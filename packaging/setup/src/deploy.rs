use crate::{
    package_footer::{self, Maintenance},
    shell,
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom, Write},
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;
const MARK: &str = ".satishost-install.json";
const RETAINED: &str = ".satishost-retained";
const APP: &str = "SatisHost.exe";
const REMOVE: &str = "Uninstall SatisHost.exe";
const ID: &str = "SatisHost.Windows.User.1";
#[derive(Deserialize, Serialize)]
struct Record {
    product: String,
    hub_sha256: String,
    maintenance_sha256: String,
}
pub struct Layout {
    pub dir: PathBuf,
    pub menu: PathBuf,
    pub desk: PathBuf,
    pub register: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MaintenanceAction {
    Update,
    Repair,
}

#[derive(Debug, Clone)]
pub struct ExistingInstall {
    pub version: Option<String>,
    pub update_reason: Option<&'static str>,
    pub repair_reason: Option<&'static str>,
    pub intact: bool,
}

impl ExistingInstall {
    pub fn reason(&self, action: MaintenanceAction) -> Option<&'static str> {
        match action {
            MaintenanceAction::Update => self.update_reason,
            MaintenanceAction::Repair => self.repair_reason,
        }
    }
}

pub struct Package {
    pub src: PathBuf,
    pub compressed: u64,
    pub plain: u64,
    payload_offset: u64,
    pub sha: [u8; 32],
    maintenance: Option<Maintenance>,
}
impl Package {
    pub fn open(src: &Path) -> Result<Self> {
        let footer = package_footer::read_footer(File::open(src)?)?;
        Ok(Self {
            src: src.to_path_buf(),
            compressed: footer.compressed,
            plain: footer.plain,
            payload_offset: footer.payload_offset,
            sha: footer.sha256,
            maintenance: footer.maintenance,
        })
    }
}
fn digest_bytes(p: &Path) -> Result<[u8; 32]> {
    let mut f = File::open(p)?;
    let mut sha = Sha256::new();
    io::copy(&mut f, &mut sha)?;
    Ok(sha.finalize().into())
}
fn hex_digest(sha: &[u8]) -> String {
    sha.iter().map(|x| format!("{x:02x}")).collect()
}
fn digest(p: &Path) -> Result<String> {
    Ok(hex_digest(&digest_bytes(p)?))
}
pub fn record_path(dir: &Path) -> PathBuf {
    dir.join(MARK)
}
fn read_record(dir: &Path) -> Result<Record> {
    let path = record_path(dir);
    let m = fs::symlink_metadata(&path)?;
    ensure!(
        m.is_file() && m.file_attributes() & 0x400 == 0 && m.len() <= 16 * 1024,
        "The SatisHost installation receipt is not a regular file."
    );
    let r: Record = serde_json::from_slice(&fs::read(path)?)?;
    let is_digest = |s: &str| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit());
    ensure!(
        is_digest(&r.hub_sha256) && is_digest(&r.maintenance_sha256),
        "The SatisHost installation receipt is invalid."
    );
    ensure!(
        r.product == ID,
        "This folder is not a managed SatisHost installation."
    );
    Ok(r)
}
fn check_managed(dir: &Path) -> Result<Record> {
    let r = read_record(dir)?;
    for (file, expect) in [(APP, &r.hub_sha256), (REMOVE, &r.maintenance_sha256)] {
        let f = dir.join(file);
        ensure!(
            fs::symlink_metadata(&f)?.file_attributes() & 0x400 == 0,
            "Refusing a redirected package file."
        );
        ensure!(
            digest(&f)? == *expect,
            "Installed file differs from its recorded version. Back it up before changing this installation."
        );
    }
    Ok(r)
}
type Version = [u16; 4];

fn package_version() -> Version {
    let mut out = [0; 4];
    for (part, slot) in env!("SATISHOST_VERSION_DISPLAY").split('.').zip(&mut out) {
        *slot = part.parse().expect("numeric setup version");
    }
    out
}

