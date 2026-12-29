//! The encrypted database and the encrypted image files.

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::{
        Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
};

use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use zeroize::Zeroizing;

use crate::{
    book::{Bend, Cut},
    code::{MAX_NOTEBOOKS, NotebookCode},
    crypto::{Keys, hex, random, write_atomic},
    digest::Digest,
    export::Page,
    decide::{Action, CodeRead, NotebookId, Reason},
    error::{Error, Result},
    imaging::{self, PaperLook, Quad, Whole},
    lines::{self, Area},
    pad::{Ink, is_sheet},
    search::{Fit, Query},
};

const SCHEMA: &str = "
CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL) WITHOUT ROWID;
CREATE TABLE files (
    id TEXT PRIMARY KEY, mime TEXT NOT NULL, size INTEGER NOT NULL
) WITHOUT ROWID;
CREATE TABLE notebooks (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    code TEXT NOT NULL UNIQUE,
    title TEXT NOT NULL,
    cover TEXT REFERENCES files(id),
    inside TEXT REFERENCES files(id),
    look TEXT,
    archived INTEGER NOT NULL DEFAULT 0,
    created INTEGER NOT NULL DEFAULT (unixepoch())
);
-- One photo as it came from the camera.
CREATE TABLE captures (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    client_id TEXT NOT NULL UNIQUE,
    spread INTEGER NOT NULL,
    batch INTEGER REFERENCES notebooks(id),
    original TEXT NOT NULL REFERENCES files(id),
    created INTEGER NOT NULL DEFAULT (unixepoch())
);
CREATE TABLE jobs (
    capture INTEGER PRIMARY KEY REFERENCES captures(id),
    state TEXT NOT NULL DEFAULT 'queued' CHECK (state IN ('queued','running','done','failed')),
    -- Images are cleaned first. Reading can then wait for Ollama on its own.
    cleaned INTEGER NOT NULL DEFAULT 0,
    attempts INTEGER NOT NULL DEFAULT 0,
    -- Counts starts, so an outdated run can't finish a newer one.
    run INTEGER NOT NULL DEFAULT 0,
    error TEXT,
    run_after INTEGER NOT NULL DEFAULT 0
);
-- A place in a notebook. Several captures of it can exist.
CREATE TABLE pages (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    notebook INTEGER NOT NULL REFERENCES notebooks(id),
    number INTEGER,
    current INTEGER REFERENCES page_versions(id),
    UNIQUE (notebook, number)
);
CREATE TABLE page_versions (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    capture INTEGER NOT NULL REFERENCES captures(id),
    side TEXT NOT NULL CHECK (side IN ('single','left','right')),
    quad TEXT NOT NULL,
    found INTEGER NOT NULL,
    color TEXT REFERENCES files(id),
    contrast TEXT REFERENCES files(id),
    thumb TEXT REFERENCES files(id),
    look TEXT,
    code_read TEXT,
    state TEXT NOT NULL DEFAULT 'pending'
        CHECK (state IN ('pending','filed','review','unsorted','discarded')),
    page INTEGER REFERENCES pages(id),
    check_me INTEGER NOT NULL DEFAULT 0,
    question TEXT,
    created INTEGER NOT NULL DEFAULT (unixepoch())
);
CREATE INDEX versions_by_state ON page_versions(state, id);
CREATE INDEX versions_by_capture ON page_versions(capture);
CREATE INDEX versions_by_page ON page_versions(page);
CREATE TABLE decisions (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    version INTEGER NOT NULL REFERENCES page_versions(id),
    by_user INTEGER NOT NULL,
    action TEXT NOT NULL,
    notebook INTEGER REFERENCES notebooks(id),
    number INTEGER,
    reasons TEXT NOT NULL,
    created INTEGER NOT NULL DEFAULT (unixepoch())
);
CREATE INDEX decisions_by_version ON decisions(version, id);
";

/// Version 2: the writing on each page, and whether the page is complete. Text has its own queue, since it waits
/// for a slow model while pages are already filed.
const SCHEMA_2: &str = "
CREATE TABLE texts (
    version INTEGER PRIMARY KEY REFERENCES page_versions(id),
    state TEXT NOT NULL DEFAULT 'queued' CHECK (state IN ('queued','running','done','failed')),
    text TEXT NOT NULL DEFAULT '',
    -- Written or corrected by the user: never replaced by a model.
    by_user INTEGER NOT NULL DEFAULT 0,
    model TEXT,
    attempts INTEGER NOT NULL DEFAULT 0,
    run INTEGER NOT NULL DEFAULT 0,
    error TEXT,
    run_after INTEGER NOT NULL DEFAULT 0
);
-- Whether the photo shows the whole page: 'yes', 'cut' or 'unclear'.
ALTER TABLE page_versions ADD COLUMN whole TEXT;
INSERT INTO texts (version) SELECT id FROM page_versions WHERE color IS NOT NULL;
";

pub struct Vault {
    pub keys: Keys,
    db: Mutex<Connection>,
    files: PathBuf,
    /// Files to delete later, while a backup still needs them.
    kept: Mutex<Option<Vec<String>>>,
    /// Something was learned, so unsorted pages may have a place now.
    learned: AtomicBool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Clean,
    Read,
}

pub struct Capture {
    pub id: i64,
    pub stage: Stage,
    run: i64,
    pub spread: bool,
    pub batch: Option<NotebookId>,
    pub original: String,
    /// The page, if the original is a PDF.
    pub sheet: Option<u32>,
}

/// Version 3: how long reading takes, to tell the user before a long run.
const SCHEMA_3: &str = "
ALTER TABLE texts ADD COLUMN seconds REAL;
ALTER TABLE texts ADD COLUMN read_at INTEGER;
";

/// Version 4: places of lines, and what a model says a page is about.
const SCHEMA_4: &str = "
ALTER TABLE page_versions ADD COLUMN areas TEXT;
-- Made from the text. NULL while it is still to be done.
ALTER TABLE texts ADD COLUMN digest TEXT;
ALTER TABLE texts ADD COLUMN digest_by_user INTEGER NOT NULL DEFAULT 0;
ALTER TABLE texts ADD COLUMN digest_tries INTEGER NOT NULL DEFAULT 0;
ALTER TABLE texts ADD COLUMN digest_after INTEGER NOT NULL DEFAULT 0;
";

/// Version 5: the original can be a PDF, shared by the captures of its pages.
const SCHEMA_5: &str = "ALTER TABLE captures ADD COLUMN sheet INTEGER;";

/// Version 6: curved pages, and open books in one photo with a single sheet or the other way round. Books that nobody
/// has filed yet are looked at again with the better method.
const SCHEMA_6: &str = "
ALTER TABLE page_versions ADD COLUMN bend TEXT;
ALTER TABLE captures ADD COLUMN look_again INTEGER NOT NULL DEFAULT 0;
UPDATE captures SET look_again = 1 WHERE spread
    AND EXISTS (SELECT 1 FROM page_versions v WHERE v.capture = captures.id)
    AND NOT EXISTS (SELECT 1 FROM page_versions v LEFT JOIN texts t ON t.version = v.id
        WHERE v.capture = captures.id AND (v.state NOT IN ('pending','unsorted','review') OR t.by_user));
UPDATE jobs SET state = 'queued', cleaned = 0, attempts = 0, run_after = 0
    WHERE capture IN (SELECT id FROM captures WHERE look_again);
";

/// Version 7: every page in a notebook has a number. Pages without one go to the back, and a second page with the same
/// number gets a letter: 12, 12a, 12b. Foreign keys are off while the table is replaced.
const SCHEMA_7: &str = "
CREATE TABLE pages_new (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    notebook INTEGER NOT NULL REFERENCES notebooks(id),
    number INTEGER NOT NULL,
    suffix TEXT NOT NULL DEFAULT '',
    current INTEGER REFERENCES page_versions(id),
    UNIQUE (notebook, number, suffix)
);
INSERT INTO pages_new (id, notebook, number, current)
    SELECT id, notebook, coalesce(number,
        (SELECT coalesce(max(number), 0) FROM pages o WHERE o.notebook = p.notebook)
        + (SELECT count(*) FROM pages o WHERE o.notebook = p.notebook AND o.number IS NULL AND o.current <= p.current)), current
    FROM pages p;
DROP TABLE pages;
ALTER TABLE pages_new RENAME TO pages;
";

/// Version 8: the cover the user has chosen, and its colors.
const SCHEMA_8: &str = "
ALTER TABLE notebooks ADD COLUMN style TEXT;
UPDATE notebooks SET style = '{\"art\":\"own\"}' WHERE cover IS NOT NULL;
";

/// Version 9: a wide picture that belongs to the cover.
const SCHEMA_9: &str = "ALTER TABLE notebooks ADD COLUMN banner TEXT REFERENCES files(id);";

/// Version 10: the trash. `trashed` is when, `was` the place in a notebook.
const SCHEMA_10: &str = "
ALTER TABLE page_versions ADD COLUMN trashed INTEGER;
ALTER TABLE page_versions ADD COLUMN was TEXT;
ALTER TABLE captures ADD COLUMN trashed INTEGER;
";

/// Version 11: notes without a photo, the pictures in them, and where imported ones came from. The original of such a
/// note is the Markdown file it was made from.
const SCHEMA_11: &str = "
ALTER TABLE page_versions ADD COLUMN typed INTEGER NOT NULL DEFAULT 0;
CREATE TABLE note_files (
    version INTEGER NOT NULL REFERENCES page_versions(id),
    name TEXT NOT NULL,
    file TEXT NOT NULL REFERENCES files(id),
    PRIMARY KEY (version, name)
) WITHOUT ROWID;
CREATE TABLE imports (
    version INTEGER PRIMARY KEY REFERENCES page_versions(id),
    source TEXT NOT NULL, path TEXT NOT NULL,
    -- Of the whole file, and of the text that was made from it.
    hash TEXT NOT NULL, text_hash TEXT NOT NULL
);
";

/// Version 12: what was drawn in the app. On a typed note, or on a sheet of its own, whose pictures are then made from
/// it. The original of such a sheet is the first drawing.
const SCHEMA_12: &str = "CREATE TABLE inks (version INTEGER PRIMARY KEY REFERENCES page_versions(id), ink TEXT NOT NULL);";

/// Days in the trash, unless the user chose others.
const TRASH_DAYS: u32 = 30;

/// Where a page in the trash was.
#[derive(serde::Deserialize)]
struct Place {
    page: i64,
    notebook: NotebookId,
    number: u32,
    suffix: String,
    check: u8,
}

/// Pages in the order of their numbers: 12, 12a, 12b, 13.
const BY_NUMBER: &str = "p.number, length(p.suffix), p.suffix";

/// Texts that wait for their digest, as a condition on `texts t`.
const NO_DIGEST: &str = "t.state = 'done' AND t.digest IS NULL AND t.text <> '' AND t.digest_tries < 6 AND t.digest_after <= unixepoch()";

/// A text nobody has summed up yet, due or not.
const UNSUMMED: &str = "state = 'done' AND digest IS NULL AND text <> '' AND digest_tries < 6";

/// Seconds until Ollama is asked again when it didn't answer.
const OLLAMA_PAUSE: i64 = 15 * 60;

/// Pages whose text can be read: cleaned, and not a hidden duplicate.
const READABLE: &str = "version IN (SELECT id FROM page_versions WHERE color IS NOT NULL AND state <> 'discarded')";

/// Seconds for a page while nothing was measured yet.
const FIRST_GUESS: f64 = 6.0;

/// Which pages to read again.
pub enum Again {
    Everything,
    Notebook(NotebookId),
    Pages(Vec<i64>),
}

/// A page whose writing is to be read.
pub struct TextJob {
    pub version: i64,
    run: i64,
    /// The cleaned picture.
    pub color: String,
}

pub struct Version {
    pub id: i64,
    pub side: String,
    pub quad: Quad,
    /// The shape of a curved page.
    pub bend: Option<Bend>,
    pub found: bool,
    pub cleaned: bool,
    pub look: PaperLook,
    pub read: Option<CodeRead>,
    pub state: String,
    pub notebook: Option<NotebookId>,
    pub number: Option<u32>,
}

pub struct Notebook {
    pub id: NotebookId,
    pub code: NotebookCode,
    pub look: PaperLook,
}

/// How a notebook looks in the app. What is missing is chosen by the app.
#[derive(Default, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Style {
    /// One of the pictures that come with the app, or `own`.
    pub art: Option<String>,
    /// Colors like `#1f4a32`.
    pub title: Option<String>,
    pub banner: Option<String>,
}

impl Style {
    pub const ART: [&str; 27] = [
        "garden", "work", "ideas", "taipei", "recipes", "night", "fuji", "cranes", "blossom", "bamboo", "koi",
        "harbor", "desert", "pines", "maple", "snow", "mushrooms", "meadow", "reef", "whale", "planets",
        "shapes", "terrazzo", "porcelain", "tea", "cats", "own",
    ];

