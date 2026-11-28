//! Optional component cleanup. Default removal preserves worlds and external
//! installs. Explicit full cleanup lists the dedicated product roots it erases.
#[allow(dead_code)]
#[path = "../../../src/server_ownership.rs"]
mod ownership;

use anyhow::{Context, Result, ensure};
use ownership::{Receipt, is_missing, key, ordinary};
use serde::Deserialize;
use std::{
    collections::BTreeSet,
    env,
    fs::{self, File, OpenOptions},
    io,
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::{Path, PathBuf},
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, ERROR_NO_MORE_FILES, HANDLE, INVALID_HANDLE_VALUE},
    Storage::FileSystem::{LOCKFILE_EXCLUSIVE_LOCK, LOCKFILE_FAIL_IMMEDIATELY, LockFileEx},
    System::{
        Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
            TH32CS_SNAPPROCESS,
        },
        IO::OVERLAPPED,
        Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW},
    },
};

const STEAM_SOURCE: &str = "https://steamcdn-a.akamaihd.net/client/installer/steamcmd.zip";

#[derive(Clone, Copy, Debug, Default)]
pub struct Options {
    pub server: bool,
    pub steamcmd: bool,
    pub cache: bool,
}

impl Options {
    pub fn any(self) -> bool {
        self.server || self.steamcmd || self.cache
    }
}

#[derive(Clone, Debug, Default)]
pub struct Inventory {
    pub servers: Vec<PathBuf>,
    pub steamcmd: bool,
    pub cache: bool,
    server_records: Vec<Receipt>,
    steam_dirs: Vec<PathBuf>,
    cache_files: Vec<PathBuf>,
    cache_dirs: Vec<PathBuf>,
}

#[derive(Clone, Debug)]
pub struct Purge {
    pub roots: Vec<PathBuf>,
}

#[derive(Deserialize)]
struct SteamRecord {
    plan: SteamPlan,
    source: String,
    zip_sha256: String,
    exe_sha256: String,
    bootstrap_signer: Signer,
    installed_signer: Signer,
}

#[derive(Deserialize)]
struct SteamPlan {
    id: String,
}

#[derive(Deserialize)]
struct Signer {
    common_name: String,
    organization: String,
}

impl Signer {
    fn recognized(&self) -> bool {
        matches!(
            (self.common_name.as_str(), self.organization.as_str()),
            ("Valve", "Valve") | ("Valve Corp.", "Valve Corp.")
        )
    }
}

#[derive(Default, Deserialize)]
struct Preferences {
    saved: Option<PathBuf>,
}

fn data_and_protected_paths() -> Result<(PathBuf, PathBuf)> {
    let local = env::var_os("LOCALAPPDATA").context("Local application data folder not found")?;
    let local = PathBuf::from(local);
    Ok((local.join("SatisHost"), local.join("FactoryGame/Saved")))
}

fn overlaps(a: &Path, b: &Path) -> bool {
    let a = key(a);
    let b = key(b);
    a == b || a.starts_with(&(b.clone() + "/")) || b.starts_with(&(a + "/"))
}

fn declared_path(path: &Path) -> PathBuf {
    // A missing configured Saved folder should still remain protected by
    // its configured absolute spelling.
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

fn safe_targets(app: &Path, data: &Path, default_saved: &Path, list: &[&Path]) -> Result<()> {
    let candidate = data.join("settings.json");
    let saved = if candidate.exists() {
        ownership::read::<Preferences>(&candidate, 1024 * 1024)?.saved
    } else {
        None
    };
    let protected = [
        Some(declared_path(app)),
        Some(declared_path(default_saved)),
        saved.as_ref().map(|p| declared_path(p)),
    ];
    for path in list {
        let path = ownership::local_path(path)?;
        ensure!(
            protected
                .iter()
                .flatten()
                .all(|protected| !overlaps(&path, protected)),
            "Cleanup overlaps an application or preserved saves folder: {}",
            path.display()
        );
    }
    Ok(())
}

fn version_name(name: &str) -> bool {
    name.strip_prefix("copy-")
        .and_then(|id| id.split_once('-'))
        .is_some_and(|(time, pid)| {
            !time.is_empty()
                && time.len() <= 20
                && !pid.is_empty()
                && pid.len() <= 10
                && time.bytes().chain(pid.bytes()).all(|x| x.is_ascii_digit())
        })
}

fn hex(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|x| x.is_ascii_hexdigit())
}

fn steam_versions(data: &Path) -> Result<Vec<PathBuf>> {
    let root = data.join("steamcmd-managed");
    let versions = root.join("versions");
    if !root.exists() || !versions.exists() {
        return Ok(vec![]);
    }
    ownership::local_path(&versions)?;
    let mut owned = Vec::new();
    for entry in fs::read_dir(&versions)? {
        let entry = entry?;
        let path = entry.path();
        let name = entry.file_name();
        let Some(name) = name.to_str().filter(|s| version_name(s)) else {
            continue;
        };
        let marker = path.join("provenance.json");
        // A folder name by itself is never proof of ownership.
        if !marker.exists() {
            continue;
        }
        ownership::local_path(&path)?;
        let source: SteamRecord = ownership::read(&marker, 64 * 1024)?;
        ensure!(
            source.plan.id == name
                && source.source == STEAM_SOURCE
                && hex(&source.zip_sha256)
                && hex(&source.exe_sha256)
                && source.bootstrap_signer.recognized()
                && source.installed_signer.recognized(),
            "Unrecognized SteamCMD provenance: {}",
            path.display()
        );
        owned.push(path);
        ensure!(owned.len() <= 128, "Too many managed SteamCMD copies");
    }
    owned.sort_unstable();
    Ok(owned)
}