fn file_version(path: &Path) -> Option<Version> {
    use std::ptr::null_mut;
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileVersionInfoSizeW, GetFileVersionInfoW, VS_FIXEDFILEINFO, VerQueryValueW,
    };
    let wide = shell::wide(path.as_os_str());
    unsafe {
        let mut ignored = 0;
        let bytes = GetFileVersionInfoSizeW(wide.as_ptr(), &mut ignored);
        if bytes == 0 || bytes > 4 * 1024 * 1024 {
            return None;
        }
        let mut buffer = vec![0u32; (bytes as usize).div_ceil(4)];
        if GetFileVersionInfoW(wide.as_ptr(), 0, bytes, buffer.as_mut_ptr().cast()) == 0 {
            return None;
        }
        let mut info = null_mut();
        let mut len = 0;
        if VerQueryValueW(
            buffer.as_ptr().cast(),
            [b'\\' as u16, 0].as_ptr(),
            &mut info,
            &mut len,
        ) == 0
            || info.is_null()
            || (len as usize) < std::mem::size_of::<VS_FIXEDFILEINFO>()
        {
            return None;
        }
        let info = std::ptr::read_unaligned(info.cast::<VS_FIXEDFILEINFO>());
        (info.dwSignature == 0xfeef04bd).then_some([
            (info.dwFileVersionMS >> 16) as u16,
            info.dwFileVersionMS as u16,
            (info.dwFileVersionLS >> 16) as u16,
            info.dwFileVersionLS as u16,
        ])
    }
}

fn version_label([major, minor, patch, build]: Version) -> String {
    if build == 0 {
        format!("{major}.{minor}.{patch}")
    } else {
        format!("{major}.{minor}.{patch}.{build:02}")
    }
}

