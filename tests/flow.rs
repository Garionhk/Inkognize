//! From photo to filed page on a real encrypted vault. The code reader is
//! replaced, so no Ollama is needed.

use std::{fs, path::PathBuf};

use image::{DynamicImage, Rgb, RgbImage};
use inkognize::{
    backup,
    code::NotebookCode,
    digest::Digest,
    error::Error,
    export::{self, Format},
    crypto::{VaultFile, hex, random},
    decide::{CodeRead, reason},
    imaging::{self, Quad, Whole},
    import::{self, Source},
    markdown,
    notes,
    pad::{Ink, Item, Paper, Stroke, Tool},
    pdf,
    reader::ReadError,
    store::{Again, Capture, Filter, Filed, JobError, NewNote, Order, Stage, Taken, Vault},
    search::Query,
    worker::{clean, find_edges, read_and_file, set_book, recheck, work_digest, work_text},
};

struct Folder(PathBuf);

#[test]
fn a_closed_vault_is_one_file_that_can_move() {
    let old = Folder::new();
    let vault = old.vault();
    vault.set_setting("trash_days", "7").unwrap();
    vault.settle().unwrap();
    // Even if the program is cut off now, nothing is left in the second file.
    assert_eq!(fs::metadata(old.0.join("inkognize.db-wal")).unwrap().len(), 0);
    drop(vault);
    let new = Folder::new();
    for name in ["vault.json", "inkognize.db"] {
        fs::copy(old.0.join(name), new.0.join(name)).unwrap();
    }
    let keys = VaultFile::load(&new.0.join("vault.json")).unwrap().unlock("correct horse").unwrap();
    assert_eq!(Vault::open(&new.0, keys).unwrap().setting("trash_days", "").unwrap(), "7");
}