fn auth_file(name: &str) -> bool {
    name.strip_prefix("api-auth-")
        .and_then(|s| s.strip_suffix(".bin"))
        .and_then(|s| s.parse::<u16>().ok())
        .is_some_and(|n| n > 0)
}

fn cache_targets(data: &Path) -> Result<(Vec<PathBuf>, Vec<PathBuf>)> {
    let mut files = vec![];
    let mut dirs = vec![];
    for entry in fs::read_dir(data)? {
        let entry = entry?;
        if let Some(name) = entry.file_name().to_str()
            && (matches!(
                name,
                "settings.json" | "guided-setup.json" | "window-seen.json"
            ) || auth_file(name))
        {
            ensure!(
                ordinary(&entry.path())?.is_file(),
                "Invalid SatisHost state file"
            );
            files.push(entry.path());
        }
    }
    let logs = data.join("logs");
    if logs.exists() {
        ownership::local_path(&logs)?;
        for name in ["FactoryServer.log", "FactoryServer.previous.log"] {
            let path = logs.join(name);
            if path.exists() {
                ensure!(ordinary(&path)?.is_file(), "Invalid SatisHost log file");
                files.push(path);
            }
        }
    }
    let staged = data.join("mod-staging");
    if staged.exists() {
        ownership::local_path(&staged)?;
        for entry in fs::read_dir(staged)? {
            let entry = entry?;
            let path = entry.path();
            if entry
                .file_name()
                .to_string_lossy()
                .starts_with("windows-server-")
                && path.join("staged-windows-server-mods.json").exists()
            {
                ownership::local_path(&path)?;
                ensure!(
                    ordinary(&path.join("staged-windows-server-mods.json"))?.is_file(),
                    "Invalid SatisHost mod cache receipt"
                );
                dirs.push(path);
            }
        }
    }
    files.sort_unstable();
    dirs.sort_unstable();
    Ok((files, dirs))
}

fn inspect_at(app: &Path, data: &Path, default_saved: &Path) -> Result<Inventory> {
    match ordinary(data) {
        Ok(m) => ensure!(m.is_dir(), "Invalid SatisHost data folder"),
        Err(error) if is_missing(&error) => return Ok(Inventory::default()),
        Err(error) => return Err(error),
    }
    let data = ownership::local_path(data)?;
    let server_records = ownership::roots(&data)?;
    let servers = server_records.iter().map(|r| r.root.clone()).collect();
    let steam_dirs = steam_versions(&data)?;
    let (cache_files, cache_dirs) = cache_targets(&data)?;
    let targets = server_records
        .iter()
        .map(|r| r.root.as_path())
        .chain(steam_dirs.iter().chain(&cache_dirs).map(PathBuf::as_path))
        .collect::<Vec<_>>();
    safe_targets(app, &data, default_saved, &targets)?;
    Ok(Inventory {
        servers,
        steamcmd: !steam_dirs.is_empty(),
        cache: !cache_files.is_empty() || !cache_dirs.is_empty(),
        server_records,
        steam_dirs,
        cache_files,
        cache_dirs,
    })
}

pub fn inspect(app: &Path) -> Result<Inventory> {
    let (data, saved) = data_and_protected_paths()?;
    inspect_at(app, &data, &saved)
}

fn purge_plan(app: &Path, data: &Path) -> Result<Purge> {
    let app = ownership::local_path(app)?;
    let data = ownership::local_path(data)?;
    ensure!(
        !overlaps(&app, &data),
        "Full cleanup is not available for overlapping installation and app-data folders."
    );
    let local = data
        .parent()
        .context("Missing local application data folder")?;
    let mut roots = vec![app, data.clone()];
    let server = local.join(ownership::DEFAULT_SERVER_FOLDER);
    let maintenance = folder_of(&server)?;
    // The installer historically put its server BESIDE the state directory.
    // Only offer whole-directory removal for this fixed product location,
    // never for a drive path read from settings or Steam autodiscovery.
    if legacy_default_server(&server)? {
        roots.push(ownership::local_path(&server)?);
    }
    if maintenance.exists() {
        let maintenance = ownership::local_path(&maintenance)?;
        // This name is reserved by the hub for staging/rollback at this
        // exact default location, including a download that never finished.
        roots.push(maintenance);
    }
    for (i, target) in roots.iter().enumerate() {
        ensure!(
            roots[..i].iter().all(|prev| !overlaps(prev, target)),
            "The full cleanup folders overlap."
        );
    }
    Ok(Purge { roots })
}

