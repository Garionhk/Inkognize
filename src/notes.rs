//! Pages as notes for other programs: one Markdown file per page with its
//! picture, as a ZIP or written into the folder of an Obsidian vault.
//!
//! In a vault, a file that the user changed there is never touched.

use std::{
    collections::{BTreeMap, HashSet},
    fs,
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
    sync::Mutex,
};

use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

use crate::{
    crypto::hex,
    error::{Error, Result},
    decide::NotebookId,
    export::{self, Page},
    markdown::map_pictures,
    store::{Vault, drive_of},
};

/// Everything is written below this folder of a vault.
const TOP: &str = "Inkognize";
const PICTURES: &str = "pictures";

/// What the user chose in the settings.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Target {
    pub folder: String,
    pub notebooks: Vec<NotebookId>,
    /// Write changes regularly, without being asked.
    pub auto: bool,
    /// The drive that the app itself was on, when the folder was chosen.
    pub drive: String,
}

impl Target {
    pub fn load(vault: &Vault) -> Result<Self> {
        let mut target: Self = serde_json::from_str(&vault.setting("notes_to", "{}")?)?;
        if let Some(moved) = moved(&target.folder, &target.drive, &vault.drive()).filter(|f| Path::new(f).is_dir()) {
            target.folder = moved;
        }
        Ok(target)
    }

    pub fn save(&mut self, vault: &Vault) -> Result<()> {
        if !self.folder.is_empty() {
            open_folder(&self.folder)?;
        }
        self.drive = vault.drive();
        vault.set_setting("notes_to", &serde_json::to_string(self)?)
    }
}

/// The same folder, after the drive that it shares with the app got another letter.
fn moved(folder: &str, before: &str, now: &str) -> Option<String> {
    let same = !before.is_empty() && !now.is_empty() && before != now && drive_of(folder)?.eq_ignore_ascii_case(before);
    same.then(|| format!("{now}{}", &folder[2..]))
}

fn open_folder(folder: &str) -> Result<PathBuf> {
    let path = PathBuf::from(folder);
    if folder.is_empty() {
        Err(Error::Bad("no_notes_folder"))
    } else if !path.is_absolute() || !path.is_dir() {
        Err(Error::Bad("notes_folder_gone"))
    } else {
        Ok(path)
    }
}

// ---- one note ----

