//! Typed local network configuration for the shipped Windows dedicated server.
//! Deliberately separate from Satisfactory's four live Network Quality presets.
use crate::files;
use anyhow::{Context, Result, bail, ensure};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

const MAX_CONFIG: u64 = 2 * 1024 * 1024;
const CONFIG_DIRS: &[&str] = &["FactoryGame", "Saved", "Config", "WindowsServer"];
const IP_DRIVER: &str = "/Script/OnlineSubsystemUtils.IpNetDriver";
const FACTORY_DRIVER: &str = "/Script/FactoryDedicatedServer.FGDSIpNetDriver";
const STEAM_DRIVER: &str = "/Script/SteamSockets.SteamSocketsNetDriver";
const EOS_DRIVER: &str = "/Script/SocketSubsystemEOS.NetDriverEOSBase";
const EPIC_DRIVER: &str = "/Script/SocketSubsystemEpic.EpicNetDriver";
const ENGINE: &str = "/Script/Engine.Engine";
const SAVE_SESSION: &str = "/Script/FactoryGame.FGSaveSession";
const DRIVERS: [&str; 7] = [
    FACTORY_DRIVER,
    IP_DRIVER,
    EPIC_DRIVER,
    ENGINE,
    SAVE_SESSION,
    STEAM_DRIVER,
    EOS_DRIVER,
];
const KEYS: [&str; 8] = [
    "NetServerMaxTickRate",
    "MaxInternetClientRate",
    "MaxClientRate",
    "LanServerMaxTickRate",
    "NetClientTicksPerSecond",
    "InitialConnectTimeout",
    "ConnectionTimeout",
    "mNumRotatingAutosaves",
];

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Patch {
    pub tick_rate: Option<u32>,
    pub internet_rate: Option<u32>,
    pub lan_rate: Option<u32>,
    pub initial_timeout: Option<u32>,
    pub connected_timeout: Option<u32>,
    pub rotating_autosaves: Option<u32>,
}

