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
    let r: Record = serde_json::from_slice(&fs::read(record_path(dir))?)?;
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

fn preflight_idle(dir: &Path) -> Result<()> {
    // A running Windows image cannot be opened for writing. Do not move the
    // first binary only to discover the second one is still mapped/in use.
    for file in [APP, REMOVE] {
        std::fs::OpenOptions::new()
            .write(true)
            .open(dir.join(file))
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
    safe_dir(&l.dir)?;
    fs::create_dir_all(&l.dir).context("Could not create the installation folder.")?;
    if record_path(&l.dir).exists() {
        check_managed(&l.dir)?;
        preflight_idle(&l.dir)?;
    } else {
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
    install(&p, &layout, false, true, &mut |_| {})?;
    ensure!(
        !layout.desk.join("SatisHost.lnk").exists() && layout.menu.join("SatisHost.lnk").exists(),
        "Disabling Desktop should not remove the Start shortcut"
    );
    install(&p, &layout, true, false, &mut |_| {})?;
    ensure!(
        layout.desk.join("SatisHost.lnk").exists() && !layout.menu.join("SatisHost.lnk").exists(),
        "Disabling Start should not remove the Desktop shortcut"
    );
    let other = layout.dir.join("my-world.sav");
    fs::write(&other, b"untouched")?;
    install(&p, &layout, true, true, &mut |_| {})?;
    ensure!(
        fs::read(&other)? == b"untouched",
        "User file changed on update"
    );
    let original = fs::read(layout.dir.join(APP))?;
    fs::write(layout.dir.join(APP), b"locally replaced")?;
    ensure!(
        uninstall(&layout, None, None).is_err() && layout.dir.join(REMOVE).is_file(),
        "Modified files must not be removed"
    );
    fs::write(layout.dir.join(APP), original)?;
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
        SeekFrom::End(if p.maintenance.is_some() { -33 } else { -1 }),
    )?;
    let bad = Package::open(&corrupt)?;
    ensure!(
        install(&bad, &layout, false, false, &mut |_| {}).is_err(),
        "Invalid payload digest accepted"
    );
    check_managed(&layout.dir)?;
    if let Some(m) = p.maintenance {
        let bad_tool = tmp.path().join("corrupt-tool.exe");
        fs::copy(exe, &bad_tool)?;
        corrupt_at(&bad_tool, SeekFrom::Start(m.offset + m.bytes / 2))?;
        let damaged = Package::open(&bad_tool)?;
        let reason = install(&damaged, &layout, false, false, &mut |_| {})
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
            && !layout.desk.join("SatisHost.lnk").exists(),
        "Uninstall failed to preserve user data or remove owned artifacts"
    );
    if install(&p, &layout, false, false, &mut |_| {}).is_ok() {
        bail!("Refused nonempty unmanaged folder test failed.");
    }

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
        "PASS: extracted and hash-verified {} bytes from {}; {}; Start/Desktop link targets; repair; uninstall; preserved foreign file; refused unmanaged folder; packaged worker used internal state and refused an incomplete depot; ordinary reinstall retained data. No real registry or shortcuts modified.",
        p.plain,
        p.compressed,
        if p.maintenance.is_some() {
            "separate uninstaller hash and length verified; corrupt PE and length refused"
        } else {
            "legacy V1 maintenance copy preserved"
        }
    ))
}
