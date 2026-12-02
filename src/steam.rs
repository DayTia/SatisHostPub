use crate::files::{
    self, APP_ID, Config, Install, atomic_json, copy_tree, ensure_plain, inspect, tree_size,
};
use crate::mod_staging::control as mod_control;
use crate::process::{Log, Tail, capture, hidden_command};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

const GIB: u64 = 1024 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Branch {
    pub build: String,
    pub password_required: bool,
}

pub type Branches = BTreeMap<String, Branch>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Executable {
    pub path: PathBuf,
    pub overridden: bool,
    pub file: std::result::Result<FileStamp, String>,
}

impl Executable {
    // For the in-memory UI preview only; this path is never executed.
    pub(crate) fn preview() -> Self {
        Self {
            path: PathBuf::from(r"C:\SatisHost Preview\SteamCMD\steamcmd.exe"),
            overridden: false,
            file: Ok(FileStamp { size: 0, modified: None }),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileStamp {
    size: u64,
    modified: Option<SystemTime>,
}

#[derive(Clone, Debug, Default)]
pub enum Check {
    #[default]
    Unchecked,
    Running,
    Verified,
    Failed(String),
}

#[cfg(debug_assertions)]
pub static QA_MANAGED_ONLY: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

pub fn discover(data: &Path, override_path: Option<&Path>) -> Option<Executable> {
    #[cfg(debug_assertions)]
    if QA_MANAGED_ONLY.load(std::sync::atomic::Ordering::Relaxed) {
        return select(
            override_path,
            std::iter::once(data.join("steamcmd/steamcmd.exe")),
        );
    }
    let app_copy = data.join("steamcmd/steamcmd.exe");
    if files::managed_root_for_data(data).is_some() {
        return select(override_path, std::iter::once(app_copy));
    }
    let search_path = std::env::var_os("PATH").unwrap_or_default();
    let on_path = std::env::split_paths(&search_path)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join("steamcmd.exe"));
    let program_folders = ["ProgramFiles", "ProgramFiles(x86)"]
        .into_iter()
        .filter_map(std::env::var_os)
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join("steamcmd/steamcmd.exe"));
    let system_drive = std::env::var_os("SystemDrive").and_then(|mut drive| {
        drive.push(r"\steamcmd\steamcmd.exe");
        let path = PathBuf::from(drive);
        path.is_absolute().then_some(path)
    });
    select(
        override_path,
        std::iter::once(app_copy)
            .chain(on_path)
            .chain(program_folders)
            .chain(system_drive),
    )
}

fn select(
    override_path: Option<&Path>,
    candidates: impl IntoIterator<Item = PathBuf>,
) -> Option<Executable> {
    let inspect = |path: PathBuf, overridden| Executable {
        file: validate_executable(&path).map_err(|error| format!("{error:#}")),
        path,
        overridden,
    };
    if let Some(path) = override_path {
        return Some(inspect(path.to_path_buf(), true));
    }
    let mut first_invalid = None;
    for path in candidates {
        if matches!(fs::metadata(&path), Err(error) if error.kind() == std::io::ErrorKind::NotFound)
        {
            continue;
        }
        let found = inspect(path, false);
        if found.file.is_ok() {
            return Some(found);
        }
        first_invalid.get_or_insert(found);
    }
    first_invalid
}

fn validate_executable(path: &Path) -> Result<FileStamp> {
    ensure!(
        path.is_absolute()
            && path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("exe")),
        "Choose an absolute path to a Windows .exe file"
    );
    let meta = fs::metadata(path).context("Cannot find or access the SteamCMD file")?;
    ensure!(meta.is_file(), "The selected path is a folder");
    let mut file = fs::File::open(path).context("Cannot read the SteamCMD file")?;
    let mut dos = [0; 64];
    let mut pe = [0; 26];
    let invalid = "The selected file does not have a valid Windows executable header";
    file.read_exact(&mut dos).context(invalid)?;
    let offset = u64::from(u32::from_le_bytes(dos[60..64].try_into()?));
    ensure!(
        &dos[..2] == b"MZ" && offset >= 64 && offset + 26 <= meta.len(),
        "{invalid}"
    );
    file.seek(SeekFrom::Start(offset)).context(invalid)?;
    file.read_exact(&mut pe).context(invalid)?;
    let optional_size = u64::from(u16::from_le_bytes(pe[20..22].try_into()?));
    let flags = u16::from_le_bytes(pe[22..24].try_into()?);
    let magic = u16::from_le_bytes(pe[24..26].try_into()?);
    ensure!(
        &pe[..4] == b"PE\0\0"
            && flags & 0x2002 == 2
            && matches!(magic, 0x10b | 0x20b)
            && optional_size >= 2
            && offset + 24 + optional_size <= meta.len(),
        "{invalid}"
    );
    Ok(FileStamp {
        size: meta.len(),
        modified: meta.modified().ok(),
    })
}

