#![windows_subsystem = "windows"]
#[cfg(all(feature = "installed-uninstaller", feature = "legacy-uninstaller"))]
compile_error!("Select either installed or legacy uninstall mode, not both.");
mod cleanup;
mod deploy;
mod package_footer;
mod shell;
mod ui;
use anyhow::{Context, Result, ensure};
use std::os::windows::process::CommandExt;
use std::{env, fs, path::Path, process::Command};
const NO_WINDOW: u32 = 0x08000000;

fn run() -> Result<()> {
    let exe = env::current_exe()?;
    let args: Vec<_> = env::args_os().skip(1).collect();
    if cfg!(feature = "installed-uninstaller") {
        ensure!(
            args.is_empty()
                || (args.len() == 1 && (args[0] == "--uninstall" || args[0] == "--remove-ui")),
            "Open the installed SatisHost uninstaller from Windows Apps."
        );
    }
    if args.first().is_some_and(|s| s == "--legacy-self-test") {
        ensure!(
            cfg!(feature = "legacy-uninstaller") && args.len() == 3,
            "Expected the previously distributed installer and a report path."
        );
        let result = deploy::previous_self_test(Path::new(&args[1]));
        fs::write(
            &args[2],
            match &result {
                Ok(summary) => summary.to_owned(),
                Err(error) => format!("FAILED: {error:#}"),
            },
        )?;
        result?;
        return Ok(());
    }
    if cfg!(feature = "legacy-uninstaller") {
        ensure!(
            args.is_empty(),
            "Open the previous-build uninstaller without arguments."
        );
        let layout = shell::layout()?;
        if !deploy::recovery_only(&layout)? {
            deploy::validate_previous(&layout.dir)?;
        }
        return ui::run(layout, None, true, None);
    }
    if args.first().is_some_and(|s| s == "--self-test-app-update") {
        ensure!(args.len() == 3, "Expected the older Setup and a test report path.");
        let result = deploy::app_update_self_test(&exe, Path::new(&args[1]));
        fs::write(&args[2], match &result {
            Ok(summary) => summary.to_owned(),
            Err(error) => format!("FAILED: {error:#}"),
        })?;
        result?;
        return Ok(());
    }
    if args.first().is_some_and(|s| s == "--self-test") {
        ensure!(args.len() == 2, "Expected a path for the test report.");
        let result = deploy::self_test(&exe);
        fs::write(
            &args[1],
            match &result {
                Ok(s) => s.to_owned(),
                Err(e) => format!("FAILED: {e:#}"),
            },
        )?;
        result?;
        return Ok(());
    }
    if args
        .first()
        .is_some_and(|s| s == "--qa-ui" || s == "--qa-remove-ui" || s == "--qa-maintain-ui")
    {
        let tmp = tempfile::Builder::new()
            .prefix("satishost-isolated-ui-")
            .tempdir()?;
        let l = deploy::Layout {
            dir: tmp.path().join("Programs/SatisHost"),
            menu: tmp.path().join("Start"),
            desk: tmp.path().join("Desktop"),
            register: false,
        };
        let pkg = deploy::Package::open(&exe)?;
        if args[0] == "--qa-remove-ui" {
            deploy::install(&pkg, &l, true, true, &mut |_| {})?;
            if args.get(1).is_some_and(|arg| arg == "--qa-purge-fixture") {
                let fixture_data = l
                    .dir
                    .parent()
                    .context("Missing QA parent")?
                    .join("Simulated LocalAppData/SatisHost");
                fs::create_dir_all(&fixture_data)?;
                fs::write(fixture_data.join("profile.sav"), b"QA only")?;
                fs::write(l.dir.join("manual-notes.txt"), b"QA only")?;
            }
            return ui::run(l, None, true, None);
        }
        if args[0] == "--qa-maintain-ui" {
            deploy::install(&pkg, &l, true, true, &mut |_| {})?;
            if args.get(1).is_some_and(|arg| arg == "--qa-update-fixture") {
                deploy::make_different_build_fixture(&l.dir)?;
            } else if args.get(1).is_some_and(|arg| arg == "--qa-damaged-fixture") {
                fs::remove_file(l.dir.join("SatisHost.exe"))?;
            }
        }
        return ui::run(l, Some(pkg), false, None);
    }
    if args.first().is_some_and(|s| s == "--uninstall")
        || (args.is_empty()
            && exe
                .file_name()
                .is_some_and(|n| n.eq_ignore_ascii_case("Uninstall SatisHost.exe")))
    {
        let l = shell::layout()?;
        ensure!(
            fs::canonicalize(&exe)? == fs::canonicalize(l.dir.join("Uninstall SatisHost.exe"))?,
            "Uninstall must start from the registered SatisHost directory."
        );
        ensure!(
            deploy::record_path(&l.dir).is_file(),
            "Installation receipt not found."
        );
        let tmp = tempfile::Builder::new()
            .prefix("SatisHost-maintenance-")
            .suffix(".exe")
            .tempfile_in(env::temp_dir())?;
        let (_, path) = tmp.keep()?;
        fs::copy(&exe, &path)?;
        Command::new(path)
            .arg("--remove-ui")
            .creation_flags(NO_WINDOW)
            .spawn()?;
        return Ok(());
    }
    if args.first().is_some_and(|s| s == "--app-update") {
        ensure!(
            args.len() == 3 && !cfg!(feature = "installed-uninstaller"),
            "Invalid app update handoff."
        );
        ensure!(
            args[2] == env!("SATISHOST_VERSION_DISPLAY"),
            "This installer does not match the release selected in SatisHost."
        );
        let layout = shell::layout()?;
        let registered = shell::registered()?.context("No registered SatisHost installation.")?;
        ensure!(
            fs::canonicalize(Path::new(&args[1]))? == fs::canonicalize(&registered)?
                && fs::canonicalize(&layout.dir)? == fs::canonicalize(&registered)?,
            "The updater will not change a different SatisHost installation."
        );
        return ui::run_app_update(layout, deploy::Package::open(&exe)?);
    }
    let remove = args.first().is_some_and(|s| s == "--remove-ui");
    let layout = shell::layout()?;
    if remove {
        ensure!(
            deploy::record_path(&layout.dir).is_file(),
            "The installation receipt is missing."
        );
    }
    let pkg = if remove {
        None
    } else {
        Some(deploy::Package::open(&exe)?)
    };
    ui::run(layout, pkg, remove, None)
}
fn launch(dir: &Path, prep: bool, install_server: bool) -> Result<()> {
    let exe = dir.join("SatisHost.exe");
    ensure!(exe.is_file(), "Installed application not found.");
    let mut cmd = Command::new(exe);
    cmd.current_dir(dir).creation_flags(NO_WINDOW).arg("--show");
    if install_server {
        cmd.arg("--install-server-console");
    } else if prep {
        cmd.arg("--prepare-steamcmd");
    }
    cmd.spawn().context("Could not open SatisHost.")?;
    Ok(())
}
fn launch_server_setup(dir: &Path) -> Result<std::process::Child> {
    use std::process::Stdio;
    Command::new(dir.join("SatisHost.exe"))
        .current_dir(dir)
        .arg("--install-server-console")
        .creation_flags(NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("Could not start dedicated server setup.")
}

fn main() {
    if let Err(e) = run() {
        let txt = format!("{e:#}");
        if env::args_os().any(|x| x == "--self-test" || x == "--legacy-self-test" || x == "--self-test-app-update") {
            std::process::exit(1);
        }
        let layout = shell::layout().unwrap_or_else(|_| deploy::Layout {
            dir: env::temp_dir(),
            desk: env::temp_dir(),
            menu: env::temp_dir(),
            register: false,
        });
        if ui::run(layout, None, false, Some(txt.clone())).is_err() {
            ui::error_box(&txt);
        }
        std::process::exit(1);
    }
}
