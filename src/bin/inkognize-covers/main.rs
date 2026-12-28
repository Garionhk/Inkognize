//! Inkognize Covers: paints notebook covers with ComfyUI. A program of its own,
//! which never touches the notes.

mod shop;
mod workflow;

use std::{net::Ipv4Addr, path::PathBuf, process::ExitCode, sync::Arc, time::Duration};

use axum::{
    Json, Router,
    body::Bytes,
    extract::{DefaultBodyLimit, Path, Request, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{delete, get, post},
};
use inkognize::{
    paint::{BANNER, CALM, COVER, Comfy, FRIEZE, STYLE},
    start,
};
use serde_json::{Value, json};

use shop::{Order, Part, Settings, Shop};

const HELP: &str = "\
Inkognize Covers: paints notebook covers with ComfyUI.

  inkognize-covers [--data FOLDER] [--port NUMBER] [--other-devices] [--no-browser]
      Start it and open it in the browser. Covers are kept in the folder
      `covers` next to the program.
      --port            Default: 7430
      --other-devices   Phones and other computers in the network can open it
                        too. There is no password. Default: this computer only
";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        print!("{HELP}");
        return ExitCode::SUCCESS;
    }
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("Error: {e}");
            start::wait_if_own_window();
            ExitCode::FAILURE
        }
    }
}

#[tokio::main]
async fn run(args: &[String]) -> Result<(), String> {
    let option = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1));
    let has = |name: &str| args.iter().any(|a| a == name);
    let port: u16 = option("--port").map_or(Ok(7430), |p| p.parse()).map_err(|_| "--port needs a number")?;
    let home = std::env::current_exe().ok().and_then(|p| Some(p.parent()?.to_owned())).unwrap_or_default();
    let dir = option("--data").map_or_else(|| home.join("covers"), PathBuf::from);
    let url = format!("http://127.0.0.1:{port}");
    let address = if has("--other-devices") { Ipv4Addr::UNSPECIFIED } else { Ipv4Addr::LOCALHOST };
    let listener = match tokio::net::TcpListener::bind((address, port)).await {
        Ok(listener) => listener,
        Err(_) if already_running(&url).await => {
            println!("Inkognize Covers is already running at {url}");
            start::open_browser(&url);
            return Ok(());
        }
        Err(e) => return Err(format!("port {port}: {e}")),
    };
    let shop = Arc::new(Shop::open(dir)?);
    std::thread::spawn({
        let shop = shop.clone();
        move || shop.work()
    });
    println!("Inkognize Covers is running at {url}");
    println!("  Keep this window open. Close it to stop.");
    if has("--other-devices") {
        println!("  Other devices in the network can open it too, at this computer's address and port {port}.");
    }
    if !has("--no-browser") {
        start::open_browser(&url);
    }
    axum::serve(listener, router(shop)).await.map_err(|e| e.to_string())
}

async fn already_running(url: &str) -> bool {
    let url = format!("{url}/api/state");
    let ask = move || {
        let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(3))).proxy(None).build().into();
        agent.get(url).call().and_then(|mut r| r.body_mut().read_json::<Value>()).is_ok_and(|v| v["covers"].is_array())
    };
    tokio::task::spawn_blocking(ask).await.unwrap_or(false)
}

type Shared = State<Arc<Shop>>;

/// A key the page translates.
struct Refused(StatusCode, &'static str);

impl IntoResponse for Refused {
    fn into_response(self) -> Response {
        (self.0, Json(json!({ "error": self.1 }))).into_response()
    }
}

impl From<&'static str> for Refused {
    fn from(key: &'static str) -> Self {
        Self(StatusCode::BAD_REQUEST, key)
    }
}

type Answer = Result<Json<Value>, Refused>;

fn router(shop: Arc<Shop>) -> Router {
    macro_rules! file {
        ($mime:literal, $path:literal) => {
            get(async || ([(header::CONTENT_TYPE, $mime), (header::CACHE_CONTROL, "no-cache")], &include_bytes!($path)[..]))
        };
    }
    Router::new()
        .route("/", file!("text/html; charset=utf-8", "../../../web/covers/index.html"))
        .route("/app.js", file!("text/javascript; charset=utf-8", "../../../web/covers/app.js"))
        .route("/text.js", file!("text/javascript; charset=utf-8", "../../../web/covers/text.js"))
        .route("/covers.css", file!("text/css; charset=utf-8", "../../../web/covers/covers.css"))
        // The same look as Inkognize.
        .route("/style.css", file!("text/css; charset=utf-8", "../../../web/style.css"))
        .route("/icon.svg", file!("image/svg+xml", "../../../web/icon.svg"))
        .route("/banner.webp", file!("image/webp", "../../../web/art/work-wide.webp"))
        .route("/api/state", get(state))
        .route("/api/comfy", get(comfy))
        .route("/api/settings", post(save_settings))
        .route("/api/paint", post(paint))
        .route("/api/jobs/{id}", delete(drop_job).post(retry_job))
        .route("/api/covers/{id}", delete(delete_cover))
        .route("/api/covers/{id}/again", post(again))
        .route("/api/workflows/{name}", post(add_workflow).delete(delete_workflow))
        .route("/pictures/{name}", get(picture))
        .layer(DefaultBodyLimit::max(8 << 20))
        .layer(middleware::from_fn(protect))
        .with_state(shop)
}

