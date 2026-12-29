//! Notes from other programs: Markdown files with their pictures, or Google
//! Keep notes from Google Takeout. They come from a folder on this computer or
//! a ZIP. The files there are only read.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    io::{Cursor, Read, Seek},
    path::PathBuf,
    sync::Mutex,
    time::UNIX_EPOCH,
};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest as _, Sha256};
use zip::ZipArchive;

use crate::{
    crypto::hex,
    decide::NotebookId,
    error::{Error, Result},
    imaging,
    markdown::{self, is_picture},
    store::{NewNote, Origin, Vault},
};

const MAX_NOTE: u64 = 4 << 20;
const MAX_PICTURE: u64 = 60 << 20;
const MAX_INNER_ZIP: u64 = 1 << 30;
const MAX_FILES: usize = 100_000;

enum Place {
    Disk(PathBuf),
    /// Which archive, and which file in it.
    Zip(usize, usize),
    Memory(Vec<u8>),
}

struct File {
    /// Relative to the source, with `/`.
    path: String,
    place: Place,
    /// When it was made, if that is known: seconds, or local time as text.
    time: Option<Time>,
}

enum Time {
    Seconds(i64),
    Local(String),
}

trait Archive: Read + Seek + Send {}
impl<T: Read + Seek + Send> Archive for T {}

/// Where notes come from.
pub struct Source {
    name: String,
    files: Vec<File>,
    zips: Vec<ZipArchive<Box<dyn Archive>>>,
}

/// What other programs keep for themselves, and what a system adds.
fn is_hidden(path: &str) -> bool {
    path.split('/').any(|part| part.starts_with('.') || part == "__MACOSX") || path.starts_with("logseq/")
}

fn is_note(path: &str) -> bool {
    let path = path.to_lowercase();
    path.ends_with(".md") || path.ends_with(".markdown")
}

impl Source {
    /// A folder, or a ZIP file on this computer.
    pub fn folder(folder: &str) -> Result<Self> {
        let top = PathBuf::from(folder.trim().trim_matches('"'));
        if top.is_absolute() && top.is_file() && top.extension().is_some_and(|e| e.eq_ignore_ascii_case("zip")) {
            return Self::archive(Box::new(std::io::BufReader::new(fs::File::open(top)?)));
        }
        if !top.is_absolute() || !top.is_dir() {
            return Err(Error::Bad("notes_folder_gone"));
        }
        let mut files = Vec::new();
        let mut folders = vec![(top.clone(), String::new())];
        while let Some((folder, before)) = folders.pop() {
            // A folder that can't be read must not look like an empty one.
            for entry in fs::read_dir(&folder)? {
                let entry = entry?;
                let path = format!("{before}{}", entry.file_name().to_string_lossy());
                // Links could lead anywhere, also in a circle.
                let kind = entry.file_type()?;
                if is_hidden(&path) || kind.is_symlink() {
                    continue;
                }
                if kind.is_dir() {
                    folders.push((entry.path(), format!("{path}/")));
                } else {
                    let seconds = |t: std::io::Result<std::time::SystemTime>| Some(t.ok()?.duration_since(UNIX_EPOCH).ok()?.as_secs() as i64);
                    let about = entry.metadata()?;
                    // Copying a file makes a new "created", and changing it a new "modified".
                    let time = [seconds(about.created()), seconds(about.modified())].into_iter().flatten().min();
                    files.push(File { path, place: Place::Disk(entry.path()), time: time.map(Time::Seconds) });
                }
                if files.len() > MAX_FILES {
                    return Err(Error::Bad("too_many_files"));
                }
            }
        }
        Ok(Self { name: top.to_string_lossy().trim_end_matches(['/', '\\']).into(), files, zips: Vec::new() }.sorted())
    }

    pub fn zip(bytes: Vec<u8>) -> Result<Self> {
        Self::archive(Box::new(Cursor::new(bytes)))
    }