fn legacy_default_server(server: &Path) -> Result<bool> {
    if !server.exists() {
        return Ok(false);
    }
    let server = ownership::local_path(server)?;
    if server.join(ownership::MARKER).exists() {
        let marker: Receipt = ownership::read(&server.join(ownership::MARKER), 16 * 1024)?;
        ownership::receipt_at(&server, &server, &marker)?;
        ownership::payload(&server)?;
        return Ok(true);
    }
    // Old builds did not always leave receipts. Limit the fallback to the
    // historical default and require both a Steam app manifest and payload.
    let manifest_dir = server.join("steamapps");
    let manifest = manifest_dir.join("appmanifest_1690800.acf");
    if !manifest.exists() {
        return Ok(false);
    }
    ownership::local_path(&manifest_dir)?;
    let meta = ordinary(&manifest)?;
    if !meta.is_file() || meta.len() > 1024 * 1024 {
        return Ok(false);
    }
    let acf = fs::read_to_string(&manifest)?;
    let mut tokens = acf.split('"').skip(1).step_by(2);
    let app_id = tokens
        .find(|part| part.eq_ignore_ascii_case("appid"))
        .and_then(|_| tokens.next());
    Ok(app_id == Some("1690800")
        && ordinary(&server.join("FactoryServer.exe")).is_ok_and(|m| m.is_file()))
}

pub fn review_purge(app: &Path) -> Result<Purge> {
    let data = crate::shell::local_app_data()?.join("SatisHost");
    purge_plan(app, &data)
}

fn no_redirects(root: &Path) -> Result<()> {
    match ordinary(root) {
        Ok(meta) => ensure!(meta.is_dir(), "The cleanup target is not a folder"),
        Err(error) if is_missing(&error) => return Ok(()),
        Err(error) => return Err(error),
    }
    let mut queue = vec![(root.to_path_buf(), 0)];
    let mut count = 0;
    while let Some((dir, depth)) = queue.pop() {
        ensure!(
            depth < 64,
            "This folder is nested too deeply for safe full cleanup."
        );
        for entry in fs::read_dir(dir)? {
            let child = entry?.path();
            count += 1;
            ensure!(
                count <= 250_000,
                "This folder has too many files to verify safely."
            );
            if ordinary(&child)?.is_dir() {
                queue.push((child, depth + 1));
            }
        }
    }
    Ok(())
}

fn validate_purge_at(app: &Path, data: &Path, reviewed: &Purge) -> Result<Purge> {
    let live = purge_plan(app, data)?;
    ensure!(
        live.roots == reviewed.roots,
        "The reviewed cleanup paths changed. Review again."
    );
    guard_processes(&live.roots.iter().map(PathBuf::as_path).collect::<Vec<_>>())?;
    for state in [data.to_path_buf(), app.join(ownership::BUNDLE_STATE)] {
        if state.exists() {
            let lock = lock_hub(&state)?;
            drop(lock);
        }
    }
    for root in &live.roots {
        no_redirects(root)?;
    }
    Ok(live)
}

impl Purge {
    pub fn includes(&self, root: &Path) -> bool {
        self.roots.iter().any(|target| {
            let target = key(target);
            let root = key(root);
            root == target || root.starts_with(&(target + "/"))
        })
    }
}

impl Inventory {
    pub fn outside(&self, purge: &Purge) -> Self {
        let mut remaining = self.clone();
        remaining.servers.retain(|p| !purge.includes(p));
        remaining
            .server_records
            .retain(|r| !purge.includes(&r.root));
        remaining
    }
}

pub fn validate_purge(app: &Path, reviewed: &Purge) -> Result<()> {
    let data = crate::shell::local_app_data()?.join("SatisHost");
    validate_purge_at(app, &data, reviewed).map(drop)
}

#[cfg(test)]
fn purge_at(app: &Path, data: &Path, reviewed: &Purge) -> Result<()> {
    erase_roots(validate_purge_at(app, data, reviewed)?.roots)
}

pub fn erase_app(dir: &Path) -> Result<()> {
    no_redirects(dir)?;
    erase_roots([dir.to_path_buf()])
}

fn erase_roots(roots: impl IntoIterator<Item = PathBuf>) -> Result<()> {
    let roots: Vec<_> = roots.into_iter().collect();
    // App and profile last so the app registration can still be used to retry
    // when a game file is locked or unavailable.
    for root in roots.into_iter().rev() {
        let path = ownership::local_path(&root)?;
        if path.exists() {
            fs::remove_dir_all(&path)
                .with_context(|| format!("Empty the reviewed folder {}", path.display()))?;
        }
    }
    Ok(())
}

/// Remove the reviewed server, staging and data before unregistering the
/// application. A locked file must not leave the user without an uninstaller.
pub fn purge_components(app: &Path, reviewed: &Purge) -> Result<()> {
    let data = crate::shell::local_app_data()?.join("SatisHost");
    erase_roots(
        validate_purge_at(app, &data, reviewed)?
            .roots
            .into_iter()
            .skip(1),
    )
}