/// Other websites must not reach this through the browser, neither directly nor
/// under a name of theirs that points to this computer.
async fn protect(request: Request, next: Next) -> Response {
    let safe = matches!(*request.method(), Method::GET | Method::HEAD);
    if !own_name(request.headers()) || !safe && !request.headers().contains_key("x-inkognize") {
        return StatusCode::FORBIDDEN.into_response();
    }
    let mut response = next.run(request).await;
    let mut set = |name, value| response.headers_mut().insert(name, HeaderValue::from_static(value));
    set(
        "content-security-policy",
        "default-src 'self'; img-src 'self' blob: data:; object-src 'none'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'",
    );
    set("x-content-type-options", "nosniff");
    set("referrer-policy", "no-referrer");
    response
}

/// An address in numbers, or a name only the local network can give.
fn own_name(headers: &HeaderMap) -> bool {
    let host = headers.get(header::HOST).and_then(|h| h.to_str().ok()).unwrap_or_default();
    let name = if host.starts_with('[') { return true } else { host.split(':').next().unwrap_or_default().to_lowercase() };
    !name.is_empty() && (name.parse::<Ipv4Addr>().is_ok() || !name.contains('.') || name.ends_with(".local"))
}

async fn state(State(shop): Shared) -> Json<Value> {
    Json(shop.state())
}

/// What ComfyUI offers. May take seconds, if it doesn't answer.
async fn comfy(State(shop): Shared) -> Json<Value> {
    let url = shop.settings().comfy_url;
    let shelf = tokio::task::spawn_blocking(move || Comfy::new(&url).shelf()).await.unwrap_or(Err("comfy_failed"));
    let words = json!({ "calm": CALM, "ending": STYLE, "banner_ending": FRIEZE, "cover": COVER, "banner": BANNER });
    Json(match shelf {
        Ok(shelf) => json!({ "setups": shelf.setups(), "shelf": shelf, "defaults": words }),
        Err(problem) => json!({ "problem": problem, "defaults": words }),
    })
}

async fn save_settings(State(shop): Shared, Json(new): Json<Settings>) -> Answer {
    shop.change_settings(new)?;
    Ok(Json(json!({})))
}

async fn paint(State(shop): Shared, Json(orders): Json<Vec<Order>>) -> Answer {
    shop.add(orders)?;
    Ok(Json(json!({})))
}

async fn drop_job(State(shop): Shared, Path(id): Path<u64>) -> Json<Value> {
    shop.drop_job(id);
    Json(json!({}))
}

async fn retry_job(State(shop): Shared, Path(id): Path<u64>) -> Json<Value> {
    shop.retry(id);
    Json(json!({}))
}

async fn again(State(shop): Shared, Path(id): Path<u64>, Json(part): Json<Part>) -> Answer {
    shop.again(id, part)?;
    Ok(Json(json!({})))
}

async fn delete_cover(State(shop): Shared, Path(id): Path<u64>) -> Answer {
    shop.delete(id).ok_or(Refused(StatusCode::NOT_FOUND, "not_found"))?;
    Ok(Json(json!({})))
}

async fn add_workflow(State(shop): Shared, Path(name): Path<String>, body: Bytes) -> Answer {
    let found = shop.add_workflow(&name, &body)?;
    Ok(Json(json!(found)))
}

async fn delete_workflow(State(shop): Shared, Path(name): Path<String>) -> Answer {
    shop.delete_workflow(&name)?;
    Ok(Json(json!({})))
}

async fn picture(State(shop): Shared, Path(name): Path<String>) -> Response {
    match shop.picture(&name) {
        // A banner may be painted again under the same name.
        Some(bytes) => ([(header::CONTENT_TYPE, "image/jpeg"), (header::CACHE_CONTROL, "no-cache")], bytes).into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_local_names_are_answered() {
        let ok = |host: &'static str| own_name(&HeaderMap::from_iter([(header::HOST, HeaderValue::from_static(host))]));
        assert!(ok("127.0.0.1:7430") && ok("localhost:7430") && ok("192.168.1.20:7430") && ok("desk.local") && ok("[::1]:7430"));
        assert!(!ok("evil.example.com:7430") && !ok("127.0.0.1.evil.com") && !ok(""));
    }
}
