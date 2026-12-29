use std::{
    net::{SocketAddr, TcpListener},
    path::{Path, PathBuf},
    process::ExitCode,
    sync::Arc,
    time::Duration,
};

use axum_server::{Handle, tls_rustls::RustlsConfig};
use inkognize::{
    backup,
    config::Config,
    probe,
    reader::Ollama,
    start::{self, Running},
    tls, web, worker,
};

const HELP: &str = "\
Inkognize: files photographed notebook pages in the right notebook.

  inkognize
      Start the app and open it in the browser. The notes are in the folder
      `data` next to the program, the settings in `config.txt`.

  inkognize [--data FOLDER] [--config FILE] [--listen ADDRESS:PORT]
            [--https ADDRESS:PORT] [--no-browser]
      --listen is for this computer. Default: 127.0.0.1:7420
      --https is for other devices, encrypted. Default: 0.0.0.0:7443, or none
      with --listen or with `other_devices = false` in the settings
      --no-browser only starts the app. --listen does so too

  inkognize restore BACKUP [--data FOLDER]
      Unpack a backup. The folder must not hold notes yet.

  inkognize probe FOLDER [--model NAME] [--ollama URL] [--save FOLDER]
      Measure how well codes are read. Name each photo after its code:
      A01-12.jpg, \"A01-12 dark.jpg\", \"none 3.jpg\", A01-12+A01-13.jpg
";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let option = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        print!("{HELP}");
        return ExitCode::SUCCESS;
    }
    let home = start::home();
    let data = option("--data").map_or_else(|| home.join("data"), PathBuf::from);
    let result = if args.first().is_some_and(|a| a == "probe") {
        let Some(folder) = args.get(1) else {
            eprint!("{HELP}");
            return ExitCode::FAILURE;
        };
        let url = option("--ollama").unwrap_or_else(|| worker::DEFAULT_URL.into());
        let model = option("--model").unwrap_or_else(|| worker::DEFAULT_MODEL.into());
        let save = option("--save").map(PathBuf::from);
        probe::run(folder.as_ref(), &Ollama::new(&url, &model), save.as_deref())
    } else if args.first().is_some_and(|a| a == "restore") {
        let Some(from) = args.get(1) else {
            eprint!("{HELP}");
            return ExitCode::FAILURE;
        };
        backup::restore(from.as_ref(), &data).map(|n| println!("Restored {n} files to {}. Your password is the same as before.", data.display()))
    } else {
        let config = option("--config").map(PathBuf::from).unwrap_or_else(|| {
            let path = home.join("config.txt");
            start::write_config(&path);
            path
        });
        app(data, &home, &config, option("--listen"), option("--https"), !args.iter().any(|a| a == "--no-browser"))
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("Error: {e}");
            start::wait_if_own_window();
            ExitCode::FAILURE
        }
    }
}

fn app(data: PathBuf, home: &Path, config: &Path, listen: Option<String>, https: Option<String>, browser: bool) -> Result<(), String> {
    let mut config = Config::load(config)?;
    // A folder without a drive is next to the program, also after a move.
    config.backup_folder = config.backup_folder.map(|folder| home.join(folder));
    let simple = listen.is_none();
    let listen = listen.unwrap_or_else(|| "127.0.0.1:7420".into());
    let url = format!("http://{listen}");
    let bound = match bind(&listen) {
        Ok(bound) => bound,
        Err(e) => {
            return match if simple { start::running(&url, &data) } else { Running::No } {
                Running::Here => {
                    println!("Inkognize is already running at {url}");
                    if browser {
                        start::open_browser(&url);
                    }
                    Ok(())
                }
                Running::Elsewhere => Err(format!(
                    "Another Inkognize is open on this computer, with the notes of a different folder.\nClose it first, then start this one again. The notes of this one are in {}",
                    data.display()
                )),
                Running::No => Err(e),
            };
        }
    };
    let https = https.or_else(|| (simple && config.other_devices).then(|| "0.0.0.0:7443".into()));
    serve(data, config, bound, https, simple && browser)
}

