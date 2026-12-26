//! Passwords and file encryption.
//!
//! Adapted from Ghostline's `keystore.rs`, `atrest.rs` and `primitives.rs`.
//! A random master key is locked twice with Argon2id: with the password, and
//! with a second password for when the first is forgotten. Changing one
//! re-encrypts only the master key. Older vaults have a printed recovery key
//! instead of the second password, until one is set.

use std::{fs, io::Write, path::Path};

use argon2::{Algorithm, Argon2, Params, Version};
use base64::{Engine, engine::general_purpose::STANDARD as B64};
use chacha20poly1305::{
    KeyInit, XChaCha20Poly1305,
    aead::{Aead, Payload},
};
use hkdf::Hkdf;
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

const VERSION: u8 = 1;
const NONCE: usize = 24;
/// No I, L, O or U, so a recovery key can be copied by hand.
const BASE32: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

#[derive(Debug, PartialEq, Eq)]
pub enum CryptoError {
    /// Wrong password or recovery key, or changed data.
    Decrypt,
    /// The vault file is damaged or from a newer version.
    BadVault,
}

impl std::fmt::Display for CryptoError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Decrypt => "could not decrypt",
            Self::BadVault => "the vault file is damaged",
        })
    }
}
impl std::error::Error for CryptoError {}

/// 32 secret bytes: wiped on drop, never printed.
#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct Secret32([u8; 32]);

impl std::fmt::Debug for Secret32 {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret32(..)")
    }
}

