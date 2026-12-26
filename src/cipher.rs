//! The cryptography of the database, for SQLCipher.
//!
//! SQLCipher normally links to OpenSSL, which would be a second file next to
//! the program. This gives it the same algorithms from Rust, so databases
//! made with either can be read by the other.
//!
//! `.cargo/config.toml` tells SQLCipher the name of the setup function.

use std::{
    ffi::{c_char, c_int, c_void},
    panic::catch_unwind,
    slice,
};

use aes::Aes256;
use cbc::cipher::{BlockModeDecrypt, BlockModeEncrypt, KeyIvInit, block_padding::NoPadding};
use hmac::{Hmac, KeyInit, Mac};
use sha1::Sha1;
use sha2::{Sha256, Sha512};

const OK: c_int = 0;
const ERROR: c_int = 1;
const KEY: usize = 32;
const BLOCK: usize = 16;

type Bytes = *const u8;

/// `struct sqlcipher_provider` in sqlcipher.c.
#[repr(C)]
pub struct Provider {
    init: Option<extern "C" fn() -> c_int>,
    shutdown: Option<extern "C" fn()>,
    name: extern "C" fn(*mut c_void) -> *const c_char,
    add_random: extern "C" fn(*mut c_void, *const c_void, c_int) -> c_int,
    random: extern "C" fn(*mut c_void, *mut c_void, c_int) -> c_int,
    hmac: extern "C" fn(*mut c_void, c_int, Bytes, c_int, Bytes, c_int, Bytes, c_int, *mut u8) -> c_int,
    kdf: extern "C" fn(*mut c_void, c_int, Bytes, c_int, Bytes, c_int, c_int, c_int, *mut u8) -> c_int,
    cipher: extern "C" fn(*mut c_void, c_int, Bytes, c_int, Bytes, Bytes, c_int, *mut u8) -> c_int,
    cipher_name: extern "C" fn(*mut c_void) -> *const c_char,
    key_size: extern "C" fn(*mut c_void) -> c_int,
    iv_size: extern "C" fn(*mut c_void) -> c_int,
    block_size: extern "C" fn(*mut c_void) -> c_int,
    hmac_size: extern "C" fn(*mut c_void, c_int) -> c_int,
    ctx_init: extern "C" fn(*mut *mut c_void) -> c_int,
    ctx_free: extern "C" fn(*mut *mut c_void) -> c_int,
    fips: extern "C" fn(*mut c_void) -> c_int,
    next: *mut Provider,
}

/// Called by SQLCipher when it starts. It sets `next` itself.
///
/// # Safety
/// `provider` points to a `sqlcipher_provider`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn inkognize_sqlcipher_setup(provider: *mut Provider) -> c_int {
    // SAFETY: SQLCipher passes memory it has just allocated for this struct.
    unsafe {
        let next = (&raw const (*provider).next).read();
        provider.write(Provider {
            init: None,
            shutdown: None,
            name,
            add_random,
            random,
            hmac,
            kdf,
            cipher,
            cipher_name,
            key_size,
            iv_size,
            block_size,
            hmac_size,
            ctx_init: nothing,
            ctx_free: nothing,
            fips,
            next,
        });
    }
    OK
}

/// Keeps the setup function in the program. Only C code calls it, which the
/// linker of some systems doesn't look at in time.
pub fn link() {
    std::hint::black_box(inkognize_sqlcipher_setup as unsafe extern "C" fn(*mut Provider) -> c_int);
}

/// # Safety
/// `data` points to `len` bytes, or is null with `len` 0.
unsafe fn bytes<'a>(data: Bytes, len: c_int) -> &'a [u8] {
    if data.is_null() || len <= 0 {
        return &[];
    }
    // SAFETY: see above.
    unsafe { slice::from_raw_parts(data, len as usize) }
}

/// A panic must not cross into C.
fn guard(work: impl FnOnce() -> Option<()> + std::panic::UnwindSafe) -> c_int {
    if catch_unwind(work).ok().flatten().is_some() { OK } else { ERROR }
}

extern "C" fn name(_: *mut c_void) -> *const c_char {
    c"rustcrypto".as_ptr()
}
extern "C" fn cipher_name(_: *mut c_void) -> *const c_char {
    c"aes-256-cbc".as_ptr()
}
extern "C" fn key_size(_: *mut c_void) -> c_int {
    KEY as c_int
}
extern "C" fn iv_size(_: *mut c_void) -> c_int {
    BLOCK as c_int
}
extern "C" fn block_size(_: *mut c_void) -> c_int {
    BLOCK as c_int
}
extern "C" fn nothing(_: *mut *mut c_void) -> c_int {
    OK
}
extern "C" fn fips(_: *mut c_void) -> c_int {
    0
}
extern "C" fn hmac_size(_: *mut c_void, algorithm: c_int) -> c_int {
    match algorithm {
        0 => 20,
        1 => 32,
        2 => 64,
        _ => 0,
    }
}

/// The system's generator needs no extra randomness.
extern "C" fn add_random(_: *mut c_void, _: *const c_void, _: c_int) -> c_int {
    OK
}

extern "C" fn random(_: *mut c_void, out: *mut c_void, len: c_int) -> c_int {
    guard(|| {
        if len <= 0 {
            return Some(());
        }
        // SAFETY: SQLCipher passes a buffer of `len` bytes.
        let out = unsafe { slice::from_raw_parts_mut(out.cast::<u8>(), len as usize) };
        getrandom::fill(out).ok()
    })
}

