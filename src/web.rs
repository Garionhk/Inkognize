//! The HTTP API and the pages of the web app.

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex, RwLock, Weak},
    time::{Duration, Instant},
};

use axum::{
    Json, Router,
    body::{Body, Bytes},
    extract::{DefaultBodyLimit, Path, Query, Request, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{delete, get, post, put},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use futures_util::TryStreamExt;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio_util::io::{ReaderStream, StreamReader};
use zeroize::Zeroizing;

use crate::{
    backup,
    export::{self, Format},
    code::NotebookCode,
    config::Config,
    crypto::{CryptoError, Recovery, VaultFile, hex, random},
    decide::{reason, reason_with},
    error::{Error, Result},
    import::{self, Source, showable},
    markdown,
    imaging::{self, Quad},
    notes,
    pad::Ink,
    paint::{self, Comfy, Painting, Problem},
    pdf,
    reader::Ollama,
    search,
    digest::Digest,
    store::{Again, Filed, Filter, NewNote, Stage, Style, Taken, Vault},
    worker,
};

const IDLE: Duration = Duration::from_secs(30 * 60);
const FREE_ATTEMPTS: u32 = 5;
const MIN_PASSWORD: usize = 10;
/// Longer, since it is used rarely and guessed as easily as the first.
const MIN_SECOND: usize = 16;
const MAX_UPLOAD: usize = 400 * 1024 * 1024;

pub struct App {
    pub dir: PathBuf,
    /// Different at every start, so that a second start recognizes this one.
    run: String,
    quit: tokio::sync::Notify,
    config: Config,
    vault: RwLock<Option<Arc<Vault>>>,
    /// The last vault. It stays open after locking until a running job ends.
    closing: Mutex<Weak<Vault>>,
    sessions: Mutex<HashMap<String, Instant>>,
    login: Mutex<Login>,
    backup: Mutex<Backup>,
    easel: Mutex<Easel>,
}

/// The cover being painted, or the last one. Only kept in memory, until the app locks.
#[derive(Default)]
struct Easel {
    id: i64,
    state: Paint,
    text: String,
    painting: Option<Painting>,
}

#[derive(Default, Clone, Copy, PartialEq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
enum Paint {
    #[default]
    Idle,
    Waiting,
    Painting,
    Done,
    Failed(Problem),
}

/// The backup being made, or how the last one ended.
#[derive(Default, Clone, serde::Serialize)]
struct Backup {
    running: bool,
    done: usize,
    total: usize,
    failed: bool,
    finished: Option<String>,
}

/// Held while a password is checked, so guesses are never tried in parallel.
#[derive(Default)]
struct Login {
    failed: u32,
    blocked_until: Option<Instant>,
}

type Shared = State<Arc<App>>;

impl App {
    pub fn new(dir: PathBuf, config: Config) -> Arc<Self> {
        Arc::new(Self { dir, run: hex(&random::<16>()), quit: tokio::sync::Notify::new(), config, vault: RwLock::default(), closing: Mutex::default(), sessions: Mutex::default(), login: Mutex::default(), backup: Mutex::default(), easel: Mutex::default() })
    }

    pub fn run(&self) -> &str {
        &self.run
    }

    /// Waits until the user closes the app in the browser.
    pub async fn quit_asked(&self) {
        self.quit.notified().await;
    }

    /// Lock, and leave the database as one complete file.
    pub fn close(&self) {
        let vault = self.current().or_else(|| self.closing.lock().unwrap().upgrade());
        self.lock();
        if let Some(vault) = vault
            && let Err(e) = vault.settle()
        {
            eprintln!("closing: {e}");
        }
    }

    fn vault_path(&self) -> PathBuf {
        self.dir.join("vault.json")
    }

    fn backup_folder(&self) -> PathBuf {
        let beside = || self.dir.parent().unwrap_or(std::path::Path::new("")).join("backups");
        self.config.backup_folder.clone().unwrap_or_else(beside)
    }

    fn current(&self) -> Option<Arc<Vault>> {
        self.vault.read().unwrap().clone()
    }

    fn start_session(&self) -> String {
        let token = hex(&random::<32>());
        self.sessions.lock().unwrap().insert(token.clone(), Instant::now());
        token
    }

    /// `active` is false for automatic refreshes, which don't keep a session alive.
    fn has_session(&self, headers: &HeaderMap, active: bool) -> bool {
        let Some(token) = session_token(headers) else { return false };
        let mut sessions = self.sessions.lock().unwrap();
        match sessions.get_mut(token) {
            Some(last) if last.elapsed() < IDLE || !self.config.normal_security => {
                if active {
                    *last = Instant::now();
                }
                true
            }
            _ => false,
        }
    }

    /// Drop the keys. A photo being processed is finished first.
    pub fn lock(&self) {
        self.sessions.lock().unwrap().clear();
        *self.vault.write().unwrap() = None;
        *self.easel.lock().unwrap() = Easel::default();
    }

    fn lock_when_idle(&self) {
        if !self.config.normal_security {
            return;
        }
        let idle = {
            let mut sessions = self.sessions.lock().unwrap();
            sessions.retain(|_, last| last.elapsed() < IDLE);
            sessions.is_empty()
        };
        if idle && self.current().is_some_and(|v| !v.busy().unwrap_or(false)) {
            self.lock();
        }
    }
}

/// Clean photos for as long as the program runs.
pub fn run_cleaner(app: &App) {
    loop {
        if !work(app, Stage::Clean) {
            std::thread::sleep(Duration::from_millis(300));
        }
    }
}

/// Read codes and file pages for as long as the program runs.
pub fn run_reader(app: &App) {
    let mut used: Option<Ollama> = None;
    let mut last_check = Instant::now();
    let mut trash_check: Option<Instant> = None;
    let mut notes_check: Option<Instant> = None;
    loop {
        // Someone waits for a cover, so it comes before the next page. Never
        // together with Ollama: both need the graphics card.
        if app.easel.lock().unwrap().state == Paint::Waiting {
            if let Some(ollama) = used.take()
                && let Err(e) = ollama.unload()
            {
                eprintln!("Ollama did not unload its model: {e}");
            }
            paint_cover(app);
        }
        // Asked before the job, since locking may take the vault away meanwhile.
        let codes = app.current().and_then(|vault| worker::ollama(&vault).ok());
        let text = app.current().and_then(|vault| worker::text_ollama(&vault).ok());
        // Filing comes first. Only one model is kept in memory at a time.
        if work(app, Stage::Read) {
            swap(&mut used, codes);
            continue;
        }
        if let (Some(vault), Some(text)) = (app.current(), text)
            && vault.text_waiting().unwrap_or(false)
        {
            swap(&mut used, Some(text));
            if let Some(ollama) = &used {
                // One page completely before the next, so that times are right.
                let done = match worker::work_digest(&vault, &|text| ollama.sum_up(text)) {
                    Ok(false) => worker::work_text(&vault, ollama.model(), &|picture| ollama.read_page(picture)),
                    other => other,
                };
                if done.unwrap_or_else(|e| { eprintln!("text: {e}"); false }) {
                    continue;
                }
            }
        }
        if let Some(vault) = app.current()
            && !vault.busy().unwrap_or(true)
            && vault.take_learned()
            && let Err(e) = worker::recheck(&vault)
        {
            eprintln!("unsorted pages: {e}");
        }
        // Give the graphics memory back to other programs, but not between two
        // pages of a batch: the next one may still be being cleaned.
        let more = app.current().is_some_and(|vault| vault.busy().unwrap_or(false));
        if !more
            && let Some(ollama) = used.take()
            && let Err(e) = ollama.unload()
        {
            eprintln!("Ollama did not unload its model: {e}");
        }
        if last_check.elapsed() > Duration::from_secs(20) {
            last_check = Instant::now();
            app.lock_when_idle();
            if let Some(vault) = app.current()
                && trash_check.is_none_or(|t| t.elapsed() > Duration::from_secs(3600))
            {
                trash_check = Some(Instant::now());
                match vault.clean_trash() {
                    Ok(0) => {}
                    Ok(n) => println!("Deleted from the trash, since its time was over: {n}"),
                    Err(e) => eprintln!("trash: {e}"),
                }
            }
            if let Some(vault) = app.current()
                && notes_check.is_none_or(|t| t.elapsed() > Duration::from_secs(600))
                && !vault.busy().unwrap_or(true)
                && notes::Target::load(&vault).is_ok_and(|t| t.auto && !t.folder.is_empty())
            {
                notes_check = Some(Instant::now());
                if let Err(e) = notes::write_all(&vault, false) {
                    eprintln!("notes: {e}");
                }
            }
        }
        std::thread::sleep(Duration::from_millis(300));
    }
}

fn paint_cover(app: &App) {
    let Some(comfy) = app.current().and_then(|vault| comfy(&vault).ok()) else { return };
    let (id, text) = {
        let mut easel = app.easel.lock().unwrap();
        easel.state = Paint::Painting;
        (easel.id, easel.text.clone())
    };
    let result = comfy.paint(&text, u32::from_le_bytes(random()));
    let mut easel = app.easel.lock().unwrap();
    // Locked meanwhile: nothing may stay.
    if easel.id != id {
        return;
    }
    match result {
        Ok(painting) => (easel.state, easel.painting) = (Paint::Done, Some(painting)),
        Err(problem) => easel.state = Paint::Failed(problem),
    }
}

fn comfy(vault: &Vault) -> Result<Comfy> {
    Ok(Comfy::new(&vault.setting("comfy_url", paint::DEFAULT_URL)?))
}

/// Remember the model in use, and unload the one before if it is another.
fn swap(used: &mut Option<Ollama>, next: Option<Ollama>) {
    let Some(next) = next else { return };
    if let Some(before) = used.replace(next)
        && used.as_ref().is_some_and(|now| now.model() != before.model())
        && let Err(e) = before.unload()
    {
        eprintln!("Ollama did not unload its model: {e}");
    }
}

fn work(app: &App, stage: Stage) -> bool {
    app.current().is_some_and(|vault| {
        worker::work(&vault, stage).unwrap_or_else(|e| {
            eprintln!("queue: {e}");
            false
        })
    })
}

/// Over HTTP/2, browsers send each cookie in a header of its own. Cookies of
/// other programs on this computer arrive too, since ports don't separate them.
fn session_token(headers: &HeaderMap) -> Option<&str> {
    let cookies = headers.get_all(header::COOKIE).iter().filter_map(|h| h.to_str().ok());
    cookies.flat_map(|h| h.split(';')).find_map(|c| c.trim().strip_prefix("ink="))
}

impl IntoResponse for Error {
    fn into_response(self) -> Response {
        let (status, key) = match &self {
            Self::NotFound => (StatusCode::NOT_FOUND, "not_found"),
            Self::Bad(key @ ("locked" | "wrong_password" | "wrong_second" | "wrong_recovery")) => (StatusCode::UNAUTHORIZED, *key),
            Self::Bad(key) => (StatusCode::BAD_REQUEST, *key),
            Self::Internal(text) => {
                eprintln!("request failed: {text}");
                (StatusCode::INTERNAL_SERVER_ERROR, "internal")
            }
        };
        (status, Json(json!({ "error": key }))).into_response()
    }
}

/// Run slow work outside the async threads.
async fn blocking<T: Send + 'static>(work: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(work).await.map_err(|_| Error::Internal("a request crashed".into()))?
}

/// The open vault, for signed-in requests only.
struct Open(Arc<Vault>);

impl axum::extract::FromRequestParts<Arc<App>> for Open {
    type Rejection = Error;
    async fn from_request_parts(parts: &mut axum::http::request::Parts, app: &Arc<App>) -> Result<Self> {
        let active = !parts.headers.contains_key("x-refresh");
        if !app.has_session(&parts.headers, active) {
            return Err(Error::Bad("locked"));
        }
        app.current().map(Self).ok_or(Error::Bad("locked"))
    }
}

pub fn router(app: Arc<App>) -> Router {
    Router::new()
        .route("/", get(|| page("text/html; charset=utf-8", include_str!("../web/index.html"))))
        .route("/app.js", get(|| page("text/javascript; charset=utf-8", include_str!("../web/app.js"))))
        .route("/text.js", get(|| page("text/javascript; charset=utf-8", include_str!("../web/text.js"))))
        .route("/markdown.js", get(|| page("text/javascript; charset=utf-8", include_str!("../web/markdown.js"))))
        .route("/pad.js", get(|| page("text/javascript; charset=utf-8", include_str!("../web/pad.js"))))
        .route("/viewer.js", get(|| page("text/javascript; charset=utf-8", include_str!("../web/viewer.js"))))
        .route("/dates.js", get(|| page("text/javascript; charset=utf-8", include_str!("../web/dates.js"))))
        .route("/art/{name}", get(art))
        .route("/camera.js", get(|| page("text/javascript; charset=utf-8", include_str!("../web/camera.js"))))
        .route("/style.css", get(|| page("text/css; charset=utf-8", include_str!("../web/style.css"))))
        .route("/sw.js", get(|| page("text/javascript; charset=utf-8", include_str!("../web/sw.js"))))
        .route("/icon.svg", get(|| page("image/svg+xml", include_str!("../web/icon.svg"))))
        .route("/manifest.webmanifest", get(|| page("application/manifest+json", include_str!("../web/manifest.webmanifest"))))
        .route("/api/state", get(state))
        .route("/api/setup", post(setup))
        .route("/api/unlock", post(unlock))
        .route("/api/recover", post(recover))
        .route("/api/lock", post(lock))
        .route("/api/quit", post(quit))
        .route("/api/password", post(change_password))
        .route("/api/second", post(change_second))
        .route("/api/notebooks", get(notebooks).post(add_notebook))
        .route("/api/notebooks/{id}", get(notebook_pages).patch(update_notebook))
        .route("/api/notebooks/{id}/{photo}", put(set_notebook_photo).get(notebook_photo))
        .route("/api/paint", get(paint_state).post(start_paint))
        .route("/api/paint/{id}/{which}", get(painted))
        .route("/api/captures", post(capture))
        .route("/api/captures/{id}", delete(delete_photo))
        .route("/api/captures/{id}/restore", post(restore_photo))
        .route("/api/versions/{id}/restore", post(restore_page))
        .route("/api/trash", get(trash).post(set_trash_days).delete(empty_trash))
        .route("/api/recent", get(recent))
        .route("/api/retry", post(retry))
        .route("/api/review", get(review))
        .route("/api/versions/{id}", get(version).delete(delete_page))
        .route("/api/versions/{id}/image/{kind}", get(version_image))
        .route("/api/versions/{id}/files/{name}", get(note_picture))
        .route("/api/typed", post(add_note))
        .route("/api/typed/{id}", put(change_note))
        .route("/api/versions/{id}/ink", get(ink))
        .route("/api/drawings", post(add_drawing))
        .route("/api/drawings/{id}", put(change_drawing))
        .route("/api/import/folder", post(import_folder))
        .route("/api/import/zip", post(import_zip))
        .route("/api/import/texts", post(import_texts))
        .route("/api/versions/{id}/file", post(file_version))
        .route("/api/versions/{id}/unsort", post(unsort))
        .route("/api/versions/{id}/discard", post(discard))
        .route("/api/versions/{id}/confirm", post(confirm))
        .route("/api/versions/{id}/corners", post(corners))
        .route("/api/versions/{id}/edges", post(edges))
        .route("/api/versions/{id}/book", post(set_book))
        .route("/api/versions/{id}/whole", post(whole))
        .route("/api/versions/{id}/text", put(set_text))
        .route("/api/versions/{id}/digest", put(set_digest))
        .route("/api/versions/{id}/areas", get(areas))
        .route("/api/read", post(read_again))
        .route("/api/read/stop", post(stop_reading))
        .route("/api/search", post(find))
        .route("/api/times", get(times))
        .route("/api/versions/{id}/spots", post(spots))
        .route("/api/export", post(export_pages))
        .route("/api/notes", get(notes_target).post(set_notes_target))
        .route("/api/notes/write", post(write_notes))
        .route("/api/backups", get(backups).post(start_backup))
        .route("/api/backups/{name}", get(download_backup))
        .route("/api/restore", post(restore))
        .route("/api/settings", get(settings).post(save_settings))
        .layer(DefaultBodyLimit::max(MAX_UPLOAD))
        .layer(middleware::from_fn(protect))
        .with_state(app)
}

/// The same app for an encrypted listener, so that its cookies are `Secure`.
pub fn https_router(app: Arc<App>) -> Router {
    router(app).layer(middleware::map_request(async |mut request: Request| {
        request.headers_mut().insert("x-forwarded-proto", HeaderValue::from_static("https"));
        request
    }))
}

async fn page(mime: &'static str, body: &'static str) -> impl IntoResponse {
    ([(header::CONTENT_TYPE, mime), (header::CACHE_CONTROL, "no-cache")], body)
}

/// Covers that come with the app, each with a wide picture for its banners.
async fn art(Path(name): Path<String>) -> Response {
    macro_rules! pictures {
        ($($name:literal)*) => {
            match &*name { $($name => &include_bytes!(concat!("../web/art/", $name))[..],)* _ => return StatusCode::NOT_FOUND.into_response() }
        };
    }
    let picture = pictures!(
        "garden.webp" "garden-wide.webp" "work.webp" "work-wide.webp" "ideas.webp" "ideas-wide.webp"
        "taipei.webp" "taipei-wide.webp" "recipes.webp" "recipes-wide.webp" "night.webp" "night-wide.webp"
        "fuji.webp" "fuji-wide.webp" "cranes.webp" "cranes-wide.webp" "blossom.webp" "blossom-wide.webp"
        "bamboo.webp" "bamboo-wide.webp" "koi.webp" "koi-wide.webp" "harbor.webp" "harbor-wide.webp"
        "desert.webp" "desert-wide.webp" "pines.webp" "pines-wide.webp" "maple.webp" "maple-wide.webp"
        "snow.webp" "snow-wide.webp" "mushrooms.webp" "mushrooms-wide.webp" "meadow.webp" "meadow-wide.webp"
        "reef.webp" "reef-wide.webp" "whale.webp" "whale-wide.webp" "planets.webp" "planets-wide.webp"
        "shapes.webp" "shapes-wide.webp" "terrazzo.webp" "terrazzo-wide.webp" "porcelain.webp" "porcelain-wide.webp"
        "tea.webp" "tea-wide.webp" "cats.webp" "cats-wide.webp"
    );
    ([(header::CONTENT_TYPE, "image/webp"), (header::CACHE_CONTROL, "public, max-age=604800")], picture).into_response()
}

/// Headers for every answer, and a check that changes come from our own page.
async fn protect(request: Request, next: Next) -> Response {
    // Other sites can't add this header without permission we never give.
    let safe = matches!(*request.method(), Method::GET | Method::HEAD);
    if !safe && !request.headers().contains_key("x-inkognize") {
        return StatusCode::FORBIDDEN.into_response();
    }
    let api = request.uri().path().starts_with("/api/");
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    let mut set = |name, value| headers.insert(name, HeaderValue::from_static(value));
    set(
        "content-security-policy",
        "default-src 'self'; img-src 'self' blob: data:; media-src 'self' blob:; object-src 'none'; \
         base-uri 'none'; form-action 'none'; frame-ancestors 'none'",
    );
    set("x-content-type-options", "nosniff");
    set("referrer-policy", "no-referrer");
    if api {
        // Notes must not end up in the browser's cache on disk.
        set("cache-control", "no-store");
    }
    response
}

// ---- password ----

fn signed_in(app: &App, headers: &HeaderMap, body: Value) -> Response {
    let token = app.start_session();
    let secure = headers.get("x-forwarded-proto").is_some_and(|p| p == "https");
    let cookie = format!("ink={token}; Path=/; HttpOnly; SameSite=Strict{}", if secure { "; Secure" } else { "" });
    ([(header::SET_COOKIE, cookie)], Json(body)).into_response()
}

async fn state(State(app): Shared, headers: HeaderMap) -> Result<Json<Value>> {
    let open = app.current().filter(|_| app.has_session(&headers, !headers.contains_key("x-refresh")));
    let mut out = match open {
        Some(vault) => blocking(move || vault.status_json()).await?,
        None => json!({}),
    };
    let ready = app.vault_path().exists();
    out["ready"] = ready.into();
    out["recovery"] = json!(if ready { load_vault_file(&app)?.recovery() } else { Recovery::None });
    out["run"] = app.run.as_str().into();
    out["normal"] = app.config.normal_security.into();
    out["open"] = out.get("waiting").is_some().into();
    Ok(Json(out))
}

#[derive(Deserialize)]
struct Password {
    password: Zeroizing<String>,
    #[serde(default)]
    new: Zeroizing<String>,
    #[serde(default)]
    second: Zeroizing<String>,
}

fn check_strength(app: &App, password: &str) -> Result<()> {
    let least = if app.config.normal_security { MIN_PASSWORD } else { 1 };
    if password.chars().count() < least { Err(Error::Bad("password_short")) } else { Ok(()) }
}

fn check_second(app: &App, second: &str, password: &str) -> Result<()> {
    let least = if app.config.normal_security { MIN_SECOND } else { 1 };
    if second.chars().count() < least {
        Err(Error::Bad("second_short"))
    } else if second == password {
        Err(Error::Bad("passwords_same"))
    } else {
        Ok(())
    }
}

async fn setup(State(app): Shared, headers: HeaderMap, Json(body): Json<Password>) -> Result<Response> {
    blocking(move || {
        let _one_at_a_time = app.login.lock().unwrap();
        if app.vault_path().exists() || app.dir.join("inkognize.db").exists() {
            return Err(Error::Bad("already_set_up"));
        }
        check_strength(&app, &body.password)?;
        // While testing, the second password may be left out.
        let second = Some(body.second.as_str()).filter(|s| app.config.normal_security || !s.is_empty());
        if let Some(second) = second {
            check_second(&app, second, &body.password)?;
        }
        std::fs::create_dir_all(&app.dir)?;
        let (file, keys) = VaultFile::create(&body.password, second)?;
        // The keys must be safe on disk before anything is encrypted with them.
        file.save(&app.vault_path())?;
        open_vault(&app, keys)?;
        Ok(signed_in(&app, &headers, json!({})))
    })
    .await
}

impl Login {
    fn check<T>(&mut self, app: &App, wrong: &'static str, attempt: impl FnOnce() -> std::result::Result<T, CryptoError>) -> Result<T> {
        if self.blocked_until.is_some_and(|t| t > Instant::now()) {
            return Err(Error::Bad("too_many_attempts"));
        }
        match attempt() {
            Ok(value) => {
                *self = Self::default();
                Ok(value)
            }
            Err(CryptoError::Decrypt) => {
                self.failed += 1;
                if app.config.normal_security && self.failed >= FREE_ATTEMPTS {
                    // 30 s, 1 min, 2 min ... up to 16 min.
                    let wait = 30 << (self.failed - FREE_ATTEMPTS).min(5);
                    self.blocked_until = Some(Instant::now() + Duration::from_secs(wait));
                }
                Err(Error::Bad(wrong))
            }
            Err(e) => Err(e.into()),
        }
    }
}

fn load_vault_file(app: &App) -> Result<VaultFile> {
    VaultFile::load(&app.vault_path()).map_err(|e| Error::Internal(format!("vault file: {e}")))
}

fn open_vault(app: &App, keys: crate::crypto::Keys) -> Result<()> {
    let mut vault = app.vault.write().unwrap();
    if vault.is_none() {
        let mut closing = app.closing.lock().unwrap();
        // The database allows only one connection, so reuse one still in use.
        let open = match closing.upgrade() {
            Some(open) => open,
            None => Arc::new(Vault::open(&app.dir, keys)?),
        };
        *closing = Arc::downgrade(&open);
        *vault = Some(open);
    }
    Ok(())
}

async fn unlock(State(app): Shared, headers: HeaderMap, Json(body): Json<Password>) -> Result<Response> {
    blocking(move || {
        let mut login = app.login.lock().unwrap();
        let file = load_vault_file(&app)?;
        let keys = login.check(&app, "wrong_password", || file.unlock(&body.password))?;
        open_vault(&app, keys)?;
        Ok(signed_in(&app, &headers, json!({})))
    })
    .await
}

/// Set a new password with the second one, or with an older vault's recovery key.
async fn recover(State(app): Shared, headers: HeaderMap, Json(body): Json<Password>) -> Result<Response> {
    blocking(move || {
        check_strength(&app, &body.new)?;
        let mut login = app.login.lock().unwrap();
        let mut file = load_vault_file(&app)?;
        let wrong = if file.recovery() == Recovery::Key { "wrong_recovery" } else { "wrong_second" };
        let keys = login.check(&app, wrong, || file.recover(&body.password))?;
        if body.new == body.password {
            return Err(Error::Bad("passwords_same"));
        }
        file.set_password(&keys, &body.new)?;
        file.save(&app.vault_path())?;
        app.sessions.lock().unwrap().clear();
        open_vault(&app, keys)?;
        Ok(signed_in(&app, &headers, json!({})))
    })
    .await
}

async fn change_password(State(app): Shared, _open: Open, headers: HeaderMap, Json(body): Json<Password>) -> Result<Response> {
    blocking(move || {
        check_strength(&app, &body.new)?;
        let mut login = app.login.lock().unwrap();
        let mut file = load_vault_file(&app)?;
        let keys = login.check(&app, "wrong_password", || file.unlock(&body.password))?;
        if file.recover(&body.new).is_ok() {
            return Err(Error::Bad("passwords_same"));
        }
        file.set_password(&keys, &body.new)?;
        file.save(&app.vault_path())?;
        // Sign out every other device.
        app.sessions.lock().unwrap().clear();
        Ok(signed_in(&app, &headers, json!({})))
    })
    .await
}

async fn change_second(State(app): Shared, _open: Open, Json(body): Json<Password>) -> Result<Json<Value>> {
    blocking(move || {
        check_second(&app, &body.second, &body.password)?;
        let mut login = app.login.lock().unwrap();
        let mut file = load_vault_file(&app)?;
        let keys = login.check(&app, "wrong_password", || file.unlock(&body.password))?;
        file.set_second(&keys, &body.second)?;
        file.save(&app.vault_path())?;
        Ok(Json(json!({})))
    })
    .await
}

async fn lock(State(app): Shared, _open: Open) -> Json<Value> {
    app.lock();
    Json(json!({}))
}

/// Stop the program. The answer still goes out.
async fn quit(State(app): Shared, _open: Open) -> Json<Value> {
    app.quit.notify_one();
    Json(json!({}))
}

// ---- notebooks ----

async fn notebooks(Open(vault): Open) -> Result<Json<Value>> {
    blocking(move || {
        let next = vault.next_code().ok().map(|c| c.to_string());
        Ok(Json(json!({ "notebooks": vault.notebooks_json()?, "next": next })))
    })
    .await
}

#[derive(Deserialize)]
struct NewNotebook {
    #[serde(default)]
    title: String,
    /// Given when a page already carries an unregistered code.
    code: Option<String>,
}

async fn add_notebook(Open(vault): Open, Json(body): Json<NewNotebook>) -> Result<Json<Value>> {
    blocking(move || {
        let code = match body.code {
            Some(code) => Some(NotebookCode::parse(&code).ok_or(Error::Bad("bad_code"))?),
            None => None,
        };
        let title: String = body.title.trim().chars().take(120).collect();
        Ok(Json(json!({ "id": vault.add_notebook(&title, code)? })))
    })
    .await
}

#[derive(Deserialize)]
struct NotebookChange {
    title: Option<String>,
    archived: Option<bool>,
    style: Option<Style>,
}

async fn update_notebook(Open(vault): Open, Path(id): Path<i64>, Json(body): Json<NotebookChange>) -> Result<Json<Value>> {
    blocking(move || {
        if let Some(style) = &body.style {
            vault.set_style(id, style)?;
        }
        vault.update_notebook(id, body.title.as_deref().map(str::trim), body.archived)?;
        Ok(Json(json!({})))
    })
    .await
}

async fn notebook_pages(Open(vault): Open, Path(id): Path<i64>) -> Result<Json<Value>> {
    blocking(move || Ok(Json(vault.notebook_pages_json(id)?))).await
}

#[derive(Deserialize)]
struct Cut {
    /// It is a photo of the real cover, with the table around it.
    #[serde(default)]
    cut: bool,
}

async fn set_notebook_photo(Open(vault): Open, Path((id, photo)): Path<(i64, String)>, Query(Cut { cut }): Query<Cut>, body: Bytes) -> Result<Json<Value>> {
    blocking(move || {
        let image = imaging::decode(&body).map_err(|_| Error::Bad("unreadable_photo"))?;
        match &*photo {
            "cover" => {
                // Covers can be dark or patterned, so the cut may fail. Then the
                // whole photo is kept.
                let quad = if cut { imaging::find_page(&image) } else { None };
                let cover = quad.map(|q| imaging::straighten(&image, &q, 1600.0)).unwrap_or(image);
                vault.set_cover(id, &imaging::thumbnail(&cover, 1600))?;
            }
            "banner" => vault.set_banner(id, &imaging::thumbnail(&image, 1600))?,
            "inside" => {
                let found = imaging::find_page(&image);
                let quad = found.unwrap_or(Quad::FULL);
                let page = imaging::page(&image, &quad, None);
                let look = imaging::paper_look(&page, &quad, found.is_some());
                vault.set_inside(id, &imaging::thumbnail(&page, 1600), look)?;
            }
            _ => return Err(Error::NotFound),
        }
        Ok(Json(json!({})))
    })
    .await
}

async fn image_answer(vault: Arc<Vault>, find: impl FnOnce(&Vault) -> Result<String> + Send + 'static) -> Result<Response> {
    blocking(move || {
        let (mime, bytes) = vault.read_file(&find(&vault)?)?;
        Ok(([(header::CONTENT_TYPE, mime)], bytes.to_vec()).into_response())
    })
    .await
}

async fn notebook_photo(Open(vault): Open, Path((id, photo)): Path<(i64, String)>) -> Result<Response> {
    image_answer(vault, move |v| v.notebook_photo(id, &photo)).await
}

// ---- painting covers ----

async fn paint_state(_: Open, State(app): State<Arc<App>>) -> Json<Value> {
    let easel = app.easel.lock().unwrap();
    let (state, error) = match easel.state {
        Paint::Failed(problem) => (json!("failed"), Some(problem)),
        state => (json!(state), None),
    };
    Json(json!({ "id": easel.id, "state": state, "error": error }))
}

#[derive(Deserialize)]
struct Wish {
    text: String,
}

async fn start_paint(Open(vault): Open, State(app): State<Arc<App>>, Json(wish): Json<Wish>) -> Result<Json<Value>> {
    blocking(move || {
        let text: String = wish.text.trim().trim_end_matches(['.', '。']).chars().take(600).collect();
        if text.is_empty() {
            return Err(Error::Bad("bad_request"));
        }
        // Tell at once if it can't work.
        comfy(&vault)?.setup().map_err(Error::Bad)?;
        let mut easel = app.easel.lock().unwrap();
        if matches!(easel.state, Paint::Waiting | Paint::Painting) {
            return Err(Error::Bad("paint_busy"));
        }
        let id = i64::from(u32::from_le_bytes(random()));
        *easel = Easel { id, state: Paint::Waiting, text, painting: None };
        Ok(Json(json!({ "id": id })))
    })
    .await
}

async fn painted(_: Open, State(app): State<Arc<App>>, Path((id, which)): Path<(i64, String)>) -> Result<Response> {
    let easel = app.easel.lock().unwrap();
    let painting = easel.painting.as_ref().filter(|_| easel.id == id).ok_or(Error::NotFound)?;
    let picture = if which == "banner" { &painting.banner } else { &painting.cover };
    Ok(([(header::CONTENT_TYPE, "image/jpeg")], picture.clone()).into_response())
}

// ---- capture ----

#[derive(Deserialize)]
struct CaptureInfo {
    client_id: String,
    #[serde(default)]
    spread: bool,
    batch: Option<i64>,
    /// When the photo was made, in seconds since 1970.
    taken: Option<i64>,
}

async fn capture(Open(vault): Open, Query(info): Query<CaptureInfo>, body: Bytes) -> Result<Json<Value>> {
    blocking(move || {
        if info.client_id.is_empty() || info.client_id.len() > 64 {
            return Err(Error::Bad("bad_request"));
        }
        let mime = imaging::mime(&body).ok_or(Error::Bad("unsupported_photo"))?;
        let sheets = if mime == "application/pdf" { Some(pdf::count(body.to_vec())?) } else { None };
        let id = vault.add_captures(&info.client_id, info.spread, info.batch, mime, &body, sheets, info.taken)?;
        Ok(Json(json!({ "id": id, "pages": sheets.unwrap_or(1) })))
    })
    .await
}

async fn recent(Open(vault): Open) -> Result<Json<Value>> {
    blocking(move || Ok(Json(vault.recent_json()?))).await
}

async fn retry(Open(vault): Open) -> Result<Json<Value>> {
    blocking(move || {
        vault.retry_jobs()?;
        Ok(Json(json!({})))
    })
    .await
}

// ---- pages ----

async fn review(Open(vault): Open) -> Result<Json<Value>> {
    blocking(move || Ok(Json(vault.review_json()?))).await
}

async fn version(Open(vault): Open, Path(id): Path<i64>) -> Result<Json<Value>> {
    blocking(move || Ok(Json(vault.version_json(id)?))).await
}

async fn version_image(Open(vault): Open, Path((id, kind)): Path<(i64, String)>) -> Result<Response> {
    if kind != "original" {
        return image_answer(vault, move |v| v.version_file(id, &kind)).await;
    }
    blocking(move || {
        let file = vault.version_file(id, "original")?;
        let (mut mime, bytes) = vault.read_file(&file)?;
        let mut bytes = bytes.to_vec();
        // Browsers show neither of them as a picture.
        if ["image/heic", "application/pdf"].contains(&&*mime) {
            let picture = worker::picture(&vault, &file, vault.sheet(id)?)?;
            (mime, bytes) = ("image/jpeg".into(), imaging::jpeg(&picture.into(), 90));
        }
        Ok(([(header::CONTENT_TYPE, mime)], bytes).into_response())
    })
    .await
}

#[derive(Deserialize)]
struct FileChoice {
    notebook: i64,
    number: Option<u32>,
    /// Add to the page that already has this number.
    #[serde(default)]
    new_version: bool,
    /// Or keep both, with a letter behind the number of the new one.
    #[serde(default)]
    keep_both: bool,
}

async fn file_version(Open(vault): Open, Path(id): Path<i64>, Json(choice): Json<FileChoice>) -> Result<Json<Value>> {
    blocking(move || {
        if choice.number.is_some_and(|n| n == 0 || n > 9999) {
            return Err(Error::Bad("bad_number"));
        }
        let taken = match (choice.new_version, choice.keep_both) {
            (true, _) => Taken::NewVersion,
            (_, true) => Taken::KeepBoth,
            _ => Taken::Ask,
        };
        let filed = vault.file(id, choice.notebook, choice.number, taken, true, false, &[reason("you")])?;
        Ok(Json(match filed {
            Filed::Done => json!({}),
            Filed::Taken { version } => json!({ "taken": version }),
        }))
    })
    .await
}

async fn unsort(Open(vault): Open, Path(id): Path<i64>) -> Result<Json<Value>> {
    blocking(move || {
        vault.unsort(id, true, &[reason("you")])?;
        Ok(Json(json!({})))
    })
    .await
}

async fn discard(Open(vault): Open, Path(id): Path<i64>) -> Result<Json<Value>> {
    blocking(move || {
        vault.discard(id, &[reason_with("you", "duplicate")])?;
        Ok(Json(json!({})))
    })
    .await
}

async fn delete_page(Open(vault): Open, Path(id): Path<i64>) -> Result<Json<Value>> {
    blocking(move || {
        vault.trash_page(id)?;
        Ok(Json(json!({})))
    })
    .await
}

async fn delete_photo(Open(vault): Open, Path(id): Path<i64>) -> Result<Json<Value>> {
    blocking(move || {
        vault.trash_photo(id)?;
        Ok(Json(json!({})))
    })
    .await
}

async fn restore_page(Open(vault): Open, Path(id): Path<i64>) -> Result<Json<Value>> {
    blocking(move || {
        vault.restore_page(id)?;
        Ok(Json(json!({})))
    })
    .await
}

async fn restore_photo(Open(vault): Open, Path(id): Path<i64>) -> Result<Json<Value>> {
    blocking(move || {
        vault.restore_photo(id)?;
        Ok(Json(json!({})))
    })
    .await
}

async fn trash(Open(vault): Open) -> Result<Json<Value>> {
    blocking(move || {
        let mut list = vault.trash_json()?;
        list["days"] = vault.trash_days()?.into();
        Ok(Json(list))
    })
    .await
}

/// Delete everything in the trash for good.
async fn empty_trash(Open(vault): Open) -> Result<Json<Value>> {
    blocking(move || Ok(Json(json!({ "deleted": vault.empty_trash(0)? })))).await
}

async fn set_trash_days(Open(vault): Open, Json(days): Json<u32>) -> Result<Json<Value>> {
    blocking(move || {
        vault.set_setting("trash_days", &days.min(3650).to_string())?;
        Ok(Json(json!({})))
    })
    .await
}

async fn confirm(Open(vault): Open, Path(id): Path<i64>) -> Result<Json<Value>> {
    blocking(move || {
        vault.confirm(id)?;
        Ok(Json(json!({})))
    })
    .await
}

async fn corners(Open(vault): Open, Path(id): Path<i64>, Json(quad): Json<Quad>) -> Result<Json<Value>> {
    blocking(move || {
        vault.set_corners(id, &quad, imaging::Whole::Yes)?;
        Ok(Json(json!({})))
    })
    .await
}

async fn edges(Open(vault): Open, Path(id): Path<i64>) -> Result<Json<Value>> {
    blocking(move || Ok(Json(json!({ "found": worker::find_edges(&vault, id)? })))).await
}

async fn set_book(Open(vault): Open, Path(id): Path<i64>, Json(book): Json<bool>) -> Result<Json<Value>> {
    blocking(move || {
        worker::set_book(&vault, id, book)?;
        Ok(Json(json!({})))
    })
    .await
}

async fn whole(Open(vault): Open, Path(id): Path<i64>) -> Result<Json<Value>> {
    blocking(move || {
        vault.accept_whole(id)?;
        Ok(Json(json!({})))
    })
    .await
}

#[derive(Deserialize)]
struct NewText {
    text: String,
}

async fn set_text(Open(vault): Open, Path(id): Path<i64>, Json(new): Json<NewText>) -> Result<Json<Value>> {
    blocking(move || {
        vault.set_text(id, new.text.replace("\r\n", "\n").trim())?;
        Ok(Json(json!({})))
    })
    .await
}

async fn set_digest(Open(vault): Open, Path(id): Path<i64>, Json(new): Json<Digest>) -> Result<Json<Value>> {
    blocking(move || {
        vault.set_digest(id, &new.trimmed())?;
        Ok(Json(json!({})))
    })
    .await
}

/// The place of each line of the text on the page, or null.
async fn areas(Open(vault): Open, Path(id): Path<i64>) -> Result<Json<Value>> {
    blocking(move || Ok(Json(json!(vault.line_places(id)?)))).await
}

/// Without a notebook and pages, it means everything.
#[derive(Deserialize)]
struct ReadAgain {
    notebook: Option<i64>,
    pages: Option<Vec<i64>>,
    /// False only asks how long it would take.
    start: bool,
}

async fn read_again(Open(vault): Open, Json(body): Json<ReadAgain>) -> Result<Json<Value>> {
    blocking(move || {
        let which = match (body.pages, body.notebook) {
            (Some(pages), _) => Again::Pages(pages),
            (None, Some(notebook)) => Again::Notebook(notebook),
            (None, None) => Again::Everything,
        };
        Ok(Json(vault.read_again(&which, body.start)?))
    })
    .await
}

async fn stop_reading(Open(vault): Open) -> Result<Json<Value>> {
    blocking(move || {
        vault.stop_reading_again()?;
        Ok(Json(json!({})))
    })
    .await
}

/// Sent as a body, so that searched words don't end up in addresses.
#[derive(Deserialize)]
struct Search {
    query: String,
    #[serde(flatten)]
    filter: Filter,
}

async fn find(Open(vault): Open, Json(body): Json<Search>) -> Result<Json<Value>> {
    blocking(move || {
        let query = search::Query::new(&body.query);
        // Without words, this lists pages by day.
        Ok(Json(vault.search_json(&query, &body.filter)?))
    })
    .await
}

#[derive(Deserialize)]
struct Span {
    notebook: Option<i64>,
    from: i64,
    to: i64,
}

async fn times(Open(vault): Open, Query(span): Query<Span>) -> Result<Json<Value>> {
    blocking(move || Ok(Json(vault.times(span.notebook, span.from, span.to)?.into()))).await
}

async fn spots(Open(vault): Open, Path(id): Path<i64>, Json(body): Json<Search>) -> Result<Json<Value>> {
    blocking(move || Ok(Json(json!(vault.spots(id, &search::Query::new(&body.query))?)))).await
}

// ---- export ----

#[derive(Deserialize)]
struct Export {
    format: Format,
    notebook: Option<i64>,
    #[serde(default)]
    pages: Vec<i64>,
}

async fn export_pages(Open(vault): Open, Json(body): Json<Export>) -> Result<Response> {
    blocking(move || {
        let pages = vault.export_pages(body.notebook, &body.pages)?;
        if pages.is_empty() {
            return Err(Error::Bad("nothing_to_export"));
        }
        let file = export::export(&vault, &pages, body.format)?;
        Ok(([(header::CONTENT_TYPE, file.mime), (header::HeaderName::from_static("x-extension"), file.extension)], file.bytes).into_response())
    })
    .await
}

// ---- typed notes ----

#[derive(Deserialize)]
struct TypedNote {
    /// Only for a new one.
    notebook: Option<i64>,
    title: String,
    tags: Vec<String>,
    text: String,
    /// Only new ones.
    #[serde(default)]
    pictures: Vec<NewPicture>,
    /// The whole drawing on it. Without one, it stays as it is.
    ink: Option<Ink>,
}

impl TypedNote {
    fn text(&self) -> String {
        self.text.replace("\r\n", "\n").trim_matches('\n').trim_end().into()
    }

    fn digest(&self, text: &str) -> Digest {
        markdown::digest(self.title.trim(), self.tags.iter().map(|t| t.trim().to_owned()).collect(), text)
    }
}

/// A picture as the browser may send it: a name without folders, and the content in Base64.
#[derive(Deserialize)]
struct NewPicture {
    name: String,
    data: String,
}

type Pictures = Vec<(String, &'static str, Vec<u8>)>;

fn new_pictures(list: Vec<NewPicture>) -> Result<Pictures> {
    list.into_iter()
        .map(|p| {
            let simple = p.name.chars().all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.')) && p.name.len() <= 300;
            if !simple || !markdown::is_picture(&p.name) {
                return Err(Error::Bad("bad_request"));
            }
            let bytes = STANDARD.decode(p.data).map_err(|_| Error::Bad("bad_request"))?;
            let (mime, bytes) = showable(bytes).ok_or(Error::Bad("unsupported_photo"))?;
            Ok((p.name, mime, bytes))
        })
        .collect()
}

/// Add pictures of the sheets, for programs that only know text and pictures. Without the fonts for that the drawing is
/// stored all the same.
fn add_sheets(ink: Option<&Ink>, pictures: &mut Pictures, stored: impl Fn(&str) -> Option<Vec<u8>>) -> Result<()> {
    let Some(ink) = ink else { return Ok(()) };
    ink.check()?;
    if ink.is_empty() {
        return Ok(());
    }
    let sheets = ink.sheets(|name| {
        let new = pictures.iter().find(|p| p.0 == name).map(|p| p.2.clone());
        export::on_white(&new.or_else(|| stored(name))?)
    });
    match sheets {
        Ok(sheets) => pictures.extend(sheets),
        Err(Error::Bad("no_font")) => {}
        Err(e) => return Err(e),
    }
    Ok(())
}

async fn add_note(Open(vault): Open, Json(note): Json<TypedNote>) -> Result<Json<Value>> {
    blocking(move || {
        let text = note.text();
        if text.is_empty() && note.title.trim().is_empty() && note.ink.as_ref().is_none_or(Ink::is_empty) {
            return Err(Error::Bad("empty_note"));
        }
        let notebook = note.notebook.ok_or(Error::Bad("bad_request"))?;
        let digest = note.digest(&text);
        let mut pictures = new_pictures(note.pictures)?;
        add_sheets(note.ink.as_ref(), &mut pictures, |_| None)?;
        let id = vault.add_note(&NewNote {
            notebook, replaces: None, created: None, original: text.as_bytes(), text: &text, digest: &digest, pictures: &pictures, ink: note.ink.as_ref(), origin: None,
        })?;
        Ok(Json(json!({ "id": id })))
    })
    .await
}

async fn change_note(Open(vault): Open, Path(id): Path<i64>, Json(note): Json<TypedNote>) -> Result<Json<Value>> {
    blocking(move || {
        let text = note.text();
        let digest = note.digest(&text);
        let mut pictures = new_pictures(note.pictures)?;
        let files = vault.note_files(id)?;
        add_sheets(note.ink.as_ref(), &mut pictures, |name| Some(vault.read_file(&files.iter().find(|f| f.0 == name)?.1).ok()?.1.to_vec()))?;
        vault.change_note(id, &text, &digest, &pictures, note.ink.as_ref())?;
        Ok(Json(json!({})))
    })
    .await
}

// ---- drawings ----

#[derive(Deserialize)]
struct NewDrawing {
    /// Only for a new one.
    notebook: Option<i64>,
    ink: Ink,
}

async fn ink(Open(vault): Open, Path(id): Path<i64>) -> Result<Json<Option<Ink>>> {
    blocking(move || Ok(Json(vault.ink(id)?))).await
}

async fn add_drawing(Open(vault): Open, Json(new): Json<NewDrawing>) -> Result<Json<Value>> {
    blocking(move || {
        new.ink.check()?;
        Ok(Json(json!({ "id": vault.add_drawing(new.notebook.ok_or(Error::Bad("bad_request"))?, &new.ink)? })))
    })
    .await
}

async fn change_drawing(Open(vault): Open, Path(id): Path<i64>, Json(new): Json<NewDrawing>) -> Result<Json<Value>> {
    blocking(move || {
        new.ink.check()?;
        vault.change_drawing(id, &new.ink)?;
        Ok(Json(json!({})))
    })
    .await
}

async fn note_picture(Open(vault): Open, Path((id, name)): Path<(i64, String)>) -> Result<Response> {
    image_answer(vault, move |v| v.note_files(id)?.into_iter().find(|f| f.0 == name).map(|f| f.1).ok_or(Error::NotFound)).await
}

/// Where imported notes go. Without a notebook it only tells what would happen.
#[derive(Deserialize)]
struct ImportTo {
    notebook: Option<i64>,
    /// Notes that changed since the last import become a newer version.
    #[serde(default)]
    update: bool,
    /// Also the archived notes of Google Keep.
    #[serde(default = "yes")]
    archived: bool,
}

fn yes() -> bool {
    true
}

#[derive(Deserialize)]
struct ImportFolder {
    folder: String,
    #[serde(flatten)]
    to: ImportTo,
}

#[derive(Deserialize)]
struct ImportTexts {
    /// Names and contents.
    notes: Vec<(String, String)>,
    #[serde(flatten)]
    to: ImportTo,
}

async fn import_from(vault: Arc<Vault>, to: ImportTo, source: impl FnOnce() -> Result<Source> + Send + 'static) -> Result<Json<import::Report>> {
    blocking(move || Ok(Json(import::run(&vault, source()?, import::Choice { notebook: to.notebook, update: to.update, archived: to.archived })?))).await
}

async fn import_folder(Open(vault): Open, Json(body): Json<ImportFolder>) -> Result<Json<import::Report>> {
    import_from(vault, body.to, move || Source::folder(&body.folder)).await
}

async fn import_zip(Open(vault): Open, Query(to): Query<ImportTo>, body: Bytes) -> Result<Json<import::Report>> {
    import_from(vault, to, move || Source::zip(body.to_vec())).await
}

async fn import_texts(Open(vault): Open, Json(body): Json<ImportTexts>) -> Result<Json<import::Report>> {
    import_from(vault, body.to, move || Ok(Source::texts(body.notes))).await
}

// ---- Obsidian ----

async fn notes_target(Open(vault): Open) -> Result<Json<Value>> {
    blocking(move || {
        let last: Value = serde_json::from_str(&vault.setting("notes_last", "null")?)?;
        Ok(Json(json!({ "target": notes::Target::load(&vault)?, "found": notes::vaults(), "last": last })))
    })
    .await
}

async fn set_notes_target(Open(vault): Open, Json(mut target): Json<notes::Target>) -> Result<Json<Value>> {
    blocking(move || {
        target.folder = target.folder.trim().trim_matches('"').into();
        target.save(&vault)?;
        Ok(Json(json!({})))
    })
    .await
}

#[derive(Deserialize)]
struct WriteNotes {
    /// Without a notebook or pages: everything that the settings say.
    notebook: Option<i64>,
    #[serde(default)]
    pages: Vec<i64>,
    #[serde(default)]
    again: bool,
}

async fn write_notes(Open(vault): Open, Json(body): Json<WriteNotes>) -> Result<Json<notes::Report>> {
    blocking(move || {
        if body.notebook.is_none() && body.pages.is_empty() {
            return Ok(Json(notes::write_all(&vault, body.again)?));
        }
        let pages = vault.export_pages(body.notebook, &body.pages)?;
        if pages.is_empty() {
            return Err(Error::Bad("nothing_to_export"));
        }
        Ok(Json(notes::write(&vault, &notes::Target::load(&vault)?.folder, &pages, body.again)?))
    })
    .await
}

// ---- backup ----

fn is_backup(name: &str) -> bool {
    name.starts_with("Inkognize ") && name.ends_with(".zip") && !name.contains(['/', '\\', ':'])
}

async fn backups(State(app): Shared, _open: Open) -> Result<Json<Value>> {
    blocking(move || {
        let folder = app.backup_folder();
        let mut files = Vec::new();
        for entry in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if is_backup(&name) {
                files.push(json!({ "name": name, "size": entry.metadata()?.len() }));
            }
        }
        // The names start with the date.
        files.sort_by_key(|f| std::cmp::Reverse(f["name"].to_string()));
        let folder = std::path::absolute(&folder).unwrap_or(folder);
        Ok(Json(json!({ "now": *app.backup.lock().unwrap(), "folder": folder.to_string_lossy(), "files": files })))
    })
    .await
}

async fn start_backup(State(app): Shared, Open(vault): Open) -> Result<Json<Value>> {
    {
        let mut now = app.backup.lock().unwrap();
        if now.running {
            return Ok(Json(json!({})));
        }
        *now = Backup { running: true, ..Backup::default() };
    }
    let time = time::OffsetDateTime::now_local().unwrap_or_else(|_| time::OffsetDateTime::now_utc());
    let time = time.format(time::macros::format_description!("[year]-[month]-[day] [hour][minute][second]")).unwrap_or_default();
    let name = format!("Inkognize {time}.zip");
    std::thread::spawn(move || {
        let progress = |done, total| {
            let mut now = app.backup.lock().unwrap();
            (now.done, now.total) = (done, total);
        };
        let work = || backup::create(&vault, &app.dir, &app.backup_folder().join(&name), &progress);
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(work));
        if let Ok(Err(e)) = &result {
            eprintln!("backup: {e}");
        }
        let ok = matches!(result, Ok(Ok(())));
        *app.backup.lock().unwrap_or_else(|e| e.into_inner()) = Backup { failed: !ok, finished: ok.then_some(name), ..Backup::default() };
    });
    Ok(Json(json!({})))
}

