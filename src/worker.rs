//! Turns captured photos into filed pages, one photo at a time.
//!
//! Each stage saves its result, so a retry continues where it stopped.

use std::collections::{HashMap, HashSet};

use image::RgbImage;
use serde_json::json;

use crate::{
    book::Cut,
    decide::{self, Action, CodeRead, Evidence, NotebookId, reason, reason_with},
    digest::Digest,
    error::{Error, Result},
    imaging::{self, Corner, Quad, Whole},
    pdf,
    reader::{Ollama, ReadError},
    search::words,
    store::{Capture, JobError, Known, Rendered, Stage, Taken, Vault, Version, by_id},
};

pub const DEFAULT_URL: &str = "http://127.0.0.1:11434";
pub const DEFAULT_MODEL: &str = "qwen2.5vl:7b";

pub fn ollama(vault: &Vault) -> Result<Ollama> {
    Ok(Ollama::new(&vault.setting("ollama_url", DEFAULT_URL)?, &vault.setting("code_model", DEFAULT_MODEL)?))
}

pub fn text_ollama(vault: &Vault) -> Result<Ollama> {
    Ok(Ollama::new(&vault.setting("ollama_url", DEFAULT_URL)?, &vault.setting("text_model", DEFAULT_MODEL)?))
}

/// Read the writing on one page. Returns false when none is waiting.
pub fn work_text(vault: &Vault, model: &str, read: &dyn Fn(&[u8]) -> std::result::Result<String, ReadError>) -> Result<bool> {
    let Some(job) = vault.take_text_job()? else { return Ok(false) };
    let start = std::time::Instant::now();
    let outcome = match vault.read_file(&job.color) {
        Ok((_, picture)) => read(&picture).map_err(later),
        // Being cleaned again: a new job follows.
        Err(Error::NotFound) => Err(JobError::Later("corners_changed")),
        Err(e) => Err(e.into()),
    };
    let answered = outcome.is_ok();
    vault.finish_text_job(&job, model, start.elapsed().as_secs_f64(), outcome)?;
    if answered {
        vault.ollama_answered()?;
    }
    Ok(true)
}

/// Sum up one page that was read. Returns false when none is waiting.
pub fn work_digest(vault: &Vault, sum_up: &dyn Fn(&str) -> std::result::Result<Digest, ReadError>) -> Result<bool> {
    let Some((version, text)) = vault.take_digest_job()? else { return Ok(false) };
    let start = std::time::Instant::now();
    let outcome = sum_up(&text).map_err(later);
    let answered = outcome.is_ok();
    vault.finish_digest_job(version, &text, start.elapsed().as_secs_f64(), outcome)?;
    if answered {
        vault.ollama_answered()?;
    }
    Ok(true)
}

/// Look again at pages without a place, now that more is known.
pub fn recheck(vault: &Vault) -> Result<()> {
    let captures = vault.unplaced()?;
    if captures.is_empty() {
        return Ok(());
    }
    let topics = Topics::new(vault.known()?);
    for capture in captures {
        let versions = vault.versions(capture.id)?;
        match file_all(vault, &capture, &versions, Some(&topics)) {
            // Deleted meanwhile.
            Err(Error::NotFound) => {}
            other => other?,
        }
    }
    Ok(())
}

/// Which notebooks write about the same things as a page.
struct Topics {
    pages: Vec<(i64, Option<NotebookId>, HashSet<String>)>,
    /// In how many notebooks a word is used.
    spread: HashMap<String, HashSet<NotebookId>>,
}

impl Topics {
    fn new(known: Vec<Known>) -> Self {
        let pages: Vec<_> = known.into_iter().map(|k| (k.version, k.notebook, words(&k.text))).collect();
        let mut spread: HashMap<String, HashSet<NotebookId>> = HashMap::new();
        for (_, notebook, words) in &pages {
            for word in notebook.iter().flat_map(|_| words) {
                spread.entry(word.clone()).or_default().insert(notebook.unwrap());
            }
        }
        Self { pages, spread }
    }

