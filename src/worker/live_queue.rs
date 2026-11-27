use crate::{api::ServerOptions, files};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    io::Read,
    path::{Path, PathBuf},
};

pub type Changes = BTreeMap<String, String>;
const FILE: &str = "queued-game-options.json";
const MAX_BYTES: u64 = 64 * 1024;

/// Captured from the displayed setup, before the user clicks Save.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Selection {
    path: PathBuf,
    port: u16,
    pin: String,
}

impl Selection {
    pub fn from_config(config: &files::Config) -> Option<Self> {
        let pin = config.pins.get(&config.port)?;
        Some(Self {
            path: config.server.clone(),
            port: config.port,
            pin: pin.clone(),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    server: PathBuf,
    port: u16,
    pin: String,
    pub changes: Changes,
    // Disarm before any game mutation. Even a crash or failed HTTP response
    // cannot inadvertently reapply changes on a later automatic poll.
    pub armed: bool,
}

impl Record {
    pub fn new(config: &files::Config, selection: Selection, changes: Changes) -> Result<Self> {
        ensure!(
            Selection::from_config(config).as_ref() == Some(&selection),
            "The selected server changed. Reopen Game options."
        );
        validate(&changes)?;
        ensure!(
            files::ensure_plain(&selection.path)?.is_dir(),
            "Select an installed server"
        );
        ensure!(
            files::ensure_plain(&selection.path.join(files::SERVER_EXE))?.is_file(),
            "Select an installed server"
        );
        Ok(Self {
            server: selection
                .path
                .canonicalize()
                .context("Verify the selected installation")?,
            port: selection.port,
            pin: selection.pin,
            changes,
            armed: true,
        })
    }

    pub fn matches(&self, config: &files::Config) -> bool {
        config.port == self.port
            && config.pins.get(&config.port) == Some(&self.pin)
            && config
                .server
                .canonicalize()
                .is_ok_and(|path| files::same_path(&path, &self.server))
    }

    pub fn read(data: &Path) -> Result<Option<Self>> {
        let path = data.join(FILE);
        match fs::symlink_metadata(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e).context("Inspect queued game options"),
            Ok(_) => {}
        }
        let meta = files::ensure_plain(&path)?;
        ensure!(
            meta.is_file() && meta.len() <= MAX_BYTES,
            "Invalid queued game options file"
        );
        let mut bytes = Vec::new();
        fs::File::open(path)?
            .take(MAX_BYTES + 1)
            .read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() as u64 <= MAX_BYTES,
            "Invalid queued game options file"
        );
        let record: Option<Self> = serde_json::from_slice(&bytes)?;
        if let Some(record) = &record {
            ensure!(
                record.server.is_absolute() && record.port > 0,
                "Invalid queued server selection"
            );
            validate(&record.changes)?;
        }
        Ok(record)
    }

    pub fn write(record: Option<&Self>, data: &Path) -> Result<()> {
        files::atomic_json(&data.join(FILE), &record)
    }
}

fn validate(changes: &Changes) -> Result<()> {
    // Preserve the same strict allowlist as edit-now. Bound persisted storage
    // even if a numeric string is thousands of characters long.
    ensure!(
        changes.values().all(|value| value.len() <= 32),
        "A queued value is too long"
    );
    ensure!(
        !(changes.contains_key("FG.EnableSeasonalEvents")
            && changes.contains_key("FG.DisableSeasonalEvents")),
        "Queue only one seasonal-events setting"
    );
    crate::api::validate_server_option_patch(changes)
}

fn equivalent(key: &str, actual: &str, target: &str) -> bool {
    match key {
        "FG.AutosaveInterval" | "FG.ServerRestartTimeSlot" | "FG.NetworkQuality" => target
            .parse::<f64>()
            .ok()
            .is_some_and(|value| actual.parse::<f64>().ok() == Some(value)),
        _ => actual.eq_ignore_ascii_case(target),
    }
}

fn most_recent<'a>(options: &'a ServerOptions, key: &str) -> Option<&'a str> {
    options
        .pending_server_options
        .get(key)
        .or_else(|| options.server_options.get(key))
        .map(String::as_str)
}