/// Fresh bytes from the operating system.
pub fn random<const N: usize>() -> [u8; N] {
    let mut out = [0; N];
    getrandom::fill(&mut out).expect("operating system random generator failed");
    out
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn derive(ikm: &[u8], purpose: &str) -> Secret32 {
    let mut out = Secret32([0; 32]);
    Hkdf::<Sha256>::new(None, ikm)
        .expand(format!("inkognize/v1/{purpose}").as_bytes(), &mut out.0)
        .expect("32 bytes is a valid length");
    out
}

fn seal(key: &Secret32, aad: &[u8], msg: &[u8]) -> Vec<u8> {
    let nonce: [u8; NONCE] = random();
    let sealed = seal_with(&key.0, &nonce, aad, msg);
    [&[VERSION], &nonce[..], &sealed].concat()
}

fn seal_with(key: &[u8; 32], nonce: &[u8; NONCE], aad: &[u8], msg: &[u8]) -> Vec<u8> {
    XChaCha20Poly1305::new(key.into())
        .encrypt(nonce.into(), Payload { msg, aad })
        .expect("message is far below the cipher's size limit")
}

fn open(key: &Secret32, aad: &[u8], sealed: &[u8]) -> Result<Zeroizing<Vec<u8>>, CryptoError> {
    let Some((&VERSION, rest)) = sealed.split_first() else {
        return Err(CryptoError::Decrypt);
    };
    let (nonce, msg) = rest.split_first_chunk::<NONCE>().ok_or(CryptoError::Decrypt)?;
    XChaCha20Poly1305::new((&key.0).into())
        .decrypt(nonce.into(), Payload { msg, aad })
        .map(Zeroizing::new)
        .map_err(|_| CryptoError::Decrypt)
}

/// Argon2id cost, stored in the vault file so it can be raised later.
#[derive(Clone, Copy, Serialize, Deserialize)]
struct Cost {
    memory_kib: u32,
    passes: u32,
    lanes: u32,
}

const COST: Cost = Cost { memory_kib: 64 * 1024, passes: 3, lanes: 4 };

impl Cost {
    fn derive(self, password: &str, salt: &[u8]) -> Result<Secret32, CryptoError> {
        // A damaged file must not hang or exhaust the machine.
        if self.memory_kib > 1024 * 1024 || self.passes > 16 || self.lanes > 16 {
            return Err(CryptoError::BadVault);
        }
        let params = Params::new(self.memory_kib, self.passes, self.lanes, Some(32))
            .map_err(|_| CryptoError::BadVault)?;
        let mut key = Secret32([0; 32]);
        Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
            .hash_password_into(password.as_bytes(), salt, &mut key.0)
            .map_err(|_| CryptoError::BadVault)?;
        Ok(key)
    }
}

/// The only file that isn't encrypted as a whole. It holds no readable secret.
#[derive(Serialize, Deserialize)]
pub struct VaultFile {
    version: u8,
    cost: Cost,
    salt: String,
    by_password: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    second: Option<Locked>,
    /// Only in older vaults without a second password.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    by_recovery: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Recovery {
    Second,
    Key,
    None,
}

/// The master key, locked with a password.
#[derive(Serialize, Deserialize)]
struct Locked {
    salt: String,
    key: String,
}

/// The keys in use while unlocked.
pub struct Keys {
    master: Secret32,
    files: Secret32,
}

impl Keys {
    fn new(master: Secret32) -> Self {
        Self { files: derive(&master.0, "files"), master }
    }

    /// SQLCipher's raw key, as the statement that sets it.
    pub fn database_pragma(&self) -> Zeroizing<String> {
        Zeroizing::new(format!("PRAGMA key = \"{}\";", *self.database_key()))
    }

    /// The raw key in SQLCipher's notation.
    pub fn database_key(&self) -> Zeroizing<String> {
        let key = derive(&self.master.0, "database");
        let hex = Zeroizing::new(hex(&key.0));
        Zeroizing::new(format!("x'{}'", *hex))
    }

    /// Encrypt a file. It opens only under the same id.
    pub fn seal_file(&self, id: &str, plain: &[u8]) -> Vec<u8> {
        seal(&self.files, format!("file/{id}").as_bytes(), plain)
    }

    pub fn open_file(&self, id: &str, sealed: &[u8]) -> Result<Zeroizing<Vec<u8>>, CryptoError> {
        open(&self.files, format!("file/{id}").as_bytes(), sealed)
    }
}

impl VaultFile {
    pub fn create(password: &str, second: Option<&str>) -> Result<(Self, Keys), CryptoError> {
        Self::create_with(password, second, COST)
    }

    fn create_with(password: &str, second: Option<&str>, cost: Cost) -> Result<(Self, Keys), CryptoError> {
        let keys = Keys::new(Secret32(random()));
        let mut vault = Self {
            version: VERSION,
            cost,
            salt: String::new(),
            by_password: String::new(),
            second: None,
            by_recovery: None,
        };
        vault.set_password(&keys, password)?;
        if let Some(second) = second {
            vault.set_second(&keys, second)?;
        }
        Ok((vault, keys))
    }

    pub fn set_password(&mut self, keys: &Keys, password: &str) -> Result<(), CryptoError> {
        let salt: [u8; 16] = random();
        let key = self.cost.derive(password, &salt)?;
        self.salt = B64.encode(salt);
        self.by_password = B64.encode(seal(&key, b"vault/password", &keys.master.0));
        Ok(())
    }

    /// Set the second password. It replaces an older vault's recovery key.
    pub fn set_second(&mut self, keys: &Keys, second: &str) -> Result<(), CryptoError> {
        let salt: [u8; 16] = random();
        let key = self.cost.derive(second, &salt)?;
        self.second = Some(Locked { salt: B64.encode(salt), key: B64.encode(seal(&key, b"vault/second", &keys.master.0)) });
        self.by_recovery = None;
        Ok(())
    }

    /// How a forgotten password can be replaced, if at all.
    pub fn recovery(&self) -> Recovery {
        match (&self.second, &self.by_recovery) {
            (Some(_), _) => Recovery::Second,
            (None, Some(_)) => Recovery::Key,
            (None, None) => Recovery::None,
        }
    }

    pub fn unlock(&self, password: &str) -> Result<Keys, CryptoError> {
        let salt = B64.decode(&self.salt).map_err(|_| CryptoError::BadVault)?;
        let key = self.cost.derive(password, &salt)?;
        self.open_master(&key, b"vault/password", &self.by_password)
    }

    /// Open with the second password, or with an older vault's recovery key.
    pub fn recover(&self, text: &str) -> Result<Keys, CryptoError> {
        if let Some(second) = &self.second {
            let salt = B64.decode(&second.salt).map_err(|_| CryptoError::BadVault)?;
            return self.open_master(&self.cost.derive(text, &salt)?, b"vault/second", &second.key);
        }
        let sealed = self.by_recovery.as_ref().ok_or(CryptoError::Decrypt)?;
        let secret = read_recovery(text).ok_or(CryptoError::Decrypt)?;
        self.open_master(&derive(&*secret, "recovery"), b"vault/recovery", sealed)
    }

    fn open_master(&self, key: &Secret32, aad: &[u8], sealed: &str) -> Result<Keys, CryptoError> {
        let sealed = B64.decode(sealed).map_err(|_| CryptoError::BadVault)?;
        let plain = open(key, aad, &sealed)?;
        let master = plain[..].try_into().map_err(|_| CryptoError::BadVault)?;
        Ok(Keys::new(Secret32(master)))
    }

    pub fn load(path: &Path) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        let vault: Self = serde_json::from_slice(&fs::read(path)?)?;
        if vault.version != VERSION {
            return Err(CryptoError::BadVault.into());
        }
        Ok(vault)
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        write_atomic(path, &serde_json::to_vec_pretty(self)?)
    }
}

/// Write a whole file, or leave the old one untouched.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let temp = path.with_extension("tmp");
    let mut file = fs::File::create(&temp)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    fs::rename(temp, path)
}