    pub fn valid(&self) -> bool {
        let color = |c: &Option<String>| {
            c.as_ref().is_none_or(|c| c.len() == 7 && c.starts_with('#') && c[1..].bytes().all(|b| b.is_ascii_hexdigit()))
        };
        self.art.as_ref().is_none_or(|a| Self::ART.contains(&&**a)) && color(&self.title) && color(&self.banner)
    }
}

/// Which pages to search.
#[derive(Default, serde::Deserialize)]
#[serde(default)]
pub struct Filter {
    pub notebook: Option<NotebookId>,
    /// When the page was photographed, in seconds since 1970.
    pub from: Option<i64>,
    pub to: Option<i64>,
    /// Only pages with something to do.
    pub todos: bool,
    /// The order without words to look for.
    pub order: Order,
    /// Oldest or lowest first.
    pub ascending: bool,
}

#[derive(Default, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Order {
    #[default]
    Date,
    Number,
}

/// A stored page, to compare others with.
pub struct Known {
    pub version: i64,
    pub notebook: Option<NotebookId>,
    pub number: Option<u32>,
    pub text: String,
}

/// A note without a photo.
pub struct NewNote<'a> {
    pub notebook: NotebookId,
    /// Become a newer version of this note's page.
    pub replaces: Option<i64>,
    /// In seconds since 1970, if it is not from now.
    pub created: Option<i64>,
    pub original: &'a [u8],
    pub text: &'a str,
    pub digest: &'a Digest,
    /// Names as they are in the text, types and contents.
    pub pictures: &'a [(String, &'static str, Vec<u8>)],
    /// What was drawn on it.
    pub ink: Option<&'a Ink>,
    pub origin: Option<Origin>,
}

/// The file a note was imported from.
#[derive(Clone)]
pub struct Origin {
    /// A folder, or `zip` or `files`.
    pub source: String,
    pub path: String,
    pub hash: String,
}

/// A note that was imported before.
pub struct Imported {
    pub version: i64,
    pub origin: Origin,
    /// The user has changed or deleted it since then.
    pub touched: bool,
}

/// What to do when the page number is already taken.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Taken {
    Ask,
    /// Add a letter: 12a.
    KeepBoth,
    NewVersion,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Filed {
    Done,
    /// The number belongs to a page whose current version is this one.
    Taken { version: i64 },
}

pub struct Rendered<'a> {
    pub color: &'a [u8],
    pub contrast: &'a [u8],
    pub thumb: &'a [u8],
    pub look: PaperLook,
}