    fn archive(file: Box<dyn Archive>) -> Result<Self> {
        let mut source = Self { name: "zip".into(), files: Vec::new(), zips: Vec::new() };
        source.add_zip(file, true)?;
        // Most programs put everything into one folder with a name that changes.
        let top = source.files.first().and_then(|f| Some(f.path.split_once('/')?.0.to_owned() + "/"));
        if let Some(top) = top.filter(|top| source.files.iter().all(|f| f.path.starts_with(top))) {
            for file in &mut source.files {
                file.path.drain(..top.len());
            }
        }
        source.files.retain(|f| !is_hidden(&f.path));
        Ok(source.sorted())
    }

    fn add_zip(&mut self, file: Box<dyn Archive>, outer: bool) -> Result<()> {
        let mut zip = ZipArchive::new(file).map_err(|_| Error::Bad("bad_zip"))?;
        let mut inner = Vec::new();
        let number = self.zips.len();
        for i in 0..zip.len() {
            let file = zip.by_index_raw(i).map_err(|_| Error::Bad("bad_zip"))?;
            let path = file.name().map_err(|_| Error::Bad("bad_zip"))?.replace('\\', "/");
            if file.is_dir() || path.starts_with("__MACOSX/") {
                continue;
            }
            // Notion puts a ZIP into the ZIP.
            if outer && path.to_lowercase().ends_with(".zip") {
                drop(file);
                let mut bytes = Vec::new();
                let mut file = zip.by_index(i).map_err(|_| Error::Bad("bad_zip"))?;
                file.by_ref().take(MAX_INNER_ZIP).read_to_end(&mut bytes).map_err(|_| Error::Bad("bad_zip"))?;
                inner.push(bytes);
                continue;
            }
            let time = file.last_modified().filter(|t| t.year() > 1980).map(|t| {
                Time::Local(format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02}", t.year(), t.month(), t.day(), t.hour(), t.minute(), t.second()))
            });
            self.files.push(File { path, place: Place::Zip(number, i), time });
            if self.files.len() > MAX_FILES {
                return Err(Error::Bad("too_many_files"));
            }
        }
        self.zips.push(zip);
        for bytes in inner {
            self.add_zip(Box::new(Cursor::new(bytes)), false)?;
        }
        Ok(())
    }

    /// Single notes, by name. Their pictures are not there.
    pub fn texts(notes: Vec<(String, String)>) -> Self {
        let file = |(name, text): (String, String)| File { path: name.replace(['/', '\\'], "-"), place: Place::Memory(text.into_bytes()), time: None };
        Self { name: "files".into(), files: notes.into_iter().map(file).collect(), zips: Vec::new() }.sorted()
    }

    fn sorted(mut self) -> Self {
        self.files.sort_by(|a, b| a.path.cmp(&b.path));
        self
    }

    fn read(&mut self, file: usize, most: u64) -> Option<Vec<u8>> {
        let mut out = Vec::new();
        match &self.files[file].place {
            Place::Disk(path) => fs::File::open(path).ok()?.take(most + 1).read_to_end(&mut out).ok()?,
            Place::Zip(zip, i) => self.zips[*zip].by_index(*i).ok()?.take(most + 1).read_to_end(&mut out).ok()?,
            Place::Memory(bytes) => {
                out.clone_from(bytes);
                out.len()
            }
        };
        (out.len() as u64 <= most).then_some(out)
    }
}

/// Where the pictures of a source are.
struct Pictures {
    by_path: HashMap<String, usize>,
    by_name: HashMap<String, usize>,
}

impl Pictures {
    fn new(files: &[File]) -> Self {
        let (mut by_path, mut by_name) = (HashMap::new(), HashMap::new());
        for (i, file) in files.iter().enumerate().filter(|(_, f)| is_picture(&f.path)) {
            let path = file.path.to_lowercase();
            by_name.entry(path.rsplit('/').next().unwrap_or_default().to_owned()).or_insert(i);
            by_path.insert(path, i);
        }
        Self { by_path, by_name }
    }