impl Folder {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("inkognize-test-{}", hex(&random::<8>())));
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
    fn vault(&self) -> Vault {
        let (file, keys) = VaultFile::create("correct horse", None).unwrap();
        file.save(&self.0.join("vault.json")).unwrap();
        Vault::open(&self.0, keys).unwrap()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// A bright page on a dark desk. `seed` changes what is written on it.
fn photo(seed: u32) -> Vec<u8> {
    paper(seed, 600)
}

/// An open book: wider than tall, with a shadow in its fold.
fn open_book(seed: u32) -> Vec<u8> {
    let mut image = image::load_from_memory(&paper(seed, 1100)).unwrap().into_rgb8();
    for (x, _, pixel) in image.enumerate_pixels_mut() {
        let dark = 1.0 - 0.35 * (-(x as f32 - 550.0).abs() / 25.0).exp();
        pixel.0 = pixel.0.map(|c| (f32::from(c) * dark) as u8);
    }
    imaging::jpeg(&DynamicImage::ImageRgb8(image), 95)
}

fn paper(seed: u32, width: u32) -> Vec<u8> {
    let image = RgbImage::from_fn(width, 800, |x, y| {
        let page = (60..width - 60).contains(&x) && (60..740).contains(&y);
        let mut mix = (x / 9).wrapping_mul(0x9e37_79b1) ^ (y / 12).wrapping_mul(0x85eb_ca77) ^ seed.wrapping_mul(0xc2b2_ae3d);
        mix = (mix ^ (mix >> 15)).wrapping_mul(0x2c1b_3c6d);
        let ink = (y / 12).is_multiple_of(3) && (mix >> 16) % 5 < 2;
        match (page, ink && (100..width - 100).contains(&x) && (120..700).contains(&y)) {
            (false, _) => Rgb([50, 40, 30]),
            (true, true) => Rgb([30, 30, 60]),
            (true, false) => Rgb([240, 240, 235]),
        }
    });
    imaging::jpeg(&DynamicImage::ImageRgb8(image), 90)
}

fn read(codes: &[&str]) -> CodeRead {
    CodeRead { clear: codes.len() == 1, boxed: true, codes: codes.iter().map(|c| c.to_string()).collect() }
}

/// Clean the next photo, then hand out its reading job.
fn clean_next(vault: &Vault) -> Capture {
    let job = vault.take_job(Stage::Clean).unwrap().expect("queued");
    let outcome = clean(vault, &job);
    assert_eq!(outcome, Ok(()));
    vault.finish_job(&job, outcome).unwrap();
    vault.take_job(Stage::Read).unwrap().expect("ready to read")
}

/// Capture a photo and process it with these readings, one per page.
fn snap(vault: &Vault, name: &str, bytes: &[u8], batch: Option<i64>, readings: &[CodeRead]) -> i64 {
    let id = vault.add_capture(name, readings.len() == 2, batch, "image/jpeg", bytes).unwrap();
    let capture = clean_next(vault);
    assert_eq!(capture.id, id);
    let next = std::cell::Cell::new(0);
    let outcome = read_and_file(vault, &capture, &|_, _| {
        next.set(next.get() + 1);
        Ok(readings[next.get() - 1].clone())
    });
    assert_eq!(outcome, Ok(()));
    vault.finish_job(&capture, outcome).unwrap();
    id
}

fn code(text: &str) -> NotebookCode {
    NotebookCode::parse(text).unwrap()
}

#[test]
fn clear_codes_are_filed_and_nothing_readable_is_on_disk() {
    let folder = Folder::new();
    let vault = folder.vault();
    let a = vault.add_notebook("GARDENPLANS", None).unwrap();
    let bytes = photo(1);
    let capture = snap(&vault, "one", &bytes, None, &[read(&["A01-12"])]);

    let version = &vault.versions(capture).unwrap()[0];
    assert_eq!((version.state.as_str(), version.notebook, version.found), ("filed", Some(a), true));
    // The original comes back byte for byte.
    let original = vault.version_file(version.id, "original").unwrap();
    assert_eq!(*vault.read_file(&original).unwrap().1, bytes);

    // Long enough not to appear in random bytes by chance.
    let mut checked = 0;
    for entry in fs::read_dir(&folder.0).unwrap().chain(fs::read_dir(folder.0.join("files")).unwrap()) {
        let path = entry.unwrap().path();
        // The open database is locked on Windows; it is checked below.
        let Ok(data) = fs::read(&path) else { continue };
        for secret in [&b"GARDENPLANS"[..], b"\xff\xd8\xff\xe0\x00\x10JFIF", b"\x89PNG\r\n", b"SQLite", b"notebooks"] {
            assert!(!data.windows(secret.len()).any(|w| w == secret), "{path:?}");
        }
        checked += 1;
    }
    assert!(checked >= 4, "only {checked} files checked");
    drop(vault);
    for name in ["inkognize.db", "inkognize.db-wal"] {
        if let Ok(data) = fs::read(folder.0.join(name)) {
            assert!(!data.windows(6).any(|w| w == b"SQLite" || w == b"GARDEN"));
        }
    }
}

#[test]
fn a_vault_opens_again_with_its_password_only() {
    let folder = Folder::new();
    let vault = folder.vault();
    vault.add_notebook("one", None).unwrap();
    drop(vault);
    let file = VaultFile::load(&folder.0.join("vault.json")).unwrap();
    assert!(file.unlock("wrong horse").is_err());
    let vault = Vault::open(&folder.0, file.unlock("correct horse").unwrap()).unwrap();
    assert_eq!(vault.next_code().unwrap(), code("A02"));
    drop(vault);
    let (_, other_keys) = VaultFile::create("correct horse", None).unwrap();
    assert!(Vault::open(&folder.0, other_keys).is_err());
}

#[test]
fn a_taken_page_number_is_never_overwritten() {
    let folder = Folder::new();
    let vault = folder.vault();
    let a = vault.add_notebook("", None).unwrap();
    let first = vault.versions(snap(&vault, "1", &photo(1), None, &[read(&["A01-5"])])).unwrap()[0].id;
    let same = vault.versions(snap(&vault, "2", &photo(1), None, &[read(&["A01-5"])])).unwrap()[0].id;
    let different = vault.versions(snap(&vault, "3", &photo(9), None, &[read(&["A01-5"])])).unwrap()[0].id;

    // Both are kept, with a letter behind the number.
    let place = |id| {
        let v = vault.version_json(id).unwrap();
        (v["state"].as_str().unwrap().to_owned(), format!("{}{}", v["number"], v["suffix"].as_str().unwrap()), v["reasons"].to_string())
    };
    assert_eq!((place(first).1, place(same).1, place(different).1), ("5".into(), "5a".into(), "5b".into()));
    assert!(place(same).2.contains("letter_alike") && !place(different).2.contains("letter_alike"));
    let shown = vault.notebook_pages_json(a).unwrap();
    assert_eq!((shown["pages"].as_array().unwrap().len(), shown["missing"].as_array().unwrap().len()), (3, 0));
    vault.unsort(different, true, &[reason("you")]).unwrap();

    // Without saying so, the user can't overwrite it either.
    let you = [reason("you")];
    assert_eq!(vault.file(same, a, Some(5), Taken::Ask, true, false, &you).unwrap(), Filed::Taken { version: first });
    vault.file(same, a, Some(5), Taken::NewVersion, true, false, &you).unwrap();
    let pages = vault.notebook_pages_json(a).unwrap();
    assert_eq!(pages["pages"][0]["version"], same);
    assert_eq!(pages["pages"][0]["versions"], 2);

    // Undoing brings the older version back.
    vault.unsort(same, true, &you).unwrap();
    assert_eq!(vault.notebook_pages_json(a).unwrap()["pages"][0]["version"], first);
    vault.unsort(first, true, &you).unwrap();
    assert_eq!(vault.notebook_pages_json(a).unwrap()["pages"].as_array().unwrap().len(), 0);
}

#[test]
fn a_new_notebook_collects_the_pages_that_waited_for_it() {
    let folder = Folder::new();
    let vault = folder.vault();
    let capture = snap(&vault, "1", &photo(1), None, &[read(&["B07-2"])]);
    let id = vault.versions(capture).unwrap()[0].id;
    assert_eq!(vault.version_json(id).unwrap()["question"]["kind"], "new");

    let b = vault.add_notebook("", Some(code("B07"))).unwrap();
    let job = vault.take_job(Stage::Read).unwrap().expect("queued again");
    read_and_file(&vault, &job, &|_, _| panic!("the stored reading must be used")).unwrap();
    assert_eq!(vault.versions(capture).unwrap()[0].notebook, Some(b));
}

#[test]
fn a_spread_files_the_page_without_a_code_by_its_neighbour() {
    let folder = Folder::new();
    let vault = folder.vault();
    let a = vault.add_notebook("", None).unwrap();
    let capture = snap(&vault, "1", &open_book(1), None, &[read(&[]), read(&["A01-9"])]);
    let versions = vault.versions(capture).unwrap();
    assert_eq!(versions.len(), 2);
    assert!(versions.iter().all(|v| v.notebook == Some(a)));
    let left = vault.version_json(versions[0].id).unwrap();
    assert_eq!((left["number"].as_i64(), left["check"].as_bool()), (Some(8), Some(false)));
}

#[test]
fn nothing_is_lost_when_ollama_is_away_or_a_photo_is_sent_twice() {
    let folder = Folder::new();
    let vault = folder.vault();
    let a = vault.add_notebook("", None).unwrap();
    let id = vault.add_capture("x", false, None, "image/jpeg", &photo(1)).unwrap();
    assert_eq!(vault.add_capture("x", false, None, "image/jpeg", &photo(1)).unwrap(), id);
    let job = clean_next(&vault);
    assert!(vault.take_job(Stage::Clean).unwrap().is_none() && vault.take_job(Stage::Read).unwrap().is_none());

    let outcome = read_and_file(&vault, &job, &|_, _| Err(ReadError::Busy));
    assert_eq!(outcome, Err(JobError::Later("ollama_busy")));
    vault.finish_job(&job, outcome).unwrap();
    assert_eq!(vault.status_json().unwrap()["problem"], "ollama_busy");
    assert!(!work_text(&vault, "m", &|_| unreachable!()).unwrap(), "the text waits too");
    assert!(!vault.busy().unwrap(), "waits before trying again");

    // Cleaned already, so the user can file it by hand. The app then keeps out.
    let version = vault.versions(id).unwrap().remove(0);
    assert!(version.cleaned);
    vault.file(version.id, a, Some(3), Taken::Ask, true, false, &[reason("you")]).unwrap();
    vault.retry_jobs().unwrap();
    let job = vault.take_job(Stage::Read).unwrap().unwrap();
    read_and_file(&vault, &job, &|_, _| Ok(read(&["C55-1"]))).unwrap();
    assert_eq!(vault.version_json(version.id).unwrap()["number"], 3);
}

#[test]
fn ollama_is_asked_again_after_15_minutes_and_one_answer_wakes_all() {
    let folder = Folder::new();
    let vault = folder.vault();
    vault.add_notebook("", None).unwrap();
    let away = || ReadError::Away("closed".into());
    let first = snap(&vault, "1", &photo(1), None, &[read(&["A01-1"])]);
    let second = snap(&vault, "2", &photo(2), None, &[read(&["A01-2"])]);
    let id = |capture| vault.versions(capture).unwrap()[0].id;
    vault.set_text(id(first), "buy ink").unwrap();

    // More often than a summary may fail: being away doesn't count.
    for _ in 0..8 {
        vault.ollama_answered().unwrap(); // Due again.
        assert!(work_digest(&vault, &|_| Err(away())).unwrap());
    }
    let status = vault.status_json().unwrap();
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64;
    let wait = status["next_try"].as_i64().unwrap() - now;
    assert!((895..=901).contains(&wait), "{wait}");
    assert_eq!(status["problem"], "ollama");
    assert!(!vault.busy().unwrap() && !vault.text_waiting().unwrap(), "the other page waits as well");

    // A new photo asks at once. The answer starts the rest.
    let third = snap(&vault, "3", &photo(3), None, &[read(&["A01-3"])]);
    assert_eq!(vault.versions(third).unwrap()[0].state, "filed");
    let status = vault.status_json().unwrap();
    assert!(status["problem"].is_null() && status["next_try"].is_null());
    assert!(work_digest(&vault, &|_| Ok(Digest::default())).unwrap());
    assert!(work_text(&vault, "m", &|_| Ok("x".into())).unwrap());
    assert_eq!(vault.version_json(id(second)).unwrap()["text"]["text"], "x");
}

#[test]
fn changed_corners_are_cleaned_again() {
    let folder = Folder::new();
    let vault = folder.vault();
    vault.add_notebook("", None).unwrap();
    let id = snap(&vault, "x", &photo(1), None, &[read(&["A01-1"])]);
    let version = vault.versions(id).unwrap().remove(0);
    let old = vault.version_file(version.id, "color").unwrap();

    let Quad([a, b, c, d]) = version.quad;
    assert!(vault.set_corners(version.id, &Quad([a, c, b, d]), Whole::Yes).is_err());
    vault.set_corners(version.id, &Quad([b, c, d, a]), Whole::Yes).unwrap();
    assert!(vault.read_file(&old).is_err(), "replaced image is deleted");
    let job = clean_next(&vault);
    read_and_file(&vault, &job, &|_, _| panic!("a filed page is not read again")).unwrap();
    let color = vault.version_file(version.id, "color").unwrap();
    let image = image::load_from_memory(&vault.read_file(&color).unwrap().1).unwrap();
    assert!(image.width() > image.height(), "turned on its side");
    assert_eq!(vault.versions(id).unwrap()[0].state, "filed");
}

#[test]
fn an_outdated_run_cannot_finish_a_newer_one() {
    let folder = Folder::new();
    let vault = folder.vault();
    let id = vault.add_capture("x", false, None, "image/jpeg", &photo(1)).unwrap();
    let reading = clean_next(&vault);
    // The user changes the corners while Ollama is still reading.
    let version = vault.versions(id).unwrap().remove(0);
    let Quad([a, b, c, d]) = version.quad;
    vault.set_corners(version.id, &Quad([b, c, d, a]), Whole::Yes).unwrap();
    let cleaning = vault.take_job(Stage::Clean).unwrap().expect("cleaned again");
    vault.set_read(version.id, &version.quad, &read(&["A01-1"])).unwrap();
    vault.finish_job(&reading, Ok(())).unwrap();
    assert!(vault.versions(id).unwrap()[0].read.is_none(), "a reading of the old corners is dropped");
    clean(&vault, &cleaning).unwrap();
    vault.finish_job(&cleaning, Ok(())).unwrap();
    assert!(vault.take_job(Stage::Read).unwrap().is_some());
}

fn found(vault: &Vault, words: &str) -> Vec<i64> {
    let answer = vault.search_json(&Query::new(words), &Filter::default()).unwrap();
    answer["pages"].as_array().unwrap().iter().map(|p| p["id"].as_i64().unwrap()).collect()
}

#[test]
fn text_is_read_searched_and_never_replaced_after_a_correction() {
    let folder = Folder::new();
    let vault = folder.vault();
    vault.add_notebook("Garden", None).unwrap();
    let capture = snap(&vault, "1", &photo(1), None, &[read(&["A01-5"])]);
    let version = vault.versions(capture).unwrap().remove(0);
    let id = version.id;

    // Ollama is away at first: the job waits.
    assert!(work_text(&vault, "m", &|_| Err(ReadError::Busy)).unwrap());
    assert!(!vault.text_waiting().unwrap());
    assert_eq!(vault.status_json().unwrap()["problem"], "ollama_busy");
    vault.retry_jobs().unwrap();
    let reader = |jpeg: &[u8]| {
        assert!(jpeg.starts_with(b"\xff\xd8"));
        Ok("buy ink\n書架尺寸".to_string())
    };
    assert!(work_text(&vault, "m", &reader).unwrap());
    assert!(!work_text(&vault, "m", &|_| unreachable!()).unwrap());
    assert_eq!(found(&vault, "ink 書架"), [id]);
    assert_eq!(found(&vault, "a01-5"), [id]);
    assert!(found(&vault, "pencil").is_empty());

    vault.set_text(id, "buy a pencil").unwrap();
    assert_eq!(vault.read_again(&Again::Pages(vec![id]), true).unwrap()["corrected"], 1);
    // A new cut must not bring the model's text back either.
    vault.set_corners(id, &version.quad, Whole::Yes).unwrap();
    let job = vault.take_job(Stage::Clean).unwrap().unwrap();
    vault.finish_job(&job, clean(&vault, &job)).unwrap();
    assert!(!work_text(&vault, "m", &|_| unreachable!()).unwrap());
    assert_eq!(found(&vault, "pencil"), [id]);

    // A hidden duplicate is not found.
    vault.discard(id, &[reason("you")]).unwrap();
    assert!(found(&vault, "pencil").is_empty());
}

#[test]
fn pages_are_read_again_by_choice_notebook_or_all() {
    let folder = Folder::new();
    let vault = folder.vault();
    let a = vault.add_notebook("", None).unwrap();
    vault.add_notebook("", None).unwrap();
    let ids: Vec<i64> = ["A01-1", "A01-2", "A02-1"]
        .iter()
        .enumerate()
        .map(|(n, c)| vault.versions(snap(&vault, c, &photo(n as u32), None, &[read(&[c])])).unwrap()[0].id)
        .collect();
    let count = |which: &Again, start| vault.read_again(which, start).unwrap()["pages"].as_i64().unwrap();
    let run = |text: &str| {
        let mut n = 0;
        while work_text(&vault, "qwen2.5vl:7b", &|_| Ok(text.into())).unwrap() {
            n += 1;
        }
        n
    };
    assert_eq!(vault.read_again(&Again::Everything, false).unwrap()["measured"], false);
    assert_eq!(run("first"), 3);

    // Asking changes nothing.
    let plan = vault.read_again(&Again::Everything, false).unwrap();
    assert_eq!((plan["pages"].as_i64(), plan["measured"].as_bool()), (Some(3), Some(true)));
    assert_eq!(run("no"), 0);

    vault.set_text(ids[0], "mine").unwrap();
    assert_eq!(count(&Again::Notebook(a), true), 1);
    // Still found by its old text while it waits.
    assert_eq!(found(&vault, "first"), [ids[2], ids[1]]);
    assert_eq!(vault.status_json().unwrap()["again"], 1);
    assert_eq!(run("second"), 1);
    assert_eq!(found(&vault, "second"), [ids[1]]);
    assert_eq!(count(&Again::Pages(vec![ids[2]]), true), 1);
    assert_eq!(run("third"), 1);

    // Stopping keeps the old texts, and a new page is still read.
    assert_eq!(count(&Again::Everything, true), 2);
    snap(&vault, "new", &photo(9), None, &[read(&["A02-9"])]);
    vault.stop_reading_again().unwrap();
    assert_eq!(run("fresh"), 1);
    assert_eq!((found(&vault, "second").len(), found(&vault, "third").len(), found(&vault, "mine").len()), (1, 1, 1));
}

#[test]
fn a_backup_restores_in_another_place() {
    let (folder, other) = (Folder::new(), Folder::new());
    let vault = folder.vault();
    vault.add_notebook("Garden", None).unwrap();
    let capture = snap(&vault, "1", &photo(1), None, &[read(&["A01-5"])]);
    let version = vault.versions(capture).unwrap()[0].id;
    vault.set_text(version, "茶餐廳 idea").unwrap();
    let file = folder.0.join("backups").join("b.zip");
    let seen = std::cell::Cell::new((0, 0));
    backup::create(&vault, &folder.0, &file, &|done, total| seen.set((done, total))).unwrap();
    assert!(seen.get().0 > 0 && seen.get().0 == seen.get().1);
    // Nothing is left over, and what came later is not in it.
    assert_eq!(fs::read_dir(folder.0.join("backups")).unwrap().count(), 1);
    vault.set_text(version, "changed").unwrap();
    let raw = fs::read(&file).unwrap();
    assert!(!raw.windows(6).any(|w| w == b"SQLite" || w == b"Garden"));

    backup::restore(&file, &other.0).unwrap();
    let passwords = VaultFile::load(&other.0.join("vault.json")).unwrap();
    assert!(passwords.unlock("wrong").is_err());
    let copy = Vault::open(&other.0, passwords.unlock("correct horse").unwrap()).unwrap();
    assert_eq!(found(&copy, "餐廳"), [version]);
    let original = copy.version_file(version, "original").unwrap();
    assert_eq!(*copy.read_file(&original).unwrap().1, photo(1));

    // Never over existing notes, and never half a backup.
    assert!(backup::restore(&file, &other.0).is_err());
    let empty = Folder::new();
    let half = folder.0.join("half.zip");
    fs::write(&half, &raw[..raw.len() / 2]).unwrap();
    assert!(backup::restore(&half, &empty.0).is_err());
    assert!(!empty.0.join("vault.json").exists());
}

#[test]
fn digests_follow_the_text_until_the_user_writes_one() {
    let folder = Folder::new();
    let vault = folder.vault();
    vault.add_notebook("Garden", None).unwrap();
    let capture = snap(&vault, "1", &photo(1), None, &[read(&["A01-5"])]);
    let id = vault.versions(capture).unwrap()[0].id;
    let titled = |title: &str| Digest { title: title.into(), todos: vec!["買紙".into()], ..Digest::default() };
    let title = || vault.version_json(id).unwrap()["text"]["digest"]["title"].as_str().map(String::from);
    let sum_up = |t: &'static str| work_digest(&vault, &|_| Ok(titled(t))).unwrap();

    assert!(!sum_up("early"), "nothing to sum up before the text");
    work_text(&vault, "m", &|_| Ok("記得買紙".into())).unwrap();
    assert!(sum_up("one") && !sum_up("again"));
    assert_eq!(title().as_deref(), Some("one"));
    // Found by its title, and listed with its to-do.
    assert_eq!(found(&vault, "one"), [id]);
    let list = |todos| vault.search_json(&Query::new(""), &Filter { todos, ..Filter::default() }).unwrap()["total"].clone();
    assert_eq!(list(true), 1);

    vault.set_text(id, "other text").unwrap();
    assert_eq!(title(), None);
    assert!(sum_up("two"));
    vault.set_digest(id, &Digest { title: "mine".into(), ..Digest::default() }).unwrap();
    vault.set_text(id, "third text").unwrap();
    assert!(!sum_up("three"));
    assert_eq!((title().as_deref(), list(true)), (Some("mine"), 0.into()));
    // Failing is tried again later, not at once.
    let capture = snap(&vault, "2", &photo(2), None, &[read(&["A01-6"])]);
    let id = vault.versions(capture).unwrap()[0].id;
    vault.set_text(id, "x").unwrap();
    assert!(work_digest(&vault, &|_| Err(ReadError::Busy)).unwrap());
    assert!(!vault.busy().unwrap());
}

#[test]
fn unsorted_pages_get_suggestions_when_more_is_known() {
    let folder = Folder::new();
    let vault = folder.vault();
    let a = vault.add_notebook("", None).unwrap();
    let b = vault.add_notebook("", None).unwrap();
    let state = |capture: i64| vault.versions(capture).unwrap()[0].state.clone();
    let candidates = |id: i64| {
        let review = vault.review_json().unwrap();
        let page = review.as_array().or_else(|| review["pages"].as_array()).unwrap().iter().find(|p| p["id"] == id).unwrap().clone();
        page["question"]["candidates"].clone()
    };
    let lost = snap(&vault, "lost", &photo(1), None, &[read(&[])]);
    let id = vault.versions(lost).unwrap()[0].id;
    assert_eq!(state(lost), "unsorted");
    vault.set_text(id, "tomato seedlings need a greenhouse and compost").unwrap();
    recheck(&vault).unwrap();
    assert_eq!(state(lost), "unsorted");

    // The next photo, and then one about the same things.
    snap(&vault, "a", &photo(2), None, &[read(&["A01-1"])]);
    recheck(&vault).unwrap();
    assert_eq!((state(lost).as_str(), candidates(id)), ("review", serde_json::json!([a])));
    let other = snap(&vault, "b", &photo(3), None, &[read(&["A02-1"])]);
    let other = vault.versions(other).unwrap()[0].id;
    vault.set_text(other, "greenhouse compost for tomato").unwrap();
    recheck(&vault).unwrap();
    assert_eq!(candidates(id), serde_json::json!([a, b]));

    // What the user set aside is left alone.
    vault.unsort(id, true, &[reason("you")]).unwrap();
    recheck(&vault).unwrap();
    assert_eq!(state(lost), "unsorted");
}

#[test]
fn the_facing_page_gives_the_number() {
    let folder = Folder::new();
    let vault = folder.vault();
    let a = vault.add_notebook("", None).unwrap();
    let capture = snap(&vault, "s", &open_book(1), None, &[read(&[]), read(&["A01-13"])]);
    let pages: Vec<_> = vault.versions(capture).unwrap().iter().map(|v| (v.notebook, v.number)).collect();
    assert_eq!(pages, [(Some(a), Some(12)), (Some(a), Some(13))]);
    // Page 12 is there already: keep both.
    let capture = snap(&vault, "t", &open_book(2), None, &[read(&["A01-11"]), read(&[])]);
    let pages: Vec<_> = vault.versions(capture).unwrap().iter().map(|v| (v.notebook, v.number)).collect();
    assert_eq!(pages, [(Some(a), Some(11)), (Some(a), Some(12))]);
    let last = vault.versions(capture).unwrap()[1].id;
    assert_eq!(vault.version_json(last).unwrap()["suffix"], "a");
}

#[test]
fn pages_without_a_number_go_to_the_back() {
    let folder = Folder::new();
    let vault = folder.vault();
    let a = vault.add_notebook("", None).unwrap();
    let you = [reason("you")];
    let mut ids = Vec::new();
    for (i, codes) in [&["A01-7"][..], &["A01"], &["A01"], &["A01-3"], &["A01-8"]].iter().enumerate() {
        ids.push(vault.versions(snap(&vault, &i.to_string(), &photo(i as u32 + 1), None, &[read(codes)])).unwrap()[0].id);
    }
    let search = |order, ascending| -> Vec<String> {
        let filter = Filter { notebook: Some(a), order, ascending, ..Default::default() };
        let found = vault.search_json(&Query::new(""), &filter).unwrap();
        found["pages"].as_array().unwrap().iter().map(|p| format!("{}{}", p["number"], p["suffix"].as_str().unwrap())).collect()
    };
    assert_eq!(search(Order::Number, true), ["3", "7", "8", "8a", "9"]);
    assert_eq!(search(Order::Number, false), ["9", "8a", "8", "7", "3"]);
    assert_eq!(search(Order::Date, true), ["7", "8", "9", "3", "8a"]);

    // A free number is used again, and so is a letter.
    vault.unsort(ids[1], true, &you).unwrap();
    vault.file(ids[1], a, Some(8), Taken::KeepBoth, true, false, &you).unwrap();
    assert_eq!(search(Order::Number, true), ["3", "7", "8", "8a", "9"]);
    vault.file(ids[1], a, None, Taken::Ask, true, false, &you).unwrap();
    assert_eq!(search(Order::Number, true), ["3", "7", "8a", "9", "10"]);
    // Joined with another page, it is a newer photo of it.
    vault.file(ids[1], a, Some(7), Taken::NewVersion, true, false, &you).unwrap();
    assert_eq!(search(Order::Number, true), ["3", "7", "8a", "9"]);
}

#[test]
fn every_format_can_be_exported() {
    let folder = Folder::new();
    let vault = folder.vault();
    let a = vault.add_notebook("Garden & <b>", None).unwrap();
    for (n, code) in ["A01-2", "A01-1"].iter().enumerate() {
        let capture = snap(&vault, code, &photo(n as u32), None, &[read(&[code])]);
        vault.set_text(vault.versions(capture).unwrap()[0].id, "寫字 & <text>\nline ☐ two\u{0}").unwrap();
    }
    let pages = vault.export_pages(Some(a), &[]).unwrap();
    assert_eq!(pages.iter().map(|p| p.label.as_str()).collect::<Vec<_>>(), ["A01-1", "A01-2"]);
    for (format, start) in [
        (Format::Scan, &b"%PDF"[..]), (Format::Vector, b"%PDF"), (Format::Text, b"%PDF"),
        (Format::Svg, b"PK"), (Format::Docx, b"PK"), (Format::Notes, b"PK"), (Format::Markdown, b"# A01 Garden"),
    ] {
        assert!(export::export(&vault, &pages, format).unwrap().bytes.starts_with(start), "{format:?}");
    }
    assert_eq!(export::export(&vault, &pages[..1], Format::Svg).unwrap().extension, "svg");
}

#[test]
fn heic_photos_are_read_like_others() {
    let bytes = include_bytes!("page.heic");
    assert_eq!(imaging::mime(bytes), Some("image/heic"));
    assert_eq!(imaging::mime(&bytes[..40]), None);
    let folder = Folder::new();
    let vault = folder.vault();
    vault.add_notebook("", None).unwrap();
    let capture = snap(&vault, "1", bytes, None, &[read(&["A01-5"])]);
    let version = &vault.versions(capture).unwrap()[0];
    assert!(version.found && version.state == "filed");
}

#[test]
fn every_page_of_a_pdf_becomes_a_page() {
    let folder = Folder::new();
    let vault = folder.vault();
    let a = vault.add_notebook("", None).unwrap();
    for n in 1..=2 {
        let code = format!("A01-{n}");
        snap(&vault, &code, &photo(n), None, &[read(&[&code])]);
    }
    let bytes = export::export(&vault, &vault.export_pages(Some(a), &[]).unwrap(), Format::Scan).unwrap().bytes;
    assert_eq!(imaging::mime(&bytes), Some("application/pdf"));
    let sheets = pdf::count(bytes.clone()).unwrap();
    assert_eq!(sheets, 2);
    let first = vault.add_captures("pdf", false, None, "application/pdf", &bytes, Some(sheets), None).unwrap();
    // Sent again after a lost answer.
    assert_eq!(vault.add_captures("pdf", false, None, "application/pdf", &bytes, Some(sheets), None).unwrap(), first);
    for (id, code) in [(first, "A01-8"), (first + 1, "A01-9")] {
        let job = clean_next(&vault);
        assert_eq!(job.id, id);
        read_and_file(&vault, &job, &|_, _| Ok(read(&[code]))).unwrap();
        vault.finish_job(&job, Ok(())).unwrap();
        let version = &vault.versions(id).unwrap()[0];
        assert_eq!((version.quad, version.number), (Quad::FULL, Some(if id == first { 8 } else { 9 })));
        assert_eq!(vault.version_json(version.id).unwrap()["whole"], "yes");
    }
    assert!(vault.take_job(Stage::Clean).unwrap().is_none());
    assert!(pdf::count(b"%PDF-1.7 broken".to_vec()).is_err());
}

#[test]
fn only_the_trash_deletes_for_good() {
    let folder = Folder::new();
    let vault = folder.vault();
    vault.add_notebook("", None).unwrap();
    let on_disk = || fs::read_dir(folder.0.join("files")).unwrap().count();
    let page = |id: i64| vault.version_json(id).unwrap();

    // Hidden everywhere, but nothing is lost.
    let alone = snap(&vault, "alone", &photo(1), None, &[read(&[])]);
    let id = vault.versions(alone).unwrap()[0].id;
    assert!(work_text(&vault, "m", &|_| Ok("lamp".into())).unwrap());
    vault.trash_page(id).unwrap();
    assert_eq!(on_disk(), 4);
    assert!(found(&vault, "lamp").is_empty());
    assert_eq!(vault.recent_json().unwrap(), serde_json::json!([]));
    assert_eq!(vault.review_json().unwrap(), serde_json::json!([]));
    assert_eq!(vault.trash_json().unwrap()["pages"][0]["id"], id);
    vault.restore_page(id).unwrap();
    assert_eq!(page(id)["state"], "unsorted");
    assert_eq!(found(&vault, "lamp").len(), 1);

    // Then without a trace: the page, its text and every file.
    vault.trash_page(id).unwrap();
    assert_eq!(vault.clean_trash().unwrap(), 0, "its time is not over");
    assert_eq!(vault.empty_trash(60).unwrap(), 0);
    assert_eq!(vault.empty_trash(0).unwrap(), 1);
    assert_eq!(on_disk(), 0);
    assert!(matches!(vault.trash_page(id), Err(Error::NotFound)));
    assert!(matches!(vault.restore_page(id), Err(Error::NotFound)));

    // Two pages in one photo: it stays for the page that is left.
    let both = snap(&vault, "both", &open_book(3), None, &[read(&["A01-4"]), read(&["A01-5"])]);
    let [left, right] = [0, 1].map(|n| vault.versions(both).unwrap()[n].id);
    vault.trash_page(left).unwrap();
    vault.empty_trash(0).unwrap();
    assert!(vault.read_file(&vault.version_file(right, "original").unwrap()).is_ok());
    assert_eq!(vault.versions(both).unwrap().len(), 1);

    // The pages of a PDF share a file. Its first page may be gone when it is sent again.
    let before = on_disk();
    let send = || vault.add_captures("pdf", false, None, "application/pdf", b"%PDF", Some(2), None).unwrap();
    let first = send();
    vault.trash_photo(first).unwrap();
    vault.retry_jobs().unwrap();
    assert_eq!(vault.take_job(Stage::Clean).unwrap().unwrap().id, first + 1, "a photo in the trash is not read");
    vault.empty_trash(0).unwrap();
    assert_eq!(on_disk(), before + 1);
    assert_eq!(send(), first + 1);
    vault.trash_photo(first + 1).unwrap();
    vault.restore_photo(first + 1).unwrap();
    assert_eq!(vault.empty_trash(0).unwrap(), 0);
    vault.trash_photo(first + 1).unwrap();
    vault.empty_trash(0).unwrap();
    assert_eq!(on_disk(), before);
}

#[test]
fn a_page_goes_back_to_its_place_from_the_trash() {
    let folder = Folder::new();
    let vault = folder.vault();
    let book = vault.add_notebook("", None).unwrap();
    let page = |id: i64| {
        let v = vault.version_json(id).unwrap();
        (v["state"].as_str().unwrap().to_owned(), v["number"].as_i64(), v["suffix"].as_str().unwrap_or("-").to_owned())
    };
    let at = |n, s: &str| ("filed".to_owned(), Some(n), s.to_owned());
    let one = |name: &str, seed| {
        let capture = snap(&vault, name, &photo(seed), None, &[read(&[])]);
        vault.versions(capture).unwrap()[0].id
    };
    let file = |id, taken| vault.file(id, book, Some(7), taken, true, false, &[reason("you")]).unwrap();

    let first = one("a", 1);
    file(first, Taken::Ask);
    vault.trash_page(first).unwrap();
    assert_eq!(vault.version_json(first).unwrap()["was"]["number"], 7);
    vault.restore_page(first).unwrap();
    assert_eq!(page(first), at(7, ""));

    // Another page has the number meanwhile: neither replaces the other.
    vault.trash_page(first).unwrap();
    let second = one("b", 2);
    file(second, Taken::Ask);
    vault.restore_page(first).unwrap();
    assert_eq!([page(first), page(second)], [at(7, "a"), at(7, "")]);

    // A newer photo of the same page: the older one shows until it is back.
    let third = one("c", 3);
    file(third, Taken::NewVersion);
    let current = || vault.version_json(second).unwrap()["current"].as_bool().unwrap();
    assert!(!current());
    vault.trash_page(third).unwrap();
    assert!(current());
    vault.restore_page(third).unwrap();
    assert!(!current());
    assert_eq!(page(third), at(7, ""));

    // Filed from another device while it was in the trash.
    vault.trash_page(third).unwrap();
    file(third, Taken::NewVersion);
    assert_eq!(vault.empty_trash(0).unwrap(), 0);
}

#[test]
fn deleting_during_work_does_not_stop_the_other_page() {
    let folder = Folder::new();
    let vault = folder.vault();
    vault.add_notebook("", None).unwrap();
    let id = vault.add_capture("x", true, None, "image/jpeg", &open_book(1)).unwrap();
    let job = clean_next(&vault);
    let [left, right] = [0, 1].map(|n| vault.versions(id).unwrap()[n].id);
    let outcome = read_and_file(&vault, &job, &|_, _| {
        let _ = vault.trash_page(left);
        vault.empty_trash(0).unwrap();
        Ok(read(&["A01-5"]))
    });
    assert_eq!(outcome, Err(JobError::Later("page_deleted")));
    vault.finish_job(&job, outcome).unwrap();
    vault.retry_jobs().unwrap();
    let job = vault.take_job(Stage::Read).unwrap().unwrap();
    read_and_file(&vault, &job, &|_, _| Ok(read(&["A01-5"]))).unwrap();
    assert_eq!(vault.version_json(right).unwrap()["state"], "filed");
}

#[test]
fn a_photo_can_be_one_page_or_an_open_book() {
    let folder = Folder::new();
    let vault = folder.vault();
    vault.add_notebook("", None).unwrap();
    // A single sheet, taken as an open book.
    let sheet = snap(&vault, "1", &photo(1), None, &[read(&[]), read(&[])]);
    assert_eq!(vault.versions(sheet).unwrap().len(), 1, "one page");

    // An open book, by mistake called a page and back.
    let id = snap(&vault, "2", &paper(2, 1100), None, &[read(&["A01-7"])]);
    let sides = || vault.versions(id).unwrap().into_iter().map(|v| (v.id, v.side, v.state)).collect::<Vec<_>>();
    let page = sides()[0].0;
    set_book(&vault, page, true).unwrap();
    assert_eq!(sides()[0], (page, "left".into(), "filed".into()), "it stays in its notebook");
    let job = clean_next(&vault);
    read_and_file(&vault, &job, &|_, _| Ok(read(&["A01-8"]))).unwrap();
    vault.finish_job(&job, Ok(())).unwrap();
    // Half as wide as the page before, so the app asks.
    let garden = vault.versions(id).unwrap()[0].notebook.unwrap();
    vault.file(sides()[1].0, garden, Some(8), Taken::Ask, true, false, &[reason("you")]).unwrap();
    let other = sides()[1].clone();
    assert_eq!((&*other.1, &*other.2), ("right", "filed"));
    assert!(vault.versions(id).unwrap().iter().all(|v| v.cleaned));

    set_book(&vault, other.0, false).unwrap();
    assert_eq!(sides(), [(page, "left".into(), "discarded".into()), (other.0, "single".into(), "filed".into())]);
    set_book(&vault, other.0, true).unwrap();
    let again = sides();
    assert_eq!(again.len(), 2, "the hidden page is used again");
    assert!(again.contains(&(page, "left".into(), "pending".into())) && again.contains(&(other.0, "right".into(), "filed".into())));

    // Both pages share the fold, until the user moves one.
    assert!(find_edges(&vault, page).unwrap());
    let mut quad = vault.versions(id).unwrap()[0].quad;
    quad.0[1][0] -= 0.1;
    vault.set_corners(page, &quad, Whole::Yes).unwrap();
    assert!(find_edges(&vault, other.0).unwrap());
    assert_eq!(vault.versions(id).unwrap()[0].quad, quad, "corners set by hand stay");
}

#[test]
fn pages_are_listed_by_the_day_they_were_photographed() {
    let folder = Folder::new();
    let vault = folder.vault();
    let garden = vault.add_notebook("Garden", None).unwrap();
    let day = 1_790_000_000;
    // Sent in another order than they were taken. The last one claims to be from the future.
    let taken = [day + 86_400, day, day + 20 * 86_400, i64::MAX];
    let pages: Vec<i64> = (0..4)
        .map(|n| {
            vault.add_captures(&format!("p{n}"), false, None, "image/jpeg", &photo(n), None, Some(taken[n as usize])).unwrap();
            let job = clean_next(&vault);
            vault.versions(job.id).unwrap()[0].id
        })
        .collect();
    vault.file(pages[0], garden, Some(1), Taken::Ask, true, false, &[reason("you")]).unwrap();

    let ids = |answer: serde_json::Value| -> Vec<i64> { answer["pages"].as_array().unwrap().iter().map(|p| p["id"].as_i64().unwrap()).collect() };
    let list = |filter| ids(vault.search_json(&Query::new(""), &filter).unwrap());
    assert_eq!(list(Filter::default()), [pages[3], pages[2], pages[0], pages[1]]);
    assert_eq!(list(Filter { from: Some(day), to: Some(day + 86_400), ..Filter::default() }), [pages[1]]);
    assert_eq!(vault.times(None, day, day + 86_401).unwrap(), [day, day + 86_400]);
    assert_eq!(vault.times(Some(garden), day, day + 30 * 86_400).unwrap(), [day + 86_400]);
}

#[test]
fn a_chosen_cover_is_kept() {
    use inkognize::store::Style;
    let folder = Folder::new();
    let vault = folder.vault();
    let a = vault.add_notebook("one", None).unwrap();
    let look = |vault: &Vault| vault.notebooks_json().unwrap()[0].clone();
    assert!(look(&vault)["style"]["art"].is_null() && look(&vault)["cover"].is_null());

    let style = |art: &str, title: &str| Style { art: Some(art.into()), title: Some(title.into()), banner: None };
    vault.set_style(a, &style("night", "#8c2f1d")).unwrap();
    for (art, title) in [("nothing", "#8c2f1d"), ("night", "red"), ("night", "#8c2f1"), ("night", "#8c2f1g")] {
        assert!(vault.set_style(a, &style(art, title)).is_err(), "{art} {title}");
    }
    assert!(vault.set_style(a + 1, &style("night", "#8c2f1d")).is_err());
    vault.set_cover(a, &photo(1)).unwrap();
    let first = look(&vault)["cover"].clone();
    vault.set_cover(a, &photo(2)).unwrap();
    assert_ne!(look(&vault)["cover"], first, "a new picture has a new address");
    drop(vault);

    let keys = VaultFile::load(&folder.0.join("vault.json")).unwrap().unlock("correct horse").unwrap();
    let vault = Vault::open(&folder.0, keys).unwrap();
    assert_eq!((look(&vault)["style"]["art"].as_str(), look(&vault)["style"]["title"].as_str()), (Some("night"), Some("#8c2f1d")));
}

#[test]
fn a_new_cover_replaces_the_banner_of_the_one_before() {
    let folder = Folder::new();
    let vault = folder.vault();
    let a = vault.add_notebook("one", None).unwrap();
    let banner = || vault.notebooks_json().unwrap()[0]["banner"].clone();
    vault.set_cover(a, &photo(1)).unwrap();
    vault.set_banner(a, &photo(2)).unwrap();
    let file = banner().as_str().unwrap().to_owned();
    assert_eq!(vault.notebook_photo(a, "banner").unwrap(), file);
    vault.set_cover(a, &photo(3)).unwrap();
    assert!(banner().is_null() && vault.read_file(&file).is_err());
}

#[test]
fn notes_in_a_vault_follow_the_pages_but_never_replace_what_the_user_wrote() {
    let (folder, place) = (Folder::new(), Folder::new());
    let vault = folder.vault();
    let book = vault.add_notebook("Garden", None).unwrap();
    let target = place.0.to_str().unwrap().to_owned();
    let dir = place.0.join("Inkognize").join("A01 Garden");
    let list = |sub: &str| {
        let mut names: Vec<String> = fs::read_dir(dir.join(sub)).unwrap().map(|e| e.unwrap()).filter(|e| e.path().is_file())
            .map(|e| e.file_name().into_string().unwrap()).collect();
        names.sort();
        names
    };
    let write = |again| {
        let r = notes::write(&vault, &target, &vault.export_pages(Some(book), &[]).unwrap(), again).unwrap();
        ([r.written, r.updated, r.same, r.waiting, r.gone, r.failed], r.left)
    };
    let about = |id, title: &str| vault.set_digest(id, &Digest { title: title.into(), ..Digest::default() }).unwrap();

    let first = snap(&vault, "a", &photo(1), None, &[read(&["A01-1"])]);
    let id = vault.versions(first).unwrap()[0].id;
    assert_eq!(write(false).0, [0, 0, 0, 1, 0, 0], "not read yet");
    assert!(work_text(&vault, "m", &|_| Ok("lamp".into())).unwrap());
    about(id, "Light: one");
    assert_eq!(write(false).0, [1, 0, 0, 0, 0, 0]);
    assert_eq!(write(false).0, [0, 0, 1, 0, 0, 0]);
    let file = dir.join("A01-1 Light one.md");
    let text = fs::read_to_string(&file).unwrap();
    assert!(text.contains("\nlamp\n") && text.contains(&format!("(pictures/{})", list("pictures")[0])));

    // A new title changes the note, not its name.
    about(id, "Light: two");
    assert_eq!(write(false).0, [0, 1, 0, 0, 0, 0]);
    assert!(fs::read_to_string(&file).unwrap().contains("Light: two"));

    // Changed by the user: left alone, or a second file when asked.
    fs::write(&file, "mine").unwrap();
    about(id, "Light: three");
    let (counts, left) = write(false);
    assert_eq!(counts, [0; 6]);
    assert_eq!(left, [notes::Left { id, label: "A01-1".into(), changed: true }]);
    assert_eq!(write(true).0, [1, 0, 0, 0, 0, 0]);
    assert_eq!(fs::read_to_string(&file).unwrap(), "mine");
    let second = dir.join("A01-1 Light three.md");
    assert!(second.is_file());

    // Deleted there: it does not come back by itself.
    fs::remove_file(&second).unwrap();
    assert!(!write(false).1[0].changed);
    assert!(!second.exists());
    write(true);
    assert!(second.exists());

    // Moved to another page: the note moves, and the old name goes.
    vault.file(id, book, Some(5), Taken::Ask, true, false, &[reason("you")]).unwrap();
    assert_eq!(write(false).0, [0, 1, 0, 0, 0, 0]);
    assert_eq!(list(""), ["A01-1 Light one.md", "A01-5 Light three.md"]);

    // A better photo of the page takes over its note, and the old picture goes.
    let better = snap(&vault, "b", &photo(2), None, &[read(&[])]);
    let new = vault.versions(better).unwrap()[0].id;
    assert!(work_text(&vault, "m", &|_| Ok("bright lamp".into())).unwrap());
    about(new, "Better");
    vault.file(new, book, Some(5), Taken::NewVersion, true, false, &[reason("you")]).unwrap();
    let pictures = list("pictures").len();
    assert_eq!(write(false).0, [0, 1, 0, 0, 0, 0]);
    assert!(fs::read_to_string(dir.join("A01-5 Light three.md")).unwrap().contains("bright lamp"));
    assert_eq!(list("pictures").len(), pictures);

    // A deleted page is only reported.
    vault.trash_page(new).unwrap();
    vault.trash_page(id).unwrap();
    assert_eq!(write(false).0, [0, 0, 0, 0, 1, 0]);
    assert_eq!(list("").len(), 2);

    // Never makes the vault itself: the drive may just not be there.
    let gone = place.0.join("gone");
    assert!(matches!(notes::write(&vault, gone.to_str().unwrap(), &[], false), Err(Error::Bad("notes_folder_gone"))));
    assert!(matches!(notes::write(&vault, "", &[], false), Err(Error::Bad("no_notes_folder"))));
    assert!(!gone.exists());
}

#[test]
fn notes_are_imported_once_with_their_pictures_and_follow_changes() {
    let (folder, place) = (Folder::new(), Folder::new());
    let vault = folder.vault();
    let book = vault.add_notebook("Old notes", None).unwrap();
    let put = |name: &str, bytes: &[u8]| {
        let path = place.0.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    };
    put("Lamp.md", b"---\ncreated: 2024-03-05T10:00:00Z\ntags: [light]\n---\n# Lamp\nA **bright** one #desk\n\n![[lamp (1).jpg|200]] ![](gone.png)\n- [ ] buy a bulb\n");
    put("days/2024-03-04.md", "\u{feff}花園\r\nsecond line".as_bytes());
    put("files/lamp (1).jpg", &photo(1));
    put("files/plan.pdf", b"%PDF");
    put("Empty.md", b"---\na: b\n---\n");
    put("broken.md", &[0xc3, 0x28]);
    put(".obsidian/x.md", b"no");
    put("Inkognize/A09 X/A09-1.md", b"---\nnotebook: \"A09 X\"\npage: \"A09-1\"\n---\n\nours");
    let run = |notebook, update| import::run(&vault, Source::folder(place.0.to_str().unwrap()).unwrap(), import::Choice { notebook, update, archived: true }).unwrap();
    let pages = || vault.export_pages(Some(book), &[]).unwrap();

    // Only a look: nothing is stored.
    let look = run(None, false);
    assert_eq!([look.new, look.changed, look.same, look.empty, look.ours, look.others, look.pictures], [2, 0, 0, 1, 1, 1, 1]);
    assert_eq!((look.failed, look.without, look.titles), (vec!["broken.md".to_owned()], vec!["Lamp.md".to_owned()], vec!["Lamp".to_owned(), "2024-03-04".into()]));
    assert!(pages().is_empty());

    run(Some(book), false);
    let [day, lamp] = &pages()[..] else { panic!("two notes, the older first") };
    assert_eq!((&*day.label, &*day.text), ("A01-1", "花園\nsecond line"));
    assert!(day.created.starts_with("2024-03-04T00:00"));
    assert_eq!((&*lamp.label, &*lamp.text), ("A01-2", "A **bright** one #desk\n\n![](lamp--1-.jpg) ![](gone.png)\n- [ ] buy a bulb"));
    assert_eq!((&*lamp.digest.title, &lamp.digest.keywords, &lamp.digest.todos), ("Lamp", &vec!["light".to_owned(), "desk".into()], &vec!["buy a bulb".to_owned()]));
    assert_eq!(vault.read_file(&lamp.files[0].1).unwrap().1[..], photo(1));
    assert!(vault.read_file(&vault.version_file(lamp.version, "original").unwrap()).unwrap().1.starts_with(b"---\ncreated"));
    assert_eq!(found(&vault, "bright").len(), 1);
    assert_eq!(vault.recent_json().unwrap(), serde_json::json!([]));
    assert!(!vault.busy().unwrap());

    // Again: nothing twice, also from a ZIP of the same files.
    let again = run(Some(book), true);
    assert_eq!([again.new, again.changed, again.same], [0, 0, 2]);
    let zip = |text: &[u8]| {
        use std::io::Write;
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        zip.start_file("Export 1/Lamp.md", zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(text).unwrap();
        Source::zip(zip.finish().unwrap().into_inner()).unwrap()
    };
    assert_eq!(import::run(&vault, zip(&fs::read(place.0.join("Lamp.md")).unwrap()), LOOK).unwrap().same, 1);
    assert_eq!(import::run(&vault, zip(b"another"), LOOK).unwrap().new, 1);
    assert!(matches!(Source::zip(b"PK no".to_vec()), Err(Error::Bad("bad_zip"))));

    // Changed there: a newer version of the same page, if wanted.
    let (day, lamp) = (day.version, lamp.version);
    put("Lamp.md", b"A new lamp");
    assert_eq!([run(Some(book), false).changed, pages().len()], [1, 2]);
    assert_eq!(pages()[1].version, lamp);
    assert_eq!(run(Some(book), true).updated, 1);
    assert_eq!((&*pages()[1].text, pages().len()), ("A new lamp", 2));
    assert_eq!(vault.version_json(lamp).unwrap()["versions"].as_array().unwrap().len(), 2);

    // Changed here too: the user wins.
    vault.change_note(day, "mine", &Digest::default(), &[], None).unwrap();
    put("days/2024-03-04.md", b"theirs");
    assert_eq!(run(Some(book), true).kept, ["days/2024-03-04.md"]);
    assert_eq!(pages()[0].text, "mine");

    // Deleted here: it stays away until the trash is emptied.
    vault.trash_page(day).unwrap();
    assert_eq!(run(None, true).kept.len(), 1);
    vault.restore_page(day).unwrap();
    assert_eq!(vault.version_json(day).unwrap()["state"], "filed");
    for id in [day, lamp, pages()[1].version] {
        vault.trash_page(id).unwrap();
    }
    vault.empty_trash(0).unwrap();
    assert_eq!(fs::read_dir(folder.0.join("files")).unwrap().count(), 0, "with their pictures");
    assert_eq!(run(None, false).new, 2);
}

#[test]
fn typed_notes_live_between_photographed_pages() {
    let (folder, place) = (Folder::new(), Folder::new());
    let vault = folder.vault();
    let book = vault.add_notebook("Garden", None).unwrap();
    let add = |text: &str| {
        let digest = markdown::digest("Plan", vec!["x".into()], text);
        vault.add_note(&NewNote { notebook: book, replaces: None, created: None, original: text.as_bytes(), text, digest: &digest, pictures: &[], ink: None, origin: None }).unwrap()
    };
    snap(&vault, "a", &photo(1), None, &[read(&["A01-7"])]);
    assert!(work_text(&vault, "m", &|_| Ok("lamp".into())).unwrap());
    let long = format!("# Beds\n- [ ] sow 番茄\n{}", "many words to fill a page and more 很多字 ".repeat(200));
    let [first, second] = [add(&long), add("b")];
    let labels = || vault.export_pages(Some(book), &[]).unwrap().into_iter().map(|p| p.label).collect::<Vec<_>>();
    assert_eq!(labels(), ["A01-7", "A01-7a", "A01-7b"]);

    // Every kind of file has them, except the one that needs ink.
    let pages = vault.export_pages(Some(book), &[]).unwrap();
    for format in [Format::Scan, Format::Vector, Format::Text, Format::Svg, Format::Notes, Format::Markdown, Format::Docx] {
        let bytes = export::export(&vault, &pages, format).unwrap().bytes;
        if format == Format::Scan {
            assert!(pdf::count(bytes.clone()).unwrap() > 3, "a long note needs several pages");
        }
        if format == Format::Markdown {
            assert!(String::from_utf8(bytes).unwrap().contains("## A01-7a · Plan\n\n# Beds\n- [ ] sow 番茄\n"));
        }
    }
    assert!(matches!(export::export(&vault, &pages[1..], Format::Svg), Err(Error::Bad("no_ink"))));
    notes::write(&vault, place.0.to_str().unwrap(), &pages[2..], false).unwrap();
    let note = fs::read_to_string(place.0.join("Inkognize/A01 Garden/A01-7b Plan.md")).unwrap();
    assert!(note.ends_with("---\n\nb\n"), "{note}");

    let nowhere = NewNote { notebook: 99, replaces: None, created: None, original: b"x", text: "x", digest: &Digest::default(), pictures: &[], ink: None, origin: None };
    assert!(matches!(vault.add_note(&nowhere), Err(Error::NotFound)));

    // Nothing here is for a photo or a model.
    assert!(vault.set_corners(first, &Quad([[0.1, 0.1], [0.9, 0.1], [0.9, 0.9], [0.1, 0.9]]), Whole::Yes).is_err());
    assert_eq!(vault.read_again(&Again::Pages(vec![first, second]), true).unwrap()["pages"], 0);
    vault.change_note(first, "- [ ] water", &markdown::digest("New", vec![], "- [ ] water"), &[], None).unwrap();
    assert_eq!(vault.version_json(first).unwrap()["text"]["digest"]["todos"], serde_json::json!(["water"]));
    vault.unsort(first, true, &[]).unwrap();
    assert_eq!(vault.review_json().unwrap()[0]["typed"], true);
}

const LOOK: import::Choice = import::Choice { notebook: None, update: false, archived: true };

#[test]
fn google_keep_notes_come_from_takeout() {
    use std::io::Write;
    let folder = Folder::new();
    let vault = folder.vault();
    let book = vault.add_notebook("Keep", None).unwrap();
    let note = |fields: &str, created: u64, edited: u64| {
        format!(r#"{{"color":"DEFAULT","isTrashed":false,"isPinned":false,"isArchived":false,{fields},"userEditedTimestampUsec":{edited},"createdTimestampUsec":{created}}}"#)
    };
    let list = |checked: bool| note(&format!(r#""title":"Shop 買","listContent":[{{"textHtml":"<p>x</p>","text":"milk","isChecked":{checked}}},{{"text":"茶","isChecked":true}}],"labels":[{{"name":"Home stuff"}}]"#), 1_700_000_000_000_000, 1);
    let zip = |shop: String, name: &str| {
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let mut put = |name: &str, bytes: &[u8]| {
            zip.start_file(format!("Takeout/{name}"), zip::write::SimpleFileOptions::default()).unwrap();
            zip.write_all(bytes).unwrap();
        };
        put("archive_browser.html", b"x");
        put(&format!("Keep/{name}.json"), shop.as_bytes());
        put(&format!("Keep/{name}.html"), b"x");
        put("Keep/2023.json", note(r#""title":"","textContent":"A lamp\r\nfor * me","textContentHtml":null,"attachments":[{"filePath":"18a.b.jpeg","mimetype":"image/jpeg"},{"filePath":"r.3gp","mimetype":"audio/3gpp"}],"annotations":[{"description":"","source":"WEBLINK","title":"A [site]","url":"https://a.b/c_(d)"}]"#, 1_600_000_000_000_000, 5).as_bytes());
        put("Keep/2023.html", b"x");
        put("Keep/18a.b.jpg", &photo(1));
        put("Keep/r.3gp", b"sound");
        put("Keep/Labels.txt", b"Home stuff");
        put("Keep/gone.json", note(r#""title":"gone","textContent":"x""#, 3, 3).replace("isTrashed\":false", "isTrashed\":true").as_bytes());
        put("Keep/old.json", note(r#""title":"Old","textContent":"kept""#, 1_500_000_000_000_000, 3).replace("isArchived\":false", "isArchived\":true").as_bytes());
        put("Keep/nothing.json", note(r#""title":"","textContent":"""#, 9, 3).as_bytes());
        put("Keep/bad.json", note(r#""title":7"#, 9, 3).as_bytes());
        put("Photos/a.json", br#"{"title":"a.jpg"}"#);
        Source::zip(zip.finish().unwrap().into_inner()).unwrap()
    };
    let run = |source, notebook, archived| import::run(&vault, source, import::Choice { notebook, update: true, archived }).unwrap();

    let look = run(zip(list(false), "Shop"), None, true);
    assert_eq!([look.new, look.archived, look.trashed, look.empty, look.pictures], [3, 1, 1, 1, 1]);
    assert_eq!(look.others, 2, "the recording and what isn't from Keep");
    assert_eq!((look.failed, look.without.len()), (vec!["Keep/bad.json".to_owned()], 0));

    assert_eq!(run(zip(list(false), "Shop"), Some(book), false).stored, 2);
    let pages = vault.export_pages(Some(book), &[]).unwrap();
    assert_eq!(pages[0].text, "![](18a-b.jpg)\n\nA lamp\nfor * me\n\n[A  site ](<https://a.b/c_(d)>)".replace("site ]", "site]"));
    assert_eq!((&*pages[0].digest.title, pages[0].files.len()), ("", 1));
    assert_eq!((&*pages[1].digest.title, &*pages[1].text), ("Shop 買", "- [ ] milk\n- [x] 茶"));
    assert_eq!((&pages[1].digest.todos, &pages[1].digest.keywords), (&vec!["milk".to_owned()], &vec!["Home stuff".to_owned()]));
    assert!(pages[1].created.starts_with("2023-11-1"));

    // A newer Takeout: the same note, also when its file has another name.
    let again = run(zip(list(true), "Shopping"), Some(book), false);
    assert_eq!([again.new, again.updated, again.same], [0, 1, 1]);
    assert_eq!(vault.export_pages(Some(book), &[]).unwrap()[1].text, "- [x] milk\n- [x] 茶");
    let last = run(zip(list(true), "Shopping"), Some(book), true);
    assert_eq!([last.stored, last.updated, last.same], [1, 0, 2]);
}

fn ink(points: Vec<[f32; 3]>) -> Ink {
    let strokes = if points.is_empty() { Vec::new() } else { vec![Stroke { tool: Tool::Pen, color: "#202020".into(), at: None, points }] };
    Ink { width: 1000.0, height: 1414.0, paper: Paper::Ruled, strokes, tops: Vec::new(), items: Vec::new() }
}

#[test]
fn a_drawn_sheet_is_a_page_that_can_be_read_and_changed() {
    let folder = Folder::new();
    let vault = folder.vault();
    let book = vault.add_notebook("", None).unwrap();
    assert!(vault.add_drawing(book, &ink(vec![])).is_err());
    assert!(vault.add_drawing(99, &ink(vec![[1.0, 1.0, 3.0]])).is_err());
    let id = vault.add_drawing(book, &ink(vec![[100.0, 500.0, 6.0], [800.0, 900.0, 6.0]])).unwrap();
    let page = vault.version_json(id).unwrap();
    assert_eq!((page["ink"].as_bool(), page["typed"].as_bool(), page["ready"].as_bool()), (Some(true), Some(false), Some(true)));
    assert_eq!(page["text"]["state"], "queued");
    let first = vault.version_file(id, "color").unwrap();
    assert_eq!(vault.take_text_job().unwrap().unwrap().color, first);

    // The next one gets the next number, and photos leave both alone.
    let next = vault.add_drawing(book, &ink(vec![[1.0, 1.0, 3.0]])).unwrap();
    assert_eq!(vault.version_json(next).unwrap()["number"], 2);
    assert!(vault.set_corners(id, &Quad([[0.0, 0.0], [0.9, 0.0], [0.9, 1.0], [0.0, 1.0]]), Whole::Yes).is_err());

    let changed = ink(vec![[100.0, 100.0, 6.0], [800.0, 100.0, 6.0]]);
    vault.change_drawing(id, &changed).unwrap();
    assert_eq!(vault.ink(id).unwrap(), Some(changed));
    assert_ne!(vault.version_file(id, "color").unwrap(), first);
    assert!(vault.read_file(&first).is_err());
    assert_eq!(vault.version_json(id).unwrap()["text"]["state"], "queued");

    let pages = vault.export_pages(Some(book), &[]).unwrap();
    let svg = export::export(&vault, &pages[..1], Format::Svg).unwrap();
    assert!(String::from_utf8(svg.bytes).unwrap().contains("M100.0 100.0L800.0 100.0"));
    for format in [Format::Scan, Format::Vector, Format::Text, Format::Notes, Format::Docx] {
        assert!(!export::export(&vault, &pages, format).unwrap().bytes.is_empty());
    }

    vault.trash_page(id).unwrap();
    vault.restore_page(id).unwrap();
    assert_eq!(vault.version_json(id).unwrap()["number"], 1);
    vault.trash_page(id).unwrap();
    vault.empty_trash(0).unwrap();
    assert!(vault.ink(id).unwrap().is_none());
}

#[test]
fn drawings_on_a_typed_note_stay_with_it() {
    let folder = Folder::new();
    let vault = folder.vault();
    let book = vault.add_notebook("", None).unwrap();
    let picture = |name: &str| (name.to_owned(), "image/jpeg", photo(1));
    let mut drawn = ink(vec![[100.0, 50.0, 6.0], [800.0, 50.0, 6.0]]);
    drawn.tops = vec![0.0, 40.0];
    drawn.strokes[0].at = Some(1);
    drawn.items = vec![
        Item { text: "買紙 now".into(), picture: String::new(), area: [40.0, 40.0, 200.0, 70.0], size: 17.0 },
        Item { text: String::new(), picture: "a.jpg".into(), area: [40.0, 80.0, 400.0, 500.0], size: 0.0 },
    ];
    let sheet = |n: &str| (format!("~drawing-{n}.jpg"), "image/jpeg", photo(2));
    let digest = Digest::default();
    let text = "買紙 now\n\n![](a.jpg)\n\n![](b.jpg)";
    let note = NewNote { notebook: book, replaces: None, created: None, original: text.as_bytes(), text, digest: &digest, pictures: &[picture("a.jpg"), picture("b.jpg"), sheet("001"), sheet("002")], ink: Some(&drawn), origin: None };
    let id = vault.add_note(&note).unwrap();
    let names = || vault.note_files(id).unwrap().into_iter().map(|f| f.0).collect::<Vec<_>>();
    assert_eq!(vault.ink(id).unwrap().as_ref(), Some(&drawn));

    // Other programs get the sheets as pictures.
    let pages = vault.export_pages(Some(book), &[]).unwrap();
    let files = export::export(&vault, &pages, Format::Notes).unwrap().bytes;
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(files)).unwrap();
    assert_eq!(zip.len(), 5);
    let mut written = String::new();
    std::io::Read::read_to_string(&mut zip.by_index(0).unwrap(), &mut written).unwrap();
    assert_eq!(written.matches("![✎](pictures/").count(), 2);
    let pdf = export::export(&vault, &pages, Format::Scan).unwrap().bytes;
    assert_eq!(pdf::count(pdf).unwrap(), 1);
    assert!(export::export(&vault, &pages, Format::Svg).is_ok());

    // New words alone leave the drawing. A picture that the text no longer has is deleted.
    vault.change_note(id, "買紙\n\n![](a.jpg)", &digest, &[], None).unwrap();
    assert_eq!(names(), ["a.jpg", "~drawing-001.jpg", "~drawing-002.jpg"]);
    // An empty drawing removes it.
    vault.change_note(id, "買紙\n\n![](a.jpg)", &digest, &[], Some(&ink(vec![]))).unwrap();
    assert_eq!((names(), vault.ink(id).unwrap()), (vec!["a.jpg".to_owned()], None));
}