#[tokio::main]
async fn serve(data: PathBuf, config: Config, (listener, address): (TcpListener, SocketAddr), https: Option<String>, browser: bool) -> Result<(), String> {
    // Everything that can fail comes before the first message.
    let normal = config.normal_security;
    let app = web::App::new(data.clone(), config);
    // Before the certificate, which is written to the same folder.
    start::claim(&data, app.run())?;
    let secure = match https {
        Some(https) => {
            let (listener, address) = bind(&https)?;
            let identity = tls::identity(&data)?;
            let pem = identity.pem.into_bytes();
            let tls = RustlsConfig::from_pem(pem.clone(), pem).await.map_err(|e| format!("certificate: {e}"))?;
            Some((listener, address, tls, identity.fingerprint))
        }
        None => None,
    };

    for run in [web::run_cleaner, web::run_reader] {
        let app = Arc::clone(&app);
        std::thread::spawn(move || run(&app));
    }

    let handle = Handle::new();
    tokio::spawn({
        let (handle, app) = (handle.clone(), Arc::clone(&app));
        async move {
            tokio::select! {
                () = asked_to_stop() => {}
                () = app.quit_asked() => {}
            }
            // Windows allows five seconds after its window was closed.
            let close = tokio::task::spawn_blocking(move || {
                app.close();
                start::unclaim(&data);
            });
            let _ = tokio::time::timeout(Duration::from_secs(3), close).await;
            handle.graceful_shutdown(Some(Duration::from_millis(700)));
            tokio::time::sleep(Duration::from_secs(1)).await;
            // Whatever still runs starts again next time.
            std::process::exit(0);
        }
    });

    if !normal {
        println!("TESTING: password rules, waits and the automatic lock are off. See config.txt");
    }
    println!("Inkognize is running at http://{address}");
    println!("  The notes are in {}", std::path::absolute(&app.dir).unwrap_or(app.dir.clone()).display());
    println!("  Keep this window open. Close it to stop, also before removing a thumb drive.");
    if browser {
        // The port is open already, so the browser at most waits a moment.
        start::open_browser(&format!("http://{address}"));
    }
    if !address.ip().is_loopback() {
        println!("Warning: this address is not encrypted. Use --https for other devices.");
    }
    let plain = axum_server::from_tcp(listener)
        .map_err(|e| e.to_string())?
        .handle(handle.clone())
        .serve(web::router(Arc::clone(&app)).into_make_service());
    let Some((listener, address, tls, fingerprint)) = secure else {
        return plain.await.map_err(|e| e.to_string());
    };

    let shown = if address.ip().is_unspecified() { tls::lan_address().unwrap_or(address.ip()) } else { address.ip() };
    println!("On your phone, same network: https://{}", SocketAddr::new(shown, address.port()));
    println!("  The browser warns once, because this PC made the certificate itself.");
    println!("  Its SHA-256 fingerprint: {fingerprint}");
    let encrypted = axum_server::from_tcp_rustls(listener, tls)
        .map_err(|e| e.to_string())?
        .handle(handle)
        .serve(web::https_router(app).into_make_service());
    tokio::try_join!(plain, encrypted).map(|_| ()).map_err(|e| e.to_string())
}

/// Ctrl+C, or the window was closed.
async fn asked_to_stop() {
    #[cfg(windows)]
    {
        use tokio::signal::windows::{ctrl_close, ctrl_shutdown};
        if let (Ok(mut close), Ok(mut shutdown)) = (ctrl_close(), ctrl_shutdown()) {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = close.recv() => {}
                _ = shutdown.recv() => {}
            }
            return;
        }
    }
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        if let (Ok(mut hangup), Ok(mut end)) = (signal(SignalKind::hangup()), signal(SignalKind::terminate())) {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = hangup.recv() => {}
                _ = end.recv() => {}
            }
            return;
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}

fn bind(address: &str) -> Result<(TcpListener, SocketAddr), String> {
    let wanted: SocketAddr = address.parse().map_err(|_| format!("{address} is not an address and port"))?;
    let listener = TcpListener::bind(wanted).map_err(|e| format!("{address}: {e}"))?;
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    Ok((listener, wanted))
}