async fn download_backup(State(app): Shared, _open: Open, Path(name): Path<String>) -> Result<Response> {
    if !is_backup(&name) {
        return Err(Error::NotFound);
    }
    let file = tokio::fs::File::open(app.backup_folder().join(&name)).await?;
    let size = file.metadata().await?.len();
    let headers = [
        (header::CONTENT_TYPE, "application/zip".to_string()),
        (header::CONTENT_LENGTH, size.to_string()),
        (header::CONTENT_DISPOSITION, format!("attachment; filename=\"{name}\"")),
    ];
    Ok((headers, Body::from_stream(ReaderStream::with_capacity(file, 256 * 1024))).into_response())
}

/// Only possible while there are no notes yet, like the setup itself.
async fn restore(State(app): Shared, body: Body) -> Result<Json<Value>> {
    if app.vault_path().exists() || app.dir.join("inkognize.db").exists() {
        return Err(Error::Bad("already_set_up"));
    }
    std::fs::create_dir_all(&app.dir)?;
    let part = app.dir.join(format!("upload-{}.part", hex(&random::<8>())));
    let receive = async {
        let stream = body.into_data_stream().map_err(std::io::Error::other);
        let mut file = tokio::fs::File::create(&part).await?;
        tokio::io::copy(&mut StreamReader::new(stream), &mut file).await?;
        file.sync_all().await
    };
    let received = receive.await;
    let from = part.clone();
    let result = blocking(move || {
        received?;
        let _one_at_a_time = app.login.lock().unwrap();
        backup::restore(&from, &app.dir).map_err(|e| {
            eprintln!("restore: {e}");
            Error::Bad("bad_backup")
        })
    })
    .await;
    let _ = std::fs::remove_file(&part);
    result.map(|files| Json(json!({ "files": files })))
}