    /// Notebooks that share several words few other notebooks have, best first.
    fn like(&self, version: i64) -> Vec<NotebookId> {
        let Some((_, _, own)) = self.pages.iter().find(|p| p.0 == version) else { return Vec::new() };
        let mut scores: HashMap<NotebookId, f32> = HashMap::new();
        for notebooks in own.iter().filter_map(|w| self.spread.get(w)) {
            for id in notebooks {
                *scores.entry(*id).or_default() += 1.0 / notebooks.len() as f32;
            }
        }
        let mut best: Vec<_> = scores.into_iter().filter(|s| s.1 >= 3.0).collect();
        best.sort_by(|a, b| b.1.total_cmp(&a.1).then(b.0.cmp(&a.0)));
        best.into_iter().map(|s| s.0).take(2).collect()
    }
}

fn later(e: ReadError) -> JobError {
    match e {
        ReadError::Busy => JobError::Later("ollama_busy"),
        ReadError::Away(text) => {
            eprintln!("Ollama: {text}");
            JobError::Later("ollama")
        }
        ReadError::Failed(text) => {
            eprintln!("Ollama: {text}");
            JobError::Later("ollama_error")
        }
    }
}

/// Do one job of this kind. Returns false when none is waiting.
pub fn work(vault: &Vault, stage: Stage) -> Result<bool> {
    let Some(capture) = vault.take_job(stage)? else { return Ok(false) };
    // One strange photo must not stop the queue.
    let run = std::panic::AssertUnwindSafe(|| match stage {
        Stage::Clean => clean(vault, &capture),
        Stage::Read => read_and_file(vault, &capture, &|page, corners| {
            let reader = ollama(vault).map_err(|e| ReadError::Failed(e.to_string()))?;
            reader.read_code(page, corners)
        }),
    });
    let outcome = std::panic::catch_unwind(run).unwrap_or(Err(JobError::Never("crashed")));
    vault.finish_job(&capture, outcome)?;
    Ok(true)
}

type JobResult = std::result::Result<(), JobError>;
type ReadCode<'a> = &'a dyn Fn(&RgbImage, &[Corner]) -> std::result::Result<CodeRead, ReadError>;

impl From<Error> for JobError {
    fn from(e: Error) -> Self {
        match e {
            // Clean again with the new corners.
            Error::Bad("corners_changed") => Self::Later("corners_changed"),
            // The user deleted one page of the photo. Go on with the other.
            Error::NotFound => Self::Later("page_deleted"),
            e => {
                eprintln!("job failed: {e}");
                Self::Never("internal")
            }
        }
    }
}

fn load_photo(vault: &Vault, capture: &Capture) -> std::result::Result<RgbImage, JobError> {
    picture(vault, &capture.original, capture.sheet).map_err(|e| match e {
        Error::Bad(_) => JobError::Never("unreadable_photo"),
        e => e.into(),
    })
}

/// A photo, or a page of a PDF.
pub fn picture(vault: &Vault, file: &str, sheet: Option<u32>) -> Result<RgbImage> {
    let (_, bytes) = vault.read_file(file)?;
    match sheet {
        Some(sheet) => pdf::page(bytes.to_vec(), sheet),
        None => imaging::decode(&bytes).map_err(|_| Error::Bad("unreadable_photo")),
    }
}

/// The outline of the page, and whether all of it is there.
fn outline(photo: &RgbImage, sheet: Option<u32>) -> (Option<Quad>, Whole) {
    let found = imaging::find_page(photo);
    if sheet.is_some() && !found.is_some_and(|q| imaging::on_table(photo, &q)) {
        // Scanned: the picture is the page.
        return (None, Whole::Yes);
    }
    (found, Whole::of(found.as_ref()))
}