    /// Next to the note, from the top, or anywhere with this name, as Obsidian does it.
    fn find(&self, note: &str, target: &str) -> Option<usize> {
        let target = target.replace('\\', "/").to_lowercase();
        let note = note.to_lowercase();
        let mut parts: Vec<&str> = note.split('/').collect();
        parts.pop();
        for part in target.split('/') {
            match part {
                "" | "." => {}
                ".." => drop(parts.pop()),
                part => parts.push(part),
            }
        }
        let name = target.rsplit('/').next().unwrap_or_default();
        let found = [self.by_path.get(&parts.join("/")), self.by_path.get(target.trim_start_matches('/')), self.by_name.get(name)].into_iter().flatten().next().copied();
        // Google Takeout writes `.jpeg` into a note and calls the file `.jpg`.
        found.or_else(|| self.by_name.get(&format!("{}.jpg", name.strip_suffix(".jpeg")?)).copied())
    }
}

/// A picture as browsers show it.
pub(crate) fn showable(bytes: Vec<u8>) -> Option<(&'static str, Vec<u8>)> {
    if bytes.starts_with(b"GIF8") {
        return Some(("image/gif", bytes));
    }
    match imaging::mime(&bytes)? {
        "image/heic" => Some(("image/jpeg", imaging::jpeg(&imaging::decode(&bytes).ok()?.into(), 92))),
        "application/pdf" => None,
        mime => Some((mime, bytes)),
    }
}

/// A name that needs no quoting in Markdown.
fn simple_name(path: &str, mime: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or_default();
    let stem = name.rsplit_once('.').map_or(name, |n| n.0);
    let stem: String = stem.chars().map(|c| if c.is_alphanumeric() || matches!(c, '-' | '_') { c } else { '-' }).take(60).collect();
    let end = match mime {
        "image/png" => "png",
        "image/webp" => "webp",
        "image/gif" => "gif",
        _ => "jpg",
    };
    format!("{}.{end}", if stem.trim_matches('-').is_empty() { "picture" } else { &stem })
}

/// The title a file name gives.
fn title_of(path: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or_default();
    let stem = name.rsplit_once('.').map_or(name, |n| n.0).trim();
    // Notion adds a long number to every name.
    match stem.rsplit_once(' ') {
        Some((title, id)) if id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()) => title.trim().into(),
        _ => stem.into(),
    }
}

/// Text in UTF-8, or in UTF-16 with its mark in front.
fn decode(bytes: &[u8]) -> Option<String> {
    let wide = |of: fn([u8; 2]) -> u16| String::from_utf16(&bytes[2..].as_chunks::<2>().0.iter().map(|p| of(*p)).collect::<Vec<_>>()).ok();
    let text = match bytes {
        [0xff, 0xfe, ..] => wide(u16::from_le_bytes)?,
        [0xfe, 0xff, ..] => wide(u16::from_be_bytes)?,
        _ => std::str::from_utf8(bytes).ok()?.trim_start_matches('\u{feff}').to_owned(),
    };
    Some(text.replace("\r\n", "\n"))
}

/// A note as Google Takeout writes it. Colors, pins and people are not used,
/// so a change to those makes no new version.
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
#[derive(Default)]
struct Keep {
    title: String,
    text_content: String,
    list_content: Vec<KeepItem>,
    labels: Vec<KeepLabel>,
    attachments: Vec<KeepFile>,
    annotations: Vec<KeepLink>,
    #[serde(skip_serializing)]
    is_trashed: bool,
    #[serde(skip_serializing)]
    is_archived: bool,
    /// In millionths of a second.
    #[serde(skip_serializing)]
    created_timestamp_usec: i64,
    #[serde(skip_serializing)]
    user_edited_timestamp_usec: i64,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
struct KeepItem {
    text: String,
    is_checked: bool,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(default)]
struct KeepLabel {
    name: String,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
struct KeepFile {
    file_path: String,
    mimetype: String,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(default)]
struct KeepLink {
    title: String,
    url: String,
}

impl Keep {
    /// None if this JSON is something else, as many programs write it.
    fn read(bytes: &[u8]) -> Option<serde_json::Result<Self>> {
        let mut json: Value = serde_json::from_slice(bytes).ok()?;
        let fields = json.as_object_mut()?;
        if !fields.contains_key("isTrashed") || !fields.contains_key("userEditedTimestampUsec") {
            return None;
        }
        fields.retain(|_, value| !value.is_null());
        Some(serde_json::from_value(json))
    }