fn lock_hub(data: &Path) -> Result<File> {
    ownership::local_path(data)?;
    let lock = data.join("hub.lock");
    if lock.exists() {
        ensure!(ordinary(&lock)?.is_file(), "Invalid SatisHost lock file");
    }
    // Match the fs2 whole-file Windows lock used by the hub. OPEN_REPARSE_POINT
    // ensures the final path cannot silently open a replacement junction/link.
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .custom_flags(0x00200000)
        .open(lock)?;
    let mut offset: OVERLAPPED = unsafe { std::mem::zeroed() };
    let locked = unsafe {
        LockFileEx(
            file.as_raw_handle().cast(),
            LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY,
            0,
            u32::MAX,
            u32::MAX,
            &mut offset,
        )
    };
    if locked == 0 {
        return Err(io::Error::last_os_error())
            .context("Close SatisHost before removing its components.");
    }
    Ok(file)
}

struct Handle(HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

pub(crate) fn guard_processes(owned: &[&Path]) -> Result<()> {
    if owned.is_empty() {
        return Ok(());
    }
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error())
            .context("Check running server and SteamCMD processes");
    }
    let snapshot = Handle(snapshot);
    let mut proc: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
    proc.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
    let mut ok = unsafe { Process32FirstW(snapshot.0, &mut proc) };
    while ok != 0 {
        let end = proc
            .szExeFile
            .iter()
            .position(|x| *x == 0)
            .unwrap_or(proc.szExeFile.len());
        let name = String::from_utf16_lossy(&proc.szExeFile[..end]).to_ascii_lowercase();
        if name == "steamcmd.exe" || (name.starts_with("factoryserver") && name.ends_with(".exe")) {
            let handle =
                unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, proc.th32ProcessID) };
            ensure!(
                !handle.is_null(),
                "Close {name} or allow Windows to identify its location."
            );
            let handle = Handle(handle);
            let mut buf = vec![0_u16; 32_768];
            let mut size = buf.len() as u32;
            ensure!(
                unsafe { QueryFullProcessImageNameW(handle.0, 0, buf.as_mut_ptr(), &mut size) }
                    != 0,
                "Close {name} before continuing: its running location could not be checked."
            );
            let path = PathBuf::from(String::from_utf16_lossy(&buf[..size as usize]));
            let path = declared_path(&path);
            ensure!(
                owned.iter().all(|root| !overlaps(root, &path)),
                "Stop {name} before continuing. Running from {}.",
                path.display()
            );
        }
        ok = unsafe { Process32NextW(snapshot.0, &mut proc) };
    }
    let error = io::Error::last_os_error();
    ensure!(
        error.raw_os_error() == Some(ERROR_NO_MORE_FILES as i32),
        "Could not finish checking running server and SteamCMD processes: {error}"
    );
    Ok(())
}

fn folder_of(root: &Path) -> Result<PathBuf> {
    Ok(root
        .parent()
        .context("Missing server parent")?
        .join(format!(
            ".{}.satishost",
            root.file_name()
                .context("Missing server name")?
                .to_string_lossy()
        )))
}

fn check_payload_path(root: &Path, relative: &Path) -> Result<Option<PathBuf>> {
    ensure!(
        ownership::safe_payload_path(relative),
        "Invalid server payload file"
    );
    let mut full = root.to_path_buf();
    let mut parts = relative.components().peekable();
    while let Some(part) = parts.next() {
        full.push(part.as_os_str());
        match ordinary(&full) {
            Ok(m) => ensure!(
                if parts.peek().is_some() {
                    m.is_dir()
                } else {
                    m.is_file()
                },
                "A server payload path changed: {}",
                full.display()
            ),
            Err(e) if is_missing(&e) => return Ok(None),
            Err(e) => return Err(e),
        }
    }
    Ok(Some(full))
}

#[derive(Default)]
struct Removal {
    roots: Vec<(PathBuf, BTreeSet<PathBuf>)>,
    files: Vec<PathBuf>,
    trees: Vec<PathBuf>,
    empty: BTreeSet<PathBuf>,
}

fn review_server(receipt: &Receipt, removal: &mut Removal) -> Result<()> {
    let root = &receipt.root;
    ownership::receipt_at(root, root, receipt)?;
    removal
        .roots
        .push((root.clone(), ownership::payload(root)?));
    let base = folder_of(root)?;
    if !base.exists() {
        return Ok(());
    }
    ownership::local_path(&base)?;
    ensure!(
        !base.join("swap.json").exists(),
        "Resolve the interrupted game installation in SatisHost before cleaning up {}.",
        root.display()
    );
    let versions = base.join("versions");
    if !versions.exists() {
        return Ok(());
    }
    ownership::local_path(&versions)?;
    for entry in fs::read_dir(&versions)? {
        let entry = entry?;
        let path = entry.path();
        if entry.file_name().to_string_lossy().starts_with("version-")
            && path.join(ownership::MARKER).exists()
        {
            ownership::receipt_at(&path, root, receipt)?;
            removal
                .roots
                .push((path.clone(), ownership::payload(&path)?));
            ensure!(
                removal.roots.len() <= 256,
                "Too many managed versions to review"
            );
        }
    }
    removal.empty.insert(versions);
    removal.empty.insert(base);
    Ok(())
}

