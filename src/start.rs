//! Starting with a double-click: where the notes are, the browser, and a
//! window that stays open when something is wrong.

use std::{
    env, fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};

const CONFIG: &str = include_str!("config-default.txt");

/// The folder with `data`, `backups` and `config.txt`: the program's own, so
/// that everything moves together.
pub fn home() -> PathBuf {
    let current = env::current_dir().unwrap_or_default();
    let own = env::current_exe().ok().and_then(|p| Some(p.parent()?.to_owned()));
    choose(own, current)
}

fn choose(own: Option<PathBuf>, current: PathBuf) -> PathBuf {
    let has_notes = |dir: &Path| dir.join("data").join("vault.json").exists();
    match own {
        Some(own) if has_notes(&own) => own,
        // Cargo's build folder may be deleted at any time.
        Some(own) if !has_notes(&current) && !own.ends_with("release") && !own.ends_with("debug") => own,
        _ => current,
    }
}

/// Write the settings file with its explanations, if there is none. Without
/// it the same settings apply, so a failure doesn't matter.
pub fn write_config(path: &Path) {
    if !path.exists() {
        let text = if cfg!(windows) { CONFIG.replace("\r\n", "\n").replace('\n', "\r\n") } else { CONFIG.to_owned() };
        let _ = fs::write(path, text);
    }
}

/// Whether Inkognize itself answers at this address.
pub fn is_running(url: &str) -> bool {
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(3))).proxy(None).build().into();
    let state = agent.get(format!("{url}/api/state")).call().and_then(|mut r| r.body_mut().read_json::<serde_json::Value>());
    state.is_ok_and(|s| s["ready"].is_boolean() && s["recovery"].is_string())
}

pub fn open_browser(url: &str) {
    let (program, args): (_, &[&str]) = if cfg!(windows) {
        ("rundll32", &["url.dll,FileProtocolHandler"])
    } else if cfg!(target_os = "macos") {
        ("open", &[])
    } else {
        ("xdg-open", &[])
    };
    let started = Command::new(program).args(args).arg(url).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
    if started.is_err() {
        println!("Open {url} in your browser.");
    }
}

/// After a double-click, Windows closes the window together with the program,
/// and nobody could read the error.
pub fn wait_if_own_window() {
    #[cfg(windows)]
    {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetConsoleProcessList(list: *mut u32, count: u32) -> u32;
        }
        let mut list = [0u32; 2];
        // SAFETY: the list has room for the announced two entries.
        if unsafe { GetConsoleProcessList(list.as_mut_ptr(), 2) } == 1 {
            eprintln!("\nPress Enter to close this window.");
            let _ = std::io::stdin().read_line(&mut String::new());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_are_next_to_the_program() {
        let dir = env::temp_dir().join(format!("inkognize-start-{}", std::process::id()));
        let (app, build, project) = (dir.join("app"), dir.join("target").join("release"), dir.join("project"));
        for d in [&app, &build, &project] {
            fs::create_dir_all(d).unwrap();
        }
        let from = |own: &Path, current: &Path| choose(Some(own.to_owned()), current.to_owned());
        // A Mac starts it in the home folder.
        assert_eq!(from(&app, &project), app);
        assert_eq!(from(&build, &project), project);
        // Existing notes are found from the folder they are in.
        fs::create_dir_all(project.join("data")).unwrap();
        fs::write(project.join("data").join("vault.json"), "{}").unwrap();
        assert_eq!(from(&app, &project), project);
        fs::create_dir_all(app.join("data")).unwrap();
        fs::write(app.join("data").join("vault.json"), "{}").unwrap();
        assert_eq!(from(&app, &project), app);
        fs::remove_dir_all(&dir).unwrap();
    }
}
