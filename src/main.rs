#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

mod api;
mod app;
mod app_update;
mod files;
mod install_status;
mod installer;
mod mod_staging;
mod network_tuning;
#[cfg(windows)]
mod prerequisites;
mod process;
mod server_ownership;
mod steam;
mod worker;

fn native_options(viewport: eframe::egui::ViewportBuilder) -> eframe::NativeOptions {
    eframe::NativeOptions {
        viewport,
        // Windowed Windows OpenGL can spend substantial CPU waiting in a
        // synchronized buffer swap, particularly on non-active desktops.
        // Keep presentation event-driven; telemetry has its own paced timer.
        vsync: !cfg!(windows) || std::env::var_os("SATISHOST_FORCE_VSYNC").is_some(),
        ..Default::default()
    }
}

fn main() -> eframe::Result<()> {
    // The separate preview mode never creates a worker, installs packages,
    // opens network ports, or resolves any existing server paths.
    let quick_preview = std::env::args_os()
        .skip(1)
        .any(|arg| arg == "--quick-preview");
    if quick_preview
        || cfg!(feature = "power-preview-only")
        || std::env::args_os()
            .skip(1)
            .any(|arg| arg == "--power-preview")
        || std::env::current_exe()
            .ok()
            .and_then(|p| {
                p.file_stem()
                    .map(|s| s.to_string_lossy().to_ascii_lowercase())
            })
            .is_some_and(|s| s == "satishost-power-test")
    {
        let viewport = eframe::egui::ViewportBuilder::default()
            .with_inner_size([1240.0, 810.0])
            .with_min_inner_size([600.0, 475.0])
            .with_decorations(!cfg!(target_os = "windows"))
            .with_transparent(false);
        #[cfg(windows)]
        let viewport = match app::icon_data() {
            Some(icon) => viewport.with_icon(icon),
            None => viewport,
        };
        let options = native_options(viewport);
        return eframe::run_native(
            if cfg!(feature = "power-preview-only")
                && std::env::args_os().any(|arg| arg == "--save-world-preview")
            {
                "SatisHost - Save World audio test"
            } else if cfg!(feature = "power-preview-only")
                && std::env::args_os().any(|arg| arg == "--save-library-preview")
            {
                "SatisHost - Save Library test"
            } else {
                "SatisHost · Polish preview"
            },
            options,
            Box::new(move |cc| Ok(Box::new(app::Hub::new_power_preview(cc, quick_preview)))),
        );
    }

    let installed = files::installed_root().is_some();
    let override_path = |name| {
        (!installed)
            .then(|| std::env::var_os(name).map(std::path::PathBuf::from))
            .flatten()
    };
    let data = override_path("SATISHOST_DATA_DIR").unwrap_or_else(files::data_dir);
    let server = override_path("SATISHOST_SERVER_DIR");
    if std::env::args_os()
        .skip(1)
        .any(|arg| arg == "--install-server-console")
    {
        if let Err(error) = worker::install_from_setup(data, server) {
            use std::io::{self, Write};
            let message = error.to_string().replace(['\r', '\n', '\t'], " ");
            let _ = writeln!(io::stdout().lock(), "\t{message}");
            std::process::exit(1);
        }
        return Ok(());
    }
    let prepare_steam = std::env::args_os()
        .skip(1)
        .any(|arg| arg == "--prepare-steamcmd");
    #[cfg(windows)]
    let start_hidden = !prepare_steam
        && app::close_to_tray_enabled(&data)
        && data.join("window-seen.json").is_file()
        && !std::env::args_os().skip(1).any(|arg| arg == "--show");
    #[cfg(windows)]
    if app::restore_existing(&data) {
        return Ok(());
    }

    let viewport = eframe::egui::ViewportBuilder::default()
        .with_inner_size([1160.0, 770.0])
        .with_min_inner_size([480.0, 360.0])
        .with_decorations(!cfg!(target_os = "windows"))
        .with_transparent(false);
    #[cfg(windows)]
    let viewport = match app::icon_data() {
        Some(icon) => viewport.with_icon(icon),
        None => viewport,
    };
    let options = native_options(viewport);
    eframe::run_native(
        "SatisHost",
        options,
        Box::new(move |cc| {
            #[cfg(windows)]
            let tray_scope = data.clone();
            let hub = app::Hub::new(cc, data, server, prepare_steam);
            #[cfg(windows)]
            let hub = {
                let mut hub = hub;
                if !start_hidden && files::validate_managed_storage(&tray_scope, None).is_ok() {
                    let seen = tray_scope.join("window-seen.json");
                    if !seen.exists() {
                        let _ = files::atomic_json(&seen, &true);
                    }
                }
                hub.attach_tray(cc, &tray_scope, start_hidden);
                hub
            };
            Ok(Box::new(hub))
        }),
    )
}