    /// The note in Markdown. As in Keep, the pictures come first.
    fn text(&self) -> String {
        let mut parts = Vec::new();
        let pictures = self.attachments.iter().filter(|a| a.mimetype.starts_with("image/"));
        parts.extend(pictures.map(|a| format!("![](<{}{}>)", a.file_path, if is_picture(&a.file_path) { "" } else { ".jpg" })));
        parts.push(self.text_content.replace("\r\n", "\n").trim_matches('\n').trim_end().to_owned());
        let items = self.list_content.iter().filter(|i| !i.text.trim().is_empty());
        let items = items.map(|i| format!("- [{}] {}", if i.is_checked { 'x' } else { ' ' }, i.text.split_whitespace().collect::<Vec<_>>().join(" ")));
        parts.push(items.collect::<Vec<_>>().join("\n"));
        // Links that Keep shows below a note, unless they are in its text.
        for link in self.annotations.iter().filter(|l| !l.url.is_empty()) {
            if parts.iter().any(|p| p.contains(&link.url)) {
                continue;
            }
            let title = link.title.replace(['[', ']', '\n'], " ");
            parts.push(if title.trim().is_empty() { link.url.clone() } else { format!("[{}](<{}>)", title.trim(), link.url) });
        }
        parts.retain(|p| !p.is_empty());
        parts.join("\n\n")
    }
}

/// A note that was read, from any program.
struct Found {
    bytes: Vec<u8>,
    title: String,
    tags: Vec<String>,
    created: Option<i64>,
    text: String,
    origin: Origin,
    /// How to call it in the report.
    name: String,
    archived: bool,
}

enum Look {
    Note(Found),
    /// Not a note at all.
    Other,
    Empty,
    Ours,
    Trashed,
    Failed,
}

fn look(vault: &Vault, source: &mut Source, file: usize) -> Result<Look> {
    let path = source.files[file].path.clone();
    let markdown = is_note(&path);
    let Some(bytes) = source.read(file, MAX_NOTE) else { return Ok(if markdown { Look::Failed } else { Look::Other }) };
    if !markdown {
        let keep = match Keep::read(&bytes) {
            None => return Ok(Look::Other),
            Some(Err(_)) => return Ok(Look::Failed),
            Some(Ok(keep)) if keep.is_trashed => return Ok(Look::Trashed),
            Some(Ok(keep)) => keep,
        };
        let text = keep.text();
        let title = keep.title.split_whitespace().collect::<Vec<_>>().join(" ");
        if text.is_empty() && title.is_empty() {
            return Ok(Look::Empty);
        }
        let first = text.lines().find(|l| !l.is_empty() && !l.starts_with("![")).unwrap_or(&path);
        let name = if title.is_empty() { first.chars().take(60).collect() } else { title.clone() };
        let time = if keep.created_timestamp_usec > 0 { keep.created_timestamp_usec } else { keep.user_edited_timestamp_usec };
        // The file is called after the title, which can change. The time can't.
        let key = if keep.created_timestamp_usec > 0 { keep.created_timestamp_usec.to_string() } else { title_of(&path) };
        let hash = hex(&Sha256::digest(serde_json::to_vec(&keep).unwrap_or_default()));
        return Ok(Look::Note(Found {
            bytes,
            title,
            tags: keep.labels.into_iter().map(|l| l.name).filter(|l| !l.is_empty()).collect(),
            created: Some(time / 1_000_000),
            text,
            origin: Origin { source: KEEP.into(), path: key, hash },
            name,
            archived: keep.is_archived,
        }));
    }
    let Some(note) = decode(&bytes) else { return Ok(Look::Failed) };
    let (front, text) = markdown::front(&note);
    if front.page.is_some() {
        return Ok(Look::Ours);
    }
    if text.trim().is_empty() {
        return Ok(Look::Empty);
    }
    let mut text = text.to_owned();
    let mut title = title_of(&path);
    // What the author wrote counts most, then the name of a daily note, then the file.
    let mut created = vault.seconds(&front.created)?;
    if created.is_none() {
        created = vault.seconds(title.get(..10).unwrap_or_default())?;
    }
    if created.is_none() {
        created = match &source.files[file].time {
            Some(Time::Seconds(seconds)) => Some(*seconds),
            Some(Time::Local(time)) => vault.seconds(time)?,
            None => None,
        };
    }
    if !front.title.is_empty() {
        title = front.title;
    }
    let heading = text.trim_start().lines().next().and_then(|l| l.strip_prefix("# ")).map(|l| l.trim().to_owned());
    if let Some(heading) = heading {
        if ["untitled", "note", "未命名", "無標題", "无标题"].iter().any(|n| title.to_lowercase().starts_with(n)) {
            title.clone_from(&heading);
        }
        // The title stands above the note already.
        if heading == title {
            text = text.trim_start().split_once('\n').map_or(String::new(), |t| t.1.into());
        }
    }
    let hash = hex(&Sha256::digest(&bytes));
    let origin = Origin { source: source.name.clone(), path: path.clone(), hash };
    Ok(Look::Note(Found { bytes, title, tags: front.tags, created, text, origin, name: path, archived: false }))
}

/// The source of notes from Google Keep, wherever their files are.
pub const KEEP: &str = "keep";

#[derive(Debug, Default, Serialize)]
pub struct Report {
    /// Not imported before.
    pub new: usize,
    /// Imported before, and changed in the other program since then.
    pub changed: usize,
    /// Changed ones that became a newer version of their page.
    pub updated: usize,
    /// New ones that are in the notebook now.
    pub stored: usize,
    /// Changed there, but also changed or deleted here. Left alone.
    pub kept: Vec<String>,
    pub same: usize,
    pub empty: usize,
    /// Written by Inkognize itself.
    pub ours: usize,
    /// In the trash of Google Keep.
    pub trashed: usize,
    /// New ones from the archive of Google Keep.
    pub archived: usize,
    /// Files that are not text, too large, or could not be read or stored.
    pub failed: Vec<String>,
    pub pictures: usize,
    /// Notes that show a picture which isn't there or can't be read.
    pub without: Vec<String>,
    /// Files that are neither notes nor pictures.
    pub others: usize,
    /// The first new notes, to see whether this is the right place.
    pub titles: Vec<String>,
}

/// What the user chose for an import.
#[derive(Clone, Copy, Debug)]
pub struct Choice {
    /// Without a notebook, only tell what would happen.
    pub notebook: Option<NotebookId>,
    /// Notes that changed since the last import become a newer version.
    pub update: bool,
    /// Also new notes from the archive of Google Keep.
    pub archived: bool,
}

/// Import the notes into a notebook, or only look at them.
pub fn run(vault: &Vault, mut source: Source, choice: Choice) -> Result<Report> {
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());