fn exit_failure(code: Option<i32>) -> String {
    match code.map(|code| code as u32) {
        Some(0xC000_00FD) => "SteamCMD crashed with a Windows stack overflow (0xC00000FD). Select a fresh Valve copy in a separate folder.".into(),
        Some(code) => format!("SteamCMD exited with code {code} (0x{code:08X}). See the console for details."),
        None => "SteamCMD stopped before completing the command. See the console for details.".into(),
    }
}

#[derive(Debug)]
pub struct ProcessExit(Option<i32>);

impl std::fmt::Display for ProcessExit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&exit_failure(self.0))
    }
}

impl std::error::Error for ProcessExit {}

fn leaf<'a>(
    object: &'a keyvalues_parser::Obj<'a>,
    key: &str,
) -> Option<&'a keyvalues_parser::Value<'a>> {
    object.get(key)?.first()
}

fn parse_branches(output: &str) -> Result<Branches> {
    // Use actual byte offsets because SteamCMD uses CRLF on Windows.
    let app_key = format!("\"{APP_ID}\"");
    let start = output
        .split_inclusive('\n')
        .scan(0, |offset, line| {
            let start = *offset;
            *offset += line.len();
            Some((start, line))
        })
        .find_map(|(start, line)| (line.trim() == app_key).then_some(start))
        .context("SteamCMD did not return dedicated-server app metadata")?;
    let tail = &output[start..];
    let mut end = 0;
    let mut depth = 0i32;
    for line in tail.split_inclusive('\n') {
        end += line.len();
        match line.trim() {
            "{" => depth += 1,
            "}" => {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
            _ => {}
        }
    }
    let app = keyvalues_parser::parse(&tail[..end])
        .map(keyvalues_parser::Vdf::from)
        .context("Read Steam branch metadata")?;
    let depot = leaf(app.value.get_obj().context("Missing app fields")?, "depots")
        .and_then(|value| value.get_obj())
        .context("Missing Steam depots")?;
    let branches = leaf(depot, "branches")
        .and_then(|value| value.get_obj())
        .context("Missing Steam branches")?;
    let result: Branches = branches
        .iter()
        .filter_map(|(name, values)| {
            let object = values.first()?.get_obj()?;
            let build = leaf(object, "buildid")?.get_str()?;
            if name.is_empty()
                || !name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
                || build.is_empty()
                || !build.bytes().all(|b| b.is_ascii_digit())
            {
                return None;
            }
            Some((
                name.to_string(),
                Branch {
                    build: build.to_string(),
                    password_required: leaf(object, "pwdrequired")
                        .and_then(|value| value.get_str())
                        == Some("1"),
                },
            ))
        })
        .collect();
    ensure!(
        result.contains_key("public"),
        "Steam metadata did not contain a public build"
    );
    Ok(result)
}

pub fn target<'a>(config: &Config, branches: &'a Branches) -> Result<&'a Branch> {
    let name = config.beta.as_deref().unwrap_or("public");
    let branch = branches
        .get(name)
        .with_context(|| format!("Steam did not report the {name} branch"))?;
    ensure!(
        !branch.password_required,
        "This Steam branch requires a password and is unavailable"
    );
    Ok(branch)
}

fn app_update_args(staging: &Path, beta: Option<&str>) -> Vec<OsString> {
    vec![
        "+force_install_dir".into(),
        staging.as_os_str().into(),
        "+login".into(),
        "anonymous".into(),
        "+app_update".into(),
        APP_ID.into(),
        "-beta".into(),
        beta.unwrap_or("public").into(),
        "+quit".into(),
    ]
}