fn ordinary_file(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(m) => {
            ensure!(
                m.is_file() && m.file_attributes() & 0x400 == 0,
                "Refusing a redirected or non-file package component."
            );
            Ok(true)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

fn file_matches(path: &Path, sha: &str) -> Result<bool> {
    Ok(ordinary_file(path)? && digest(path)? == sha)
}

fn update_block_reason(
    same_build: bool,
    intact: bool,
    current: Option<Version>,
    offered: Version,
) -> Option<&'static str> {
    if same_build {
        Some("This build is already installed.")
    } else if !intact {
        Some("Repair with the matching installer first.")
    } else if let Some(v) = current {
        (v > offered).then_some("This package is older than the installed app.")
    } else {
        Some("Setup could not verify the installed version.")
    }
}

/// Only the matching package can repair an installation. Updating a different
/// build requires an intact starting point and forbids an older release.
pub fn existing_install(pkg: &Package, dir: &Path) -> Result<Option<ExistingInstall>> {
    safe_dir(dir)?;
    if !ordinary_file(&record_path(dir))? {
        return Ok(None);
    }
    let rec = read_record(dir)?;
    let app = dir.join(APP);
    let uninstaller = dir.join(REMOVE);
    let app_intact = file_matches(&app, &rec.hub_sha256)?;
    let tool_intact = file_matches(&uninstaller, &rec.maintenance_sha256)?;
    let intact = app_intact && tool_intact;
    let current = app_intact
        .then(|| file_version(&app))
        .flatten()
        .or_else(|| tool_intact.then(|| file_version(&uninstaller)).flatten());
    let same_build = rec.hub_sha256 == hex_digest(&pkg.sha);
    let update_reason = update_block_reason(same_build, intact, current, package_version());
    let repair_reason = (!same_build).then_some("Repair needs the installer for this exact build.");
    Ok(Some(ExistingInstall {
        version: current.map(version_label),
        update_reason,
        repair_reason,
        intact,
    }))
}

fn verify_maintenance(pkg: &Package, dir: &Path, action: MaintenanceAction) -> Result<()> {
    let found =
        existing_install(pkg, dir)?.context("No managed SatisHost installation was found.")?;
    if let Some(reason) = found.reason(action) {
        bail!("{reason}");
    }
    preflight_idle(dir)
}

fn retain_damaged_files(dir: &Path) -> Result<Option<PathBuf>> {
    let rec = read_record(dir)?;
    let mut changed = Vec::new();
    for (file, expect) in [(APP, rec.hub_sha256), (REMOVE, rec.maintenance_sha256)] {
        let path = dir.join(file);
        if ordinary_file(&path)? && digest(&path)? != expect {
            changed.push((path, file));
        }
    }
    if changed.is_empty() {
        return Ok(None);
    }
    let backup = tempfile::Builder::new()
        .prefix("SatisHost repair backup ")
        .tempdir_in(dir)?;
    for (path, file) in changed {
        fs::copy(path, backup.path().join(file))
            .context("Could not back up the replaced app file.")?;
    }
    Ok(Some(backup.keep()))
}

const PREVIOUS_HUB: &str = "181c4f20c61ff73c152baff0f270eb06169aee2ab4b38ced8a27946fa2ac286a";

const QUICK_ACCESS_HUB: &str = "0367927f17c0b8de31f9ba9a3ce498156253bfac6295684523ca0667a4038ae4";

pub fn recovery_only(l: &Layout) -> Result<bool> {
    if !cfg!(feature = "legacy-uninstaller") || !l.register {
        return Ok(false);
    }
    let missing = match fs::symlink_metadata(&l.dir) {
        Ok(_) => false,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => true,
        Err(err) => return Err(err.into()),
    };
    Ok(missing && shell::registered()?.is_none())
}

pub fn validate_previous(dir: &Path) -> Result<()> {
    safe_dir(dir)?;
    let record = check_managed(dir)
        .context("The previously shared SatisHost build was not found in Windows Apps.")?;
    ensure!(
        [PREVIOUS_HUB, QUICK_ACCESS_HUB].contains(&record.hub_sha256.as_str()),
        "This tool supports the two previously shared SatisHost builds. Use the matching installed SatisHost uninstaller for other builds."
    );
    Ok(())
}

pub fn previous_self_test(old_setup: &Path) -> Result<String> {
    let tmp = tempfile::Builder::new()
        .prefix("satishost-previous-uninstall-test-")
        .tempdir()?;
    let layout = Layout {
        dir: tmp.path().join("Programs/SatisHost"),
        menu: tmp.path().join("Start"),
        desk: tmp.path().join("Desktop"),
        register: false,
    };
    let package = Package::open(old_setup)?;
    install(&package, &layout, true, true, &mut |_| {})?;
    validate_previous(&layout.dir)?;
    let receipt_path = record_path(&layout.dir);
    let mut record = read_record(&layout.dir)?;
    let original = fs::read(layout.dir.join(APP))?;
    fs::write(layout.dir.join(APP), b"another build")?;
    record.hub_sha256 = digest(&layout.dir.join(APP))?;
    fs::write(&receipt_path, serde_json::to_vec(&record)?)?;
    ensure!(
        validate_previous(&layout.dir).is_err(),
        "Different installed build not rejected"
    );
    fs::write(layout.dir.join(APP), original)?;
    record.hub_sha256 = digest(&layout.dir.join(APP))?;
    fs::write(&receipt_path, serde_json::to_vec(&record)?)?;
    validate_previous(&layout.dir)?;
    let other = layout.dir.join("Personal world.sav");
    fs::write(&other, b"keep this")?;
    uninstall(&layout, None, None)?;
    ensure!(
        !layout.dir.join(APP).exists()
            && !layout.desk.join("SatisHost.lnk").exists()
            && !layout.menu.join("SatisHost.lnk").exists()
            && fs::read(&other)? == b"keep this",
        "Removal did not leave the expected files"
    );
    Ok("PASS: previously shared package accepted, different build refused, matching application and shortcuts removed; personal file retained.".into())
}

pub(crate) fn preflight_idle(dir: &Path) -> Result<()> {
    // A running Windows image cannot be opened for writing. Do not move the
    // first binary only to discover the second one is still mapped/in use.
    for file in [APP, REMOVE] {
        let path = dir.join(file);
        if !ordinary_file(&path)? {
            continue;
        }
        std::fs::OpenOptions::new()
            .write(true)
            .open(path)
            .with_context(|| {
                format!("Close SatisHost and any other setup windows before changing {file}.")
            })?;
    }
    Ok(())
}
fn safe_dir(dir: &Path) -> Result<()> {
    use std::path::Component;
    ensure!(
        dir.is_absolute()
            && dir.parent().is_some_and(|p| p.parent().is_some())
            && !dir
                .components()
                .any(|p| matches!(p, Component::ParentDir | Component::CurDir)),
        "Select an application subfolder, not a drive root."
    );
    for p in dir.ancestors() {
        if let Ok(m) = fs::symlink_metadata(p) {
            ensure!(
                m.file_attributes() & 0x400 == 0,
                "Choose a local folder, not a junction or symbolic link."
            );
        }
    }
    Ok(())
}
fn replace_files(mut staged: Vec<(NamedTempFile, PathBuf)>) -> Result<()> {
    let mut applied: Vec<(PathBuf, Option<tempfile::TempPath>)> = Vec::new();
    let result = (|| {
        for (mut tmp, path) in staged.drain(..) {
            tmp.flush()?;
            tmp.as_file().sync_all()?;
            let backup = if path.exists() {
                let old =
                    NamedTempFile::new_in(path.parent().context("No parent")?)?.into_temp_path();
                fs::rename(&path, &old)
                    .context("Close SatisHost before updating or reinstalling it.")?;
                Some(old)
            } else {
                None
            };
            applied.push((path.clone(), backup));
            tmp.persist(&path)
                .context("Could not place the application file.")?;
        }
        Ok(())
    })();
    if result.is_err() {
        for (p, b) in applied.into_iter().rev() {
            if p.is_file() {
                fs::remove_file(&p)?;
            }
            if let Some(old) = b {
                old.persist(p)?;
            }
        }
    }
    result
}
fn retained(dir: &Path) -> Result<bool> {
    use std::os::windows::fs::MetadataExt;
    let marker = dir.join(RETAINED);
    let Ok(meta) = fs::symlink_metadata(&marker) else {
        return Ok(false);
    };
    if !meta.is_file() || meta.file_attributes() & 0x400 != 0 || meta.len() != ID.len() as u64 {
        return Ok(false);
    }
    Ok(fs::read_to_string(marker)? == ID && !dir.join(APP).exists() && !dir.join(REMOVE).exists())
}

pub fn install(
    pkg: &Package,
    l: &Layout,
    desktop: bool,
    start_menu: bool,
    progress: &mut impl FnMut(f32),
) -> Result<Vec<String>> {
    install_inner(pkg, l, None, desktop, start_menu, progress)
}

pub fn maintain(
    pkg: &Package,
    l: &Layout,
    action: MaintenanceAction,
    progress: &mut impl FnMut(f32),
) -> Result<Vec<String>> {
    install_inner(pkg, l, Some(action), false, false, progress)
}

fn install_inner(
    pkg: &Package,
    l: &Layout,
    action: Option<MaintenanceAction>,
    desktop: bool,
    start_menu: bool,
    progress: &mut impl FnMut(f32),
) -> Result<Vec<String>> {
    safe_dir(&l.dir)?;
    if action == Some(MaintenanceAction::Update) {
        crate::cleanup::guard_processes(&[&l.dir])?;
    }
    if let Some(action) = action {
        verify_maintenance(pkg, &l.dir, action)?;
    } else {
        fs::create_dir_all(&l.dir).context("Could not create the installation folder.")?;
        ensure!(
            fs::read_dir(&l.dir)?.next().is_none() || retained(&l.dir)?,
            "This folder already contains files. Choose an empty SatisHost folder; your server and saves are not an install destination."
        );
    }
    let mut src = File::open(&pkg.src)?;
    src.seek(SeekFrom::Start(pkg.payload_offset))?;
    let mut reader = lzma_rust2::XzReader::new(src.take(pkg.compressed), false);
    let mut hub = NamedTempFile::new_in(&l.dir)?;
    let mut h = Sha256::new();
    let mut bytes = 0u64;
    let mut buf = vec![0u8; 65536];
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        bytes += n as u64;
        ensure!(
            bytes <= pkg.plain,
            "The decompressed package exceeded its declared size."
        );
        h.update(&buf[..n]);
        hub.write_all(&buf[..n])?;
        progress(bytes as f32 / pkg.plain as f32 * 0.85);
    }
    ensure!(
        bytes == pkg.plain && h.finalize()[..] == pkg.sha,
        "Package integrity check failed. Download a fresh installer."
    );
    let mut tool = NamedTempFile::new_in(&l.dir)?;
    let mut tool_source = File::open(&pkg.src)?;
    let tool_size = if let Some(maintenance) = pkg.maintenance {
        tool_source.seek(SeekFrom::Start(maintenance.offset))?;
        maintenance.bytes
    } else {
        // V1 reuses the PE prefix exactly as legacy installs recorded it.
        pkg.payload_offset
    };
    ensure!(
        io::copy(&mut tool_source.take(tool_size), &mut tool)? == tool_size,
        "The packaged uninstaller is incomplete."
    );
    tool.flush()?;
    let tool_hash = digest_bytes(tool.path())?;
    if let Some(maintenance) = pkg.maintenance {
        ensure!(
            tool_hash == maintenance.sha256,
            "Uninstaller integrity check failed. Download a fresh installer."
        );
    }
    let rec = Record {
        product: ID.into(),
        hub_sha256: hex_digest(&pkg.sha),
        maintenance_sha256: hex_digest(&tool_hash),
    };
    let mut mark = NamedTempFile::new_in(&l.dir)?;
    serde_json::to_writer(mark.as_file_mut(), &rec)?;
    // Recheck immediately before placing anything in case the application or
    // another installer was opened while we verified the package.
    if action == Some(MaintenanceAction::Update) {
        crate::cleanup::guard_processes(&[&l.dir])?;
    }
    let repair_backup = if let Some(action) = action {
        verify_maintenance(pkg, &l.dir, action)?;
        if action == MaintenanceAction::Repair {
            retain_damaged_files(&l.dir)?
        } else {
            None
        }
    } else {
        ensure!(
            !ordinary_file(&record_path(&l.dir))?
                && !ordinary_file(&l.dir.join(APP))?
                && !ordinary_file(&l.dir.join(REMOVE))?,
            "Another SatisHost installation was created while setup was running."
        );
        None
    };
    replace_files(vec![
        (hub, l.dir.join(APP)),
        (tool, l.dir.join(REMOVE)),
        (mark, record_path(&l.dir)),
    ])?;
    progress(0.93);
    let mut warnings = vec![];
    if l.register
        && let Err(e) = shell::register(&l.dir, pkg.plain + tool_size)
    {
        warnings.push(format!("Windows Apps registration: {e}"));
    }
    if action.is_none() {
        for (folder, enabled) in [(&l.menu, start_menu), (&l.desk, desktop)] {
            let result = if enabled {
                shell::shortcut(folder, &l.dir.join(APP))
            } else {
                shell::remove_our_link(folder, &l.dir.join(APP))
            };
            if let Err(error) = result {
                warnings.push(format!("Shortcut: {error}"));
            }
        }
    }
    if let Some(backup) = repair_backup {
        warnings.push(format!(
            "Replaced app files were backed up to {}.",
            backup.display()
        ));
    }
    progress(1.);
    Ok(warnings)
}
pub fn uninstall(
    l: &Layout,
    reviewed: Option<&crate::cleanup::Inventory>,
    purge: Option<&crate::cleanup::Purge>,
) -> Result<Vec<String>> {
    if recovery_only(l)? {
        let plan = purge.context("Select Full cleanup and confirm the reviewed folders.")?;
        crate::cleanup::purge_components(&l.dir, plan)?;
        return Ok(vec![]);
    }
    safe_dir(&l.dir)?;
    if cfg!(feature = "legacy-uninstaller") && l.register {
        validate_previous(&l.dir)?;
    } else {
        check_managed(&l.dir)?;
    }
    preflight_idle(&l.dir)?;
    let purge = purge.filter(|_| l.register);
    if let Some(plan) = purge {
        crate::cleanup::validate_purge(&l.dir, plan)?;
    }
    let hub = l.dir.join(APP);
    let mut warnings = if let Some(inventory) = reviewed.filter(|_| l.register) {
        let filtered = purge.map(|plan| inventory.outside(plan));
        let inventory = filtered.as_ref().unwrap_or(inventory);
        crate::cleanup::remove(
            &l.dir,
            inventory,
            crate::cleanup::Options {
                server: !inventory.servers.is_empty(),
                steamcmd: purge.is_none() && inventory.steamcmd,
                cache: purge.is_none() && inventory.cache,
            },
            purge,
        )?
    } else {
        Vec::new()
    };
    if let Some(plan) = purge {
        crate::cleanup::purge_components(&l.dir, plan)?;
    }
    // Stage both owned binaries as one reversible operation. In-use files must
    // not leave a half-removed app with a receipt that cannot be retried.
    let stage = tempfile::Builder::new()
        .prefix(".removed-")
        .tempdir_in(&l.dir)?;
    let mut moved = Vec::new();
    for name in [APP, REMOVE] {
        if let Err(e) = fs::rename(l.dir.join(name), stage.path().join(name)) {
            for old in moved.iter().rev() {
                fs::rename(stage.path().join(old), l.dir.join(old))?;
            }
            return Err(e).with_context(|| format!("Close SatisHost before removing {name}."));
        }
        moved.push(name);
    }
    stage.close()?;
    for dir in [&l.desk, &l.menu] {
        if let Err(e) = shell::remove_our_link(dir, &hub) {
            warnings.push(format!("Shortcut: {e}"));
        }
    }
    if l.register {
        shell::unregister(&l.dir)?;
    }
    fs::remove_file(record_path(&l.dir))?;
    if let Some(plan) = purge {
        ensure!(plan.includes(&l.dir), "The app folder was not reviewed.");
        crate::cleanup::erase_app(&l.dir)?;
        return Ok(warnings);
    }
    let retained_marker = l.dir.join(RETAINED);
    if retained(&l.dir)? {
        fs::remove_file(&retained_marker)?;
    }
    if fs::read_dir(&l.dir)?.next().is_none() {
        fs::remove_dir(&l.dir)?;
    } else if l.dir.join("state").is_dir() || l.dir.join("server").is_dir() {
        // Standard uninstall intentionally leaves the server and worlds.
        // Permit setup to reclaim only its former location, not a foreign app.
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(retained_marker)?;
        use std::io::Write;
        file.write_all(ID.as_bytes())?;
    }
    Ok(warnings)
}
/// Creates only a temporary QA state; never use as a production migration.
pub fn make_different_build_fixture(dir: &Path) -> Result<()> {
    let mut rec = check_managed(dir)?;
    let hub = dir.join(APP);
    fs::write(&hub, b"isolated setup test: previous managed build")?;
    rec.hub_sha256 = digest(&hub)?;
    fs::write(record_path(dir), serde_json::to_vec(&rec)?)?;
    Ok(())
}