extern "C" fn hmac(_: *mut c_void, algorithm: c_int, key: Bytes, key_len: c_int, a: Bytes, a_len: c_int, b: Bytes, b_len: c_int, out: *mut u8) -> c_int {
    guard(|| {
        if a.is_null() {
            return None;
        }
        // SAFETY: SQLCipher passes buffers with these sizes, and `out` has
        // `hmac_size` bytes.
        unsafe {
            let (key, a, b) = (bytes(key, key_len), bytes(a, a_len), bytes(b, b_len));
            macro_rules! run {
                ($hash:ty) => {{
                    let tag = Hmac::<$hash>::new_from_slice(key).ok()?.chain_update(a).chain_update(b).finalize().into_bytes();
                    slice::from_raw_parts_mut(out, tag.len()).copy_from_slice(&tag);
                }};
            }
            match algorithm {
                0 => run!(Sha1),
                1 => run!(Sha256),
                2 => run!(Sha512),
                _ => return None,
            }
        }
        Some(())
    })
}

extern "C" fn kdf(_: *mut c_void, algorithm: c_int, pass: Bytes, pass_len: c_int, salt: Bytes, salt_len: c_int, rounds: c_int, key_len: c_int, key: *mut u8) -> c_int {
    guard(|| {
        let rounds = u32::try_from(rounds).ok().filter(|&r| r > 0)?;
        // SAFETY: SQLCipher passes buffers with these sizes.
        let (pass, salt, key) = unsafe { (bytes(pass, pass_len), bytes(salt, salt_len), slice::from_raw_parts_mut(key, usize::try_from(key_len).ok()?)) };
        match algorithm {
            0 => pbkdf2::pbkdf2_hmac::<Sha1>(pass, salt, rounds, key),
            1 => pbkdf2::pbkdf2_hmac::<Sha256>(pass, salt, rounds, key),
            2 => pbkdf2::pbkdf2_hmac::<Sha512>(pass, salt, rounds, key),
            _ => return None,
        }
        Some(())
    })
}

/// AES-256-CBC without padding. `mode` is 1 to encrypt and 0 to decrypt.
extern "C" fn cipher(_: *mut c_void, mode: c_int, key: Bytes, key_len: c_int, iv: Bytes, input: Bytes, len: c_int, out: *mut u8) -> c_int {
    guard(|| {
        let len = usize::try_from(len).ok()?;
        // SAFETY: the sizes are as announced above, and `out` has `len` bytes.
        // SQLCipher may pass the same buffer twice, so the input is copied
        // first and never read afterwards.
        let (key, iv, out) = unsafe {
            std::ptr::copy(input, out, len);
            (bytes(key, key_len), bytes(iv, BLOCK as c_int), slice::from_raw_parts_mut(out, len))
        };
        if mode == 1 {
            cbc::Encryptor::<Aes256>::new_from_slices(key, iv).ok()?.encrypt_padded::<NoPadding>(out, len).ok()?;
        } else {
            cbc::Decryptor::<Aes256>::new_from_slices(key, iv).ok()?.decrypt_padded::<NoPadding>(out).ok()?;
        }
        Some(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use hex_literal::hex;
    use std::ptr::null_mut;

    #[test]
    fn known_answers() {
        // NIST SP 800-38A, F.2.5 (CBC-AES256), first two blocks.
        let key = hex!("603deb1015ca71be2b73aef0857d77811f352c073b6108d72d9810a30914dff4");
        let iv = hex!("000102030405060708090a0b0c0d0e0f");
        let plain = hex!("6bc1bee22e409f96e93d7e117393172aae2d8a571e03ac9c9eb76fac45af8e51");
        let sealed = hex!("f58c4c04d6e5f1ba779eabfb5f7bfbd69cfc4e967edb808d679f777bc6702c7d");
        let mut out = [0; 32];
        assert_eq!(cipher(null_mut(), 1, key.as_ptr(), 32, iv.as_ptr(), plain.as_ptr(), 32, out.as_mut_ptr()), OK);
        assert_eq!(out, sealed);
        // In place, as SQLCipher may do.
        let same = out.as_mut_ptr();
        assert_eq!(cipher(null_mut(), 0, key.as_ptr(), 32, iv.as_ptr(), same, 32, same), OK);
        assert_eq!(out, plain);
        // Not a whole block, and a wrong key size.
        assert_eq!(cipher(null_mut(), 1, key.as_ptr(), 32, iv.as_ptr(), plain.as_ptr(), 31, out.as_mut_ptr()), ERROR);
        assert_eq!(cipher(null_mut(), 1, key.as_ptr(), 16, iv.as_ptr(), plain.as_ptr(), 32, out.as_mut_ptr()), ERROR);

        // RFC 4231, case 2, with the text in two parts.
        let mut tag = [0; 64];
        assert_eq!(hmac(null_mut(), 2, b"Jefe".as_ptr(), 4, b"what do ya want ".as_ptr(), 16, b"for nothing?".as_ptr(), 12, tag.as_mut_ptr()), OK);
        assert_eq!(tag, hex!("164b7a7bfcf819e2e395fbe73b56e0a387bd64222e831fd610270cd7ea2505549758bf75c05a994a6d034f65f8f0e6fdcaeab1a34d4a6b4b636e070a38bce737"));

        // RFC 6070, case 2.
        let mut key = [0; 20];
        assert_eq!(kdf(null_mut(), 0, b"password".as_ptr(), 8, b"salt".as_ptr(), 4, 2, 20, key.as_mut_ptr()), OK);
        assert_eq!(key, hex!("ea6c014dc72d6f8ccd1ed92ace1d41f0d8de8957"));
    }
}