/// SteamCMD redraws progress with a bare CR. Forward each complete record as
/// soon as it arrives, treating CRLF as one boundary and preserving multiline VDF.
fn read_steam_output(mut source: impl Read, mut line: impl FnMut(&str)) -> io::Result<String> {
    const OUTPUT_LIMIT: usize = 16 * 1024 * 1024;
    const RECORD_LIMIT: usize = 64 * 1024;
    let mut input = [0; 8192];
    let mut record = Vec::new();
    let mut output = String::new();
    let mut forward = |record: &mut Vec<u8>| {
        if record.is_empty() {
            return;
        }
        let value = String::from_utf8_lossy(record);
        line(&value);
        if output.len().saturating_add(value.len()).saturating_add(1) <= OUTPUT_LIMIT {
            output.push_str(&value);
            output.push('\n');
        }
        record.clear();
    };
    loop {
        let size = match source.read(&mut input) {
            Ok(0) => break,
            Ok(size) => size,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        for &byte in &input[..size] {
            if matches!(byte, b'\r' | b'\n') {
                forward(&mut record);
            } else if record.len() < RECORD_LIMIT {
                record.push(byte);
            }
        }
    }
    forward(&mut record);
    Ok(output)
}

fn execute(path: &Path, args: &[OsString], timeout: Duration, log: &Log) -> Result<String> {
    validate_executable(path)?;
    let cwd = path.parent().context("SteamCMD has no parent folder")?;
    let mut steam_errors = Tail::from_current_end(cwd.join("logs/stderr.txt"));
    let mut child = hidden_command(path)
        .current_dir(cwd)
        .args(args)
        .spawn()
        .context("Start SteamCMD")?;
    let stdout = child.stdout.take().context("SteamCMD stdout unavailable")?;
    let activity = std::sync::Arc::new(std::sync::Mutex::new(Instant::now()));
    let out = {
        let log = log.clone();
        let activity = activity.clone();
        std::thread::spawn(move || {
            read_steam_output(stdout, |line| {
                *activity.lock().unwrap() = Instant::now();
                log.add("STEAM OUT", line);
            })
        })
    };
    if let Some(stderr) = child.stderr.take() {
        capture(stderr, "STEAM ERR", log.clone());
    }
    let started = Instant::now();
    let mut exited_at = None;
    let mut noted_activity = None;
    let status = loop {
        // SteamCMD can redirect stderr internally after the inherited pipe is open.
        let _ = steam_errors.poll(log, "STEAM FILE ERR");
        if let Some(status) = child.try_wait()? {
            if !status.success() || out.is_finished() {
                break status;
            }
            let exited = exited_at.get_or_insert_with(Instant::now);
            ensure!(
                exited.elapsed() < Duration::from_secs(8),
                "SteamCMD exited, but its output did not close. Check Logs and retry from Updates; the active installation was not switched."
            );
        }
        let last = *activity.lock().unwrap();
        if last.elapsed() >= Duration::from_secs(45) && noted_activity != Some(last) {
            noted_activity = Some(last);
            log.add(
                "HUB",
                "SteamCMD is still running; no new progress has been reported.",
            );
        }
        if started.elapsed() >= timeout {
            let _ = child.kill();
            let _ = child.wait();
            bail!("SteamCMD timed out. The active installation was not switched.");
        }
        std::thread::sleep(Duration::from_millis(150));
    };
    let _ = steam_errors.poll(log, "STEAM FILE ERR");
    if !status.success() {
        return Err(ProcessExit(status.code()).into());
    }
    let output = out
        .join()
        .map_err(|_| anyhow::anyhow!("SteamCMD stdout reader stopped"))??;
    Ok(output)
}

pub fn check(path: &Path, log: &Log) -> Result<Branches> {
    let args = [
        "+login",
        "anonymous",
        "+app_info_update",
        "1",
        "+app_info_print",
        APP_ID,
        "+quit",
    ]
    .map(OsString::from);
    let output = execute(path, &args, Duration::from_secs(120), log)?;
    parse_branches(&output).context("SteamCMD ran, but the branch check did not complete")
}

#[derive(Clone, Debug)]
pub struct Snapshot {
    pub id: String,
    pub install: Install,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Journal {
    staged: String,
    outgoing: String,
}

pub struct Store {
    base: PathBuf,
}

impl Store {
    pub fn for_root(root: &Path) -> Result<Self> {
        let parent = root.parent().context("Install path has no parent")?;
        let name = root
            .file_name()
            .context("Install path has no folder name")?;
        let base = parent.join(format!(".{}.satishost", name.to_string_lossy()));
        if base.exists() {
            ensure!(
                ensure_plain(&base)?.is_dir(),
                "Maintenance path is not a folder"
            );
        }
        Ok(Self { base })
    }

    fn snapshots_dir(&self) -> PathBuf {
        self.base.join("versions")
    }
    fn journal(&self) -> PathBuf {
        self.base.join("swap.json")
    }

    pub fn interrupted(&self) -> bool {
        self.journal().exists()
    }

    pub fn snapshots(&self) -> Result<Vec<Snapshot>> {
        let mut result = Vec::new();
        let path = self.snapshots_dir();
        if !path.exists() {
            return Ok(result);
        }
        ensure!(
            ensure_plain(&path)?.is_dir(),
            "Snapshot path is not a folder"
        );
        for entry in fs::read_dir(path)? {
            let entry = entry?;
            let id = entry.file_name().to_string_lossy().into_owned();
            if valid_id(&id, "version-")
                && ensure_plain(&entry.path()).is_ok_and(|meta| meta.is_dir())
            {
                let install = inspect(&entry.path());
                if steam_ready(&install) {
                    result.push(Snapshot { id, install });
                }
            }
        }
        result.sort_by(|a, b| b.id.cmp(&a.id));
        Ok(result)
    }

    pub fn recover(&self, root: &Path, guard: &mut impl FnMut() -> Result<()>) -> Result<()> {
        guard()?;
        let record: Journal = serde_json::from_slice(&fs::read(self.journal())?)
            .context("Read maintenance journal")?;
        ensure!(
            valid_id(&record.staged, "stage-") && valid_id(&record.outgoing, "version-"),
            "Invalid maintenance journal"
        );
        let previous = self.snapshots_dir().join(record.outgoing);
        let staged = self.base.join(record.staged);
        if root.exists() {
            ensure!(
                ensure_plain(root)?.is_dir(),
                "Inspect active installation before recovery"
            );
            if previous.exists() {
                ensure!(
                    steam_ready(&inspect(root)) && !staged.exists(),
                    "Ambiguous maintenance state. Inspect the journal and both folders."
                );
            }
        } else {
            ensure!(
                ensure_plain(&self.snapshots_dir())?.is_dir(),
                "Snapshot path is not a folder"
            );
            ensure!(
                ensure_plain(&previous)?.is_dir() && steam_ready(&inspect(&previous)),
                "No complete outgoing version was found. Inspect the journal."
            );
            fs::rename(previous, root).context("Restore outgoing installation")?;
        }
        fs::remove_file(self.journal()).context("Clear maintenance journal")?;
        Ok(())
    }

    pub fn update(
        &self,
        data: &Path,
        config: &Config,
        executable: &Path,
        expected: &Branch,
        log: &Log,
        mut guard: impl FnMut() -> Result<()>,
    ) -> Result<()> {
        guard()?;
        validate_executable(executable)?;
        ensure!(
            !self.interrupted(),
            "Recover the interrupted maintenance swap first"
        );
        let root = &config.server;
        let existing = inspect(root);
        let old_size = if root.exists() {
            let meta = ensure_plain(root)?;
            ensure!(meta.is_dir(), "The installation path is not a folder");
            ensure!(
                steam_ready(&existing) || fs::read_dir(root)?.next().is_none(),
                "Choose an empty folder or a complete Steam-managed app 1690800 installation"
            );
            tree_size(root)?
        } else {
            0
        };
        let reserve = if old_size == 0 {
            32 * GIB
        } else {
            old_size.saturating_mul(2).saturating_add(2 * GIB)
        };
        self.check_space(root, reserve.saturating_add(data_size(config)?))?;
        let mod_receipt = mod_control::maintenance_receipt(root)?;
        let staged = self.stage()?;
        if root.exists() {
            log.add("HUB", "Copying the current installation to Steam staging");
            copy_tree(root, staged.path())?;
        }
        guard()?;
        if existing.present {
            let _ = self.backup(config, log)?;
        }
        log.add(
            "HUB",
            format!(
                "SteamCMD target build {} · {}",
                expected.build,
                config.beta.as_deref().unwrap_or("public")
            ),
        );
        let output = execute(
            executable,
            &app_update_args(staged.path(), config.beta.as_deref()),
            Duration::from_secs(60 * 60),
            log,
        )?;
        log.add("HUB", "Checking the downloaded server files");
        let installed = inspect(staged.path());
        let branch = config.beta.as_deref().unwrap_or("public");
        ensure!(
            output
                .to_ascii_lowercase()
                .contains("success! app '1690800' fully installed")
                && steam_ready(&installed)
                && installed.build.as_deref() == Some(&expected.build)
                && installed.branch.as_deref() == Some(branch),
            "SteamCMD did not confirm the expected build and branch. Check the console and refresh Steam metadata."
        );
        guard()?;
        ensure!(
            inspect(root).build == existing.build,
            "The active Steam build changed during maintenance"
        );
        ensure!(
            mod_control::maintenance_receipt(root)? == mod_receipt
                && mod_control::maintenance_receipt(staged.path())? == mod_receipt,
            "Steam staging changed controlled mod packages or their state. The current installation was kept."
        );
        if files::managed_root_for_data(data).is_some() {
            ensure!(
                crate::process::native_server_exe(staged.path()).is_some(),
                "Steam did not provide the native dedicated-server executable. The download was not activated."
            );
        }
        guard()?;
        if existing.present {
            crate::server_ownership::refresh(data, root, staged.path())?;
        } else {
            crate::server_ownership::claim(data, root, staged.path())?;
        }
        if root.exists() && !existing.present {
            ensure!(
                fs::read_dir(root)?.next().is_none(),
                "The install folder is no longer empty"
            );
            fs::remove_dir(root)?;
        }
        self.activate(root, staged)?;
        log.add(
            "HUB",
            format!("Active Steam build is now {}", expected.build),
        );
        Ok(())
    }

    pub fn delete_snapshot(&self, config: &Config, id: &str, build: &str, log: &Log) -> Result<()> {
        ensure!(!self.interrupted(), "Recover the interrupted maintenance swap first");
        ensure!(valid_id(id, "version-"), "Invalid snapshot name");
        let versions = self.snapshots_dir();
        ensure!(ensure_plain(&self.base)?.is_dir() && ensure_plain(&versions)?.is_dir(),
            "Snapshot storage is not a regular directory");
        let target = versions.join(id);
        ensure!(ensure_plain(&target)?.is_dir(), "Snapshot is not a regular directory");
        let current = inspect(&target);
        ensure!(steam_ready(&current) && current.build.as_deref() == Some(build),
            "The selected snapshot changed; refresh before deleting");
        let target_path = fs::canonicalize(&target)?;
        for (_, selected) in data_roots(config) {
            if let Ok(selected) = fs::canonicalize(selected) {
                ensure!(!selected.starts_with(&target_path), "Current saved data is inside this snapshot");
            }
        }
        // Reject linked descendants before inspecting or deleting a version.
        let _ = tree_size(&target)?;
        let paths = ["FactoryGame/Saved", "FactoryGame/Configs"];
        if paths.iter().any(|name| target.join(name).exists()) {
            let backups = self.base.join("data");
            fs::create_dir_all(&backups)?;
            ensure!(ensure_plain(&backups)?.is_dir(), "Backup path is not a regular directory");
            let stash = tempfile::Builder::new().prefix("backup-").tempdir_in(&backups)?;
            for name in paths {
                let saved = target.join(name);
                if saved.exists() {
                    copy_tree(&saved, &stash.path().join(saved.file_name().unwrap()))?;
                }
            }
            let archived = backups.join(format!("snapshot-data-{id}-{}", timestamp()?));
            fs::rename(stash.path(), &archived).context("Keep saved data from the old snapshot")?;
            log.add("HUB", format!("Kept old snapshot saves and configuration at {}", archived.display()));
        }
        fs::remove_dir_all(&target).context("Delete only the reviewed local version snapshot")?;
        log.add("HUB", format!("Deleted local Steam version snapshot {id} (build {build})"));
        Ok(())
    }

    pub fn rollback(
        &self,
        config: &Config,
        id: &str,
        log: &Log,
        mut guard: impl FnMut() -> Result<()>,
    ) -> Result<()> {
        guard()?;
        ensure!(
            !self.interrupted(),
            "Recover the interrupted maintenance swap first"
        );
        ensure!(valid_id(id, "version-"), "Invalid snapshot name");
        let root = &config.server;
        let existing = inspect(root);
        ensure!(
            steam_ready(&existing),
            "A complete Steam installation is required before rollback"
        );
        ensure!(
            ensure_plain(&self.snapshots_dir())?.is_dir(),
            "Snapshot path is not a folder"
        );
        let snapshot = self.snapshots_dir().join(id);
        let older = inspect(&snapshot);
        ensure!(steam_ready(&older), "This snapshot is incomplete");
        let mod_receipt = mod_control::maintenance_receipt(root)?;
        ensure!(
            mod_control::maintenance_receipt(&snapshot)? == mod_receipt,
            "This snapshot uses a different managed mod set. Test that version and matching mods in an isolated installation; the active server was kept."
        );
        let mutable = root.join("FactoryGame/Saved");
        let configs = root.join("FactoryGame/Configs");
        let mut required = tree_size(&snapshot)?.saturating_add(data_size(config)?);
        for source in [&mutable, &configs] {
            if source.exists() {
                required = required.saturating_add(tree_size(source)?);
            }
        }
        self.check_space(root, required.saturating_add(GIB / 4))?;
        let staged = self.stage()?;
        log.add("HUB", "Staging the selected local version");
        copy_tree(&snapshot, staged.path())?;
        for folder in ["FactoryGame/Saved", "FactoryGame/Configs"] {
            let source = root.join(folder);
            let dest = staged.path().join(folder);
            // Replace the staged copy only, so old saves/config cannot reappear in the active tree.
            if dest.exists() {
                ensure!(
                    dest.starts_with(staged.path()) && ensure_plain(&dest)?.is_dir(),
                    "Invalid staged mutable directory"
                );
                fs::remove_dir_all(&dest)?;
            }
            if source.exists() {
                copy_tree(&source, &dest)?;
            }
        }
        let _ = self.backup(config, log)?;
        guard()?;
        ensure!(
            inspect(root).build == existing.build,
            "The active Steam build changed during rollback"
        );
        ensure!(
            mod_control::maintenance_receipt(root)? == mod_receipt
                && mod_control::maintenance_receipt(staged.path())? == mod_receipt,
            "The managed mod set changed during rollback. The current installation was kept."
        );
        guard()?;
        self.activate(root, staged)?;
        log.add(
            "HUB",
            format!(
                "Restored local build {}",
                older.build.as_deref().unwrap_or("unknown")
            ),
        );
        Ok(())
    }

    pub fn backup(&self, config: &Config, log: &Log) -> Result<Option<PathBuf>> {
        let roots = data_roots(config);
        let mut sources = Vec::new();
        let mut size = 0u64;
        for (tag, root) in roots {
            if !root.exists() {
                continue;
            }
            ensure!(
                ensure_plain(&root)?.is_dir(),
                "Saved data path is not a folder"
            );
            for folder in ["SaveGames", "Config"] {
                let path = root.join(folder);
                if path.exists() {
                    size = size.saturating_add(tree_size(&path)?);
                    sources.push((tag, folder, path));
                }
            }
        }
        if sources.is_empty() {
            return Ok(None);
        }
        self.check_space(&config.server, size)?;
        let backups = self.base.join("data");
        fs::create_dir_all(&backups)?;
        ensure!(
            ensure_plain(&backups)?.is_dir(),
            "Backup path is not a folder"
        );
        let temp = tempfile::Builder::new()
            .prefix("backup-")
            .tempdir_in(&backups)?;
        for (tag, folder, path) in sources {
            let target = temp.path().join(tag).join(folder);
            fs::create_dir_all(target.parent().unwrap())?;
            copy_tree(&path, &target)?;
        }
        let final_path = backups.join(format!("saved-{}", timestamp()?));
        fs::rename(temp.path(), &final_path).context("Finalize save/config backup")?;
        log.add(
            "HUB",
            format!("Saved data copied to {}", final_path.display()),
        );
        Ok(Some(final_path))
    }

    fn check_space(&self, root: &Path, bytes: u64) -> Result<()> {
        let parent = root.parent().context("Installation path has no parent")?;
        ensure!(
            ensure_plain(parent)?.is_dir(),
            "Create the installation's parent folder first"
        );
        let free = fs2::available_space(parent)?;
        ensure!(
            free >= bytes,
            "Preflight needs {:.1} GiB free on the install drive; {:.1} GiB available",
            bytes as f64 / GIB as f64,
            free as f64 / GIB as f64
        );
        Ok(())
    }

    fn stage(&self) -> Result<tempfile::TempDir> {
        fs::create_dir_all(&self.base)?;
        ensure!(
            ensure_plain(&self.base)?.is_dir(),
            "Maintenance path is not a folder"
        );
        Ok(tempfile::Builder::new()
            .prefix("stage-")
            .tempdir_in(&self.base)?)
    }

    fn activate(&self, root: &Path, staged: tempfile::TempDir) -> Result<()> {
        if !root.exists() {
            fs::rename(staged.path(), root).context("Activate staged installation")?;
            return Ok(());
        }
        let snapshots = self.snapshots_dir();
        fs::create_dir_all(&snapshots)?;
        ensure!(
            ensure_plain(&snapshots)?.is_dir(),
            "Snapshot path is not a folder"
        );
        let staged_id = staged
            .path()
            .file_name()
            .context("Missing stage folder name")?
            .to_string_lossy()
            .into_owned();
        let outgoing = format!("version-{}", timestamp()?);
        let previous = snapshots.join(&outgoing);
        ensure!(!previous.exists(), "Snapshot name already exists");
        let record = Journal {
            staged: staged_id,
            outgoing,
        };
        atomic_json(&self.journal(), &record)?;
        let staged = staged.keep();
        if let Err(error) = fs::rename(root, &previous) {
            let _ = fs::remove_file(self.journal());
            return Err(error)
                .context("Archive outgoing installation. The staged copy was retained.");
        }
        if let Err(error) = fs::rename(&staged, root) {
            if fs::rename(&previous, root).is_ok() {
                let _ = fs::remove_file(self.journal());
            }
            return Err(error).context("Activate staged installation. The staged copy was retained. Check maintenance status.");
        }
        fs::remove_file(self.journal()).context(
            "Installation activated. Clear the completed journal from Steam maintenance.",
        )?;
        Ok(())
    }
}

fn steam_ready(install: &Install) -> bool {
    install.present && install.build.is_some() && install.state_flags == Some(4)
}

fn data_roots(config: &Config) -> Vec<(&'static str, PathBuf)> {
    let install = config.server.join("FactoryGame/Saved");
    if files::same_path(&config.saved, &install) {
        vec![("installation", install)]
    } else {
        vec![
            ("windows-user", config.saved.clone()),
            ("installation", install),
        ]
    }
}

fn data_size(config: &Config) -> Result<u64> {
    let mut size = 0u64;
    for (_, root) in data_roots(config) {
        for folder in ["SaveGames", "Config"] {
            let path = root.join(folder);
            if path.exists() {
                size = size.saturating_add(tree_size(&path)?);
            }
        }
    }
    Ok(size)
}

fn valid_id(id: &str, prefix: &str) -> bool {
    id.strip_prefix(prefix).is_some_and(|tail| {
        !tail.is_empty()
            && tail.len() < 64
            && tail.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    })
}

pub fn timestamp() -> Result<u128> {
    Ok(SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)?
        .as_millis())
}

#[cfg(test)]
mod tests {
    #[cfg(windows)]
    #[test]
    #[ignore = "Requires an isolated trusted SteamCMD installation and network access"]
    fn live_public_server_metadata_without_updating_installed_game() -> Result<()> {
        let exe = std::env::var_os("SATISHOST_LIVE_STEAMCMD")
            .context("Provide a disposable Valve SteamCMD path")?;
        let installed = std::env::var_os("SATISHOST_LIVE_SERVER_ROOT")
            .context("Provide an installed server root to compare read-only")?;
        let installed = PathBuf::from(installed);
        let file = inspect(&installed);
        let available = check(&PathBuf::from(exe), &Log::default())?;
        let public = available
            .get("public")
            .context("Public Satisfactory build not reported")?;
        assert!(file.present);
        assert_eq!(file.state_flags, Some(4), "Installed manifest not complete");
        println!(
            "Installed public build {:?}, available public build {}, branch {:?}, game CL {:?}",
            file.build, public.build, file.branch, file.changelist
        );
        assert_eq!(
            file.build,
            inspect(&installed).build,
            "Installed server unexpectedly changed"
        );
        Ok(())
    }

    use super::*;

    #[test]
    fn steam_output_splits_cr_progress_and_crlf_without_duplicate_entries() -> Result<()> {
        let frames = b"download 4%\rdownload 8%\r\n    \"1690800\"\n{\r\n}\rSuccess";
        let mut lines = Vec::new();
        let plain = read_steam_output(&frames[..], |line| lines.push(line.to_owned()))?;
        assert_eq!(
            lines,
            [
                "download 4%",
                "download 8%",
                "    \"1690800\"",
                "{",
                "}",
                "Success"
            ]
        );
        assert_eq!(
            plain,
            "download 4%\ndownload 8%\n    \"1690800\"\n{\n}\nSuccess\n"
        );
        Ok(())
    }

    const METADATA: &str = "Steam> output\r\n\"1690800\"\r\n{\r\n \"depots\"\r\n {\r\n \"branches\"\r\n {\r\n \"public\" { \"buildid\" \"16775547\" }\r\n \"experimental\" { \"buildid\" \"18000000\" }\r\n \"closed\" { \"buildid\" \"19000000\" \"pwdrequired\" \"1\" }\r\n }\r\n }\r\n}\r\nSteam>quit\r\n";

    fn fixture(root: &Path, build: u32) -> Result<()> {
        fs::create_dir_all(root.join("steamapps"))?;
        fs::write(root.join(files::SERVER_EXE), build.to_string())?;
        fs::write(
            root.join(files::ACF),
            format!(r#""AppState" {{ "appid" "1690800" "buildid" "{build}" "StateFlags" "4" }}"#),
        )?;
        Ok(())
    }

    #[test]
    fn discovery_checks_candidates_and_preserves_an_unusable_override() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let missing = temp.path().join("missing.exe");
        let corrupt = temp.path().join("corrupt.exe");
        let portable = temp.path().join("portable.exe");
        fs::write(&corrupt, b"Not an executable")?;
        // A minimal header fixture. This file is inspected without executing it.
        let mut header = [0u8; 112];
        header[..2].copy_from_slice(b"MZ");
        header[60..64].copy_from_slice(&64u32.to_le_bytes());
        header[64..68].copy_from_slice(b"PE\0\0");
        header[84..86].copy_from_slice(&24u16.to_le_bytes());
        header[86..88].copy_from_slice(&2u16.to_le_bytes());
        header[88..90].copy_from_slice(&0x10bu16.to_le_bytes());
        fs::write(&portable, header)?;

        let auto = select(None, [missing.clone(), corrupt.clone(), portable.clone()]).unwrap();
        assert_eq!(auto.path, portable);
        assert!(!auto.overridden);
        assert!(auto.file.is_ok());
        let chosen = select(Some(&missing), [portable.clone()]).unwrap();
        assert_eq!(chosen.path, missing);
        assert!(chosen.overridden);
        assert!(chosen.file.unwrap_err().contains("Cannot find or access"));
        let chosen = select(Some(&corrupt), [portable]).unwrap();
        assert_eq!(chosen.path, corrupt);
        assert!(
            chosen
                .file
                .unwrap_err()
                .contains("valid Windows executable header")
        );
        assert!(select(None, [missing]).is_none());
        Ok(())
    }

    #[test]
    fn explains_known_steamcmd_crash_with_the_windows_exit_code() {
        let crash = exit_failure(Some(0xC000_00FDu32 as i32));
        assert!(crash.contains("stack overflow"));
        assert!(crash.contains("0xC00000FD"));
        assert!(crash.contains("fresh Valve copy"));
        assert!(exit_failure(Some(1)).contains("0x00000001"));
    }

    #[test]
    fn finds_public_and_opted_branch_builds_and_preserves_path_argument() -> Result<()> {
        let meta = parse_branches(METADATA)?;
        assert_eq!(target(&Config::default(), &meta)?.build, "16775547");
        let mut config = Config {
            beta: Some("experimental".into()),
            ..Default::default()
        };
        assert_eq!(target(&config, &meta)?.build, "18000000");
        config.beta = Some("closed".into());
        assert!(target(&config, &meta).is_err());
        let args = app_update_args(Path::new(r"C:\Steam Folder\Stage"), None);
        assert_eq!(args[1], r"C:\Steam Folder\Stage");
        assert_eq!(args[7], "public");
        Ok(())
    }

    #[test]
    fn version_swap_and_rollback_preserve_current_saves_and_previous_install() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("install");
        fixture(&root, 100)?;
        let store = Store::for_root(&root)?;
        let stage = store.stage()?;
        fixture(stage.path(), 200)?;
        store.activate(&root, stage)?;
        assert_eq!(inspect(&root).build.as_deref(), Some("200"));
        let first = store.snapshots()?.remove(0);
        assert_eq!(first.install.build.as_deref(), Some("100"));
        let save = root.join("FactoryGame/Saved/SaveGames/server/active.sav");
        fs::create_dir_all(save.parent().unwrap())?;
        fs::write(&save, "current")?;
        let config = Config {
            server: root.clone(),
            saved: temp.path().join("user"),
            ..Default::default()
        };
        store.rollback(&config, &first.id, &Log::default(), || Ok(()))?;
        assert_eq!(inspect(&root).build.as_deref(), Some("100"));
        assert_eq!(fs::read_to_string(save)?, "current");
        assert_eq!(store.snapshots()?.len(), 2);
        assert!(!store.interrupted());
        Ok(())
    }

    #[test]
    fn deleting_a_snapshot_revalidates_build_and_keeps_saved_data() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().join("active");
        fixture(&root, 200)?;
        let store = Store::for_root(&root)?;
        let id = "version-123";
        let old = store.snapshots_dir().join(id);
        fixture(&old, 100)?;
        let save = old.join("FactoryGame/Saved/SaveGames/server/old.sav");
        fs::create_dir_all(save.parent().unwrap())?;
        fs::write(&save, "old")?;
        let active_save = root.join("FactoryGame/Saved/SaveGames/server/new.sav");
        fs::create_dir_all(active_save.parent().unwrap())?;
        fs::write(&active_save, "current")?;
        let config = Config { server: root.clone(), saved: tmp.path().join("other"), ..Default::default() };
        let log = Log::default();
        assert!(store.delete_snapshot(&config, "../active", "200", &log).is_err());
        assert!(store.delete_snapshot(&config, id, "200", &log).is_err());
        let mut unsafe_config = config.clone();
        unsafe_config.saved = old.join("FactoryGame/Saved");
        assert!(store.delete_snapshot(&unsafe_config, id, "100", &log).is_err());
        fs::write(store.journal(), "{}")?;
        assert!(store.delete_snapshot(&config, id, "100", &log).is_err());
        fs::remove_file(store.journal())?;
        store.delete_snapshot(&config, id, "100", &log)?;
        assert!(store.snapshots()?.is_empty());
        assert_eq!(inspect(&root).build.as_deref(), Some("200"));
        assert_eq!(fs::read_to_string(active_save)?, "current");
        let backup = fs::read_dir(store.base.join("data"))?.next().unwrap()?.path();
        assert_eq!(fs::read_to_string(backup.join("Saved/SaveGames/server/old.sav"))?, "old");
        Ok(())
    }

    #[test]
    fn recovery_restores_the_outgoing_install_after_first_rename() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("install");
        fixture(&root, 100)?;
        let store = Store::for_root(&root)?;
        let stage = store.stage()?.keep();
        fixture(&stage, 200)?;
        let record = Journal {
            staged: stage.file_name().unwrap().to_string_lossy().into_owned(),
            outgoing: "version-123".into(),
        };
        fs::create_dir_all(store.snapshots_dir())?;
        atomic_json(&store.journal(), &record)?;
        fs::rename(&root, store.snapshots_dir().join(&record.outgoing))?;
        store.recover(&root, &mut || Ok(()))?;
        assert_eq!(inspect(&root).build.as_deref(), Some("100"));
        assert_eq!(inspect(&stage).build.as_deref(), Some("200"));
        assert!(!store.interrupted());
        Ok(())
    }
}