pub fn self_test(exe: &Path) -> Result<String> {
    let tmp = tempfile::Builder::new()
        .prefix("satishost-setup-test-")
        .tempdir()?;
    let layout = Layout {
        dir: tmp.path().join("Programs/SatisHost"),
        menu: tmp.path().join("Test Start"),
        desk: tmp.path().join("Test Desktop"),
        register: false,
    };
    let p = Package::open(exe)?;
    ensure!(
        existing_install(&p, &layout.dir)?.is_none(),
        "An empty fixture was detected as installed"
    );
    let mut progress = 0.;
    let w = install(&p, &layout, true, true, &mut |v| progress = v)?;
    ensure!(w.is_empty() && progress == 1., "Install warnings: {w:?}");
    check_managed(&layout.dir)?;
    if let Some(m) = p.maintenance {
        ensure!(
            digest_bytes(&layout.dir.join(REMOVE))? == m.sha256
                && fs::metadata(layout.dir.join(REMOVE))?.len() == m.bytes,
            "The installed uninstaller is not the separate verified PE."
        );
    }
    ensure!(
        shell::points_to(&layout.desk.join("SatisHost.lnk"), &layout.dir.join(APP))?,
        "Bad desktop link"
    );
    ensure!(
        shell::points_to(&layout.menu.join("SatisHost.lnk"), &layout.dir.join(APP))?,
        "Bad Start link"
    );
    let desk = layout.desk.join("SatisHost.lnk");
    let menu = layout.menu.join("SatisHost.lnk");
    let hub = layout.dir.join(APP);
    shell::remove_our_link(&layout.desk, &hub)?;
    ensure!(
        !desk.exists() && menu.exists(),
        "Desktop and Start shortcuts are independent"
    );
    let found = existing_install(&p, &layout.dir)?.context("Managed installation not detected")?;
    ensure!(
        found.intact && found.update_reason.is_some() && found.repair_reason.is_none(),
        "An identical build must enter Repair rather than Update"
    );
    ensure!(
        install(&p, &layout, false, false, &mut |_| {}).is_err(),
        "The fresh-install path allowed a managed reinstallation"
    );
    let other = layout.dir.join("my-world.sav");
    let state = layout.dir.join("state");
    let server = layout.dir.join("server");
    fs::create_dir(&state)?;
    fs::create_dir(&server)?;
    fs::write(&other, b"untouched")?;
    fs::write(state.join("settings.json"), b"fixture config")?;
    fs::write(server.join("mod.keep"), b"fixture mod")?;
    fs::write(&hub, b"locally replaced")?;
    ensure!(
        uninstall(&layout, None, None).is_err() && layout.dir.join(REMOVE).is_file(),
        "Modified files must not be removed"
    );
    fs::remove_file(layout.dir.join(REMOVE))?;
    let found = existing_install(&p, &layout.dir)?.context("Damaged installation not detected")?;
    ensure!(
        !found.intact && found.repair_reason.is_none(),
        "Matching package cannot repair damage"
    );
    maintain(&p, &layout, MaintenanceAction::Repair, &mut |_| {})?;
    check_managed(&layout.dir)?;
    ensure!(
        fs::read_dir(&layout.dir)?.flatten().any(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with("SatisHost repair backup ")
                && fs::read(entry.path().join(APP)).is_ok_and(|b| b == b"locally replaced")
        }),
        "Repair lost the locally changed file"
    );
    make_different_build_fixture(&layout.dir)?;
    let found = existing_install(&p, &layout.dir)?.context("Prior installation not detected")?;
    ensure!(
        found.intact && found.update_reason.is_none() && found.repair_reason.is_some(),
        "This package must Update rather than Repair a different intact build"
    );
    ensure!(
        maintain(&p, &layout, MaintenanceAction::Repair, &mut |_| {}).is_err(),
        "Repair replaced a different build"
    );
    maintain(&p, &layout, MaintenanceAction::Update, &mut |_| {})?;
    check_managed(&layout.dir)?;
    ensure!(
        fs::read(&other)? == b"untouched"
            && fs::read(state.join("settings.json"))? == b"fixture config"
            && fs::read(server.join("mod.keep"))? == b"fixture mod"
            && !desk.exists()
            && shell::points_to(&menu, &hub)?,
        "Maintenance changed a save, settings, mod, server, or shortcut"
    );
    let corrupt = tmp.path().join("corrupt.exe");
    fs::copy(exe, &corrupt)?;
    let corrupt_at = |path: &Path, pos: SeekFrom| -> Result<()> {
        let mut bad = fs::OpenOptions::new().read(true).write(true).open(path)?;
        let offset = bad.seek(pos)?;
        let mut v = [0u8; 1];
        bad.read_exact(&mut v)?;
        bad.seek(SeekFrom::Start(offset))?;
        bad.write_all(&[v[0] ^ 1])?;
        Ok(())
    };
    corrupt_at(
        &corrupt,
        SeekFrom::Start(p.payload_offset + p.compressed / 2),
    )?;
    let bad = Package::open(&corrupt)?;
    ensure!(
        maintain(&bad, &layout, MaintenanceAction::Repair, &mut |_| {}).is_err(),
        "Invalid payload digest accepted"
    );
    check_managed(&layout.dir)?;
    if let Some(m) = p.maintenance {
        let bad_tool = tmp.path().join("corrupt-tool.exe");
        fs::copy(exe, &bad_tool)?;
        corrupt_at(&bad_tool, SeekFrom::Start(m.offset + m.bytes / 2))?;
        let damaged = Package::open(&bad_tool)?;
        let reason = maintain(&damaged, &layout, MaintenanceAction::Repair, &mut |_| {})
            .err()
            .context("Corrupted uninstaller payload was accepted")?;
        ensure!(
            reason.to_string().contains("Uninstaller integrity"),
            "Wrong rejection: {reason:#}"
        );
        ensure!(
            digest_bytes(&layout.dir.join(REMOVE))? == m.sha256,
            "Rejected installer changed the prior uninstaller"
        );
        check_managed(&layout.dir)?;
        let mut lengths = fs::OpenOptions::new().write(true).open(&bad_tool)?;
        lengths.seek(SeekFrom::End(-72))?; // the V2 maintenance length field
        lengths.write_all(&u64::MAX.to_le_bytes())?;
        drop(lengths);
        ensure!(
            Package::open(&bad_tool).is_err(),
            "Out-of-range uninstaller length accepted"
        );
    }
    uninstall(&layout, None, None)?;
    ensure!(
        fs::read(&other)? == b"untouched"
            && !layout.dir.join(APP).exists()
            && !desk.exists()
            && !menu.exists(),
        "Uninstall failed to preserve user data or remove owned artifacts"
    );
    let foreign = Layout {
        dir: tmp.path().join("Unmanaged").join("SatisHost"),
        menu: tmp.path().join("Unmanaged Start"),
        desk: tmp.path().join("Unmanaged Desktop"),
        register: false,
    };
    fs::create_dir_all(&foreign.dir)?;
    let foreign_file = foreign.dir.join("my-world.sav");
    fs::write(&foreign_file, b"foreign")?;
    ensure!(
        install(&p, &foreign, false, false, &mut |_| {}).is_err()
            && fs::read(&foreign_file)? == b"foreign",
        "Setup accepted or changed a nonempty unmanaged folder."
    );

    // Exercise the real packaged worker without contacting Steam or touching
    // the profile's legacy server: an incomplete bundled depot must be
    // detected in this install's folder, not mistaken for a successful install.
    let isolated = Layout {
        dir: tmp.path().join("Clean reinstall").join("SatisHost"),
        menu: tmp.path().join("Clean Start"),
        desk: tmp.path().join("Clean Desktop"),
        register: false,
    };
    install(&p, &isolated, false, false, &mut |_| {})?;
    let bundled = isolated.dir.join("server");
    let steamapps = bundled.join("steamapps");
    fs::create_dir_all(&steamapps)?;
    fs::write(bundled.join("FactoryServer.exe"), b"incomplete test depot")?;
    fs::write(
        steamapps.join("appmanifest_1690800.acf"),
        br#""AppState" { "appid" "1690800" "StateFlags" "2" "buildid" "123" }"#,
    )?;
    let output = crate::launch_server_setup(&isolated.dir)?.wait_with_output()?;
    let status = String::from_utf8_lossy(&output.stdout);
    ensure!(
        !output.status.success() && status.contains("incomplete server"),
        "An incomplete bundled depot was not reported: {status}"
    );
    ensure!(
        isolated.dir.join("state/hub.lock").is_file(),
        "Hub state escaped its installation."
    );
    let keeper = isolated.dir.join("state/world-example.sav");
    fs::write(&keeper, b"preserve by default")?;
    uninstall(&isolated, None, None)?;
    install(&p, &isolated, false, false, &mut |_| {})?;
    ensure!(
        fs::read(&keeper)? == b"preserve by default",
        "Ordinary reinstall discarded retained data."
    );
    Ok(format!(
        "PASS: extracted and hash-verified {} bytes from {}; {}; Start/Desktop link targets; detected managed installs, updated a different build, repaired the exact build, recovered missing files and backed up damaged files; preserved worlds, settings, mods and existing shortcuts; uninstall; preserved foreign file; refused unmanaged folder; packaged worker used internal state and refused an incomplete depot; ordinary reinstall retained data. No real registry or shortcuts modified.",
        p.plain,
        p.compressed,
        if p.maintenance.is_some() {
            "separate uninstaller hash and length verified; corrupt PE and length refused"
        } else {
            "legacy V1 maintenance copy preserved"
        }
    ))
}

