//! From photo to filed page on a real encrypted vault. The code reader is
//! replaced, so no Ollama is needed.

use std::{fs, path::PathBuf};

use image::{DynamicImage, Rgb, RgbImage};
use inkognize::{
    backup,
    code::NotebookCode,
    digest::Digest,
    export::{self, Format},
    crypto::{VaultFile, hex, random},
    decide::{CodeRead, reason},
    imaging::{self, Quad, Whole},
    pdf,
    reader::ReadError,
    store::{Again, Capture, Filter, Filed, JobError, Stage, Taken, Vault},
    search::Query,
    worker::{clean, read_and_file, recheck, work_digest, work_text},
};

struct Folder(PathBuf);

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
    let image = RgbImage::from_fn(600, 800, |x, y| {
        let page = (60..540).contains(&x) && (60..740).contains(&y);
        let mut mix = (x / 9).wrapping_mul(0x9e37_79b1) ^ (y / 12).wrapping_mul(0x85eb_ca77) ^ seed.wrapping_mul(0xc2b2_ae3d);
        mix = (mix ^ (mix >> 15)).wrapping_mul(0x2c1b_3c6d);
        let ink = (y / 12).is_multiple_of(3) && (mix >> 16) % 5 < 2;
        match (page, ink && (100..500).contains(&x) && (120..700).contains(&y)) {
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

    let question = |id| vault.version_json(id).unwrap()["question"].clone();
    assert_eq!(question(same)["kind"], "taken");
    assert_eq!(question(same)["existing"], first);
    assert_eq!(question(same)["alike"], true);
    assert_eq!(question(different)["alike"], false);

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
    let capture = snap(&vault, "1", &photo(1), None, &[read(&[]), read(&["A01-9"])]);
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
    assert!(work_text(&vault, "m", &|_| Err(ReadError::Busy)).unwrap(), "the text is still to be read");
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
    let capture = snap(&vault, "s", &photo(1), None, &[read(&[]), read(&["A01-13"])]);
    let pages: Vec<_> = vault.versions(capture).unwrap().iter().map(|v| (v.notebook, v.number)).collect();
    assert_eq!(pages, [(Some(a), Some(12)), (Some(a), Some(13))]);
    // Page 12 is there already: keep the page, without a number.
    let capture = snap(&vault, "t", &photo(2), None, &[read(&["A01-11"]), read(&[])]);
    let pages: Vec<_> = vault.versions(capture).unwrap().iter().map(|v| (v.notebook, v.number)).collect();
    assert_eq!(pages, [(Some(a), Some(11)), (Some(a), None)]);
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
        (Format::Svg, b"PK"), (Format::Docx, b"PK"), (Format::Markdown, b"# A01 Garden"),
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
    let first = vault.add_captures("pdf", false, None, "application/pdf", &bytes, Some(sheets)).unwrap();
    // Sent again after a lost answer.
    assert_eq!(vault.add_captures("pdf", false, None, "application/pdf", &bytes, Some(sheets)).unwrap(), first);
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
