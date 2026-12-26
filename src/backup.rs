//! One file that holds everything, and the way back from it.
//!
//! The file is a plain zip of what is on disk. All of that is encrypted
//! already, so the backup needs the same password and shows nothing without.

use std::{
    fs::{self, File},
    io::{BufReader, BufWriter, Read, Write},
    path::Path,
};

use zip::{CompressionMethod, ZipArchive, ZipWriter, write::SimpleFileOptions};

use crate::{
    error::{Error, Result},
    store::Vault,
};

const DATABASE: &str = "inkognize.db";
const PASSWORDS: &str = "vault.json";

fn broken(e: impl std::fmt::Display) -> Error {
    Error::Internal(format!("backup: {e}"))
}

/// Write a backup of an open vault, then read all of it back as a test.
/// `progress` gets the files done and the total, which counts both rounds.
pub fn create(vault: &Vault, data: &Path, to: &Path, progress: &dyn Fn(usize, usize)) -> Result<()> {
    if let Some(folder) = to.parent() {
        fs::create_dir_all(folder)?;
    }
    let part = to.with_extension("part");
    let copy = to.with_extension("db-part");
    let result = vault.while_keeping_files(|| {
        // Password changes only replace this file as a whole.
        let passwords = fs::read(data.join(PASSWORDS))?;
        let files = vault.copy_database(&copy)?;
        let total = files.len() * 2;
        let mut zip = ZipWriter::new(BufWriter::new(File::create(&part)?));
        let plain = SimpleFileOptions::default().compression_method(CompressionMethod::Stored).large_file(true);
        zip.start_file(PASSWORDS, plain).map_err(broken)?;
        zip.write_all(&passwords)?;
        zip.start_file(DATABASE, plain).map_err(broken)?;
        std::io::copy(&mut File::open(&copy)?, &mut zip)?;
        for (n, id) in files.iter().enumerate() {
            zip.start_file(format!("files/{id}"), plain).map_err(broken)?;
            zip.write_all(&fs::read(data.join("files").join(id))?)?;
            progress(n + 1, total);
        }
        let mut file = zip.finish().map_err(broken)?;
        file.flush()?;
        file.get_ref().sync_all()?;
        drop(file);

        let mut zip = ZipArchive::new(BufReader::new(File::open(&part)?)).map_err(broken)?;
        for (n, id) in files.iter().enumerate() {
            let mut sealed = Vec::new();
            zip.by_name(&format!("files/{id}")).map_err(broken)?.read_to_end(&mut sealed)?;
            vault.keys.open_file(id, &sealed)?;
            progress(files.len() + n + 1, total);
        }
        for name in [PASSWORDS, DATABASE] {
            // Reading to the end checks the checksum.
            std::io::copy(&mut zip.by_name(name).map_err(broken)?, &mut std::io::sink())?;
        }
        drop(zip);
        fs::rename(&part, to)?;
        Ok(())
    });
    let _ = fs::remove_file(&copy);
    if result.is_err() {
        let _ = fs::remove_file(&part);
    }
    result
}

/// Unpack a backup into a data folder that holds no vault yet.
pub fn restore(from: &Path, data: &Path) -> std::result::Result<usize, String> {
    if data.join(PASSWORDS).exists() || data.join(DATABASE).exists() {
        return Err(format!("{} already holds notes. Move that folder away first.", data.display()));
    }
    let bad = |e: &dyn std::fmt::Display| format!("{}: {e}", from.display());
    let mut zip = ZipArchive::new(BufReader::new(File::open(from).map_err(|e| bad(&e))?)).map_err(|e| bad(&e))?;
    let names: Vec<String> = zip.file_names().map(|n| n.map(String::from)).collect::<std::result::Result<_, _>>().map_err(|e| bad(&e))?;
    // Only names this app writes, so nothing lands outside the folder.
    let is_file = |n: &str| n.strip_prefix("files/").is_some_and(|id| id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()));
    let known = names.iter().all(|n| n == PASSWORDS || n == DATABASE || is_file(n));
    if !known || ![PASSWORDS, DATABASE].iter().all(|n| names.iter().any(|m| m == n)) {
        return Err(bad(&"this is not an Inkognize backup"));
    }
    let text = |e: std::io::Error| e.to_string();
    let temp = data.join("restoring");
    let _ = fs::remove_dir_all(&temp);
    fs::create_dir_all(temp.join("files")).map_err(text)?;
    let unpack = |zip: &mut ZipArchive<_>| -> std::result::Result<(), String> {
        for name in &names {
            let mut file = File::create(temp.join(name)).map_err(text)?;
            std::io::copy(&mut zip.by_name(name).map_err(|e| bad(&e))?, &mut file).map_err(|e| bad(&e))?;
            file.sync_all().map_err(text)?;
        }
        Ok(())
    };
    if let Err(e) = unpack(&mut zip) {
        let _ = fs::remove_dir_all(&temp);
        return Err(e);
    }
    // Only succeeds when empty.
    let _ = fs::remove_dir(data.join("files"));
    // The passwords come last: without them, the app sees no vault.
    for name in ["files", DATABASE, PASSWORDS] {
        fs::rename(temp.join(name), data.join(name)).map_err(text)?;
    }
    let _ = fs::remove_dir(&temp);
    Ok(names.len() - 2)
}