pub fn app_update_self_test(current_setup: &Path, old_setup: &Path) -> Result<String> {
    use std::os::windows::fs::OpenOptionsExt;
    let tmp = tempfile::tempdir()?;
    let layout = Layout {
        dir: tmp.path().join("Programs/SatisHost"),
        menu: tmp.path().join("Start"),
        desk: tmp.path().join("Desktop"),
        register: false,
    };
    let old = Package::open(old_setup)?;
    let current = Package::open(current_setup)?;
    install(&old, &layout, false, false, &mut |_| {})?;
    let exe = layout.dir.join(APP);
    let before = file_version(&exe).context("Old Setup does not provide a versioned app")?;
    ensure!(before < package_version(), "Expected an older package");
    for folder in ["state", "server"] {
        fs::create_dir_all(layout.dir.join(folder))?;
        fs::write(layout.dir.join(folder).join("keep.fixture"), folder)?;
    }
    // Simulate the old Windows image still being mapped with a read-only share.
    let busy = fs::OpenOptions::new().read(true).share_mode(1).open(&exe)?;
    ensure!(maintain(&current, &layout, MaintenanceAction::Update, &mut |_| {}).is_err(),
        "An open app executable was not protected");
    ensure!(digest_bytes(&exe)? == old.sha, "The failed handoff changed the old app");
    let release_lock = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(400));
        drop(busy);
    });
    crate::ui::wait_for_hub_exit(&layout.dir)?;
    release_lock.join().map_err(|_| anyhow::anyhow!("Fixture lock thread failed"))?;
    let mut progress = Vec::new();
    maintain(&current, &layout, MaintenanceAction::Update, &mut |p| progress.push(p))?;
    check_managed(&layout.dir)?;
    ensure!(file_version(&exe) == Some(package_version()) && digest_bytes(&exe)? == current.sha,
        "The new app version and receipt did not match");
    ensure!(progress.len() > 2 && progress.windows(2).all(|p| p[0] <= p[1])
        && progress.last() == Some(&1.0), "Update progress was incomplete");
    for folder in ["state", "server"] {
        ensure!(fs::read_to_string(layout.dir.join(folder).join("keep.fixture"))? == folder,
            "The app update replaced user data");
    }
    Ok(format!("PASS: {} to {}; refused the locked app, waited for its file to unlock, installed verified payload, reported progress and preserved state and server files. No real registry, live server or shortcuts changed.",
        version_label(before), env!("SATISHOST_VERSION_DISPLAY")))
}