    let pictures = Pictures::new(&source.files);
    let before = vault.imported()?;
    // Same name and content: the same note, also from another place.
    let known: HashSet<(&str, &str)> = before.iter().map(|i| (i.origin.path.rsplit('/').next().unwrap_or_default(), &*i.origin.hash)).collect();
    // A later import of a file replaces the earlier one in this list.
    let by_path: HashMap<(&str, &str), _> = before.iter().map(|i| ((&*i.origin.source, &*i.origin.path), i)).collect();

    let mut report = Report::default();
    struct Waiting {
        file: usize,
        key: String,
        created: Option<i64>,
        replaces: Option<i64>,
    }
    let mut list = Vec::new();
    // Files that are neither notes nor pictures, without their ending.
    let (mut others, mut twins) = (Vec::new(), HashSet::new());
    // Notes from Keep in this source, by the time they were made.
    let mut keeps: HashMap<String, String> = HashMap::new();
    for file in 0..source.files.len() {
        let path = source.files[file].path.clone();
        if is_picture(&path) {
            continue;
        }
        let stem = path.rsplit_once('.').map_or(&*path, |p| p.0).to_owned();
        let keep = path.to_lowercase().ends_with(".json");
        if !keep && !is_note(&path) {
            others.push(path);
            continue;
        }
        let look = look(vault, &mut source, file)?;
        if keep && !matches!(look, Look::Other) {
            twins.insert(stem.clone());
        }
        let mut note = match look {
            Look::Note(note) => note,
            Look::Other => {
                others.push(path);
                continue;
            }
            Look::Empty => {
                report.empty += 1;
                continue;
            }
            Look::Ours => {
                report.ours += 1;
                continue;
            }
            Look::Trashed => {
                report.trashed += 1;
                continue;
            }
            Look::Failed => {
                report.failed.push(path);
                continue;
            }
        };
        if keep {
            match keeps.get(&note.origin.path) {
                Some(hash) if *hash == note.origin.hash => {
                    report.same += 1;
                    continue;
                }
                // Two notes made at the same moment, by a program for example.
                Some(_) => note.origin.path = format!("{} {}", note.origin.path, title_of(&path)),
                None => drop(keeps.insert(note.origin.path.clone(), note.origin.hash.clone())),
            }
        }
        if known.contains(&(note.origin.path.rsplit('/').next().unwrap_or_default(), &*note.origin.hash)) {
            report.same += 1;
            continue;
        }
        let old = by_path.get(&(&*note.origin.source, &*note.origin.path)).copied();
        if old.is_some_and(|o| o.touched) {
            report.kept.push(note.name);
            continue;
        }
        if old.is_some() {
            report.changed += 1;
        } else {
            if note.archived {
                if !choice.archived {
                    continue;
                }
                report.archived += 1;
            }
            report.new += 1;
            if report.titles.len() < 8 {
                report.titles.push(if note.title.is_empty() { note.name } else { note.title });
            }
        }
        list.push(Waiting { file, key: note.origin.path, created: note.created, replaces: old.map(|o| o.version) });
    }
    // Takeout adds a page for the browser to every note, and lists of its own.
    let extra = |path: &str| path.rsplit_once('.').is_some_and(|p| p.1 == "html" && twins.contains(p.0)) || ["Labels.txt", "archive_browser.html"].contains(&path.rsplit('/').next().unwrap_or_default());
    report.others = others.iter().filter(|path| twins.is_empty() || !extra(path)).count();

