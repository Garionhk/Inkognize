//! The settings file: one `name = value` per line.

use std::{
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    /// Password rules, waits after wrong passwords, and the automatic lock.
    pub normal_security: bool,
    /// Phones and other computers on the network can open the app.
    pub other_devices: bool,
    /// Where backups go. By default `backups`, next to the data folder.
    pub backup_folder: Option<PathBuf>,
}

impl Default for Config {
    fn default() -> Self {
        Self { normal_security: true, other_devices: true, backup_folder: None }
    }
}

impl Config {
    /// Without a file, everything is on. A mistake in the file is an error, so
    /// that a typing error never changes the protection silently.
    pub fn load(path: &Path) -> Result<Self, String> {
        match fs::read_to_string(path) {
            Ok(text) => Self::parse(&text).map_err(|e| format!("{}: {e}", path.display())),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }

    fn parse(text: &str) -> Result<Self, String> {
        let mut config = Self::default();
        // Notepad may put an invisible mark at the start.
        for (n, line) in text.trim_start_matches('\u{feff}').lines().enumerate() {
            let line = line.split('#').next().unwrap_or_default().trim();
            if line.is_empty() {
                continue;
            }
            let (name, value) = line.split_once('=').ok_or_else(|| format!("line {}: write `name = value`", n + 1))?;
            let (name, value) = (name.trim(), value.trim());
            let choice = || value.to_ascii_lowercase().parse().map_err(|_| format!("line {}: write `{name} = true` or `false`", n + 1));
            match name {
                "normal_security" => config.normal_security = choice()?,
                "other_devices" => config.other_devices = choice()?,
                "backup_folder" if !value.is_empty() => config.backup_folder = Some(value.trim_matches('"').into()),
                "backup_folder" => {}
                _ => return Err(format!("line {}: unknown setting", n + 1)),
            }
        }
        Ok(config)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_clear_false_turns_protection_off() {
        let on = |text| Config::parse(text).map(|c| c.normal_security);
        assert_eq!(on(""), Ok(true));
        assert_eq!(on("# normal_security = false"), Ok(true));
        assert_eq!(on("\u{feff}normal_security = TRUE # yes\r\n"), Ok(true));
        assert_eq!(on("normal_security=False"), Ok(false));
        let folder = Config::parse("backup_folder = E:\\My backups").unwrap().backup_folder;
        assert_eq!(folder, Some("E:\\My backups".into()));
        assert_eq!(Config::parse(include_str!("config-default.txt")), Ok(Config::default()));
        assert!(!Config::parse("other_devices = false").unwrap().other_devices);
        assert!(on("normal_security = 0").is_err());
        assert!(on("normal_securty = false").is_err());
    }
}