#[cfg(test)]
mod maintenance_tests {
    use super::*;

    #[test]
    fn update_refuses_downgrades_and_unknown_or_damaged_installations() {
        let v = [0, 1, 6, 0];
        assert!(update_block_reason(false, true, Some([0, 1, 7, 0]), v).is_some());
        assert!(update_block_reason(false, false, Some([0, 1, 5, 0]), v).is_some());
        assert!(update_block_reason(false, true, None, v).is_some());
        assert!(update_block_reason(true, true, Some(v), v).is_some());
        assert!(update_block_reason(false, true, Some(v), v).is_none());
        assert!(update_block_reason(false, true, Some([0, 1, 5, 0]), v).is_none());
    }

    #[test]
    fn maintenance_uses_the_fourth_component_and_preserves_its_padding() {
        assert_eq!(version_label([0, 1, 8, 0]), "0.1.8");
        assert_eq!(version_label([0, 1, 8, 1]), "0.1.8.01");
        assert_eq!(version_label([0, 1, 8, 10]), "0.1.8.10");
        assert!(update_block_reason(false, true, Some([0, 1, 8, 0]), [0, 1, 8, 1]).is_none());
        assert!(update_block_reason(false, true, Some([0, 1, 8, 10]), [0, 1, 8, 2]).is_some());
        assert!(update_block_reason(false, true, Some([0, 1, 8, 99]), [0, 1, 9, 0]).is_none());
    }

    #[test]
    fn setup_executable_has_expected_version_resource() {
        assert_eq!(
            file_version(&std::env::current_exe().unwrap()),
            Some(package_version())
        );
    }
}