/// A name that every system and Obsidian's links accept.
fn file_name(text: &str) -> String {
    let clean: String = text
        .chars()
        .map(|c| if c.is_control() || c.is_whitespace() || r#"\/:*?"<>|#^[]%"#.contains(c) { ' ' } else { c })
        .collect();
    let clean: String = clean.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(60).collect();
    clean.trim_matches(['.', ' ']).into()
}

/// The folder of a page's notebook, and the name of its note without `.md`.
fn place(page: &Page) -> (String, String) {
    let folder = file_name(&page.notebook);
    let label = if page.label.is_empty() { format!("page {}", page.version) } else { page.label.clone() };
    (if folder.is_empty() { "Unsorted".into() } else { folder }, file_name(&format!("{label} {}", page.digest.title)))
}

/// The pictures of a note: their names in the vault and their files. A name
/// changes whenever the picture does, so none is ever overwritten.
fn pictures(page: &Page) -> Vec<(String, &str)> {
    let label = if page.label.is_empty() { format!("page-{}", page.version) } else { page.label.clone() };
    let name = |file: &str, end: &str| format!("{label}-{}.{end}", &file[..file.len().min(8)]);
    if page.typed {
        return page.files.iter().map(|(old, file)| (name(file, old.rsplit('.').next().unwrap_or("jpg")), &**file)).collect();
    }
    vec![(name(&page.picture, "jpg"), &page.picture)]
}

/// Obsidian allows no spaces in a tag, and no tag of digits alone.
fn tag(word: &str) -> Option<String> {
    let word = word.split_whitespace().collect::<Vec<_>>().join("-");
    let word: String = word.chars().filter(|&c| c.is_alphanumeric() || matches!(c, '-' | '_')).collect();
    let word = word.trim_matches('-');
    word.chars().any(|c| !c.is_numeric()).then(|| word.into())
}

fn note(page: &Page) -> Result<String> {
    // JSON strings and lists are valid YAML.
    let mut out = String::from("---\n");
    let mut line = |name: &str, value: String| out += &format!("{name}: {value}\n");
    if !page.digest.title.is_empty() {
        line("title", serde_json::to_string(&page.digest.title)?);
        line("aliases", serde_json::to_string(&[&page.digest.title])?);
    }
    if !page.label.is_empty() {
        line("notebook", serde_json::to_string(&page.notebook)?);
        line("page", serde_json::to_string(&page.label)?);
    }
    line("created", page.created.clone());
    let mut tags: Vec<String> = Vec::new();
    for tag in page.digest.keywords.iter().filter_map(|k| tag(k)) {
        if !tags.contains(&tag) {
            tags.push(tag);
        }
    }
    if !tags.is_empty() {
        line("tags", serde_json::to_string(&tags)?);
    }
    if !page.digest.names.is_empty() {
        line("names", serde_json::to_string(&page.digest.names)?);
    }
    out += "---\n\n";
    if !page.digest.summary.is_empty() {
        out += &format!("> {}\n\n", export::escape(&page.digest.summary));
    }
    let pictures = pictures(page);
    if page.typed {
        out += &map_pictures(&page.text, |name| {
            let n = page.files.iter().position(|f| f.0 == name)?;
            Some(format!("{PICTURES}/{}", pictures[n].0))
        });
        out.push('\n');
        // Other programs can't draw on a note, so its sheets follow as pictures.
        for (n, _) in page.files.iter().enumerate().filter(|(_, f)| crate::pad::is_sheet(&f.0)) {
            out += &format!("\n![✎]({PICTURES}/{})\n", pictures[n].0);
        }
        return Ok(out);
    }
    out += &format!("![{}]({PICTURES}/{})\n\n", page.label, pictures[0].0);
    out += &export::body(page);
    Ok(out)
}

// ---- ZIP ----

pub fn zip(vault: &Vault, pages: &[Page]) -> Result<Vec<u8>> {
    let failed = |e: zip::result::ZipError| Error::Internal(format!("export: {e:?}"));
    let mut zip = ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let mut taken = HashSet::new();
    for page in pages {
        let (folder, stem) = place(page);
        let mut name = format!("{folder}/{stem}.md");
        // Two photos of the same page can be chosen.
        let mut n = 2;
        while !taken.insert(name.to_lowercase()) {
            name = format!("{folder}/{stem} ({n}).md");
            n += 1;
        }
        zip.start_file(name, SimpleFileOptions::default()).map_err(failed)?;
        zip.write_all(note(page)?.as_bytes())?;
        let stored = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        for (name, file) in pictures(page) {
            let name = format!("{folder}/{PICTURES}/{name}");
            // The same photo may have been chosen twice.
            if taken.insert(name.to_lowercase()) {
                zip.start_file(name, stored).map_err(failed)?;
                zip.write_all(&vault.read_file(file)?.1)?;
            }
        }
    }
    Ok(zip.finish().map_err(failed)?.into_inner())
}

// ---- Obsidian ----

/// What was written into the vault. Kept in the encrypted database, so nothing
/// in the vault can send a write to another place.
#[derive(Default, Serialize, Deserialize)]
struct Written {
    /// Folders by notebook code. They keep their name when a notebook gets a new title.
    folders: BTreeMap<String, String>,
    /// Notes by page version.
    notes: BTreeMap<i64, Entry>,
}

#[derive(Clone, Serialize, Deserialize)]
struct Entry {
    label: String,
    /// Below the top folder, with `/`.
    path: String,
    hash: String,
    /// Names and hashes.
    #[serde(default)]
    pictures: Vec<(String, String)>,
    /// The only one, in lists of the first version with this export.
    #[serde(default, skip_serializing)]
    picture: String,
    #[serde(default, skip_serializing)]
    picture_hash: String,
}

/// A note that was left alone.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Left {
    pub id: i64,
    pub label: String,
    /// Changed in the vault. Otherwise it was moved or deleted there.
    pub changed: bool,
}

#[derive(Debug, Default, PartialEq, Eq, Serialize)]
pub struct Report {
    pub written: usize,
    pub updated: usize,
    pub same: usize,
    /// Not read yet, so they come later.
    pub waiting: usize,
    /// Notes of pages that are no longer in their notebook.
    pub gone: usize,
    pub failed: usize,
    pub left: Vec<Left>,
}