impl Patch {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            [
                self.tick_rate,
                self.internet_rate,
                self.lan_rate,
                self.initial_timeout,
                self.connected_timeout,
                self.rotating_autosaves
            ]
            .into_iter()
            .any(|n| n.is_some()),
            "Enter at least one change"
        );
        ensure!(
            self.tick_rate.is_none_or(|value| (1..=60).contains(&value)),
            "Enter a dedicated server tick cap from 1 to 60 ticks per second"
        );
        ensure!(
            [self.internet_rate, self.lan_rate]
                .into_iter()
                .flatten()
                .all(|value| (10_000..=10_000_000).contains(&value)),
            "Enter a per-player rate from 10 to 10,000 kB/s"
        );
        ensure!(
            [self.initial_timeout, self.connected_timeout]
                .into_iter()
                .flatten()
                .all(|n| (5..=300).contains(&n)),
            "Choose connection timeouts from 5 to 300 seconds"
        );
        ensure!(
            self.rotating_autosaves
                .is_none_or(|n| (1..=20).contains(&n)),
            "Choose 1 to 20 rolling auto-saves"
        );
        Ok(())
    }

    fn values(&self, driver: usize) -> [Option<u32>; KEYS.len()] {
        let section = DRIVERS[driver];
        if section == ENGINE {
            return [None, None, None, None, self.tick_rate, None, None, None];
        }
        if section == SAVE_SESSION {
            return [
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                self.rotating_autosaves,
            ];
        }
        let timeouts = matches!(section, FACTORY_DRIVER | IP_DRIVER);
        [
            self.tick_rate,
            (section != EPIC_DRIVER)
                .then_some(self.internet_rate)
                .flatten(),
            (section != EPIC_DRIVER).then_some(self.lan_rate).flatten(),
            matches!(section, FACTORY_DRIVER | IP_DRIVER | EPIC_DRIVER)
                .then_some(self.tick_rate)
                .flatten(),
            None,
            timeouts.then_some(self.initial_timeout).flatten(),
            timeouts.then_some(self.connected_timeout).flatten(),
            None,
        ]
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snapshot {
    pub revision: String,
    pub tick_rate: Option<u32>,
    pub internet_rate: Option<u32>,
    pub lan_rate: Option<u32>,
    pub initial_timeout: Option<u32>,
    pub connected_timeout: Option<u32>,
    pub rotating_autosaves: Option<u32>,
    pub mixed: bool,
}

pub struct Applied {
    pub snapshot: Snapshot,
    pub backup: Option<PathBuf>,
    pub changed: bool,
}

fn optional_plain(path: &Path) -> Result<Option<fs::Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(Some(files::ensure_plain(path)?)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn location(root: &Path, create: bool) -> Result<PathBuf> {
    ensure!(
        files::ensure_plain(root)?.is_dir(),
        "Choose a normal local server installation"
    );
    ensure!(
        files::ensure_plain(&root.join(files::SERVER_EXE))?.is_file(),
        "A supported FactoryServer installation is required"
    );
    let mut parent = root.to_path_buf();
    for name in CONFIG_DIRS {
        parent.push(name);
        match optional_plain(&parent)? {
            Some(metadata) => ensure!(
                metadata.is_dir(),
                "The server config location is not a directory"
            ),
            None if create => fs::create_dir(&parent)?,
            None => (),
        }
    }
    Ok(parent.join("Engine.ini"))
}

fn contents(path: &Path) -> Result<Option<Vec<u8>>> {
    let Some(metadata) = optional_plain(path)? else {
        return Ok(None);
    };
    ensure!(
        metadata.is_file() && metadata.len() <= MAX_CONFIG,
        "Engine.ini is not a small regular file"
    );
    let mut bytes = Vec::new();
    File::open(path)?
        .take(MAX_CONFIG + 1)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= MAX_CONFIG, "Engine.ini is too large");
    Ok(Some(bytes))
}

#[derive(Clone, Copy)]
enum Encoding {
    Utf8,
    Utf8Bom,
    Utf16Le,
    Utf16Be,
}

fn decode(raw: &[u8]) -> Result<(String, Encoding)> {
    if let Some(without_bom) = raw.strip_prefix(&[0xef, 0xbb, 0xbf]) {
        return Ok((
            std::str::from_utf8(without_bom)?.to_owned(),
            Encoding::Utf8Bom,
        ));
    }
    for (marker, encoding) in [
        ([0xff, 0xfe], Encoding::Utf16Le),
        ([0xfe, 0xff], Encoding::Utf16Be),
    ] {
        if let Some(without_bom) = raw.strip_prefix(&marker) {
            ensure!(without_bom.len() % 2 == 0, "Invalid UTF-16 in Engine.ini");
            let words = without_bom
                .as_chunks::<2>()
                .0
                .iter()
                .copied()
                .map(|pair| match encoding {
                    Encoding::Utf16Le => u16::from_le_bytes(pair),
                    _ => u16::from_be_bytes(pair),
                })
                .collect::<Vec<_>>();
            return Ok((String::from_utf16(&words)?, encoding));
        }
    }
    let text = std::str::from_utf8(raw).context(
        "Engine.ini is not UTF-8 or BOM-marked UTF-16; use a compatible text format before editing",
    )?;
    ensure!(
        !text.contains('\0'),
        "Engine.ini contains unexpected null bytes"
    );
    Ok((text.to_owned(), Encoding::Utf8))
}

fn encode(text: String, encoding: Encoding) -> Vec<u8> {
    match encoding {
        Encoding::Utf8 => text.into_bytes(),
        Encoding::Utf8Bom => [vec![0xef, 0xbb, 0xbf], text.into_bytes()].concat(),
        Encoding::Utf16Le | Encoding::Utf16Be => {
            let mut buffer = match encoding {
                Encoding::Utf16Le => vec![0xff, 0xfe],
                _ => vec![0xfe, 0xff],
            };
            for word in text.encode_utf16() {
                buffer.extend(match encoding {
                    Encoding::Utf16Le => word.to_le_bytes(),
                    _ => word.to_be_bytes(),
                });
            }
            buffer
        }
    }
}

fn revision(path: &Path, raw: Option<&[u8]>) -> String {
    let mut hasher = Sha256::new();
    hasher.update(path.as_os_str().as_encoded_bytes());
    hasher.update([0, u8::from(raw.is_some())]);
    if let Some(bytes) = raw {
        hasher.update(bytes);
    }
    format!("{:x}", hasher.finalize())
}

fn section_name(line: &str) -> Option<&str> {
    let line = line.trim_start().strip_prefix('[')?;
    let (name, tail) = line.split_once(']')?;
    let tail = tail.trim();
    (tail.is_empty() || tail.starts_with([';', '#'])).then(|| name.trim())
}

fn driver_index(name: &str) -> Option<usize> {
    DRIVERS
        .iter()
        .position(|driver| driver.eq_ignore_ascii_case(name))
}

fn line_key(line: &str) -> Option<(usize, usize)> {
    let (key, _) = line.split_once('=')?;
    let index = KEYS
        .iter()
        .position(|wanted| wanted.eq_ignore_ascii_case(key.trim()))?;
    Some((index, key.len() + 1))
}

fn display_values(text: &str) -> ([Option<u32>; 6], bool) {
    let mut by_driver = [[None; KEYS.len()]; DRIVERS.len()];
    let mut location = None;
    let mut mixed = false;
    for line in text.lines() {
        if let Some(section) = section_name(line) {
            location = driver_index(section);
        } else if let Some(indices) = location.zip(line_key(line)) {
            let (driver, (key, start)) = indices;
            let token = line[start..]
                .split([';', '#'])
                .next()
                .unwrap_or_default()
                .trim();
            let number = if matches!(key, 5 | 6) {
                let (whole, fraction) = token.split_once('.').unwrap_or((token, ""));
                fraction
                    .chars()
                    .all(|c| c == '0')
                    .then(|| whole.parse::<u32>().ok())
                    .flatten()
            } else {
                token.parse::<u32>().ok()
            };
            let previous = &mut by_driver[driver][key];
            mixed |= previous.is_some() && *previous != number || number.is_none();
            *previous = number;
        }
    }
    let values = [0, 1, 2, 5, 6, 7].map(|index| {
        let mut values = by_driver.iter().filter_map(|driver| driver[index]).chain(
            by_driver
                .iter()
                .flat_map(|driver| [driver[3], driver[4]])
                .flatten()
                .filter(move |_| index == 0),
        );
        let first = values.next();
        mixed |= values.any(|value| Some(value) != first);
        first
    });
    (values, mixed)
}

fn snapshot(path: &Path, raw: Option<&[u8]>) -> Result<Snapshot> {
    let (text, _) = decode(raw.unwrap_or_default())?;
    let (
        [
            tick_rate,
            internet_rate,
            lan_rate,
            initial_timeout,
            connected_timeout,
            rotating_autosaves,
        ],
        mixed,
    ) = display_values(&text);
    Ok(Snapshot {
        revision: revision(path, raw),
        tick_rate,
        internet_rate,
        lan_rate,
        initial_timeout,
        connected_timeout,
        rotating_autosaves,
        mixed,
    })
}

pub fn read(root: &Path) -> Result<Snapshot> {
    let path = location(root, false)?;
    let bytes = contents(&path)?;
    snapshot(&path, bytes.as_deref())
}

fn scalar(key: usize, value: u32) -> String {
    if matches!(key, 5 | 6) {
        format!("{value}.0")
    } else {
        value.to_string()
    }
}

fn write_assignments(text: &str, patch: &Patch) -> Result<String> {
    let lines: Vec<_> = text.split_inclusive('\n').collect();
    let newline = if text.is_empty() || text.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let mut seen = [[false; KEYS.len()]; DRIVERS.len()];
    let mut end = [None; DRIVERS.len()];
    let mut section = None;
    let mut changed_lines = Vec::with_capacity(lines.len());
    for (index, line) in lines.iter().enumerate() {
        if let Some(name) = section_name(line) {
            if let Some(previous) = section {
                end[previous] = Some(index);
            }
            section = driver_index(name);
        } else if let Some(driver) = section {
            let pending_values = patch.values(driver);
            // UE array edit operators don't apply to these scalar options. Do not
            // reinterpret existing files that use them on an edited key.
            if let Some((key, _)) = line.split_once('=') {
                let key = key.trim();
                if let Some(rest) = key.strip_prefix(['+', '-', '.', '!']) {
                    ensure!(
                        KEYS.iter()
                            .zip(pending_values)
                            .all(|(name, set)| set.is_none()
                                || !name.eq_ignore_ascii_case(rest.trim())),
                        "Engine.ini uses a special directive for a changed setting. Review the file first."
                    );
                }
            }
            if let Some((key, start)) = line_key(line)
                && let Some(value) = pending_values[key]
            {
                seen[driver][key] = true;
                let raw_value = &line[start..];
                let marker = raw_value
                    .find([';', '#', '\r', '\n'])
                    .unwrap_or(raw_value.len());
                let width = &raw_value[..marker];
                let leading = width.len() - width.trim_start().len();
                let content_end = width.trim_end().len().max(leading);
                let value = scalar(key, value);
                let replaced = format!(
                    "{}{value}{}",
                    &line[..start + leading],
                    &raw_value[content_end..]
                );
                changed_lines.push(replaced);
                continue;
            }
        }
        changed_lines.push((*line).to_owned());
    }
    if let Some(previous) = section {
        end[previous] = Some(lines.len());
    }
    let mut output = String::with_capacity(text.len() + 650);
    fn ensure_break(output: &mut String, ending: &str) {
        if !output.is_empty() && !output.ends_with('\n') {
            output.push_str(ending);
        }
    }
    for index in 0..=changed_lines.len() {
        for driver in 0..DRIVERS.len() {
            if end[driver] == Some(index) {
                for (key, value) in patch.values(driver).into_iter().enumerate() {
                    if let Some(value) = value.filter(|_| !seen[driver][key]) {
                        ensure_break(&mut output, newline);
                        output.push_str(&format!("{}={}{newline}", KEYS[key], scalar(key, value)));
                    }
                }
            }
        }
        if let Some(line) = changed_lines.get(index) {
            output.push_str(line);
        }
    }
    // Write the dedicated driver and the stock drivers/settings documented for
    // tick caps. Update optional legacy Steam/EOS sections only if present.
    for (driver, section) in DRIVERS.iter().enumerate().take(5) {
        if end[driver].is_none() && patch.values(driver).into_iter().any(|n| n.is_some()) {
            ensure_break(&mut output, newline);
            if !output.is_empty() {
                output.push_str(newline);
            }
            output.push_str(&format!("[{section}]{newline}"));
            for (key, value) in patch.values(driver).into_iter().enumerate() {
                if let Some(value) = value {
                    output.push_str(&format!("{}={}{newline}", KEYS[key], scalar(key, value)));
                }
            }
        }
    }
    Ok(output)
}

pub fn apply(
    root: &Path,
    patch: &Patch,
    expected: &str,
    mut guard: impl FnMut() -> Result<()>,
) -> Result<Applied> {
    patch.validate()?;
    guard()?;
    let path = location(root, false)?;
    let before = contents(&path)?;
    ensure!(
        revision(&path, before.as_deref()) == expected,
        "Engine.ini changed since review. Read it again before applying."
    );
    let (text, encoding) = decode(before.as_deref().unwrap_or_default())?;
    let after = encode(write_assignments(&text, patch)?, encoding);
    ensure!(
        after.len() as u64 <= MAX_CONFIG,
        "Updated Engine.ini exceeds the size limit"
    );
    if before.as_deref() == Some(&after) {
        return Ok(Applied {
            snapshot: snapshot(&path, before.as_deref())?,
            backup: None,
            changed: false,
        });
    }

    let path = location(root, true)?;
    let parent = path.parent().context("Engine.ini folder")?;
    let mut pending = tempfile::Builder::new()
        .prefix(".satishost-engine-")
        .tempfile_in(parent)?;
    pending.write_all(&after)?;
    pending.as_file().sync_all()?;

    let backup = if let Some(bytes) = &before {
        let mut backup = tempfile::Builder::new()
            .prefix("Engine.ini.satishost-before-")
            .suffix(".bak")
            .tempfile_in(parent)?;
        backup.write_all(bytes)?;
        backup.as_file().sync_all()?;
        Some(backup.keep()?.1)
    } else {
        None
    };
    guard()?;
    let rechecked = location(root, false)?;
    if rechecked != path || contents(&rechecked)? != before {
        bail!("Engine.ini changed during approval. It was not replaced. Read it again.");
    }
    pending
        .persist(&path)
        .context("Publish updated Engine.ini")?;
    Ok(Applied {
        snapshot: snapshot(&path, Some(&after))?,
        backup,
        changed: true,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_root() -> Result<tempfile::TempDir> {
        let dir = tempfile::tempdir()?;
        fs::write(dir.path().join(files::SERVER_EXE), [])?;
        Ok(dir)
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "Reads actual FactoryServer Engine.ini and verifies a separately disposable copy; requires SATISHOST_NETWORK_SOURCE"]
    fn rehearses_an_existing_windows_server_configuration_without_editing_it() -> Result<()> {
        let root = PathBuf::from(
            std::env::var_os("SATISHOST_NETWORK_SOURCE")
                .context("Specify a read-only server root")?,
        );
        let engine = location(&root, false)?;
        let raw = contents(&engine)?.context("No existing Engine.ini")?;
        let original = read(&root)?;
        println!(
            "Existing requested settings: ticks {:?}, internet {:?} B/s, general/LAN {:?} B/s",
            original.tick_rate, original.internet_rate, original.lan_rate
        );

        let target = fake_root()?;
        let target_ini = location(target.path(), true)?;
        fs::write(&target_ini, &raw)?;
        let copy = read(target.path())?;
        assert_ne!(copy.revision, original.revision);
        assert_eq!(copy.tick_rate, original.tick_rate);
        let written = apply(
            target.path(),
            &Patch {
                tick_rate: Some(37),
                internet_rate: Some(240_500),
                ..Patch::default()
            },
            &copy.revision,
            || Ok(()),
        )?;
        assert_eq!(written.snapshot.tick_rate, Some(37));
        assert_eq!(written.snapshot.internet_rate, Some(240_500));
        assert_eq!(written.snapshot.lan_rate, original.lan_rate);
        assert_eq!(fs::read(written.backup.context("Missing backup")?)?, raw);
        assert_eq!(
            fs::read(engine)?,
            raw,
            "original production Engine.ini unexpectedly changed"
        );
        Ok(())
    }
    #[test]
    fn edits_only_known_scalars_and_preserves_backup_bom_comments_and_untouched_rates() -> Result<()>
    {
        let root = fake_root()?;
        let ini = location(root.path(), true)?;
        let original = concat!(
            "; user settings\r\n",
            "[/Script/Engine.Player]\r\nConfiguredLanSpeed=340000\r\n",
            "[/Script/OnlineSubsystemUtils.IpNetDriver]\r\n",
            "  NetServerMaxTickRate = 90  ; original cap\r\n",
            "MaxInternetClientRate=300000\r\nMaxClientRate=300000\r\n",
            "[/Script/SteamSockets.SteamSocketsNetDriver]\r\nNetServerMaxTickRate=90\r\n",
            "[Other]\r\nKeep=0088"
        );
        let before = encode(original.to_owned(), Encoding::Utf16Le);
        fs::write(&ini, &before)?;
        let seen = read(root.path())?;
        assert_eq!(seen.tick_rate, Some(90));
        assert_eq!(seen.lan_rate, Some(300000));
        let result = apply(
            root.path(),
            &Patch {
                tick_rate: Some(45),
                lan_rate: Some(640_000),
                ..Patch::default()
            },
            &seen.revision,
            || Ok(()),
        )?;
        assert!(result.changed);
        assert_eq!(fs::read(result.backup.unwrap())?, before);
        assert_eq!(result.snapshot.lan_rate, Some(640000));
        let raw = fs::read(ini)?;
        assert!(raw.starts_with(&[0xff, 0xfe]));
        let (after, _) = decode(&raw)?;
        assert!(after.contains("  NetServerMaxTickRate = 45  ; original cap\r\n"));
        assert!(after.contains("ConfiguredLanSpeed=340000\r\n"));
        assert!(after.contains("[Other]\r\nKeep=0088\r\n"));
        assert!(after.contains("MaxInternetClientRate=300000\r\n"));
        assert!(after.contains("[/Script/FactoryDedicatedServer.FGDSIpNetDriver]\r\n"));
        assert!(!after.replace("\r\n", "").contains('\n'));
        Ok(())
    }

    #[test]
    fn offline_rotating_saves_and_timeouts_round_trip_and_keep_other_options() -> Result<()> {
        let input =
            "[/Script/OnlineSubsystemUtils.IpNetDriver]\nConnectionTimeout=38.0 ; keep\nOther=Y\n";
        let patch = Patch {
            rotating_autosaves: Some(7),
            initial_timeout: Some(40),
            connected_timeout: Some(55),
            ..Patch::default()
        };
        let output = write_assignments(input, &patch)?;
        assert!(output.contains("ConnectionTimeout=55.0 ; keep"));
        assert!(output.contains("InitialConnectTimeout=40.0"));
        assert!(output.contains("Other=Y"));
        assert!(output.contains("mNumRotatingAutosaves=7"));
        assert!(!output.contains("NetServerMaxTickRate"));
        let observed = snapshot(Path::new("Engine.ini"), Some(output.as_bytes()))?;
        assert_eq!(
            (
                observed.initial_timeout,
                observed.connected_timeout,
                observed.rotating_autosaves
            ),
            (Some(40), Some(55), Some(7))
        );
        assert_eq!(write_assignments(&output, &patch)?, output);
        assert!(
            Patch {
                connected_timeout: Some(0),
                ..Patch::default()
            }
            .validate()
            .is_err()
        );
        assert!(
            Patch {
                rotating_autosaves: Some(21),
                ..Patch::default()
            }
            .validate()
            .is_err()
        );
        Ok(())
    }

    #[test]
    fn stale_and_running_guards_never_replace_config() -> Result<()> {
        let root = fake_root()?;
        let ini = location(root.path(), true)?;
        fs::write(&ini, "First=true")?;
        let seen = read(root.path())?;
        fs::write(&ini, "Later=true")?;
        let patch = Patch {
            tick_rate: Some(55),
            ..Patch::default()
        };
        assert!(apply(root.path(), &patch, &seen.revision, || Ok(())).is_err());
        let seen = read(root.path())?;
        let mut call = 0;
        assert!(
            apply(root.path(), &patch, &seen.revision, || {
                call += 1;
                ensure!(call < 2, "server started before publishing");
                Ok(())
            })
            .is_err()
        );
        assert_eq!(fs::read_to_string(&ini)?, "Later=true");
        assert_eq!(call, 2);
        Ok(())
    }

    #[test]
    fn missing_engine_ini_can_be_created_intentionally_and_read_has_no_side_effects() -> Result<()>
    {
        let root = fake_root()?;
        let seen = read(root.path())?;
        assert_eq!(seen.tick_rate, None);
        assert!(!root.path().join("FactoryGame").exists());
        let patch = Patch {
            tick_rate: Some(30),
            internet_rate: Some(80_000),
            ..Patch::default()
        };
        let made = apply(root.path(), &patch, &seen.revision, || Ok(()))?;
        assert!(made.changed);
        assert!(made.backup.is_none());
        assert_eq!(made.snapshot.tick_rate, Some(30));
        assert_eq!(made.snapshot.internet_rate, Some(80_000));
        let again = apply(root.path(), &patch, &made.snapshot.revision, || Ok(()))?;
        assert!(!again.changed);
        assert!(again.backup.is_none());
        Ok(())
    }

    #[test]
    fn tick_cap_updates_all_documented_sections_without_touching_unrelated_settings() -> Result<()>
    {
        let original = "[/Script/Engine.Engine]\nNetClientTicksPerSecond=30 ; keep\nOther=9\n";
        let patch = Patch {
            tick_rate: Some(60),
            ..Patch::default()
        };
        let edited = write_assignments(original, &patch)?;
        for section in [IP_DRIVER, EPIC_DRIVER] {
            assert!(edited.contains(&format!(
                "[{section}]\nNetServerMaxTickRate=60\nLanServerMaxTickRate=60\n"
            )));
        }
        assert!(
            edited
                .contains("[/Script/Engine.Engine]\nNetClientTicksPerSecond=60 ; keep\nOther=9\n")
        );
        assert_eq!(write_assignments(&edited, &patch)?, edited);
        Ok(())
    }
    #[test]
    fn inconsistent_driver_configs_are_disclosed_and_scalar_directives_fail_safely() -> Result<()> {
        let text = format!(
            "[{IP_DRIVER}]\nNetServerMaxTickRate=45\n[{FACTORY_DRIVER}]\nNetServerMaxTickRate=60\n"
        );
        let mut values = snapshot(Path::new("Engine.ini"), Some(text.as_bytes()))?;
        assert_eq!(values.tick_rate, Some(60));
        assert!(values.mixed);
        let patch = Patch {
            tick_rate: Some(60),
            ..Patch::default()
        };
        let changed = write_assignments(&text, &patch)?;
        values = snapshot(Path::new("Engine.ini"), Some(changed.as_bytes()))?;
        assert!(!values.mixed);
        assert_eq!(values.tick_rate, Some(60));
        assert!(
            write_assignments(
                &format!("[{IP_DRIVER}]\n!NetServerMaxTickRate=Clear\n"),
                &patch
            )
            .is_err()
        );
        assert!(
            Patch {
                tick_rate: Some(0),
                ..Patch::default()
            }
            .validate()
            .is_err()
        );
        assert!(
            Patch {
                lan_rate: Some(1000),
                ..Patch::default()
            }
            .validate()
            .is_err()
        );
        Ok(())
    }
}