pub fn drive_of(path: &str) -> Option<&str> {
    let path = path.strip_prefix(r"\\?\").unwrap_or(path);
    let letter = path.starts_with(|c: char| c.is_ascii_alphabetic()) && path[1..].starts_with(':');
    letter.then(|| &path[..2])
}

impl Vault {
    pub fn open(dir: &Path, keys: Keys) -> Result<Self> {
        let files = dir.join("files");
        fs::create_dir_all(&files)?;
        crate::cipher::link();
        let mut db = Connection::open(dir.join("inkognize.db"))?;
        db.execute_batch(&keys.database_pragma())?;
        db.execute_batch(
            "PRAGMA cipher_memory_security = ON;
             PRAGMA locking_mode = EXCLUSIVE;
             PRAGMA journal_mode = WAL;
             PRAGMA synchronous = FULL;
             PRAGMA temp_store = MEMORY;
             PRAGMA foreign_keys = OFF;",
        )?;
        let version: i64 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        let steps = [SCHEMA, SCHEMA_2, SCHEMA_3, SCHEMA_4, SCHEMA_5, SCHEMA_6, SCHEMA_7, SCHEMA_8, SCHEMA_9, SCHEMA_10, SCHEMA_11, SCHEMA_12];
        let done = usize::try_from(version).ok().filter(|v| *v <= steps.len()).ok_or(Error::Bad("newer_data"))?;
        let tx = db.transaction()?;
        for step in &steps[done..] {
            tx.execute_batch(step)?;
        }
        if done < steps.len() && tx.prepare("PRAGMA foreign_key_check")?.exists([])? {
            return Err(Error::Internal("the notes could not be updated".into()));
        }
        tx.pragma_update(None, "user_version", steps.len() as i64)?;
        tx.commit()?;
        db.pragma_update(None, "foreign_keys", true)?;
        // Work that was cut off starts again.
        db.execute("UPDATE jobs SET state = 'queued' WHERE state = 'running'", [])?;
        db.execute("UPDATE texts SET state = 'queued' WHERE state = 'running'", [])?;
        db.execute("UPDATE texts SET digest_tries = 0, digest_after = 0 WHERE digest IS NULL", [])?;
        Ok(Self { keys, db: Mutex::new(db), files, kept: Mutex::default(), learned: AtomicBool::new(true) })
    }

    /// Bring everything into the one database file, before the app ends.
    pub fn settle(&self) -> Result<()> {
        self.db().query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?;
        Ok(())
    }

    /// The drive of the notes in Windows, such as `E:`. A thumb drive gets another letter on another PC.
    pub fn drive(&self) -> String {
        std::path::absolute(&self.files).ok().and_then(|p| drive_of(&p.to_string_lossy()).map(str::to_uppercase)).unwrap_or_default()
    }

    fn db(&self) -> MutexGuard<'_, Connection> {
        // A panic rolls its transaction back, so the connection stays usable.
        self.db.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn atomic<T>(&self, work: impl FnOnce(&Transaction) -> Result<T>) -> Result<T> {
        let mut db = self.db();
        let tx = db.transaction()?;
        let out = work(&tx)?;
        tx.commit()?;
        Ok(out)
    }

    // ---- files ----

    fn path(&self, id: &str) -> PathBuf {
        self.files.join(id)
    }

    /// Encrypt to disk. The caller stores the id in the same step as its owner.
    fn write_file(&self, bytes: &[u8]) -> Result<String> {
        let id = hex(&random::<16>());
        write_atomic(&self.path(&id), &self.keys.seal_file(&id, bytes))?;
        Ok(id)
    }

    /// Write files, then record them together with `work`. Nothing stays on failure.
    fn with_files<T>(
        &self,
        files: &[(&'static str, &[u8])],
        work: impl FnOnce(&Transaction, &[String]) -> Result<T>,
    ) -> Result<T> {
        let mut ids = Vec::new();
        let result = (|| {
            for (_, bytes) in files {
                ids.push(self.write_file(bytes)?);
            }
            self.atomic(|tx| {
                for (id, (mime, bytes)) in ids.iter().zip(files) {
                    tx.execute("INSERT INTO files VALUES (?1, ?2, ?3)", params![id, mime, bytes.len() as i64])?;
                }
                work(tx, &ids)
            })
        })();
        if result.is_err() {
            for id in &ids {
                let _ = fs::remove_file(self.path(id));
            }
        }
        result
    }

    /// Delete derived files that were replaced, or a photo the user deleted.
    fn drop_files(&self, ids: &[String]) {
        for id in ids {
            let gone = self.db().execute("DELETE FROM files WHERE id = ?1", [id]);
            if gone.is_err() {
                continue;
            }
            match &mut *self.kept.lock().unwrap() {
                Some(later) => later.push(id.clone()),
                None => drop(fs::remove_file(self.path(id))),
            }
        }
    }

    // ---- backup ----

    /// Run `work` while no file disappears from disk.
    pub fn while_keeping_files<T>(&self, work: impl FnOnce() -> Result<T>) -> Result<T> {
        *self.kept.lock().unwrap() = Some(Vec::new());
        let result = work();
        for id in self.kept.lock().unwrap().take().unwrap_or_default() {
            let _ = fs::remove_file(self.path(&id));
        }
        result
    }

    /// Copy the database, encrypted with the same key, and check the copy.
    /// Returns the files that belong to it.
    pub fn copy_database(&self, to: &Path) -> Result<Vec<String>> {
        let _ = fs::remove_file(to);
        let db = self.db();
        db.execute("ATTACH DATABASE ?1 AS copy KEY ?2", params![to.to_string_lossy(), *self.keys.database_key()])?;
        let copy = || -> Result<Vec<String>> {
            let version: i64 = db.query_row("PRAGMA main.user_version", [], |r| r.get(0))?;
            db.query_row("SELECT sqlcipher_export('copy')", [], |_| Ok(()))?;
            db.execute_batch(&format!("PRAGMA copy.user_version = {version}"))?;
            let check: String = db.query_row("PRAGMA copy.quick_check", [], |r| r.get(0))?;
            if check != "ok" {
                return Err(Error::Internal(format!("the copied database is damaged: {check}")));
            }
            let mut stmt = db.prepare("SELECT id FROM copy.files ORDER BY id")?;
            Ok(stmt.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?)
        };
        let result = copy();
        db.execute("DETACH DATABASE copy", [])?;
        result
    }

    pub fn read_file(&self, id: &str) -> Result<(String, Zeroizing<Vec<u8>>)> {
        let mime = self.db().query_row("SELECT mime FROM files WHERE id = ?1", [id], |r| r.get(0))?;
        Ok((mime, self.keys.open_file(id, &fs::read(self.path(id))?)?))
    }

    // ---- settings ----

    pub fn setting(&self, key: &str, default: &str) -> Result<String> {
        let found = self
            .db()
            .query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| r.get(0))
            .optional()?;
        Ok(found.unwrap_or_else(|| default.to_owned()))
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        self.db().execute("INSERT OR REPLACE INTO settings VALUES (?1, ?2)", [key, value])?;
        Ok(())
    }

    // ---- notebooks ----

    /// The next code in order. Codes of archived notebooks are never given again.
    pub fn next_code(&self) -> Result<NotebookCode> {
        next_code(&self.db())
    }

    /// Register a notebook, with its given code or the next free one.
    pub fn add_notebook(&self, title: &str, code: Option<NotebookCode>) -> Result<NotebookId> {
        self.atomic(|tx| {
            let code = match code {
                Some(code) => code,
                None => next_code(tx)?,
            };
            let text = code.to_string();
            let taken = tx.query_row("SELECT 1 FROM notebooks WHERE code = ?1", [&text], |_| Ok(())).optional()?;
            if taken.is_some() {
                return Err(Error::Bad("code_taken"));
            }
            tx.execute("INSERT INTO notebooks (code, title) VALUES (?1, ?2)", [&text, title])?;
            let id = tx.last_insert_rowid();
            // Pages that were waiting for exactly this notebook.
            tx.execute(
                "UPDATE jobs SET state = 'queued', run_after = 0, attempts = 0 WHERE capture IN
                   (SELECT capture FROM page_versions WHERE state = 'review' AND question ->> 'code' = ?1)",
                [&text],
            )?;
            tx.execute(
                "UPDATE page_versions SET state = 'pending', question = NULL
                 WHERE state = 'review' AND question ->> 'code' = ?1",
                [&text],
            )?;
            Ok(id)
        })
    }

    pub fn update_notebook(&self, id: NotebookId, title: Option<&str>, archived: Option<bool>) -> Result<()> {
        let changed = self.db().execute(
            "UPDATE notebooks SET title = coalesce(?2, title), archived = coalesce(?3, archived) WHERE id = ?1",
            params![id, title, archived],
        )?;
        if changed == 0 { Err(Error::NotFound) } else { Ok(()) }
    }

    pub fn set_style(&self, id: NotebookId, style: &Style) -> Result<()> {
        if !style.valid() {
            return Err(Error::Bad("bad_request"));
        }
        let changed = self.db().execute("UPDATE notebooks SET style = ?2 WHERE id = ?1", params![id, serde_json::to_string(style)?])?;
        if changed == 0 { Err(Error::NotFound) } else { Ok(()) }
    }

    pub fn set_cover(&self, id: NotebookId, jpeg: &[u8]) -> Result<()> {
        self.set_photo(id, "cover", jpeg, None)?;
        // It belonged to the cover before.
        let old: Option<String> = self.atomic(|tx| {
            let old = tx.query_row("SELECT banner FROM notebooks WHERE id = ?1", [id], |r| r.get(0))?;
            tx.execute("UPDATE notebooks SET banner = NULL WHERE id = ?1", [id])?;
            Ok(old)
        })?;
        self.drop_files(old.as_slice());
        Ok(())
    }

    /// The wide picture for the banners, after its cover.
    pub fn set_banner(&self, id: NotebookId, jpeg: &[u8]) -> Result<()> {
        self.set_photo(id, "banner", jpeg, None)
    }

    pub fn set_inside(&self, id: NotebookId, jpeg: &[u8], look: PaperLook) -> Result<()> {
        self.set_photo(id, "inside", jpeg, Some(serde_json::to_string(&look)?))?;
        self.learned.store(true, Ordering::Relaxed);
        Ok(())
    }

    fn set_photo(&self, id: NotebookId, column: &str, jpeg: &[u8], look: Option<String>) -> Result<()> {
        let old: Option<String> = self.with_files(&[("image/jpeg", jpeg)], |tx, files| {
            let old = tx.query_row(&format!("SELECT {column} FROM notebooks WHERE id = ?1"), [id], |r| r.get(0))?;
            tx.execute(
                &format!("UPDATE notebooks SET {column} = ?2, look = coalesce(?3, look) WHERE id = ?1"),
                params![id, files[0], look],
            )?;
            Ok(old)
        })?;
        self.drop_files(&old.into_iter().collect::<Vec<_>>());
        Ok(())
    }

    pub fn notebook_photo(&self, id: NotebookId, column: &str) -> Result<String> {
        let column = ["inside", "banner"].into_iter().find(|c| *c == column).unwrap_or("cover");
        let file: Option<String> =
            self.db().query_row(&format!("SELECT {column} FROM notebooks WHERE id = ?1"), [id], |r| r.get(0))?;
        file.ok_or(Error::NotFound)
    }

    pub fn active_notebooks(&self) -> Result<Vec<Notebook>> {
        let db = self.db();
        let mut stmt = db.prepare("SELECT id, code, look FROM notebooks WHERE archived = 0")?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get::<_, String>(1)?, r.get::<_, Option<String>>(2)?)))?;
        rows.map(|row| {
            let (id, code, look) = row?;
            let code = NotebookCode::parse(&code).ok_or(Error::Internal("bad code in database".into()))?;
            Ok(Notebook { id, code, look: from_json(look)?.unwrap_or_default() })
        })
        .collect()
    }

    pub fn notebooks_json(&self) -> Result<Value> {
        let db = self.db();
        let mut stmt = db.prepare(
            "SELECT id, code, title, archived, cover, look IS NOT NULL, style, banner,
                    (SELECT count(*) FROM pages WHERE notebook = n.id),
                    (SELECT max(v.created) FROM pages p JOIN page_versions v ON v.page = p.id WHERE p.notebook = n.id)
             FROM notebooks n ORDER BY archived, code",
        )?;
        let rows = stmt.query_map([], |r| {
            let style = r.get::<_, Option<String>>(6)?.and_then(|s| serde_json::from_str::<Style>(&s).ok()).unwrap_or_default();
            Ok(json!({
                "style": style,
                "id": r.get::<_, i64>(0)?, "code": r.get::<_, String>(1)?, "title": r.get::<_, String>(2)?,
                "archived": r.get::<_, bool>(3)?, "cover": r.get::<_, Option<String>>(4)?, "paper": r.get::<_, bool>(5)?,
                "banner": r.get::<_, Option<String>>(7)?, "pages": r.get::<_, i64>(8)?, "last": r.get::<_, Option<i64>>(9)?,
            }))
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?.into())
    }

    pub fn notebook_pages_json(&self, id: NotebookId) -> Result<Value> {
        let db = self.db();
        db.query_row("SELECT 1 FROM notebooks WHERE id = ?1", [id], |_| Ok(()))?;
        let mut stmt = db.prepare(&format!(
            "SELECT p.number, v.id, v.check_me, v.thumb IS NOT NULL,
                    (SELECT count(*) FROM page_versions WHERE page = p.id), p.suffix, v.typed
             FROM pages p JOIN page_versions v ON v.id = p.current
             WHERE p.notebook = ?1 ORDER BY {BY_NUMBER}"
        ))?;
        let mut numbers: Vec<u32> = Vec::new();
        let rows = stmt.query_map([id], |r| {
            let number: u32 = r.get(0)?;
            numbers.push(number);
            Ok(json!({
                "number": number, "suffix": r.get::<_, String>(5)?, "version": r.get::<_, i64>(1)?, "check": r.get::<_, bool>(2)?,
                "thumb": r.get::<_, bool>(3)?, "versions": r.get::<_, i64>(4)?, "typed": r.get::<_, bool>(6)?,
            }))
        })?;
        let pages = rows.collect::<rusqlite::Result<Vec<_>>>()?;
        // Gaps as ranges. Pages before the first one may simply be older.
        let missing: Vec<_> =
            numbers.windows(2).filter(|w| w[1] > w[0] + 1).map(|w| json!([w[0] + 1, w[1] - 1])).collect();
        Ok(json!({ "pages": pages, "missing": missing }))
    }

    // ---- captures and jobs ----

    /// Store a photo and queue it. Sending the same `client_id` again is harmless.
    pub fn add_capture(&self, client_id: &str, spread: bool, batch: Option<NotebookId>, mime: &'static str, bytes: &[u8]) -> Result<i64> {
        self.add_captures(client_id, spread, batch, mime, bytes, None, None)
    }

    /// Add a photo, or every page of a PDF. Returns the first capture. `taken` is when the photo was made, which can be
    /// long before it is sent: a phone keeps its photos while there is no connection.
    #[allow(clippy::too_many_arguments)]
    pub fn add_captures(
        &self,
        client_id: &str,
        spread: bool,
        batch: Option<NotebookId>,
        mime: &'static str,
        bytes: &[u8],
        sheets: Option<u32>,
        taken: Option<i64>,
    ) -> Result<i64> {
        let existing = |db: &Connection| {
            // The first page of a PDF may have been deleted.
            db.query_row(
                "SELECT id FROM captures WHERE client_id = ?1 OR substr(client_id, 1, length(?1) + 1) = ?1 || '/' ORDER BY id LIMIT 1",
                [client_id],
                |r| r.get(0),
            )
            .optional()
        };
        let found = existing(&self.db())?;
        if let Some(id) = found {
            return Ok(id);
        }
        self.with_files(&[(mime, bytes)], |tx, files| {
            let mut first = None;
            for n in 1..=sheets.unwrap_or(1) {
                let name = if n == 1 { client_id.to_owned() } else { format!("{client_id}/{n}") };
                tx.execute(
                    "INSERT INTO captures (client_id, spread, batch, original, sheet, created)
                     VALUES (?1, ?2, ?3, ?4, ?5, min(unixepoch(), coalesce(?6, unixepoch())))",
                    params![name, spread, batch, files[0], sheets.map(|_| n), taken.filter(|t| *t > 0)],
                )?;
                let id = tx.last_insert_rowid();
                first.get_or_insert(id);
                tx.execute("INSERT INTO jobs (capture) VALUES (?1)", [id])?;
            }
            first.ok_or(Error::Bad("unsupported_photo"))
        })
    }

    pub fn take_job(&self, stage: Stage) -> Result<Option<Capture>> {
        self.atomic(|tx| {
            let next = tx
                .query_row(
                    "SELECT c.id, c.spread, c.batch, c.original, j.run + 1, c.sheet FROM jobs j JOIN captures c ON c.id = j.capture
                     WHERE j.state = 'queued' AND j.cleaned = ?1 AND j.run_after <= unixepoch() ORDER BY j.attempts, c.id LIMIT 1",
                    [stage == Stage::Read],
                    |r| Ok(Capture { id: r.get(0)?, stage, spread: r.get(1)?, batch: r.get(2)?, original: r.get(3)?, run: r.get(4)?, sheet: r.get(5)? }),
                )
                .optional()?;
            if let Some(capture) = &next {
                tx.execute("UPDATE jobs SET state = 'running', attempts = attempts + 1, run = run + 1 WHERE capture = ?1", [capture.id])?;
            }
            Ok(next)
        })
    }

    /// Does nothing if the job was queued again meanwhile.
    pub fn finish_job(&self, capture: &Capture, outcome: std::result::Result<(), JobError>) -> Result<()> {
        let db = self.db();
        let Capture { id, run, stage, .. } = capture;
        match outcome {
            Ok(()) if *stage == Stage::Clean => db.execute(
                "UPDATE jobs SET state = 'queued', cleaned = 1, attempts = 0, error = NULL
                 WHERE capture = ?1 AND run = ?2 AND state = 'running'",
                [id, run],
            )?,
            Ok(()) => db.execute(
                "UPDATE jobs SET state = 'done', error = NULL WHERE capture = ?1 AND run = ?2 AND state = 'running'",
                [id, run],
            )?,
            Err(JobError::Later(key)) if no_answer(key) => {
                db.execute(
                    "UPDATE jobs SET state = 'queued' WHERE capture = ?1 AND run = ?2 AND state = 'running'",
                    [id, run],
                )?;
                pause(&db, key)?
            }
            // 15 s, 30 s, 1 min ... up to 5 min.
            Err(JobError::Later(key)) => db.execute(
                "UPDATE jobs SET state = 'queued', error = ?3,
                        run_after = unixepoch() + min(300, 15 << min(attempts - 1, 5))
                 WHERE capture = ?1 AND run = ?2 AND state = 'running'",
                params![id, run, key],
            )?,
            Err(JobError::Never(key)) => db.execute(
                "UPDATE jobs SET state = 'failed', error = ?3 WHERE capture = ?1 AND run = ?2 AND state = 'running'",
                params![id, run, key],
            )?,
        };
        Ok(())
    }

    /// Ollama is back: go on with everything that waited for it.
    pub fn ollama_answered(&self) -> Result<()> {
        self.db().execute_batch(
            "UPDATE jobs SET error = NULL, run_after = 0 WHERE state = 'queued' AND error IN ('ollama','ollama_busy');
             UPDATE texts SET error = NULL, run_after = 0, digest_after = 0
             WHERE state IN ('queued','done') AND error IN ('ollama','ollama_busy');",
        )?;
        Ok(())
    }

    pub fn retry_jobs(&self) -> Result<()> {
        self.db().execute_batch(
            "UPDATE jobs SET state = 'queued', run_after = 0, attempts = 0
             WHERE state IN ('queued','failed') AND capture NOT IN (SELECT id FROM captures WHERE trashed IS NOT NULL);
             UPDATE texts SET state = 'queued', run_after = 0, attempts = 0 WHERE state IN ('queued','failed');
             UPDATE texts SET digest_tries = 0, digest_after = 0;",
        )?;
        Ok(())
    }

    // ---- text ----

    pub fn take_text_job(&self) -> Result<Option<TextJob>> {
        self.atomic(|tx| {
            let next = tx
                .query_row(
                    "SELECT t.version, t.run + 1, v.color FROM texts t JOIN page_versions v ON v.id = t.version
                     WHERE t.state = 'queued' AND t.run_after <= unixepoch() AND v.color IS NOT NULL AND v.state <> 'discarded'
                     -- New pages before those that already have a text.
                     ORDER BY t.model IS NOT NULL, t.attempts, t.version LIMIT 1",
                    [],
                    |r| Ok(TextJob { version: r.get(0)?, run: r.get(1)?, color: r.get(2)? }),
                )
                .optional()?;
            if let Some(job) = &next {
                tx.execute("UPDATE texts SET state = 'running', attempts = attempts + 1, run = run + 1 WHERE version = ?1", [job.version])?;
            }
            Ok(next)
        })
    }

    pub fn text_waiting(&self) -> Result<bool> {
        Ok(self.db().query_row(
            &format!(
                "SELECT EXISTS (SELECT 1 FROM texts t WHERE {NO_DIGEST})
                     OR EXISTS (SELECT 1 FROM texts t JOIN page_versions v ON v.id = t.version
                                WHERE t.state = 'queued' AND t.run_after <= unixepoch() AND v.color IS NOT NULL AND v.state <> 'discarded')"
            ),
            [],
            |r| r.get(0),
        )?)
    }

    /// Does nothing if the page was cleaned again or corrected meanwhile.
    pub fn finish_text_job(&self, job: &TextJob, model: &str, seconds: f64, outcome: std::result::Result<String, JobError>) -> Result<()> {
        let db = self.db();
        let TextJob { version, run, .. } = job;
        match outcome {
            Ok(text) => db.execute(
                "UPDATE texts SET state = 'done', text = ?3, model = ?4, error = NULL, seconds = ?5, read_at = unixepoch(),
                        digest = iif(digest_by_user, digest, NULL), digest_tries = 0, digest_after = 0
                 WHERE version = ?1 AND run = ?2 AND state = 'running' AND NOT by_user",
                params![version, run, text, model, seconds],
            )?,
            Err(JobError::Later(key)) if no_answer(key) => {
                db.execute(
                    "UPDATE texts SET state = 'queued' WHERE version = ?1 AND run = ?2 AND state = 'running'",
                    [version, run],
                )?;
                pause(&db, key)?
            }
            Err(JobError::Later(key)) => db.execute(
                "UPDATE texts SET state = 'queued', error = ?3,
                        run_after = unixepoch() + min(300, 15 << min(attempts - 1, 5))
                 WHERE version = ?1 AND run = ?2 AND state = 'running'",
                params![version, run, key],
            )?,
            Err(JobError::Never(key)) => db.execute(
                "UPDATE texts SET state = 'failed', error = ?3 WHERE version = ?1 AND run = ?2 AND state = 'running'",
                params![version, run, key],
            )?,
        };
        Ok(())
    }

    /// A text that nobody has summed up yet.
    pub fn take_digest_job(&self) -> Result<Option<(i64, String)>> {
        let db = self.db();
        let next = db.query_row(
            &format!("SELECT t.version, t.text FROM texts t WHERE {NO_DIGEST} ORDER BY t.digest_tries, t.version LIMIT 1"),
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        );
        Ok(next.optional()?)
    }

    /// `text` is what the digest was made from. If it changed, nothing happens.
    pub fn finish_digest_job(&self, version: i64, text: &str, seconds: f64, outcome: std::result::Result<Digest, JobError>) -> Result<()> {
        let db = self.db();
        match outcome {
            Ok(digest) => db.execute(
                "UPDATE texts SET digest = ?3, error = NULL, seconds = seconds + ?4 WHERE version = ?1 AND text = ?2 AND digest IS NULL",
                params![version, text, serde_json::to_string(&digest)?, seconds],
            )?,
            // Doesn't count as a try.
            Err(JobError::Later(key)) if no_answer(key) => pause(&db, key)?,
            Err(_) => db.execute(
                "UPDATE texts SET digest_tries = digest_tries + 1, digest_after = unixepoch() + (15 << digest_tries) WHERE version = ?1",
                [version],
            )?,
        };
        Ok(())
    }

    /// Title, keywords and so on from the user. They win over a model's.
    pub fn set_digest(&self, version: i64, digest: &Digest) -> Result<()> {
        self.db().execute(
            "INSERT INTO texts (version, state, digest, digest_by_user) VALUES (?1, 'done', ?2, 1)
             ON CONFLICT (version) DO UPDATE SET digest = ?2, digest_by_user = 1",
            params![version, serde_json::to_string(digest)?],
        )?;
        Ok(())
    }

    /// Text from the user. It wins over anything a model reads.
    pub fn set_text(&self, version: i64, text: &str) -> Result<()> {
        self.db().query_row("SELECT 1 FROM page_versions WHERE id = ?1", [version], |_| Ok(()))?;
        self.db().execute(
            "INSERT INTO texts (version, state, text, by_user) VALUES (?1, 'done', ?2, 1)
             ON CONFLICT (version) DO UPDATE SET state = 'done', by_user = 1, error = NULL,
                 digest = iif(digest_by_user OR text = ?2, digest, NULL), digest_tries = 0, digest_after = 0, text = ?2",
            params![version, text],
        )?;
        Ok(())
    }

    /// Read pages again, for example with another model. The old text stays
    /// until the new one is there. Corrected pages are left out.
    /// With `start` false, it only tells how much there is to do.
    pub fn read_again(&self, which: &Again, start: bool) -> Result<Value> {
        let default = self.setting("text_model", crate::worker::DEFAULT_MODEL)?;
        self.atomic(|tx| {
            let mut stmt = tx.prepare(
                "SELECT v.id, p.notebook, t.by_user FROM page_versions v JOIN texts t ON t.version = v.id
                 LEFT JOIN pages p ON p.id = v.page
                 WHERE v.color IS NOT NULL AND v.state <> 'discarded' AND (p.id IS NULL OR p.current = v.id)
                    OR v.id IN (SELECT value FROM json_each(?1)) AND v.color IS NOT NULL",
            )?;
            let chosen = if let Again::Pages(ids) = which { &ids[..] } else { &[] };
            let rows = stmt.query_map([serde_json::to_string(chosen)?], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, Option<i64>>(1)?, r.get::<_, bool>(2)?))
            })?;
            let (mut pages, mut corrected) = (Vec::new(), 0);
            for row in rows {
                let (id, notebook, by_user) = row?;
                let wanted = match which {
                    Again::Everything => true,
                    Again::Notebook(n) => notebook == Some(*n),
                    Again::Pages(ids) => ids.contains(&id),
                };
                match (wanted, by_user) {
                    (true, true) => corrected += 1,
                    (true, false) => pages.push(id),
                    _ => {}
                }
            }
            let (each, measured) = page_seconds(tx, &default)?;
            if start {
                let mut stmt = tx.prepare("UPDATE texts SET state = 'queued', run_after = 0, attempts = 0, error = NULL WHERE version = ?1")?;
                for id in &pages {
                    stmt.execute([id])?;
                }
            }
            Ok(json!({
                "pages": pages.len(), "corrected": corrected,
                "seconds": pages.len() as f64 * each, "measured": measured,
            }))
        })
    }

    /// Stop reading pages again. New pages are still read, and old texts stay.
    pub fn stop_reading_again(&self) -> Result<()> {
        self.db().execute("UPDATE texts SET state = 'done', error = NULL WHERE state = 'queued' AND model IS NOT NULL", [])?;
        Ok(())
    }

    /// Pages that fit, best first. Older versions of a page are left out.
    pub fn search_json(&self, query: &Query, filter: &Filter) -> Result<Value> {
        // A notebook shows all of its pages, and so do the days.
        let most = if filter.notebook.is_some() || query.is_empty() { 5000 } else { 100 };
        let db = self.db();
        // The best pages come first when there are words, then the newest.
        let (by_number, direction) = if query.is_empty() {
            (filter.order == Order::Number, if filter.ascending { "ASC" } else { "DESC" })
        } else {
            (false, "DESC")
        };
        let order = if by_number {
            format!("n.code, p.number {direction}, length(p.suffix) {direction}, p.suffix {direction}")
        } else {
            format!("v.created {direction}, v.id {direction}")
        };
        let mut stmt = db.prepare(&format!(
            "SELECT v.id, coalesce(t.text, ''), n.code, n.title, p.number, v.thumb IS NOT NULL, v.state, t.digest, v.created,
                    p.suffix, v.check_me, (SELECT count(*) FROM page_versions WHERE page = p.id), v.typed
             FROM page_versions v
             LEFT JOIN texts t ON t.version = v.id
             LEFT JOIN pages p ON p.id = v.page
             LEFT JOIN notebooks n ON n.id = p.notebook
             WHERE v.state <> 'discarded' AND (p.id IS NULL OR p.current = v.id) AND (?1 IS NULL OR n.id = ?1)
               AND (?2 IS NULL OR v.created >= ?2) AND (?3 IS NULL OR v.created < ?3)
               AND (NOT ?4 OR json_array_length(t.digest, '$.todos') > 0)
             ORDER BY {order}"
        ))?;
        let mut rows = stmt.query(params![filter.notebook, filter.from, filter.to, filter.todos])?;
        let mut found = Vec::new();
        while let Some(r) = rows.next()? {
            let text: String = r.get(1)?;
            let code: Option<String> = r.get(2)?;
            let title: Option<String> = r.get(3)?;
            let number: Option<i64> = r.get(4)?;
            let mut label = code.clone().unwrap_or_default();
            let suffix: Option<String> = r.get(9)?;
            if let Some(number) = number {
                label += &format!("-{number}{}", suffix.as_deref().unwrap_or_default());
            }
            let digest: Digest = from_json(r.get(7)?)?.unwrap_or_default();
            label += &format!(" {} {}", title.as_deref().unwrap_or_default(), digest.words());
            let Some((fit, parts)) = query.find(&text, &label, r.get(12)?) else { continue };
            // Pages that only fit by their notebook's name come last.
            let in_text = parts.iter().any(|p| p.1);
            found.push(((in_text, fit), json!({
                "id": r.get::<_, i64>(0)?, "code": code, "title": title, "number": number, "suffix": suffix,
                "ready": r.get::<_, bool>(5)?, "state": r.get::<_, String>(6)?, "check": r.get::<_, bool>(10)?, "versions": r.get::<_, i64>(11)?,
                "typed": r.get::<_, bool>(12)?, "near": fit == Fit::Near, "parts": parts,
                "about": digest.title, "summary": digest.summary, "todos": digest.todos, "created": r.get::<_, i64>(8)?,
            })));
        }
        found.sort_by_key(|(rank, _)| std::cmp::Reverse(*rank)); // Keeps the order of equal ones.
        let total = found.len();
        let pages: Vec<Value> = found.into_iter().take(most).map(|(_, page)| page).collect();
        let unread: i64 = db.query_row("SELECT count(*) FROM texts WHERE state IN ('queued','running')", [], |r| r.get(0))?;
        Ok(json!({ "pages": pages, "total": total, "unread": unread }))
    }

    /// When the pages in a span of time were photographed, to mark days in a calendar.
    pub fn times(&self, notebook: Option<NotebookId>, from: i64, to: i64) -> Result<Vec<i64>> {
        let db = self.db();
        let mut stmt = db.prepare(
            "SELECT v.created FROM page_versions v LEFT JOIN pages p ON p.id = v.page
             WHERE v.state <> 'discarded' AND (p.id IS NULL OR p.current = v.id) AND (?1 IS NULL OR p.notebook = ?1)
               AND v.created >= ?2 AND v.created < ?3 ORDER BY v.created",
        )?;
        let rows = stmt.query_map(params![notebook, from, to], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Whether something could be worked on right now.
    pub fn busy(&self) -> Result<bool> {
        Ok(self.db().query_row(
            &format!("SELECT EXISTS (SELECT 1 FROM texts t WHERE {NO_DIGEST})
                 OR EXISTS (SELECT 1 FROM jobs WHERE state = 'running' OR state = 'queued' AND run_after <= unixepoch())
                 OR EXISTS (SELECT 1 FROM texts t JOIN page_versions v ON v.id = t.version
                            WHERE v.color IS NOT NULL AND v.state <> 'discarded'
                              AND (t.state = 'running' OR t.state = 'queued' AND t.run_after <= unixepoch()))"),
            [],
            |r| r.get(0),
        )?)
    }

    pub fn status_json(&self) -> Result<Value> {
        let default = self.setting("text_model", crate::worker::DEFAULT_MODEL)?;
        let db = self.db();
        let (each, _) = page_seconds(&db, &default)?;
        // Why reading waits, and when it goes on.
        let problem: Option<(String, i64)> = db
            .query_row(
                &format!(
                    "SELECT error, after FROM (
                         SELECT error, run_after AS after FROM jobs WHERE state = 'queued'
                         UNION ALL SELECT error, run_after FROM texts WHERE state = 'queued' AND {READABLE}
                         UNION ALL SELECT error, digest_after FROM texts WHERE {UNSUMMED} AND {READABLE})
                     WHERE error IS NOT NULL ORDER BY after LIMIT 1"
                ),
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let (problem, next_try) = problem.unzip();
        Ok(db.query_row(
            "SELECT (SELECT count(*) FROM jobs WHERE state IN ('queued','running')),
                    (SELECT count(*) FROM jobs j JOIN captures c ON c.id = j.capture WHERE j.state = 'failed' AND c.trashed IS NULL),
                    (SELECT count(*) FROM page_versions WHERE state IN ('review','unsorted') OR state = 'filed' AND check_me),
                    count(*), coalesce(sum(t.model IS NOT NULL), 0)
             FROM texts t JOIN page_versions v ON v.id = t.version
             WHERE t.state IN ('queued','running') AND v.color IS NOT NULL AND v.state <> 'discarded'",
            [],
            |r| {
                Ok(json!({
                    "reading": r.get::<_, i64>(3)?, "again": r.get::<_, i64>(4)?,
                    "reading_seconds": r.get::<_, i64>(3)? as f64 * each,
                    "waiting": r.get::<_, i64>(0)?, "failed": r.get::<_, i64>(1)?,
                    "problem": problem, "next_try": next_try, "review": r.get::<_, i64>(2)?,
                }))
            },
        )?)
    }

    pub fn recent_json(&self) -> Result<Value> {
        let captures: Vec<(i64, String, Option<String>, String)> = {
            let db = self.db();
            let mut stmt = db.prepare(
                "SELECT c.id, j.state, j.error, c.client_id FROM captures c JOIN jobs j ON j.capture = c.id
                 WHERE c.trashed IS NULL
                   AND (NOT EXISTS (SELECT 1 FROM page_versions WHERE capture = c.id)
                        OR EXISTS (SELECT 1 FROM page_versions WHERE capture = c.id AND trashed IS NULL))
                 ORDER BY c.id DESC LIMIT 12",
            )?;
            stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?.collect::<rusqlite::Result<_>>()?
        };
        let items = captures.into_iter().map(|(id, state, error, client)| {
            let pages = self.versions_json("v.capture = ?1 AND v.trashed IS NULL ORDER BY v.id", [id])?;
            Ok(json!({ "id": id, "client": client, "job": state, "error": error, "pages": pages }))
        });
        Ok(items.collect::<Result<Vec<_>>>()?.into())
    }

    // ---- page versions ----

    pub fn versions(&self, capture: i64) -> Result<Vec<Version>> {
        let db = self.db();
        let mut stmt = db.prepare(
            "SELECT v.id, v.side, v.quad, v.found, v.color IS NOT NULL, v.look, v.code_read, v.state, p.notebook, p.number, v.bend
             FROM page_versions v LEFT JOIN pages p ON p.id = v.page WHERE v.capture = ?1 ORDER BY v.id",
        )?;
        let mut rows = stmt.query([capture])?;
        let mut out = Vec::new();
        while let Some(r) = rows.next()? {
            out.push(Version {
                id: r.get(0)?,
                side: r.get(1)?,
                quad: serde_json::from_str(&r.get::<_, String>(2)?)?,
                found: r.get(3)?,
                cleaned: r.get(4)?,
                look: from_json(r.get(5)?)?.unwrap_or_default(),
                read: from_json(r.get(6)?)?,
                state: r.get(7)?,
                notebook: r.get(8)?,
                number: r.get(9)?,
                bend: from_json(r.get(10)?)?,
            });
        }
        Ok(out)
    }

    /// Set the pages of a photo. Known ones are kept with their place in a
    /// notebook, `keep` before others. Ones too many are hidden, not deleted.
    pub fn set_pages(&self, capture: i64, keep: Option<i64>, found: bool, whole: Whole, pages: &[(&str, Cut)]) -> Result<()> {
        let mut known: Vec<(i64, String, bool)> = {
            let db = self.db();
            let mut stmt = db.prepare("SELECT id, side, state = 'discarded' FROM page_versions WHERE capture = ?1 AND trashed IS NULL ORDER BY id")?;
            stmt.query_map([capture], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<rusqlite::Result<_>>()?
        };
        let mut take = |fits: &dyn Fn(&(i64, String, bool)) -> bool| known.iter().position(fits).map(|i| known.remove(i).0);
        // The same side, else the one the user looks at, else any.
        let mut ids: Vec<Option<i64>> = pages.iter().map(|(side, _)| take(&|v| v.1 == *side && !(v.2 && pages.len() == 1))).collect();
        for id in ids.iter_mut().filter(|id| id.is_none()) {
            *id = take(&|v| Some(v.0) == keep).or_else(|| take(&|v| !v.2)).or_else(|| take(&|_| true));
        }
        let old = self.atomic(|tx| {
            let mut old = Vec::new();
            for ((side, cut), id) in pages.iter().zip(&ids) {
                match id {
                    Some(id) => old.extend(recut(tx, *id, side, cut, whole)?),
                    None => {
                        tx.execute(
                            "INSERT INTO page_versions (capture, side, quad, bend, found, whole, created)
                             VALUES (?1, ?2, ?3, ?4, ?5, ?6, (SELECT created FROM captures WHERE id = ?1))",
                            params![capture, side, serde_json::to_string(&cut.quad)?, bend_json(cut)?, found, whole.key()],
                        )?;
                    }
                }
            }
            tx.execute("UPDATE page_versions SET found = ?2 WHERE capture = ?1 AND state <> 'discarded'", params![capture, found])?;
            tx.execute("UPDATE captures SET spread = ?2, look_again = 0 WHERE id = ?1", params![capture, pages.len() == 2])?;
            Ok(old)
        })?;
        self.drop_files(&old);
        for (id, _, hidden) in known {
            if !hidden {
                self.discard(id, &[])?;
            }
        }
        Ok(())
    }

    /// Whether a book was split by an older version of the app. Tells it once.
    pub fn look_again(&self, capture: i64) -> Result<bool> {
        Ok(self.db().execute("UPDATE captures SET look_again = 0 WHERE id = ?1 AND look_again", [capture])? == 1)
    }

    /// Store cleaned images, unless the corners were changed meanwhile.
    pub fn set_rendered(&self, id: i64, quad: &Quad, images: &Rendered) -> Result<()> {
        let files = [("image/jpeg", images.color), ("image/png", images.contrast), ("image/jpeg", images.thumb)];
        let old = self.with_files(&files, |tx, files| {
            let old = image_files(tx, id)?;
            let changed = tx.execute(
                "UPDATE page_versions SET areas = NULL, color = ?3, contrast = ?4, thumb = ?5, look = ?6 WHERE id = ?1 AND quad = ?2",
                params![id, serde_json::to_string(quad)?, files[0], files[1], files[2], serde_json::to_string(&images.look)?],
            )?;
            if changed == 0 {
                return Err(Error::Bad("corners_changed"));
            }
            // A new picture is read again, unless the user corrected the text.
            tx.execute(
                "INSERT INTO texts (version) VALUES (?1) ON CONFLICT (version) DO UPDATE
                 SET state = 'queued', attempts = 0, run_after = 0, error = NULL WHERE NOT by_user",
                [id],
            )?;
            Ok(old)
        })?;
        self.drop_files(&old);
        Ok(())
    }

    pub fn set_read(&self, id: i64, quad: &Quad, read: &CodeRead) -> Result<()> {
        self.db().execute(
            "UPDATE page_versions SET code_read = ?3 WHERE id = ?1 AND quad = ?2",
            params![id, serde_json::to_string(quad)?, serde_json::to_string(read)?],
        )?;
        Ok(())
    }

    /// Where the lines of writing are. Found once and then remembered.
    pub fn areas(&self, id: i64) -> Result<Vec<Area>> {
        let stored: Option<String> = self.db().query_row("SELECT areas FROM page_versions WHERE id = ?1", [id], |r| r.get(0))?;
        if let Some(areas) = from_json(stored)? {
            return Ok(areas);
        }
        let file = self.version_file(id, "contrast")?;
        let picture = image::load_from_memory(&self.read_file(&file)?.1).map_err(|e| Error::Internal(e.to_string()))?;
        let areas = lines::detect(&picture.into_luma8());
        // Not if the page was cleaned again meanwhile.
        self.db().execute("UPDATE page_versions SET areas = ?3 WHERE id = ?1 AND contrast = ?2", params![id, file, serde_json::to_string(&areas)?])?;
        Ok(areas)
    }

    /// The places of the lines of a page's text.
    pub fn line_places(&self, id: i64) -> Result<Vec<Option<Area>>> {
        let text: Option<String> = self.db().query_row("SELECT text FROM texts WHERE version = ?1", [id], |r| r.get(0)).optional()?.flatten();
        Ok(lines::align(&text.unwrap_or_default(), &self.areas(id)?))
    }

    /// Where searched words are on a page.
    pub fn spots(&self, id: i64, query: &Query) -> Result<Vec<Area>> {
        let text: Option<String> = self.db().query_row("SELECT text FROM texts WHERE version = ?1", [id], |r| r.get(0)).optional()?.flatten();
        let hits = query.lines(&text.unwrap_or_default());
        if hits.is_empty() {
            return Ok(Vec::new());
        }
        let places = self.line_places(id)?;
        Ok(hits.iter().filter_map(|&n| *places.get(n)?).collect())
    }

    // ---- export ----

    /// Pages to export: a notebook in page order, or chosen ones in the same order.
    pub fn export_pages(&self, notebook: Option<NotebookId>, chosen: &[i64]) -> Result<Vec<Page>> {
        let db = self.db();
        let mut stmt = db.prepare(&format!(
            "SELECT v.id, n.code, n.title, p.number || p.suffix, coalesce(t.text, ''), t.digest,
                    strftime('%Y-%m-%dT%H:%M:%S', v.created, 'unixepoch', 'localtime'), coalesce(v.color, ''),
                    coalesce(t.state IN ('queued','running') OR t.{UNSUMMED}, 0), v.typed,
                    (SELECT ink FROM inks WHERE version = v.id)
             FROM page_versions v LEFT JOIN texts t ON t.version = v.id
             LEFT JOIN pages p ON p.id = v.page LEFT JOIN notebooks n ON n.id = p.notebook
             WHERE (v.color IS NOT NULL OR v.typed) AND v.state <> 'discarded'
               AND (n.id = ?1 AND p.current = v.id OR v.id IN (SELECT value FROM json_each(?2)))
             ORDER BY n.code, {BY_NUMBER}, v.id"
        ))?;
        let mut rows = stmt.query(params![notebook, serde_json::to_string(chosen)?])?;
        let mut out = Vec::new();
        while let Some(r) = rows.next()? {
            let code: Option<String> = r.get(1)?;
            let title: Option<String> = r.get(2)?;
            let number: Option<String> = r.get(3)?;
            let code = code.unwrap_or_default();
            out.push(Page {
                version: r.get(0)?,
                label: number.map_or_else(|| code.clone(), |n| format!("{code}-{n}")),
                notebook: format!("{code} {}", title.unwrap_or_default()).trim().into(),
                text: r.get(4)?,
                digest: from_json(r.get(5)?)?.unwrap_or_default(),
                created: r.get(6)?,
                picture: r.get(7)?,
                waiting: r.get(8)?,
                typed: r.get(9)?,
                files: Vec::new(),
                ink: from_json(r.get(10)?)?,
            });
        }
        drop(rows);
        drop(stmt);
        drop(db);
        for page in out.iter_mut().filter(|p| p.typed) {
            page.files = self.note_files(page.version)?;
        }
        Ok(out)
    }

    /// Whether this is the photo that its notebook shows, or an unsorted page.
    pub fn is_shown(&self, id: i64) -> Result<bool> {
        Ok(self.db().query_row(
            "SELECT EXISTS (SELECT 1 FROM page_versions v LEFT JOIN pages p ON p.id = v.page
             WHERE v.id = ?1 AND v.state <> 'discarded' AND (p.id IS NULL OR p.current = v.id))",
            [id],
            |r| r.get(0),
        )?)
    }

    // ---- typed notes ----

    /// Store a note. In a notebook with photographed pages it goes behind the last one with a letter, such as 40a, so
    /// that the number of the next paper page stays free.
    pub fn add_note(&self, note: &NewNote) -> Result<i64> {
        let keep = note.origin.as_ref().is_some_and(|o| o.source == crate::import::KEEP);
        let mut files: Vec<(&'static str, &[u8])> = vec![(if keep { "application/json" } else { "text/markdown" }, note.original)];
        files.extend(note.pictures.iter().map(|(_, mime, bytes)| (*mime, &bytes[..])));
        self.with_files(&files, |tx, files| {
            tx.query_row("SELECT 1 FROM notebooks WHERE id = ?1", [note.notebook], |_| Ok(())).optional()?.ok_or(Error::NotFound)?;
            tx.execute(
                "INSERT INTO captures (client_id, spread, original, created) VALUES (?1, 0, ?2, min(unixepoch(), coalesce(?3, unixepoch())))",
                params![format!("note-{}", hex(&random::<16>())), files[0], note.created.filter(|t| *t > 0)],
            )?;
            let capture = tx.last_insert_rowid();
            let page = place_note(tx, note.notebook, note.replaces)?;
            tx.execute(
                "INSERT INTO page_versions (capture, side, quad, found, whole, created, typed, state, page)
                 VALUES (?1, 'single', '[[0.0,0.0],[1.0,0.0],[1.0,1.0],[0.0,1.0]]', 1, 'yes', (SELECT created FROM captures WHERE id = ?1), 1, 'filed', ?2)",
                [capture, page],
            )?;
            let id = tx.last_insert_rowid();
            tx.execute("UPDATE pages SET current = ?2 WHERE id = ?1", [page, id])?;
            tx.execute(
                "INSERT INTO texts (version, state, text, by_user, digest, digest_by_user) VALUES (?1, 'done', ?2, 1, ?3, 1)",
                params![id, note.text, serde_json::to_string(note.digest)?],
            )?;
            for ((name, ..), file) in note.pictures.iter().zip(&files[1..]) {
                tx.execute("INSERT INTO note_files VALUES (?1, ?2, ?3)", params![id, name, file])?;
            }
            set_ink(tx, id, note.ink)?;
            if let Some(o) = &note.origin {
                tx.execute("INSERT INTO imports VALUES (?1, ?2, ?3, ?4, ?5)", params![id, o.source, o.path, o.hash, text_hash(note.text)])?;
            }
            let why = if keep { "imported_keep" } else if note.origin.is_some() { "imported" } else { "typed" };
            log(tx, id, true, "file", Some(note.notebook), None, &[crate::decide::reason(why)])?;
            Ok(id)
        })
    }

    /// New words from the user for a typed note, and more pictures. Pictures that the text no longer has are deleted.
    /// `ink` is the whole drawing, with pictures of its sheets. An empty one removes it, and none leaves it alone.
    pub fn change_note(&self, id: i64, text: &str, digest: &Digest, pictures: &[(String, &'static str, Vec<u8>)], ink: Option<&Ink>) -> Result<()> {
        if !self.is_typed(id)? {
            return Err(Error::Bad("bad_request"));
        }
        let files: Vec<(&'static str, &[u8])> = pictures.iter().map(|(_, mime, bytes)| (*mime, &bytes[..])).collect();
        let old = self.with_files(&files, |tx, files| {
            let before: String = tx.query_row("SELECT text FROM texts WHERE version = ?1", [id], |r| r.get(0))?;
            let (before, now) = (crate::markdown::pictures(&before), crate::markdown::pictures(text));
            let mut stmt = tx.prepare("SELECT name, file FROM note_files WHERE version = ?1")?;
            let mut old: Vec<(String, String)> = stmt.query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
            old.retain(|(name, _)| if is_sheet(name) { ink.is_some() } else { before.contains(name) && !now.contains(name) });
            for (name, _) in &old {
                tx.execute("DELETE FROM note_files WHERE version = ?1 AND name = ?2", params![id, name])?;
            }
            for ((name, ..), file) in pictures.iter().zip(files) {
                tx.execute("INSERT INTO note_files VALUES (?1, ?2, ?3)", params![id, name, file])?;
            }
            if ink.is_some() {
                set_ink(tx, id, ink)?;
            }
            tx.execute("UPDATE texts SET text = ?2, digest = ?3 WHERE version = ?1", params![id, text, serde_json::to_string(digest)?])?;
            Ok(old.into_iter().map(|f| f.1).collect::<Vec<_>>())
        })?;
        self.drop_files(&old);
        Ok(())
    }

    // ---- drawings ----

    /// What was drawn in the app on this page.
    pub fn ink(&self, id: i64) -> Result<Option<Ink>> {
        from_json(self.db().query_row("SELECT ink FROM inks WHERE version = ?1", [id], |r| r.get(0)).optional()?)
    }

    /// Store a sheet that was drawn by hand. Its writing is read like that of a photographed page.
    pub fn add_drawing(&self, notebook: NotebookId, ink: &Ink) -> Result<i64> {
        let [color, contrast, thumb] = drawn_pictures(ink)?;
        let original = serde_json::to_vec(ink)?;
        self.with_files(&[("application/json", &original), ("image/jpeg", &color), ("image/png", &contrast), ("image/jpeg", &thumb)], |tx, files| {
            tx.query_row("SELECT 1 FROM notebooks WHERE id = ?1", [notebook], |_| Ok(())).optional()?.ok_or(Error::NotFound)?;
            tx.execute("INSERT INTO captures (client_id, spread, original) VALUES (?1, 0, ?2)", params![format!("draw-{}", hex(&random::<16>())), files[0]])?;
            let capture = tx.last_insert_rowid();
            let page = place_note(tx, notebook, None)?;
            tx.execute(
                "INSERT INTO page_versions (capture, side, quad, found, whole, created, color, contrast, thumb, state, page)
                 VALUES (?1, 'single', '[[0.0,0.0],[1.0,0.0],[1.0,1.0],[0.0,1.0]]', 1, 'yes', (SELECT created FROM captures WHERE id = ?1), ?2, ?3, ?4, 'filed', ?5)",
                params![capture, files[1], files[2], files[3], page],
            )?;
            let id = tx.last_insert_rowid();
            tx.execute("UPDATE pages SET current = ?2 WHERE id = ?1", [page, id])?;
            tx.execute("INSERT INTO texts (version) VALUES (?1)", [id])?;
            set_ink(tx, id, Some(ink))?;
            log(tx, id, true, "file", Some(notebook), None, &[crate::decide::reason("drawn")])?;
            Ok(id)
        })
    }

    /// Store changes to such a sheet. It is read again, unless the user corrected its text.
    pub fn change_drawing(&self, id: i64, ink: &Ink) -> Result<()> {
        if self.is_typed(id)? || self.ink(id)?.is_none() {
            return Err(Error::Bad("bad_request"));
        }
        let [color, contrast, thumb] = drawn_pictures(ink)?;
        let old = self.with_files(&[("image/jpeg", &color), ("image/png", &contrast), ("image/jpeg", &thumb)], |tx, files| {
            let old = image_files(tx, id)?;
            tx.execute("UPDATE page_versions SET areas = NULL, color = ?2, contrast = ?3, thumb = ?4 WHERE id = ?1", params![id, files[0], files[1], files[2]])?;
            tx.execute("UPDATE texts SET state = 'queued', attempts = 0, run_after = 0, error = NULL WHERE version = ?1 AND NOT by_user", [id])?;
            set_ink(tx, id, Some(ink))?;
            Ok(old)
        })?;
        self.drop_files(&old);
        Ok(())
    }

    pub fn is_typed(&self, id: i64) -> Result<bool> {
        Ok(self.db().query_row("SELECT typed FROM page_versions WHERE id = ?1", [id], |r| r.get(0))?)
    }

    /// The pictures in a typed note: their names and files.
    pub fn note_files(&self, id: i64) -> Result<Vec<(String, String)>> {
        let db = self.db();
        let mut stmt = db.prepare("SELECT name, file FROM note_files WHERE version = ?1 ORDER BY name")?;
        Ok(stmt.query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?)
    }

    /// Everything that was imported and is still there, also in the trash. The last import comes last.
    pub fn imported(&self) -> Result<Vec<Imported>> {
        let db = self.db();
        let mut stmt = db.prepare(
            "SELECT i.version, i.source, i.path, i.hash, i.text_hash, t.text, v.state = 'discarded' OR EXISTS (SELECT 1 FROM inks WHERE version = v.id)
             FROM imports i JOIN page_versions v ON v.id = i.version JOIN texts t ON t.version = i.version ORDER BY i.version",
        )?;
        let rows = stmt.query_map([], |r| {
            let changed = r.get::<_, String>(4)? != text_hash(&r.get::<_, String>(5)?);
            Ok(Imported {
                version: r.get(0)?,
                origin: Origin { source: r.get(1)?, path: r.get(2)?, hash: r.get(3)? },
                touched: changed || r.get(6)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Seconds since 1970 for a time that someone wrote, such as `2026-12-27 14:33`. Without a zone it is local.
    pub fn seconds(&self, time: &str) -> Result<Option<i64>> {
        let time = time.trim();
        let zone = time.ends_with(['Z', 'z']) || time.get(10..).is_some_and(|t| t.contains(['+', '-']));
        // Only dates: SQLite would also take "now" and plain numbers.
        if !time.get(..5).is_some_and(|y| y.ends_with('-') && y[..4].bytes().all(|b| b.is_ascii_digit())) {
            return Ok(None);
        }
        Ok(self.db().query_row(if zone { "SELECT unixepoch(?1)" } else { "SELECT unixepoch(?1, 'utc')" }, [time], |r| r.get(0))?)
    }

    // ---- unsorted pages ----

    /// Whether something was learned since the last time this was asked.
    pub fn take_learned(&self) -> bool {
        self.learned.swap(false, Ordering::Relaxed)
    }

    /// Photos with pages the app itself could not place.
    pub fn unplaced(&self) -> Result<Vec<Capture>> {
        let db = self.db();
        let mut stmt = db.prepare(
            "SELECT DISTINCT c.id, c.spread, c.batch, c.original, c.sheet FROM page_versions v
             JOIN captures c ON c.id = v.capture JOIN jobs j ON j.capture = c.id
             WHERE (v.state = 'unsorted' OR v.state = 'review' AND v.question ->> 'kind' = 'which')
               AND v.color IS NOT NULL AND j.state = 'done'
               AND NOT (SELECT by_user FROM decisions WHERE version = v.id ORDER BY id DESC LIMIT 1)
             ORDER BY c.id DESC LIMIT 200",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(Capture { id: r.get(0)?, stage: Stage::Read, spread: r.get(1)?, batch: r.get(2)?, original: r.get(3)?, run: 0, sheet: r.get(4)? })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Whether this would tell the user something new about a page.
    pub fn is_news(&self, id: i64, action: &Action) -> Result<bool> {
        let (state, candidates): (String, Option<String>) = self.db().query_row(
            "SELECT state, question ->> 'candidates' FROM page_versions WHERE id = ?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        Ok(match action {
            Action::Unsorted => state != "unsorted",
            Action::Ask { candidates: new } => candidates != Some(serde_json::to_string(new)?),
            _ => true,
        })
    }

    /// The current photo of the page with this number, if there is one.
    pub fn page_there(&self, notebook: NotebookId, number: u32) -> Result<Option<i64>> {
        Ok(self
            .db()
            .query_row("SELECT current FROM pages WHERE notebook = ?1 AND number = ?2 AND suffix = ''", params![notebook, number], |r| r.get(0))
            .optional()?)
    }

    /// Give a page back to the app, if the user hasn't touched it.
    pub fn reopen(&self, id: i64) -> Result<bool> {
        Ok(self.db().execute(
            "UPDATE page_versions SET state = 'pending', question = NULL WHERE id = ?1 AND state IN ('unsorted','review')
               AND NOT (SELECT by_user FROM decisions WHERE version = ?1 ORDER BY id DESC LIMIT 1)",
            [id],
        )? > 0)
    }

    /// Every page with text, newest first.
    pub fn known(&self) -> Result<Vec<Known>> {
        let db = self.db();
        let mut stmt = db.prepare(
            "SELECT v.id, n.id, p.number, t.text FROM page_versions v JOIN texts t ON t.version = v.id
             LEFT JOIN pages p ON p.id = v.page LEFT JOIN notebooks n ON n.id = p.notebook AND n.archived = 0
             WHERE t.text <> '' AND v.state <> 'discarded' AND (p.id IS NULL OR p.current = v.id AND NOT v.check_me) ORDER BY v.id DESC",
        )?;
        let rows = stmt.query_map([], |r| Ok(Known { version: r.get(0)?, notebook: r.get(1)?, number: r.get(2)?, text: r.get(3)? }))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The notebook of the photo taken just before or after this one.
    pub fn neighbour(&self, capture: i64) -> Result<Option<NotebookId>> {
        Ok(self.db().query_row(
            "SELECT p.notebook FROM captures me JOIN captures c ON c.id <> me.id AND abs(c.created - me.created) <= 600
             JOIN page_versions v ON v.capture = c.id JOIN pages p ON p.id = v.page JOIN notebooks n ON n.id = p.notebook
             WHERE me.id = ?1 AND n.archived = 0 AND NOT v.typed AND v.id NOT IN (SELECT version FROM inks) ORDER BY abs(c.id - me.id), c.id LIMIT 1",
            [capture],
            |r| r.get(0),
        ).optional()?)
    }

    pub fn side(&self, id: i64) -> Result<String> {
        Ok(self.db().query_row("SELECT side FROM page_versions WHERE id = ?1", [id], |r| r.get(0))?)
    }

    /// The user looked at a page that may be cut off, and it is fine.
    pub fn accept_whole(&self, id: i64) -> Result<()> {
        self.db().execute("UPDATE page_versions SET whole = 'yes' WHERE id = ?1", [id])?;
        Ok(())
    }

    /// New corners from the user: clean again, and read the code again if the
    /// page isn't filed. A curved page keeps its shape.
    pub fn set_corners(&self, id: i64, quad: &Quad, whole: Whole) -> Result<()> {
        let (side, old, bend): (String, String, Option<String>) =
            self.db().query_row("SELECT side, quad, bend FROM page_versions WHERE id = ?1", [id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        let old: Quad = serde_json::from_str(&old)?;
        let bend = from_json::<Bend>(bend)?.map(|b| b.moved(&old, quad));
        self.set_cut(id, &side, &Cut { quad: *quad, bend }, whole)
    }

    /// Where a page is in its photo.
    pub fn set_cut(&self, id: i64, side: &str, cut: &Cut, whole: Whole) -> Result<()> {
        let old = self.atomic(|tx| recut(tx, id, side, cut, whole))?;
        self.drop_files(&old);
        Ok(())
    }

    pub fn capture_of(&self, id: i64) -> Result<i64> {
        Ok(self.db().query_row("SELECT capture FROM page_versions WHERE id = ?1", [id], |r| r.get(0))?)
    }

    pub fn version_file(&self, id: i64, kind: &str) -> Result<String> {
        let column = match kind {
            "color" => "v.color",
            "contrast" => "v.contrast",
            "thumb" => "v.thumb",
            "original" => "c.original",
            _ => return Err(Error::NotFound),
        };
        let file: Option<String> = self.db().query_row(
            &format!("SELECT {column} FROM page_versions v JOIN captures c ON c.id = v.capture WHERE v.id = ?1"),
            [id],
            |r| r.get(0),
        )?;
        file.ok_or(Error::NotFound)
    }

    /// The page of the PDF a version comes from, if it does.
    pub fn sheet(&self, id: i64) -> Result<Option<u32>> {
        Ok(self.db().query_row("SELECT c.sheet FROM page_versions v JOIN captures c ON c.id = v.capture WHERE v.id = ?1", [id], |r| r.get(0))?)
    }

    fn versions_json(&self, filter: &str, params: impl rusqlite::Params) -> Result<Vec<Value>> {
        let db = self.db();
        let mut stmt = db.prepare(&format!(
            "SELECT v.id, v.state, v.side, v.check_me, v.question, v.thumb IS NOT NULL, v.created, n.id, n.code, n.title,
                    p.number, d.reasons, d.by_user, p.current = v.id, v.quad, v.code_read, v.whole, p.suffix, v.trashed, v.was,
                    v.typed, (SELECT digest ->> 'title' FROM texts WHERE version = v.id), EXISTS (SELECT 1 FROM inks WHERE version = v.id)
             FROM page_versions v
             LEFT JOIN pages p ON p.id = v.page
             LEFT JOIN notebooks n ON n.id = p.notebook
             LEFT JOIN decisions d ON d.id = (SELECT max(id) FROM decisions WHERE version = v.id)
             WHERE {filter}"
        ))?;
        let parsed = |r: &Row, i: usize| -> rusqlite::Result<Value> {
            let text: Option<String> = r.get(i)?;
            Ok(text.and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default())
        };
        let rows = stmt.query_map(params, |r| {
            Ok(json!({
                "id": r.get::<_, i64>(0)?, "state": r.get::<_, String>(1)?, "side": r.get::<_, String>(2)?,
                "check": r.get::<_, bool>(3)?, "question": parsed(r, 4)?, "ready": r.get::<_, bool>(5)?,
                "created": r.get::<_, i64>(6)?, "notebook": r.get::<_, Option<i64>>(7)?,
                "code": r.get::<_, Option<String>>(8)?, "title": r.get::<_, Option<String>>(9)?,
                "number": r.get::<_, Option<i64>>(10)?, "suffix": r.get::<_, Option<String>>(17)?, "reasons": parsed(r, 11)?,
                "by_user": r.get::<_, Option<bool>>(12)?, "current": r.get::<_, Option<bool>>(13)?,
                "quad": parsed(r, 14)?, "read": parsed(r, 15)?,
                "whole": r.get::<_, Option<String>>(16)?,
                "trashed": r.get::<_, Option<i64>>(18)?, "was": parsed(r, 19)?,
                "typed": r.get::<_, bool>(20)?, "about": r.get::<_, Option<String>>(21)?, "ink": r.get::<_, bool>(22)?,
            }))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Pages that need the user, the oldest photo first.
    pub fn review_json(&self) -> Result<Value> {
        let list = self.versions_json(
            "v.state IN ('review','unsorted') OR v.state = 'filed' AND v.check_me
             ORDER BY v.created, v.id LIMIT 5000",
            [],
        )?;
        Ok(list.into())
    }

    /// One version, with the other versions of the same page.
    pub fn version_json(&self, id: i64) -> Result<Value> {
        let mut version = self.versions_json("v.id = ?1", [id])?.pop().ok_or(Error::NotFound)?;
        let db = self.db();
        let mut stmt = db.prepare(
            "SELECT id, created FROM page_versions WHERE page = (SELECT page FROM page_versions WHERE id = ?1) ORDER BY id DESC",
        )?;
        let all = stmt.query_map([id], |r| Ok(json!({ "id": r.get::<_, i64>(0)?, "created": r.get::<_, i64>(1)? })))?;
        let bend: Option<String> = db.query_row("SELECT bend FROM page_versions WHERE id = ?1", [id], |r| r.get(0))?;
        version["curve"] = json!(from_json::<Bend>(bend)?.map(|b| b.outline()));
        version["versions"] = all.collect::<rusqlite::Result<Vec<_>>>()?.into();
        version["text"] = db
            .query_row("SELECT state, text, by_user, error, digest, digest_by_user FROM texts WHERE version = ?1", [id], |r| {
                Ok(json!({
                    "state": r.get::<_, String>(0)?, "text": r.get::<_, String>(1)?,
                    "by_user": r.get::<_, bool>(2)?, "error": r.get::<_, Option<String>>(3)?,
                    "digest": r.get::<_, Option<String>>(4)?.and_then(|d| serde_json::from_str::<Value>(&d).ok()),
                    "digest_by_user": r.get::<_, bool>(5)?,
                }))
            })
            .optional()?
            .unwrap_or_default();
        Ok(version)
    }

    // ---- filing ----

    /// Put a version in a notebook, at the back if it has no number. The app itself (`by_user` false) only touches
    /// pages that are still pending, so it never overrides the user.
    #[allow(clippy::too_many_arguments)]
    pub fn file(&self, id: i64, notebook: NotebookId, number: Option<u32>, taken: Taken, by_user: bool, check: bool, reasons: &[Reason]) -> Result<Filed> {
        self.atomic(|tx| {
            let state: String = tx.query_row("SELECT state FROM page_versions WHERE id = ?1", [id], |r| r.get(0))?;
            if !by_user && state != "pending" {
                return Ok(Filed::Done);
            }
            let there: Option<(i64, i64)> = match number {
                Some(number) => tx
                    .query_row(
                        "SELECT id, current FROM pages WHERE notebook = ?1 AND number = ?2 AND suffix = ''
                           AND EXISTS (SELECT 1 FROM page_versions WHERE page = pages.id AND id <> ?3)",
                        params![notebook, number, id],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?,
                None => None,
            };
            if let (Some((_, version)), Taken::Ask) = (there, taken) {
                return Ok(Filed::Taken { version });
            }
            detach(tx, id)?;
            let page = match there {
                Some((page, _)) if taken == Taken::NewVersion => page,
                _ => {
                    let number = match number {
                        Some(number) => number,
                        None => tx.query_row("SELECT coalesce(max(number), 0) + 1 FROM pages WHERE notebook = ?1", [notebook], |r| r.get(0))?,
                    };
                    let suffix = free_suffix(tx, notebook, number)?;
                    tx.execute("INSERT INTO pages (notebook, number, suffix) VALUES (?1, ?2, ?3)", params![notebook, number, suffix])?;
                    tx.last_insert_rowid()
                }
            };
            tx.execute(
                "UPDATE page_versions SET state = 'filed', page = ?2, check_me = ?3, question = NULL, trashed = NULL, was = NULL WHERE id = ?1",
                params![id, page, check],
            )?;
            tx.execute("UPDATE pages SET current = ?2 WHERE id = ?1", [page, id])?;
            // Learn the paper from the first page that is surely in this notebook.
            if !check {
                tx.execute(
                    "UPDATE notebooks SET look = (SELECT look FROM page_versions WHERE id = ?2) WHERE id = ?1 AND look IS NULL",
                    [notebook, id],
                )?;
            }
            log(tx, id, by_user, "file", Some(notebook), number, reasons)?;
            self.learned.store(true, Ordering::Relaxed);
            Ok(Filed::Done)
        })
    }

    /// Wait for the user. `question` holds what the Review screen needs.
    pub fn ask(&self, id: i64, question: &Value, reasons: &[Reason]) -> Result<()> {
        self.atomic(|tx| {
            let changed = tx.execute(
                "UPDATE page_versions SET state = 'review', question = ?2 WHERE id = ?1 AND state = 'pending'",
                params![id, question.to_string()],
            )?;
            if changed > 0 {
                log(tx, id, false, "ask", None, None, reasons)?;
            }
            Ok(())
        })
    }

    pub fn unsort(&self, id: i64, by_user: bool, reasons: &[Reason]) -> Result<()> {
        self.set_aside(id, "unsorted", by_user, reasons)
    }

    /// Hide a duplicate. Its photo is kept.
    pub fn discard(&self, id: i64, reasons: &[Reason]) -> Result<()> {
        self.set_aside(id, "discarded", true, reasons)
    }

    // ---- trash ----

    /// Move a page to the trash. Its place in a notebook is remembered.
    pub fn trash_page(&self, id: i64) -> Result<()> {
        self.atomic(|tx| {
            let (trashed, was): (bool, Option<String>) = tx.query_row(
                "SELECT v.trashed IS NOT NULL,
                        iif(p.id IS NULL, NULL, json_object('page', p.id, 'notebook', p.notebook, 'number', p.number, 'suffix', p.suffix, 'check', v.check_me))
                 FROM page_versions v LEFT JOIN pages p ON p.id = v.page WHERE v.id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            if trashed {
                return Ok(());
            }
            detach(tx, id)?;
            tx.execute(
                "UPDATE page_versions SET state = 'discarded', question = NULL, check_me = 0, trashed = unixepoch(), was = ?2 WHERE id = ?1",
                params![id, was],
            )?;
            log(tx, id, true, "trash", None, None, &[])
        })
    }

    /// Move a photo to the trash in which no page was found, such as an unreadable one.
    pub fn trash_photo(&self, capture: i64) -> Result<()> {
        self.atomic(|tx| {
            tx.query_row("SELECT 1 FROM captures WHERE id = ?1", [capture], |_| Ok(()))?;
            if tx.query_row("SELECT EXISTS (SELECT 1 FROM page_versions WHERE capture = ?1)", [capture], |r| r.get(0))? {
                return Err(Error::Bad("has_pages"));
            }
            tx.execute("UPDATE captures SET trashed = coalesce(trashed, unixepoch()) WHERE id = ?1", [capture])?;
            tx.execute("UPDATE jobs SET state = 'failed' WHERE capture = ?1", [capture])?;
            Ok(())
        })
    }

    /// Take a page out of the trash, back to its old place if it had one.
    pub fn restore_page(&self, id: i64) -> Result<()> {
        self.atomic(|tx| {
            let (trashed, was, ready): (bool, Option<String>, bool) = tx.query_row(
                "SELECT trashed IS NOT NULL, was, color IS NOT NULL OR typed FROM page_versions WHERE id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )?;
            if !trashed {
                return Ok(());
            }
            let mut place = None;
            if let Some(was) = from_json::<Place>(was)? {
                // The page itself is still there if it has other photos.
                let there = tx
                    .query_row("SELECT id FROM pages WHERE id = ?1 AND notebook = ?2", [was.page, was.notebook], |r| r.get(0))
                    .optional()?;
                let page = match there {
                    Some(page) => page,
                    None => {
                        let taken: bool = tx.query_row(
                            "SELECT EXISTS (SELECT 1 FROM pages WHERE notebook = ?1 AND number = ?2 AND suffix = ?3)",
                            params![was.notebook, was.number, was.suffix],
                            |r| r.get(0),
                        )?;
                        let suffix = if taken { free_suffix(tx, was.notebook, was.number)? } else { was.suffix.clone() };
                        tx.execute("INSERT INTO pages (notebook, number, suffix) VALUES (?1, ?2, ?3)", params![was.notebook, was.number, suffix])?;
                        tx.last_insert_rowid()
                    }
                };
                place = Some((page, was));
            }
            let state = if place.is_some() { "filed" } else if ready { "unsorted" } else { "pending" };
            tx.execute(
                "UPDATE page_versions SET state = ?2, page = ?3, check_me = ?4, trashed = NULL, was = NULL WHERE id = ?1",
                params![id, state, place.as_ref().map(|p| p.0), place.as_ref().is_some_and(|p| p.1.check != 0)],
            )?;
            if let Some((page, _)) = &place {
                tx.execute("UPDATE pages SET current = (SELECT max(id) FROM page_versions WHERE page = ?1) WHERE id = ?1", [page])?;
            }
            if !ready {
                tx.execute(
                    "UPDATE jobs SET state = 'queued', cleaned = 0, run_after = 0, attempts = 0
                     WHERE capture = (SELECT capture FROM page_versions WHERE id = ?1)",
                    [id],
                )?;
            }
            let was = place.map(|p| p.1);
            log(tx, id, true, "restore", was.as_ref().map(|w| w.notebook), was.as_ref().map(|w| w.number), &[crate::decide::reason("you")])?;
            self.learned.store(true, Ordering::Relaxed);
            Ok(())
        })
    }

    /// Take a photo without pages out of the trash. The app tries to read it again.
    pub fn restore_photo(&self, capture: i64) -> Result<()> {
        self.atomic(|tx| {
            if tx.execute("UPDATE captures SET trashed = NULL WHERE id = ?1 AND trashed IS NOT NULL", [capture])? > 0 {
                tx.execute("UPDATE jobs SET state = 'queued', cleaned = 0, run_after = 0, attempts = 0 WHERE capture = ?1", [capture])?;
            }
            Ok(())
        })
    }

    /// What is in the trash, the last deleted first.
    pub fn trash_json(&self) -> Result<Value> {
        let pages = self.versions_json("v.trashed IS NOT NULL ORDER BY v.trashed DESC, v.id DESC", [])?;
        let db = self.db();
        let mut stmt = db.prepare("SELECT id, created, trashed FROM captures WHERE trashed IS NOT NULL ORDER BY trashed DESC")?;
        let photos = stmt
            .query_map([], |r| Ok(json!({ "id": r.get::<_, i64>(0)?, "created": r.get::<_, i64>(1)?, "trashed": r.get::<_, i64>(2)? })))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(json!({ "pages": pages, "photos": photos }))
    }

    pub fn trash_count(&self) -> Result<i64> {
        Ok(self.db().query_row(
            "SELECT (SELECT count(*) FROM page_versions WHERE trashed IS NOT NULL) + (SELECT count(*) FROM captures WHERE trashed IS NOT NULL)",
            [],
            |r| r.get(0),
        )?)
    }

    /// Days until something in the trash is deleted. 0 means never.
    pub fn trash_days(&self) -> Result<u32> {
        Ok(self.setting("trash_days", "")?.parse().unwrap_or(TRASH_DAYS))
    }

    /// Delete for good what was put in the trash at least `age` seconds ago. A photo stays while another page needs
    /// it. Returns how many were deleted.
    pub fn empty_trash(&self, age: i64) -> Result<usize> {
        let (files, count) = self.atomic(|tx| {
            let list = |sql: &str| -> Result<Vec<(i64, i64)>> {
                let mut stmt = tx.prepare(sql)?;
                Ok(stmt.query_map([age], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?)
            };
            let pages = list("SELECT id, capture FROM page_versions WHERE trashed <= unixepoch() - ?1")?;
            let photos = list("SELECT id, id FROM captures WHERE trashed <= unixepoch() - ?1")?;
            let mut files = Vec::new();
            for (id, _) in &pages {
                files.extend(image_files(tx, *id)?);
                tx.execute("DELETE FROM decisions WHERE version = ?1", [id])?;
                tx.execute("DELETE FROM texts WHERE version = ?1", [id])?;
                tx.execute("DELETE FROM note_files WHERE version = ?1", [id])?;
                tx.execute("DELETE FROM inks WHERE version = ?1", [id])?;
                tx.execute("DELETE FROM imports WHERE version = ?1", [id])?;
                tx.execute("DELETE FROM page_versions WHERE id = ?1", [id])?;
            }
            let captures: std::collections::BTreeSet<i64> = pages.iter().chain(&photos).map(|p| p.1).collect();
            for capture in captures {
                files.extend(remove_capture(tx, capture)?);
            }
            Ok((files, pages.len() + photos.len()))
        })?;
        self.drop_files(&files);
        Ok(count)
    }

    /// Delete what has been in the trash for longer than the user wants.
    pub fn clean_trash(&self) -> Result<usize> {
        match self.trash_days()? {
            0 => Ok(0),
            days => self.empty_trash(i64::from(days) * 86400),
        }
    }

    fn set_aside(&self, id: i64, state: &str, by_user: bool, reasons: &[Reason]) -> Result<()> {
        self.atomic(|tx| {
            let old: String = tx.query_row("SELECT state FROM page_versions WHERE id = ?1", [id], |r| r.get(0))?;
            if !by_user && old != "pending" {
                return Ok(());
            }
            detach(tx, id)?;
            tx.execute("UPDATE page_versions SET state = ?2, question = NULL, check_me = 0, trashed = NULL, was = NULL WHERE id = ?1", params![id, state])?;
            log(tx, id, by_user, state, None, None, reasons)
        })
    }

    /// The user looked at a "check me" page and it is right.
    pub fn confirm(&self, id: i64) -> Result<()> {
        self.db().execute("UPDATE page_versions SET check_me = 0 WHERE id = ?1", [id])?;
        Ok(())
    }
}

/// Why a job stopped. The text is a key the UI translates.
#[derive(Debug, PartialEq, Eq)]
pub enum JobError {
    Later(&'static str),
    Never(&'static str),
}

/// Whether asking about another page would fail just the same.
fn no_answer(key: &str) -> bool {
    matches!(key, "ollama" | "ollama_busy")
}

/// Let everything that needs Ollama wait, so it is asked once and not for each page.
fn pause(db: &Connection, key: &str) -> rusqlite::Result<usize> {
    let after = format!("unixepoch() + {OLLAMA_PAUSE}");
    Ok(db.execute(&format!("UPDATE jobs SET error = ?1, run_after = {after} WHERE state = 'queued' AND cleaned"), [key])?
        + db.execute(&format!("UPDATE texts SET error = ?1, run_after = {after} WHERE state = 'queued' AND {READABLE}"), [key])?
        + db.execute(&format!("UPDATE texts SET error = ?1, digest_after = {after} WHERE {UNSUMMED} AND {READABLE}"), [key])?)
}

/// How long this model needs for a page on this computer, from the last pages
/// it read, and whether that was measured.
fn page_seconds(db: &Connection, model: &str) -> Result<(f64, bool)> {
    let average: Option<f64> = db.query_row(
        "SELECT avg(seconds) FROM (SELECT seconds FROM texts WHERE model = ?1 AND seconds IS NOT NULL ORDER BY read_at DESC LIMIT 20)",
        [model],
        |r| r.get(0),
    )?;
    Ok((average.unwrap_or(FIRST_GUESS), average.is_some()))
}

fn text_hash(text: &str) -> String {
    hex(&Sha256::digest(text.as_bytes()))
}

fn next_code(db: &Connection) -> Result<NotebookCode> {
    let mut stmt = db.prepare("SELECT code FROM notebooks")?;
    let used = stmt.query_map([], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<std::collections::HashSet<_>>>()?;
    (0..MAX_NOTEBOOKS)
        .filter_map(NotebookCode::from_index)
        .find(|c| !used.contains(&c.to_string()))
        .ok_or(Error::Bad("no_codes_left"))
}

fn bend_json(cut: &Cut) -> Result<Option<String>> {
    Ok(cut.bend.as_ref().map(serde_json::to_string).transpose()?)
}

/// Cut a page out of its photo anew. Returns the files that are outdated.
fn recut(tx: &Transaction, id: i64, side: &str, cut: &Cut, whole: Whole) -> Result<Vec<String>> {
    // Nothing can be cut out of what was made in the app.
    if !cut.quad.is_sane() || tx.query_row("SELECT typed OR id IN (SELECT version FROM inks) FROM page_versions WHERE id = ?1", [id], |r| r.get(0))? {
        return Err(Error::Bad("bad_corners"));
    }
    let old = image_files(tx, id)?;
    tx.execute(
        "UPDATE page_versions SET side = ?2, quad = ?3, bend = ?4, found = 1, whole = ?5, areas = NULL, color = NULL, contrast = NULL,
                thumb = NULL, code_read = iif(state = 'filed', code_read, NULL),
                question = iif(state = 'filed', question, NULL),
                state = iif(state = 'filed', state, 'pending'), trashed = NULL, was = NULL WHERE id = ?1",
        params![id, side, serde_json::to_string(&cut.quad)?, bend_json(cut)?, whole.key()],
    )?;
    tx.execute(
        "UPDATE jobs SET state = 'queued', cleaned = 0, run_after = 0, attempts = 0
         WHERE capture = (SELECT capture FROM page_versions WHERE id = ?1)",
        [id],
    )?;
    Ok(old)
}

fn image_files(tx: &Transaction, id: i64) -> Result<Vec<String>> {
    let files: [Option<String>; 3] = tx.query_row(
        "SELECT color, contrast, thumb FROM page_versions WHERE id = ?1",
        [id],
        |r| Ok([r.get(0)?, r.get(1)?, r.get(2)?]),
    )?;
    let mut stmt = tx.prepare("SELECT file FROM note_files WHERE version = ?1")?;
    let pictures = stmt.query_map([id], |r| r.get(0))?.collect::<rusqlite::Result<Vec<String>>>()?;
    Ok(files.into_iter().flatten().chain(pictures).collect())
}

/// Remove a photo that has no pages left. Returns its file, if nothing else
/// needs it: the pages of a PDF share one.
fn remove_capture(tx: &Transaction, capture: i64) -> Result<Vec<String>> {
    if tx.query_row("SELECT EXISTS (SELECT 1 FROM page_versions WHERE capture = ?1)", [capture], |r| r.get(0))? {
        return Ok(Vec::new());
    }
    let original: String = tx.query_row("SELECT original FROM captures WHERE id = ?1", [capture], |r| r.get(0))?;
    tx.execute("DELETE FROM jobs WHERE capture = ?1", [capture])?;
    tx.execute("DELETE FROM captures WHERE id = ?1", [capture])?;
    let shared: bool = tx.query_row("SELECT EXISTS (SELECT 1 FROM captures WHERE original = ?1)", [&original], |r| r.get(0))?;
    Ok(if shared { Vec::new() } else { vec![original] })
}

/// The page for a note that was made in the app: that of the older version, or a new one at the back.
fn place_note(tx: &Transaction, notebook: NotebookId, replaces: Option<i64>) -> Result<i64> {
    if let Some(old) = replaces
        && let Some(page) = tx.query_row("SELECT page FROM page_versions WHERE id = ?1", [old], |r| r.get(0)).optional()?.flatten()
    {
        return Ok(page);
    }
    let (last, paper): (u32, bool) = tx.query_row(
        "SELECT coalesce(max(p.number), 0), coalesce(max(NOT v.typed AND v.id NOT IN (SELECT version FROM inks)), 0)
         FROM pages p JOIN page_versions v ON v.id = p.current WHERE p.notebook = ?1",
        [notebook],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let number = if paper { last } else { last + 1 };
    let suffix = free_suffix(tx, notebook, number)?;
    tx.execute("INSERT INTO pages (notebook, number, suffix) VALUES (?1, ?2, ?3)", params![notebook, number, suffix])?;
    Ok(tx.last_insert_rowid())
}

fn set_ink(tx: &Transaction, id: i64, ink: Option<&Ink>) -> Result<()> {
    match ink.filter(|i| !i.is_empty()) {
        Some(ink) => tx.execute("INSERT OR REPLACE INTO inks VALUES (?1, ?2)", params![id, serde_json::to_string(ink)?])?,
        None => tx.execute("DELETE FROM inks WHERE version = ?1", [id])?,
    };
    Ok(())
}

/// The pictures that a photographed page has, for a drawn sheet: in color, in black and white, and small.
fn drawn_pictures(ink: &Ink) -> Result<[Vec<u8>; 3]> {
    if ink.is_empty() {
        return Err(Error::Bad("empty_drawing"));
    }
    let picture = ink.picture()?;
    let thumb = imaging::thumbnail(&picture, 420);
    let mut contrast = std::io::Cursor::new(Vec::new());
    ink.black()?.write_to(&mut contrast, image::ImageFormat::Png).map_err(|e| Error::Internal(e.to_string()))?;
    Ok([imaging::jpeg(&picture.into(), 90), contrast.into_inner(), thumb])
}

/// The first of "", "a" to "z", "aa" and so on that no page with this number has.
fn free_suffix(tx: &Transaction, notebook: NotebookId, number: u32) -> Result<String> {
    let mut stmt = tx.prepare("SELECT suffix FROM pages WHERE notebook = ?1 AND number = ?2")?;
    let used = stmt.query_map(params![notebook, number], |r| r.get(0))?.collect::<rusqlite::Result<std::collections::HashSet<String>>>()?;
    let suffix = |mut n: u32| {
        let mut letters = Vec::new();
        while n > 0 {
            letters.insert(0, char::from(b'a' + ((n - 1) % 26) as u8));
            n = (n - 1) / 26;
        }
        letters.into_iter().collect::<String>()
    };
    Ok((0..).map(suffix).find(|s| !used.contains(s)).expect("there is always another one"))
}

/// Take a version out of its page. An older version becomes current again,
/// and a page without versions disappears.
fn detach(tx: &Transaction, id: i64) -> Result<()> {
    let page: Option<i64> = tx.query_row("SELECT page FROM page_versions WHERE id = ?1", [id], |r| r.get(0))?;
    let Some(page) = page else { return Ok(()) };
    tx.execute("UPDATE page_versions SET page = NULL WHERE id = ?1", [id])?;
    tx.execute(
        "UPDATE pages SET current = (SELECT max(id) FROM page_versions WHERE page = ?1) WHERE id = ?1",
        [page],
    )?;
    tx.execute("DELETE FROM pages WHERE id = ?1 AND current IS NULL", [page])?;
    Ok(())
}

fn log(tx: &Transaction, id: i64, by_user: bool, action: &str, notebook: Option<NotebookId>, number: Option<u32>, reasons: &[Reason]) -> Result<()> {
    tx.execute(
        "INSERT INTO decisions (version, by_user, action, notebook, number, reasons) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![id, by_user, action, notebook, number, serde_json::to_string(reasons)?],
    )?;
    Ok(())
}

fn from_json<T: serde::de::DeserializeOwned>(text: Option<String>) -> Result<Option<T>> {
    Ok(text.map(|t| serde_json::from_str(&t)).transpose()?)
}

pub fn by_id(notebooks: Vec<Notebook>) -> BTreeMap<NotebookId, Notebook> {
    notebooks.into_iter().map(|n| (n.id, n)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_without_a_number_get_one_in_old_notes() {
        let db = Connection::open_in_memory().unwrap();
        db.pragma_update(None, "foreign_keys", false).unwrap();
        for step in [SCHEMA, SCHEMA_2, SCHEMA_3, SCHEMA_4, SCHEMA_5, SCHEMA_6] {
            db.execute_batch(step).unwrap();
        }
        db.execute_batch(
            "INSERT INTO notebooks (id, code, title) VALUES (1, 'A01', ''), (2, 'A02', '');
             INSERT INTO files VALUES ('f', 'image/png', 1);
             INSERT INTO captures (id, client_id, spread, original) VALUES (1, 'c', 0, 'f');
             INSERT INTO pages (id, notebook, number, current) VALUES (1, 1, 4, 1), (2, 1, NULL, 2), (3, 1, NULL, 3), (4, 2, NULL, 4);
             INSERT INTO page_versions (id, capture, side, quad, found, page) VALUES (1,1,'single','[]',1,1), (2,1,'single','[]',1,2), (3,1,'single','[]',1,3), (4,1,'single','[]',1,4);",
        )
        .unwrap();
        db.execute_batch(SCHEMA_7).unwrap();
        db.pragma_update(None, "foreign_keys", true).unwrap();
        assert!(!db.prepare("PRAGMA foreign_key_check").unwrap().exists([]).unwrap());
        let mut stmt = db.prepare("SELECT p.id, p.number FROM page_versions v JOIN pages p ON p.id = v.page ORDER BY v.id").unwrap();
        let rows: Vec<(i64, i64)> = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(|r| r.unwrap()).collect();
        assert_eq!(rows, [(1, 4), (2, 5), (3, 6), (4, 1)]);
        db.execute("DELETE FROM pages WHERE id = 1", []).unwrap_err();
    }
}