/// Resolve against the authenticated game's advertised options. Never send
/// unknown, absent, or read-only keys, even when a newer game build is used.
pub fn verified_changes(record: &Record, options: &ServerOptions) -> Result<Changes> {
    validate(&record.changes)?;
    let mut changes = Changes::new();
    for (key, target) in &record.changes {
        let mut key = key.as_str();
        let mut target = target.as_str();
        if !options.server_options.contains_key(key) {
            key = match key {
                "FG.EnableSeasonalEvents" => "FG.DisableSeasonalEvents",
                "FG.DisableSeasonalEvents" => "FG.EnableSeasonalEvents",
                _ => key,
            };
            if matches!(key, "FG.EnableSeasonalEvents" | "FG.DisableSeasonalEvents") {
                target = if target.eq_ignore_ascii_case("true") {
                    "False"
                } else {
                    "True"
                };
            }
        }
        ensure!(
            options.server_options.contains_key(key),
            "The connected game build does not advertise {key}. No changes were sent."
        );
        if !most_recent(options, key).is_some_and(|value| equivalent(key, value, target)) {
            changes.insert(key.into(), target.into());
        }
    }
    Ok(changes)
}

pub fn confirmed(options: &ServerOptions, changes: &Changes) -> bool {
    changes.iter().all(|(key, target)| {
        most_recent(options, key).is_some_and(|actual| equivalent(key, actual, target))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(path: &Path) -> files::Config {
        fs::write(path.join(files::SERVER_EXE), b"test only").unwrap();
        let mut cfg = files::Config {
            server: path.to_owned(),
            port: 37567,
            ..Default::default()
        };
        cfg.pins.insert(cfg.port, "test fingerprint".into());
        cfg
    }

    #[test]
    fn queue_survives_reload_but_does_not_follow_root_port_or_trust_changes() -> Result<()> {
        let data = tempfile::tempdir()?;
        let install = tempfile::tempdir()?;
        let original = config(install.path());
        let mut record = Record::new(
            &original,
            Selection::from_config(&original).unwrap(),
            Changes::from([("FG.AutosaveInterval".into(), "25".into())]),
        )?;
        Record::write(Some(&record), data.path())?;
        assert!(Record::read(data.path())?.unwrap().matches(&original));
        record.armed = false;
        Record::write(Some(&record), data.path())?;
        assert_eq!(Record::read(data.path())?, Some(record.clone()));
        assert!(!record.matches(&files::Config {
            port: 37568,
            ..original.clone()
        }));
        let another = tempfile::tempdir()?;
        assert!(!record.matches(&config(another.path())));
        let mut changed = original;
        changed
            .pins
            .insert(changed.port, "different fingerprint".into());
        assert!(!record.matches(&changed));
        Record::write(None, data.path())?;
        assert!(Record::read(data.path())?.is_none());
        Ok(())
    }

    #[test]
    fn negotiated_options_consider_game_pending_values_and_stop_on_absent_keys() -> Result<()> {
        let install = tempfile::tempdir()?;
        let cfg = config(install.path());
        let mut record = Record::new(
            &cfg,
            Selection::from_config(&cfg).unwrap(),
            Changes::from([
                ("FG.AutosaveInterval".into(), "25".into()),
                ("FG.DisableSeasonalEvents".into(), "True".into()),
            ]),
        )?;
        let options = ServerOptions {
            server_options: BTreeMap::from([
                ("FG.AutosaveInterval".into(), "300".into()),
                ("FG.EnableSeasonalEvents".into(), "true".into()),
            ]),
            pending_server_options: BTreeMap::from([(
                "FG.AutosaveInterval".into(),
                "25.000".into(),
            )]),
        };
        let changes = verified_changes(&record, &options)?;
        assert_eq!(
            changes,
            Changes::from([("FG.EnableSeasonalEvents".into(), "False".into())])
        );
        assert!(!confirmed(&options, &changes));
        let mut accepted = options.clone();
        accepted
            .pending_server_options
            .insert("FG.EnableSeasonalEvents".into(), "false".into());
        assert!(confirmed(&accepted, &changes));
        record
            .changes
            .insert("FG.NetworkQuality".into(), "3".into());
        assert!(verified_changes(&record, &options).is_err());
        record.changes.insert("FG.Unknown".into(), "1".into());
        assert!(verified_changes(&record, &options).is_err());
        Ok(())
    }
}