// ---- settings ----

async fn settings(Open(vault): Open) -> Result<Json<Value>> {
    blocking(move || {
        let (ollama, comfy) = (worker::ollama(&vault)?, comfy(&vault)?);
        // Together, since each may take seconds to not answer.
        let (models, painter) = std::thread::scope(|s| {
            let painter = s.spawn(|| comfy.setup());
            (ollama.vision_models(), painter.join().unwrap_or(Err("comfy_failed")))
        });
        Ok(Json(json!({
            "ollama_url": vault.setting("ollama_url", worker::DEFAULT_URL)?,
            "code_model": vault.setting("code_model", worker::DEFAULT_MODEL)?,
            "text_model": vault.setting("text_model", worker::DEFAULT_MODEL)?,
            "comfy_url": vault.setting("comfy_url", paint::DEFAULT_URL)?,
            "painter": painter.as_ref().ok().map(|m| &*m.name),
            "painter_problem": painter.err(),
            "trash": vault.trash_count()?,
            "trash_days": vault.trash_days()?,
            "reachable": models.is_ok(),
            "models": models.unwrap_or_default(),
        })))
    })
    .await
}

#[derive(Deserialize)]
struct NewSettings {
    ollama_url: String,
    code_model: String,
    text_model: String,
    comfy_url: Option<String>,
}

