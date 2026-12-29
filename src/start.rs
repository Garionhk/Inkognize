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
/// that everything moves together, for example on a thumb drive. It is never
/// silently another one.
pub fn home() -> PathBuf {
    let current = env::current_dir().unwrap_or_default();
    let own = env::current_exe().ok().and_then(|p| Some(p.parent()?.to_owned()));
    choose(own, current)
}

fn choose(own: Option<PathBuf>, current: PathBuf) -> PathBuf {
    match own {
        // Cargo's build folder may be deleted at any time.
        Some(own) if own.join("data").join("vault.json").exists() || !own.ends_with("release") && !own.ends_with("debug") => own,
        _ => current,
    }
}

/// The file in the data folder that says which running program uses it.
const RUNNING: &str = "running";

/// Leave a mark in the data folder. This also finds out whether anything can be
/// written there, before the user has typed a password.
pub fn claim(data: &Path, run: &str) -> Result<(), String> {
    fs::create_dir_all(data).and_then(|()| fs::write(data.join(RUNNING), run)).map_err(|e| {
        format!("Inkognize keeps everything next to the program, but cannot write to {} ({e}).\nMove its folder to a place where files can be changed, or remove the write protection of the drive.", data.display())
    })
}

pub fn unclaim(data: &Path) {
    let _ = fs::remove_file(data.join(RUNNING));
}

/// Write the settings file with its explanations, if there is none. Without
/// it the same settings apply, so a failure doesn't matter.
pub fn write_config(path: &Path) {
    if !path.exists() {
        let text = if cfg!(windows) { CONFIG.replace("\r\n", "\n").replace('\n', "\r\n") } else { CONFIG.to_owned() };
        let _ = fs::write(path, text);
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Running {
    No,
    /// With the notes of this data folder.
    Here,
    /// With other notes, for example those on the PC while this is a thumb drive.
    Elsewhere,
}

/// Whether Inkognize itself answers at this address, and with which notes.
pub fn running(url: &str, data: &Path) -> Running {
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(3))).proxy(None).build().into();
    let state = agent.get(format!("{url}/api/state")).call().and_then(|mut r| r.body_mut().read_json::<serde_json::Value>());
    match state {
        Ok(s) if s["ready"].is_boolean() && s["recovery"].is_string() => {
            let mark = fs::read_to_string(data.join(RUNNING)).ok();
            if mark.is_some() && s["run"].as_str() == mark.as_deref() { Running::Here } else { Running::Elsewhere }
        }
        _ => Running::No,
    }
}

pub fn open_browser(url: &str) {
    let (program, args): (_, &[&str]) = if cfg!(windows) {
        ("rundll32", &["url.dll,FileProtocolHandler"])
    } else if cfg!(target_os = "macos") {
        ("open", &[])
    } else {
        ("xdg-open", &[])
    };
    // A browser started from here would keep our folder in use, and Windows would not eject the drive.
    let started = Command::new(program).current_dir(env::temp_dir()).args(args).arg(url).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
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
        // Notes elsewhere are never opened by accident.
        fs::create_dir_all(project.join("data")).unwrap();
        fs::write(project.join("data").join("vault.json"), "{}").unwrap();
        assert_eq!(from(&app, &project), app);
        // The mark comes and goes, and a place that can't be written to is an error.
        claim(&app.join("data"), "abc").unwrap();
        assert_eq!(fs::read_to_string(app.join("data").join(RUNNING)).unwrap(), "abc");
        unclaim(&app.join("data"));
        assert!(!app.join("data").join(RUNNING).exists());
        assert!(claim(&project.join("data").join("vault.json"), "abc").is_err());
        fs::remove_dir_all(&dir).unwrap();
    }
}