    // Oldest first, so the pages have the order in which they were written.
    list.sort_by_key(|w| (w.created.unwrap_or(i64::MAX), w.file));
    for Waiting { file, key, created, replaces } in list {
        let path = source.files[file].path.clone();
        if replaces.is_some() && !choice.update && choice.notebook.is_some() {
            continue;
        }
        let Look::Note(note) = look(vault, &mut source, file)? else {
            report.failed.push(path);
            continue;
        };
        // New names, so that they are unique and simple within the note.
        let mut names: BTreeMap<usize, String> = BTreeMap::new();
        let mut taken: Vec<(String, &'static str, Vec<u8>)> = Vec::new();
        let mut missing = false;
        let text = markdown::map_pictures(&note.text, |target| {
            let found = pictures.find(&path, target).and_then(|picture| {
                if let Some(name) = names.get(&picture) {
                    return Some(name.clone());
                }
                let (mime, bytes) = if choice.notebook.is_some() { showable(source.read(picture, MAX_PICTURE)?)? } else { ("", Vec::new()) };
                let simple = simple_name(&source.files[picture].path, mime);
                let name = (1..).map(|n| if n == 1 { simple.clone() } else { format!("{n}-{simple}") }).find(|n| taken.iter().all(|t| t.0 != *n))?;
                names.insert(picture, name.clone());
                taken.push((name.clone(), mime, bytes));
                Some(name)
            });
            missing |= found.is_none();
            found
        });
        report.pictures += taken.len();
        if missing {
            report.without.push(note.name.clone());
        }
        let Some(notebook) = choice.notebook else { continue };

        let text = text.trim_matches('\n').trim_end();
        let mut tags = note.tags;
        for tag in markdown::tags(text) {
            if !tags.contains(&tag) {
                tags.push(tag);
            }
        }
        let stored = vault.add_note(&NewNote {
            notebook,
            replaces,
            created,
            original: &note.bytes,
            text,
            digest: &markdown::digest(&note.title, tags, text),
            pictures: &taken,
            ink: None,
            origin: Some(Origin { path: key, ..note.origin }),
        });
        match stored {
            Ok(_) if replaces.is_some() => report.updated += 1,
            Ok(_) => report.stored += 1,
            Err(e) => {
                eprintln!("import: {e}");
                report.failed.push(note.name);
            }
        }
    }
    Ok(report)
}