async fn save_settings(Open(vault): Open, Json(new): Json<NewSettings>) -> Result<Json<Value>> {
    blocking(move || {
        let url = new.ollama_url.trim();
        let comfy = new.comfy_url.as_deref().map(str::trim);
        if [Some(url), comfy].into_iter().flatten().any(|u| !(u.starts_with("http://") || u.starts_with("https://"))) {
            return Err(Error::Bad("bad_address"));
        }
        if let Some(comfy) = comfy {
            vault.set_setting("comfy_url", comfy)?;
        }
        vault.set_setting("ollama_url", url)?;
        vault.set_setting("code_model", new.code_model.trim())?;
        vault.set_setting("text_model", new.text_model.trim())?;
        vault.retry_jobs()?;
        Ok(Json(json!({})))
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_is_found_among_other_programs_cookies() {
        let token = |cookies: &[&'static str]| {
            let mut headers = HeaderMap::new();
            for c in cookies {
                headers.append(header::COOKIE, HeaderValue::from_static(c));
            }
            session_token(&headers).map(String::from)
        };
        assert_eq!(token(&["other=1; ink=abc"]).as_deref(), Some("abc"));
        assert_eq!(token(&["other=1", "ink=abc"]).as_deref(), Some("abc"));
        assert_eq!(token(&["pink=1"]), None);
    }
}