fn hash(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

fn read(path: &Path) -> Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// Write completely or not at all, so a sync program never sees half a file.
fn put(path: &Path, bytes: &[u8]) -> Result<()> {
    let folder = path.parent().unwrap_or(path);
    fs::create_dir_all(folder)?;
    // Obsidian ignores names with a dot in front.
    let part = folder.join(".inkognize-part");
    let result = fs::write(&part, bytes).and_then(|()| fs::rename(&part, path));
    if result.is_err() {
        let _ = fs::remove_file(&part);
    }
    Ok(result?)
}

/// Write a new file under a free name, and return that. A file with exactly
/// this content is taken as written before.
fn put_new(top: &Path, folder: &str, stem: &str, bytes: &[u8]) -> Result<String> {
    for n in 1.. {
        let name = if n == 1 { format!("{folder}/{stem}.md") } else { format!("{folder}/{stem} ({n}).md") };
        match read(&top.join(&name))? {
            Some(there) if there == bytes => return Ok(name),
            Some(_) => {}
            None => {
                put(&top.join(&name), bytes)?;
                return Ok(name);
            }
        }
    }
    unreachable!()
}

/// Delete a file of ours, unless it was changed.
fn remove(top: &Path, name: &str, expected: &str) -> Result<()> {
    let path = top.join(name);
    if read(&path)?.is_some_and(|bytes| hash(&bytes) == expected) {
        fs::remove_file(path)?;
    }
    Ok(())
}

/// Bring the notes of these pages up to date. With `again`, notes that would
/// be left alone get a new file next to the old one.
pub fn write(vault: &Vault, folder: &str, pages: &[Page], again: bool) -> Result<Report> {
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let top = open_folder(folder)?.join(TOP);
    // Without the folder this is another vault, or the user wants a new start.
    let mut written: Written = if top.is_dir() { serde_json::from_str(&vault.setting("notes_written", "{\"folders\":{},\"notes\":{}}")?)? } else { Written::default() };
    fs::create_dir_all(&top)?;
    let mut report = Report::default();
    for page in pages {
        if page.waiting {
            report.waiting += 1;
        } else if let Err(e) = write_one(vault, &top, page, again, &mut written, &mut report) {
            eprintln!("note: {e}");
            report.failed += 1;
        }
    }
    for id in written.notes.keys() {
        report.gone += usize::from(!vault.is_shown(*id)?);
    }
    vault.set_setting("notes_written", &serde_json::to_string(&written)?)?;
    Ok(report)
}

fn write_one(vault: &Vault, top: &Path, page: &Page, again: bool, written: &mut Written, report: &mut Report) -> Result<()> {
    let text = note(page)?;
    let new_hash = hash(text.as_bytes());

    // The note of this photo, or of the older photo that it replaced.
    let mut key = written.notes.contains_key(&page.version).then_some(page.version);
    if key.is_none() && !page.label.is_empty() {
        for (&id, entry) in &written.notes {
            if entry.label == page.label && !vault.is_shown(id)? {
                key = Some(id);
            }
        }
    }
    let mut old = key.and_then(|k| written.notes.get(&k)).cloned();
    if let Some(entry) = &old {
        let there = read(&top.join(&entry.path))?.map(|bytes| hash(&bytes));
        let changed = there.as_ref().is_some_and(|h| *h != entry.hash && *h != new_hash);
        if there.is_some() && entry.hash == new_hash {
            report.same += 1;
            return Ok(());
        }
        if there.is_none() || changed {
            if !again {
                report.left.push(Left { id: page.version, label: page.label.clone(), changed });
                return Ok(());
            }
            // The old note and its picture now belong to the user.
            old = None;
        }
    }

    let (folder, stem) = place(page);
    let code = page.label.split('-').next().unwrap_or_default();
    let folder = written.folders.entry(code.into()).or_insert(folder).clone();
    let mut stored = Vec::new();
    for (name, file) in pictures(page) {
        let name = format!("{folder}/{PICTURES}/{name}");
        let bytes = vault.read_file(file)?.1;
        if !top.join(&name).exists() {
            put(&top.join(&name), &bytes)?;
        }
        stored.push((name, hash(&bytes)));
    }
    let path = match &old {
        // Links in the vault point to this name.
        Some(entry) if entry.label == page.label => {
            put(&top.join(&entry.path), text.as_bytes())?;
            entry.path.clone()
        }
        _ => put_new(top, &folder, &stem, text.as_bytes())?,
    };
    let entry = Entry { label: page.label.clone(), path, hash: new_hash, pictures: stored, picture: String::new(), picture_hash: String::new() };
    match &old {
        Some(old) => {
            report.updated += 1;
            if old.path != entry.path {
                remove(top, &old.path, &old.hash)?;
            }
            let first = Some((&old.picture, &old.picture_hash)).filter(|p| !p.0.is_empty());
            for (name, hash) in old.pictures.iter().map(|(n, h)| (n, h)).chain(first) {
                if !entry.pictures.iter().any(|p| p.0 == *name) {
                    remove(top, name, hash)?;
                }
            }
        }
        None => report.written += 1,
    }
    if let Some(key) = key {
        written.notes.remove(&key);
    }
    written.notes.insert(page.version, entry);
    Ok(())
}

/// Write the chosen notebooks, and remember how it went.
pub fn write_all(vault: &Vault, again: bool) -> Result<Report> {
    let target = Target::load(vault)?;
    let result = (|| {
        let mut pages = Vec::new();
        for id in &target.notebooks {
            pages.extend(vault.export_pages(Some(*id), &[])?);
        }
        write(vault, &target.folder, &pages, again)
    })();
    let last = match &result {
        Ok(report) => serde_json::json!({ "report": report }),
        Err(Error::Bad(key)) => serde_json::json!({ "problem": key }),
        Err(_) => serde_json::json!({ "problem": "internal" }),
    };
    vault.set_setting("notes_last", &last.to_string())?;
    result
}

/// The vaults that Obsidian on this computer knows.
pub fn vaults() -> Vec<String> {
    let env = |name| std::env::var_os(name).map(PathBuf::from);
    let settings = if cfg!(windows) {
        env("APPDATA")
    } else if cfg!(target_os = "macos") {
        env("HOME").map(|h| h.join("Library/Application Support"))
    } else {
        env("XDG_CONFIG_HOME").or_else(|| env("HOME").map(|h| h.join(".config")))
    };
    let list = settings.and_then(|s| fs::read_to_string(s.join("obsidian/obsidian.json")).ok());
    let mut found = list.map(|text| vaults_in(&text)).unwrap_or_default();
    found.retain(|path| Path::new(path).is_dir());
    found
}

fn vaults_in(text: &str) -> Vec<String> {
    let list: serde_json::Value = serde_json::from_str(text).unwrap_or_default();
    let vaults = list["vaults"].as_object().into_iter().flat_map(|v| v.values());
    vaults.filter_map(|v| Some(v["path"].as_str()?.to_owned())).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::digest::Digest;

    #[test]
    fn a_folder_on_the_same_thumb_drive_is_found_again() {
        assert_eq!(moved(r"e:\Notes\筆記", "E:", "F:").as_deref(), Some(r"F:\Notes\筆記"));
        assert_eq!(moved(r"E:\Notes", "E:", "E:"), None);
        assert_eq!(moved(r"C:\Notes", "E:", "F:"), None);
        assert_eq!(moved("/Volumes/Stick/Notes", "", ""), None);
        assert_eq!(moved(r"E:\Notes", "", "F:"), None);
    }

    #[test]
    fn a_note_has_everything_another_program_needs() {
        let words = |list: &[&str]| list.iter().map(|w| w.to_string()).collect::<Vec<_>>();
        let page = Page {
            version: 3,
            label: "A01-2".into(),
            notebook: "A01 Garden".into(),
            text: "- [ ] 買紙 #home\n100% ==5== $3".into(),
            digest: Digest {
                title: "Shelf: \"new\" / old?".into(),
                summary: "A shelf.".into(),
                keywords: words(&["garden shed", "2026", "買紙", "C++", "garden shed"]),
                todos: words(&["買紙"]),
                ..Digest::default()
            },
            created: "2026-12-27T14:33:00".into(),
            picture: "0123456789abcdef".into(),
            waiting: false,
            typed: false,
            files: Vec::new(),
            ink: None,
        };
        assert_eq!(
            note(&page).unwrap(),
            "---\ntitle: \"Shelf: \\\"new\\\" / old?\"\naliases: [\"Shelf: \\\"new\\\" / old?\"]\nnotebook: \"A01 Garden\"\npage: \"A01-2\"\n\
             created: 2026-12-27T14:33:00\ntags: [\"garden-shed\",\"買紙\",\"C\"]\n---\n\n> A shelf.\n\n\
             ![A01-2](pictures/A01-2-01234567.jpg)\n\n\\- \\[ \\] 買紙 \\#home  \n100% \\=\\=5\\=\\= \\$3\n\n- [ ] 買紙\n\n"
        );
        assert_eq!(place(&page), ("A01 Garden".into(), "A01-2 Shelf new old".into()));
    }

    #[test]
    fn names_are_safe_on_every_system() {
        assert_eq!(file_name("../a\\b\tc: 計劃?  "), "a b c 計劃");
        assert_eq!(file_name(&"計".repeat(99)).chars().count(), 60);
        assert_eq!(file_name("..."), "");
    }

    #[test]
    fn finds_the_vaults_of_obsidian() {
        assert_eq!(vaults_in(r#"{"vaults":{"a":{"path":"D:\\Notes","ts":1},"b":{}}}"#), ["D:\\Notes"]);
        assert!(vaults_in("?").is_empty());
    }
}