fn check_steam_payload(dir: &Path) -> Result<()> {
    let library = dir.join("steamapps/common");
    let userdata = dir.join("userdata");
    for location in [library, userdata] {
        if location.exists() {
            ownership::local_path(&location)?;
            ensure!(
                fs::read_dir(&location)?.next().is_none(),
                "External Steam applications or user data were found in {}. This copy was retained.",
                dir.display()
            );
        }
    }
    let apps = dir.join("steamapps");
    if apps.exists() {
        ownership::local_path(&apps)?;
        for entry in fs::read_dir(apps)? {
            let name = entry?.file_name().to_string_lossy().to_ascii_lowercase();
            ensure!(
                !name.starts_with("appmanifest_") || name == "appmanifest_1690800.acf",
                "An external Steam application was found in {}. This copy was retained.",
                dir.display()
            );
        }
    }
    Ok(())
}

fn check_tree(dir: &Path) -> Result<()> {
    let mut todo = vec![(ownership::local_path(dir)?, 0)];
    let mut nodes = 0;
    while let Some((current, depth)) = todo.pop() {
        ensure!(depth < 48, "Too many nested folders to review safely");
        for entry in fs::read_dir(current)? {
            let entry = entry?;
            nodes += 1;
            ensure!(nodes <= 160_000, "Too many files to review safely");
            ensure!(
                ownership::safe_payload_path(Path::new(&entry.file_name())),
                "Unexpected saved data or special filename under {}. This folder was retained.",
                dir.display()
            );
            if ordinary(&entry.path())?.is_dir() {
                todo.push((entry.path(), depth + 1));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
fn remove_at(
    app: &Path,
    data: &Path,
    saved: &Path,
    reviewed: &Inventory,
    options: Options,
) -> Result<Vec<String>> {
    remove_with_purge_at(app, data, saved, reviewed, options, None)
}

fn remove_with_purge_at(
    app: &Path,
    data: &Path,
    saved: &Path,
    reviewed: &Inventory,
    options: Options,
    purge: Option<&Purge>,
) -> Result<Vec<String>> {
    if !options.any() {
        return Ok(vec![]);
    }
    if !data.exists() {
        ensure!(
            !(options.server && !reviewed.servers.is_empty()
                || options.steamcmd && reviewed.steamcmd
                || options.cache && reviewed.cache),
            "The cleanup inventory changed. Reopen the uninstaller and review the current files."
        );
        return Ok(vec![]);
    }
    let data = ownership::local_path(data)?;
    let _lock = lock_hub(&data)?;
    let live = inspect_at(app, &data, saved)?;
    let mut live = live;
    if let Some(purge) = purge {
        live = live.outside(purge);
    }
    ensure!(
        (!options.server || live.server_records == reviewed.server_records)
            && (!options.steamcmd || live.steam_dirs == reviewed.steam_dirs)
            && (!options.cache
                || (live.cache_files == reviewed.cache_files
                    && live.cache_dirs == reviewed.cache_dirs)),
        "The cleanup inventory changed. Reopen the uninstaller and review the current files."
    );
    let mut removal = Removal::default();
    if options.server {
        for receipt in &live.server_records {
            review_server(receipt, &mut removal)?;
        }
    }
    let mut info = Vec::new();
    if options.steamcmd {
        for dir in &live.steam_dirs {
            match check_steam_payload(dir).and_then(|()| check_tree(dir)) {
                Ok(()) => removal.trees.push(dir.clone()),
                Err(error) => info.push(format!("Kept SteamCMD at {}: {error:#}", dir.display())),
            }
        }
    }
    if options.cache {
        removal.files.extend(live.cache_files.iter().cloned());
        removal.trees.extend(live.cache_dirs.iter().cloned());
    }
    let protected = [saved, app];
    let all = removal
        .roots
        .iter()
        .map(|(p, _)| p.as_path())
        .chain(removal.trees.iter().map(PathBuf::as_path))
        .collect::<Vec<_>>();
    safe_targets(app, &data, saved, &all)?;
    guard_processes(&all)?;
    for (root, owned) in &removal.roots {
        for rel in owned {
            if let Some(full) = check_payload_path(root, rel)? {
                ensure!(
                    protected
                        .iter()
                        .all(|p| !overlaps(&declared_path(p), &full)),
                    "A payload file is inside a protected folder"
                );
            }
        }
    }
    for dir in &removal.trees {
        check_tree(dir)?;
    }
    for (root, paths) in &removal.roots {
        let mut prune = BTreeSet::new();
        for rel in paths {
            if let Some(file) = check_payload_path(root, rel)? {
                fs::remove_file(&file).with_context(|| format!("Remove {}", file.display()))?;
                for parent in file
                    .parent()
                    .into_iter()
                    .flat_map(Path::ancestors)
                    .take_while(|p| *p != root)
                {
                    prune.insert(parent.to_path_buf());
                }
            }
        }
        for dir in prune.into_iter().rev() {
            let _ = fs::remove_dir(dir);
        }
        // Keep receipts in any surviving owned root: they document which paths
        // were inspected and allow safely retrying if cleanup is interrupted.
        let other = fs::read_dir(root)?
            .filter_map(std::result::Result::ok)
            .any(|e| e.file_name() != ownership::MARKER && e.file_name() != ownership::MANIFEST);
        if other {
            info.push(format!(
                "Saved data or other files kept in {}",
                root.display()
            ));
        } else {
            for name in [ownership::MANIFEST, ownership::MARKER] {
                fs::remove_file(root.join(name))?;
            }
            fs::remove_dir(root)?;
        }
    }
    if options.server {
        for record in &live.server_records {
            if !record.root.exists() {
                ownership::forget(&data, record)?;
            }
        }
    }
    for dir in &removal.trees {
        check_tree(dir)?;
        fs::remove_dir_all(dir).with_context(|| format!("Remove {}", dir.display()))?;
        if let Some(parent) = dir.parent() {
            removal.empty.insert(parent.to_path_buf());
        }
    }
    for path in &removal.files {
        if path.exists() {
            ensure!(ordinary(path)?.is_file(), "Invalid SatisHost state file");
            fs::remove_file(path)?;
        }
    }
    for dir in removal.empty.into_iter().rev() {
        let _ = fs::remove_dir(dir);
    }
    if options.steamcmd && live.steamcmd {
        let _ = fs::remove_dir(data.join("steamcmd-managed"));
    }
    if options.cache {
        let _ = fs::remove_dir(data.join("logs"));
    }
    Ok(info)
}

pub fn remove(
    app: &Path,
    reviewed: &Inventory,
    options: Options,
    purge: Option<&Purge>,
) -> Result<Vec<String>> {
    if !options.any() {
        return Ok(vec![]);
    }
    let (data, saved) = data_and_protected_paths()?;
    remove_with_purge_at(app, &data, &saved, reviewed, options, purge)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixture {
        _tmp: tempfile::TempDir,
        app: PathBuf,
        data: PathBuf,
        saved: PathBuf,
        server: PathBuf,
        external: PathBuf,
        owned_steam: PathBuf,
    }

    fn put(path: &Path, bytes: &[u8]) -> Result<()> {
        fs::create_dir_all(path.parent().unwrap())?;
        fs::write(path, bytes)?;
        Ok(())
    }

    fn fixture() -> Result<Fixture> {
        let tmp = tempfile::tempdir()?;
        let app = tmp.path().join("Programs/SatisHost");
        let data = tmp.path().join("State");
        let saved = tmp.path().join("SavedData");
        let server = tmp.path().join("Verified custom server");
        let external = tmp.path().join("External Server");
        let owned_steam = data.join("steamcmd-managed/versions/copy-123-45");
        let staged = tmp.path().join("Steam staging");
        put(
            &staged.join("FactoryServer.exe"),
            b"verified server fixture",
        )?;
        put(
            &staged.join("Engine/Binaries/Win64/FactoryServer-Win64-Shipping.exe"),
            b"owned engine",
        )?;
        fs::create_dir(&data)?;
        ownership::claim(&data, &server, &staged)?;
        fs::rename(&staged, &server)?;
        put(
            &server.join("FactoryGame/Saved/SaveGames/Example.sav"),
            b"owned install, user world",
        )?;
        put(
            &server.join("Engine/custom.md"),
            b"unrelated file in owned install",
        )?;
        put(&server.join("notes.txt"), b"unrelated file in owned root")?;
        put(&external.join("FactoryServer.exe"), b"external server")?;
        put(&saved.join("Shared.sav"), b"shared client survival")?;
        put(&data.join("logs/FactoryServer.log"), b"generated log")?;
        put(&data.join("logs/personal.txt"), b"unknown app-data file")?;
        put(&data.join("settings.json"), b"{}")?;
        put(&owned_steam.join("steamcmd.exe"), b"owned SteamCMD fixture")?;
        let signer = serde_json::json!({"common_name":"Valve","organization":"Valve"});
        let source = serde_json::json!({
            "plan":{"id":"copy-123-45"},"source": STEAM_SOURCE,
            "zip_sha256": "1".repeat(64), "exe_sha256": "2".repeat(64),
            "bootstrap_signer": signer, "installed_signer": signer
        });
        put(
            &owned_steam.join("provenance.json"),
            &serde_json::to_vec(&source)?,
        )?;
        put(
            &data.join("steamcmd-managed/versions/copy-123-46/steamcmd.exe"),
            b"no proof",
        )?;
        put(
            &data.join("steamcmd/steamcmd.exe"),
            b"legacy unknown SteamCMD",
        )?;
        fs::create_dir_all(&app)?;
        Ok(Fixture {
            _tmp: tmp,
            app,
            data,
            saved,
            server,
            external,
            owned_steam,
        })
    }

    #[test]
    fn removes_selected_proven_components_preserving_saves_unknown_and_externals() -> Result<()> {
        let f = fixture()?;
        let inventory = inspect_at(&f.app, &f.data, &f.saved)?;
        assert_eq!(inventory.servers.len(), 1);
        assert!(inventory.steamcmd && inventory.cache);
        remove_at(&f.app, &f.data, &f.saved, &inventory, Options::default())?;
        assert!(f.server.join("FactoryServer.exe").exists());
        assert!(f.owned_steam.exists());

        let notes = remove_at(
            &f.app,
            &f.data,
            &f.saved,
            &inventory,
            Options {
                server: true,
                steamcmd: true,
                cache: true,
            },
        )?;
        assert_eq!(notes.len(), 1);
        assert!(!f.server.join("FactoryServer.exe").exists());
        assert!(
            !f.server
                .join("Engine/Binaries/Win64/FactoryServer-Win64-Shipping.exe")
                .exists()
        );
        assert!(!f.owned_steam.exists());
        assert!(!f.data.join("settings.json").exists());
        assert!(!f.data.join("logs/FactoryServer.log").exists());
        assert!(f.external.join("FactoryServer.exe").exists());
        assert!(f.saved.join("Shared.sav").exists());
        assert!(
            f.server
                .join("FactoryGame/Saved/SaveGames/Example.sav")
                .exists()
        );
        assert!(f.server.join("Engine/custom.md").exists());
        assert!(f.server.join("notes.txt").exists());
        assert!(f.data.join("logs/personal.txt").exists());
        assert!(
            f.data
                .join("steamcmd-managed/versions/copy-123-46/steamcmd.exe")
                .exists()
        );
        assert!(f.data.join("steamcmd/steamcmd.exe").exists());
        Ok(())
    }

    #[test]
    fn fresh_review_required_and_hub_lock_is_respected() -> Result<()> {
        let f = fixture()?;
        let review = inspect_at(&f.app, &f.data, &f.saved)?;
        let running = lock_hub(&f.data)?;
        let options = Options {
            server: true,
            steamcmd: true,
            cache: true,
        };
        assert!(
            remove_at(&f.app, &f.data, &f.saved, &review, options)
                .unwrap_err()
                .to_string()
                .contains("Close SatisHost")
        );
        assert!(f.server.join("FactoryServer.exe").exists());
        drop(running);

        put(
            &f.data.join("api-auth-7777.bin"),
            b"a post-review state file",
        )?;
        assert!(
            remove_at(&f.app, &f.data, &f.saved, &review, options)
                .unwrap_err()
                .to_string()
                .contains("inventory changed")
        );
        assert!(f.server.join("FactoryServer.exe").exists());
        Ok(())
    }

    #[test]
    fn refuses_legacy_claim_and_save_like_payload_paths() -> Result<()> {
        let f = fixture()?;
        let staged = f._tmp.path().join("Another staged server");
        put(&staged.join("FactoryServer.exe"), b"another candidate")?;
        assert!(ownership::claim(&f.data, &f.external, &staged).is_err());
        for path in [
            "../External Server/FactoryServer.exe",
            "C:/other.exe",
            "x:stream",
            "FactoryGame/Saved/work.sav",
            "x/work.SAV",
            "FactoryGame/Mods/adopted.dll",
        ] {
            assert!(!ownership::safe_payload_path(Path::new(path)), "{path}");
        }
        Ok(())
    }

    #[test]
    fn paired_receipt_cannot_be_reused_for_moved_or_unrelated_copy() -> Result<()> {
        let f = fixture()?;
        let impostor = f._tmp.path().join("External copy");
        fs::create_dir(&impostor)?;
        for r in [ownership::MARKER, ownership::MANIFEST] {
            fs::copy(f.server.join(r), impostor.join(r))?;
        }
        let owners = ownership::roots(&f.data)?;
        assert_eq!(owners.len(), 1);
        assert!(ownership::receipt_at(&impostor, &impostor, &owners[0]).is_err());
        Ok(())
    }

    #[test]
    fn update_learns_new_steam_files_and_cleanup_preserves_snapshot_worlds() -> Result<()> {
        let f = fixture()?;
        let stage = f._tmp.path().join("Downloaded update");
        put(&stage.join("FactoryServer.exe"), b"new server")?;
        put(
            &stage.join("Engine/new-steam-module.dll"),
            b"new Steam payload",
        )?;
        put(&stage.join("Engine/custom.md"), b"copied external file")?;
        put(&stage.join("notes.txt"), b"copied owner notes")?;
        put(
            &stage.join("FactoryGame/Saved/SaveGames/Example.sav"),
            b"copied world",
        )?;
        for marker in [ownership::MARKER, ownership::MANIFEST] {
            fs::copy(f.server.join(marker), stage.join(marker))?;
        }
        ownership::refresh(&f.data, &f.server, &stage)?;
        let paths = ownership::payload(&stage)?;
        assert!(paths.contains(Path::new(r"Engine\new-steam-module.dll")));
        assert!(!paths.contains(Path::new(r"Engine\custom.md")));
        assert!(!paths.contains(Path::new("notes.txt")));

        let prior = super::folder_of(&f.server)?.join("versions/version-123");
        fs::create_dir_all(prior.parent().unwrap())?;
        fs::rename(&f.server, &prior)?;
        fs::rename(&stage, &f.server)?;
        let review = inspect_at(&f.app, &f.data, &f.saved)?;
        remove_at(
            &f.app,
            &f.data,
            &f.saved,
            &review,
            Options {
                server: true,
                ..Options::default()
            },
        )?;
        assert!(!f.server.join("Engine/new-steam-module.dll").exists());
        assert!(!prior.join("FactoryServer.exe").exists());
        assert!(
            !prior
                .join("Engine/Binaries/Win64/FactoryServer-Win64-Shipping.exe")
                .exists()
        );
        assert!(
            f.server
                .join("FactoryGame/Saved/SaveGames/Example.sav")
                .exists()
        );
        assert!(
            prior
                .join("FactoryGame/Saved/SaveGames/Example.sav")
                .exists()
        );
        assert!(f.server.join("Engine/custom.md").exists());
        assert!(prior.join("Engine/custom.md").exists());
        assert!(f.owned_steam.exists());
        Ok(())
    }

    #[test]
    fn full_cleanup_erases_only_the_two_explicit_folders() -> Result<()> {
        let f = fixture()?;
        let reviewed = purge_plan(&f.app, &f.data)?;
        let private = f.app.join("manual world.sav");
        let private_data = f.data.join("userdata/odd.file");
        put(&private, b"explicitly remove in full mode")?;
        put(&private_data, b"explicitly remove in full mode")?;
        let wrong = Purge {
            roots: vec![f.external.clone(), f.data.clone()],
        };
        assert!(purge_at(&f.app, &f.data, &wrong).is_err());
        assert!(private.exists() && private_data.exists());
        assert!(purge_plan(&f.app, &f.app.join("nested")).is_err());
        purge_at(&f.app, &f.data, &reviewed)?;
        assert!(!f.app.exists() && !f.data.exists());
        assert!(f.external.exists() && f.saved.join("Shared.sav").exists());
        assert!(
            f.server.exists(),
            "Externally located game folders require separate cleanup"
        );
        Ok(())
    }

    #[test]
    fn clean_reinstall_erases_legacy_default_server_tools_and_staged_download() -> Result<()> {
        let f = fixture()?;
        let server = f
            .data
            .parent()
            .unwrap()
            .join(ownership::DEFAULT_SERVER_FOLDER);
        let staging = folder_of(&server)?;
        put(&server.join("FactoryServer.exe"), b"legacy install")?;
        put(
            &server.join("steamapps/appmanifest_1690800.acf"),
            br#""AppState" { "appid" "1690800" "StateFlags" "4" }"#,
        )?;
        put(
            &staging.join("stage-interrupted/partial.bin"),
            b"leftover download",
        )?;
        put(&staging.join("swap.json"), b"leftover journal")?;
        put(&f.data.join("guided-setup.json"), b"false")?;
        put(
            &f.owned_steam.join("userdata/0/config.vdf"),
            b"Valve bootstrap data",
        )?;
        let reviewed = purge_plan(&f.app, &f.data)?;
        assert!(reviewed.includes(&server));
        assert!(reviewed.includes(&staging));
        assert!(reviewed.includes(&f.owned_steam));
        assert!(!reviewed.includes(&f.external));
        purge_at(&f.app, &f.data, &reviewed)?;
        for path in [&server, &staging, &f.data, &f.app] {
            assert!(!path.exists(), "reinstall still sees {}", path.display());
        }
        assert!(f.external.join("FactoryServer.exe").is_file());
        assert!(f.saved.join("Shared.sav").is_file());
        assert!(!f.data.join("guided-setup.json").exists());
        assert!(
            fs::read_dir(server.parent().unwrap())?
                .all(|entry| { entry.is_ok_and(|entry| entry.path() != server) })
        );
        Ok(())
    }

    #[test]
    fn same_named_folder_is_not_proof_of_a_legacy_server() -> Result<()> {
        let f = fixture()?;
        let server = f
            .data
            .parent()
            .unwrap()
            .join(ownership::DEFAULT_SERVER_FOLDER);
        put(&server.join("notes.txt"), b"keep my files")?;
        put(&server.join("FactoryServer.exe"), b"an arbitrary copy")?;
        let reviewed = purge_plan(&f.app, &f.data)?;
        assert!(!reviewed.includes(&server));
        purge_at(&f.app, &f.data, &reviewed)?;
        assert!(server.join("notes.txt").exists());
        Ok(())
    }

    #[test]
    fn unrelated_steam_data_is_skipped_without_blocking_other_cleanup() -> Result<()> {
        let f = fixture()?;
        let review = inspect_at(&f.app, &f.data, &f.saved)?;
        let unrelated = f.owned_steam.join("steamapps/appmanifest_480.acf");
        let userdata = f.owned_steam.join("userdata/123/config.vdf");
        put(&unrelated, b"not part of SatisHost")?;
        put(&userdata, b"preserve the Steam user data")?;
        let receipt = remove_at(
            &f.app,
            &f.data,
            &f.saved,
            &review,
            Options {
                steamcmd: true,
                cache: true,
                ..Options::default()
            },
        )?;
        assert!(
            receipt
                .iter()
                .any(|warning| warning.contains("Kept SteamCMD"))
        );
        assert_eq!(fs::read(&unrelated)?, b"not part of SatisHost");
        assert_eq!(fs::read(&userdata)?, b"preserve the Steam user data");
        assert!(
            !f.data.join("settings.json").exists(),
            "Other scoped cleanup should still run"
        );
        assert!(
            f.owned_steam.join("steamcmd.exe").exists(),
            "The unverified copy stays intact"
        );
        Ok(())
    }
}