struct Pages {
    found: bool,
    whole: Whole,
    /// Each with its side.
    cuts: Vec<(&'static str, Cut)>,
}

/// What is in a photo.
enum Content {
    OnePage,
    Book,
    /// Taken as a book, but it may be a single sheet.
    MaybeBook,
}

fn find_pages(photo: &RgbImage, sheet: Option<u32>, content: Content) -> Pages {
    let (outline, whole) = outline(photo, sheet);
    let found = outline.is_some();
    let quad = outline.unwrap_or(Quad::FULL);
    let two = |[left, right]: [Cut; 2]| vec![("left", left), ("right", right)];
    if !matches!(content, Content::OnePage)
        && let Some((cuts, seen)) = imaging::find_spread(photo, outline.as_ref())
    {
        return Pages { found: found || seen.is_some(), whole: seen.unwrap_or(whole), cuts: two(cuts) };
    }
    let cuts = match content {
        Content::Book => two(imaging::split_spread(photo, &quad).map(Cut::from)),
        _ => vec![("single", quad.into())],
    };
    Pages { found, whole, cuts }
}

/// The app split this book itself: both pages still meet in the fold.
fn untouched(versions: &[Version]) -> bool {
    let quad = |side: &str| versions.iter().find(|v| v.side == side && v.state != "discarded").map(|v| v.quad.0);
    matches!((quad("left"), quad("right")), (Some(l), Some(r)) if l[1] == r[0] && l[2] == r[3])
}

/// Find the pages in a photo and clean them. Needs no AI.
pub fn clean(vault: &Vault, capture: &Capture) -> JobResult {
    let photo = load_photo(vault, capture)?;
    let mut versions = vault.versions(capture.id)?;
    if versions.is_empty() || vault.look_again(capture.id)? && untouched(&versions) {
        let content = if capture.spread { Content::MaybeBook } else { Content::OnePage };
        let pages = find_pages(&photo, capture.sheet, content);
        vault.set_pages(capture.id, None, pages.found, pages.whole, &pages.cuts)?;
        versions = vault.versions(capture.id)?;
    }
    for v in versions.iter().filter(|v| !v.cleaned) {
        let page = imaging::page(&photo, &v.quad, v.bend.as_ref());
        let cleaned = imaging::clean(&page);
        let images = Rendered {
            thumb: &imaging::thumbnail(&cleaned.color, 420),
            color: &imaging::jpeg(&cleaned.color.into(), 90),
            contrast: &png(&cleaned.contrast),
            look: imaging::paper_look(&page, &v.quad, v.found),
        };
        vault.set_rendered(v.id, &v.quad, &images)?;
    }
    Ok(())
}

/// Find the edges of a page again. Returns false when they aren't visible.
pub fn find_edges(vault: &Vault, id: i64) -> Result<bool> {
    let side = vault.side(id)?;
    let (photo, sheet) = original(vault, id)?;
    let pages = find_pages(&photo, sheet, if side == "single" { Content::OnePage } else { Content::Book });
    if !pages.found && pages.whole != Whole::Yes {
        return Ok(false);
    }
    let capture = vault.capture_of(id)?;
    if side != "single" && untouched(&vault.versions(capture)?) {
        // The other page shares the fold.
        vault.set_pages(capture, Some(id), pages.found, pages.whole, &pages.cuts)?;
    } else if let Some((_, cut)) = pages.cuts.iter().find(|c| c.0 == side) {
        vault.set_cut(id, &side, cut, pages.whole)?;
    }
    Ok(true)
}

/// The user says whether a photo shows an open book or one page.
pub fn set_book(vault: &Vault, id: i64, book: bool) -> Result<()> {
    let (photo, sheet) = original(vault, id)?;
    let pages = find_pages(&photo, sheet, if book { Content::Book } else { Content::OnePage });
    vault.set_pages(vault.capture_of(id)?, Some(id), pages.found, pages.whole, &pages.cuts)
}

fn original(vault: &Vault, id: i64) -> Result<(RgbImage, Option<u32>)> {
    let sheet = vault.sheet(id)?;
    Ok((picture(vault, &vault.version_file(id, "original")?, sheet)?, sheet))
}

/// Read the codes of pages that aren't filed yet, then file them.
pub fn read_and_file(vault: &Vault, capture: &Capture, read_code: ReadCode) -> JobResult {
    let mut versions = vault.versions(capture.id)?;
    let unread = |v: &&mut Version| v.state == "pending" && v.read.is_none();
    if versions.iter_mut().any(|v| unread(&v)) {
        let photo = load_photo(vault, capture)?;
        for v in versions.iter_mut().filter(unread) {
            let corners: &[Corner] = match &*v.side {
                "left" => &[Corner::Left],
                "right" => &[Corner::Right],
                _ => &[Corner::Left, Corner::Right],
            };
            // The untrimmed page, so the code can't have been cut off.
            let read = read_code(&imaging::page(&photo, &v.quad, v.bend.as_ref()), corners).map_err(later)?;
            vault.ollama_answered()?;
            vault.set_read(v.id, &v.quad, &read)?;
            v.read = Some(read);
        }
    }
    Ok(file_all(vault, capture, &versions, None)?)
}

fn png(image: &image::GrayImage) -> Vec<u8> {
    let mut out = std::io::Cursor::new(Vec::new());
    image.write_to(&mut out, image::ImageFormat::Png).expect("writing to memory");
    out.into_inner()
}

/// File the pages of a photo that are new, or with `topics`, those that
/// found no place before.
fn file_all(vault: &Vault, capture: &Capture, versions: &[Version], topics: Option<&Topics>) -> Result<()> {
    let open = |v: &Version| match topics {
        None => v.state == "pending",
        Some(_) => v.state == "unsorted" || v.state == "review",
    };
    let neighbour = vault.neighbour(capture.id)?;
    let notebooks = by_id(vault.active_notebooks()?);
    // The notebook each page names by itself.
    let own: Vec<Option<NotebookId>> = versions
        .iter()
        .map(|v| {
            if v.state == "filed" {
                return v.notebook;
            }
            let read = v.read.as_ref().filter(|r| r.clear)?;
            let code = crate::code::PageCode::read(read.codes.first()?)?.notebook;
            notebooks.values().find(|n| n.code == code).map(|n| n.id)
        })
        .collect();
    let nothing = CodeRead::default();
    for (i, v) in versions.iter().enumerate().filter(|(_, v)| open(v)) {
        let compared = notebooks
            .iter()
            .map(|(id, n)| (*id, (n.code, imaging::compare_paper(&n.look, &v.look))))
            .collect();
        let facing = own.iter().enumerate().find_map(|(j, id)| id.filter(|_| j != i));
        let mut hints: Vec<_> = neighbour.map(|id| (id, "neighbour")).into_iter().collect();
        hints.extend(topics.iter().flat_map(|t| t.like(v.id)).map(|id| (id, "topics")));
        let read = v.read.as_ref().unwrap_or(&nothing);
        let decision = decide::decide(&Evidence {
            read,
            facing,
            hints: &hints,
            batch: capture.batch,
            notebooks: &compared,
        });
        if topics.is_some() && (!vault.is_news(v.id, &decision.action)? || !vault.reopen(v.id)?) {
            continue;
        }
        let mut reasons = decision.reasons;
        let number = decision.page;
        match decision.action {
            Action::File { notebook, check } => {
                // The other page of the spread also tells the number.
                let mut number = number;
                if number.is_none()
                    && read.codes.is_empty()
                    && facing == Some(notebook)
                    && let Some(n) = beside(versions, i)
                {
                    reasons.push(reason_with("facing_number", n));
                    number = Some(n);
                }
                match number {
                    None => reasons.push(reason("at_back")),
                    Some(n) => {
                        if let Some(there) = vault.page_there(notebook, n)? {
                            reasons.push(reason_with(if alike(vault, v.id, there)? { "letter_alike" } else { "letter" }, n));
                        }
                    }
                }
                vault.file(v.id, notebook, number, Taken::KeepBoth, false, check, &reasons)?;
            }
            Action::Ask { candidates } => {
                vault.ask(v.id, &json!({ "kind": "which", "candidates": candidates, "number": number }), &reasons)?;
            }
            Action::NewNotebook { code } => {
                let question = json!({ "kind": "new", "code": code.to_string(), "candidates": [], "number": number });
                vault.ask(v.id, &question, &reasons)?;
            }
            Action::Unsorted => {
                if reasons.is_empty() {
                    reasons.push(reason("no_code"));
                }
                vault.unsort(v.id, false, &reasons)?;
            }
        }
    }
    Ok(())
}

/// The number of a page, from the other page in the same photo.
fn beside(versions: &[Version], i: usize) -> Option<u32> {
    let other = versions.iter().enumerate().find(|(j, _)| *j != i)?.1;
    let read = || crate::code::PageCode::read(other.read.as_ref().filter(|r| r.clear)?.codes.first()?)?.page;
    let number = other.number.or_else(read)?;
    match &*versions[i].side {
        "left" => number.checked_sub(1).filter(|&n| n > 0),
        "right" => Some(number + 1),
        _ => None,
    }
}

/// Whether two versions look like photos of the same page.
fn alike(vault: &Vault, a: i64, b: i64) -> Result<bool> {
    let load = |id| -> Result<Option<image::GrayImage>> {
        let file = match vault.version_file(id, "contrast") {
            Ok(file) => file,
            Err(Error::NotFound) => return Ok(None), // Being cleaned again.
            Err(e) => return Err(e),
        };
        Ok(image::load_from_memory(&vault.read_file(&file)?.1).ok().map(|i| i.into_luma8()))
    };
    Ok(match (load(a)?, load(b)?) {
        (Some(a), Some(b)) => imaging::similarity(&a, &b) > 0.8,
        _ => false,
    })
}