/// 160 bits as eight groups of four, as older versions showed them.
#[cfg(test)]
fn show_recovery(secret: &[u8; 20]) -> Zeroizing<String> {
    let mut out = Zeroizing::new(String::with_capacity(39));
    for (n, chunk) in secret.chunks(5).enumerate() {
        let bits = chunk.iter().fold(0u64, |acc, &b| acc << 8 | u64::from(b));
        for i in 0..8 {
            if i % 4 == 0 && n + i > 0 {
                out.push('-');
            }
            out.push(BASE32[(bits >> (35 - 5 * i) & 31) as usize] as char);
        }
    }
    out
}

fn read_recovery(text: &str) -> Option<Zeroizing<[u8; 20]>> {
    let mut values = Zeroizing::new(Vec::with_capacity(32));
    for c in text.to_ascii_uppercase().chars().filter(|c| c.is_ascii_alphanumeric()) {
        let c = match c {
            'O' => '0',
            'I' | 'L' => '1',
            c => c,
        };
        values.push(BASE32.iter().position(|&b| b as char == c)? as u64);
    }
    if values.len() != 32 {
        return None;
    }
    let mut out = Zeroizing::new([0; 20]);
    for (group, bytes) in values.chunks(8).zip(out.chunks_mut(5)) {
        let bits = group.iter().fold(0u64, |acc, v| acc << 5 | v);
        bytes.copy_from_slice(&bits.to_be_bytes()[3..]);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hex_literal::hex;

    const CHEAP: Cost = Cost { memory_kib: 64, passes: 1, lanes: 1 };

    #[test]
    fn both_passwords_open_the_same_vault() {
        let (mut vault, keys) = VaultFile::create_with("first password", Some("my second one"), CHEAP).unwrap();
        let sealed = keys.seal_file("a", b"page");

        vault.set_password(&keys, "second password").unwrap();
        assert_eq!(vault.unlock("first password").err(), Some(CryptoError::Decrypt));
        let by_password = vault.unlock("second password").unwrap();
        assert_eq!(*by_password.open_file("a", &sealed).unwrap(), b"page");
        let by_second = vault.recover("my second one").unwrap();
        assert_eq!(*by_second.open_file("a", &sealed).unwrap(), b"page");
        assert_eq!(*by_second.database_pragma(), *keys.database_pragma());
        // Each password works only in its own place.
        assert!(vault.recover("second password").is_err());
        assert!(vault.unlock("my second one").is_err());
    }

    #[test]
    fn an_older_vault_keeps_its_recovery_key_until_a_second_password_is_set() {
        let secret = random::<20>();
        let (mut vault, keys) = VaultFile::create_with("first password", None, CHEAP).unwrap();
        vault.by_recovery = Some(B64.encode(seal(&derive(&secret, "recovery"), b"vault/recovery", &keys.master.0)));
        let mut vault: VaultFile = serde_json::from_slice(&serde_json::to_vec(&vault).unwrap()).unwrap();
        assert_eq!(vault.recovery(), Recovery::Key);
        // Typed by hand: lower case, no dashes, O for 0.
        let typed = show_recovery(&secret).replace('-', " ").replace('0', "o").to_lowercase();
        assert_eq!(*vault.recover(&typed).unwrap().database_pragma(), *keys.database_pragma());
        assert!(vault.recover("0000-0000").is_err());

        vault.set_second(&keys, "my second one").unwrap();
        assert_eq!(vault.recovery(), Recovery::Second);
        assert!(vault.recover(&typed).is_err());
        assert_eq!(*vault.recover("my second one").unwrap().database_pragma(), *keys.database_pragma());
    }

    #[test]
    fn a_file_cannot_be_swapped_or_changed() {
        let keys = Keys::new(Secret32([7; 32]));
        let mut sealed = keys.seal_file("a", b"page");
        assert!(keys.open_file("b", &sealed).is_err());
        *sealed.last_mut().unwrap() ^= 1;
        assert!(keys.open_file("a", &sealed).is_err());
    }

    #[test]
    fn absurd_cost_is_refused_without_running() {
        let cost = Cost { memory_kib: u32::MAX, ..COST };
        assert_eq!(cost.derive("x", &[0; 16]).err(), Some(CryptoError::BadVault));
    }

    /// draft-irtf-cfrg-xchacha-03 appendix A.3.1.
    #[test]
    fn xchacha20poly1305_vector() {
        let key = hex!("808182838485868788898a8b8c8d8e8f909192939495969798999a9b9c9d9e9f");
        let nonce = hex!("404142434445464748494a4b4c4d4e4f5051525354555657");
        let msg = b"Ladies and Gentlemen of the class of '99: If I could offer you only one tip for the future, sunscreen would be it.";
        let sealed = seal_with(&key, &nonce, &hex!("50515253c0c1c2c3c4c5c6c7"), msg);
        assert_eq!(sealed[..16], hex!("bd6d179d3e83d43b9576579493c0e939"));
        assert_eq!(sealed[msg.len()..], hex!("c0875924c1c7987947deafd8780acf49"));
    }
}
