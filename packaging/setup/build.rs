#[path = "../../build_version.rs"]
mod build_version;

use std::{env, fs, path::PathBuf, process::Command};
fn main() {
    println!("cargo:rerun-if-changed=resources/setup.rc");
    println!("cargo:rerun-if-changed=resources/setup.ico");
    println!("cargo:rerun-if-changed=resources/uninstall.ico");
    let (version, numbers) = build_version::read(
        &env::current_dir().expect("Cargo package directory").join("../.."),
        env!("CARGO_PKG_VERSION"),
    );
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    println!("cargo:rustc-link-arg=/MANIFEST:EMBED");
    println!("cargo:rustc-link-arg=/MANIFESTUAC:level='asInvoker' uiAccess='false'");
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo output"));
    let kits = PathBuf::from(env::var_os("ProgramFiles(x86)").expect("Windows SDK location"))
        .join("Windows Kits/10/bin");
    let mut tools: Vec<_> = fs::read_dir(kits)
        .expect("Windows 10/11 SDK")
        .flatten()
        .map(|e| e.path().join("x64/rc.exe"))
        .filter(|p| p.is_file())
        .collect();
    tools.sort();
    let rc = tools.last().expect("Install Windows SDK resource compiler");
    let dest = out.join("setup.res");
    let source = out.join("setup.rc");
    let template = fs::read_to_string("resources/setup.rc").expect("Read setup resource template");
    let remove = env::var_os("CARGO_FEATURE_INSTALLED_UNINSTALLER").is_some();
    let legacy = env::var_os("CARGO_FEATURE_LEGACY_UNINSTALLER").is_some();
    let (icons, description, name, filename) = if legacy {
        (
            r#"101 ICON "uninstall.ico""#,
            "SatisHost Legacy Uninstaller",
            "SatisHostLegacyUninstall",
            "SatisHostLegacyUninstaller.exe",
        )
    } else if remove {
        (
            r#"101 ICON "uninstall.ico""#,
            "SatisHost Uninstaller",
            "SatisHostUninstall",
            "Uninstall SatisHost.exe",
        )
    } else {
        (
            "101 ICON \"setup.ico\"\n102 ICON \"uninstall.ico\"",
            "SatisHost Setup",
            "SatisHostSetup",
            "SatisHostSetup.exe",
        )
    };
    fs::write(
        &source,
        template
            .replace("SATISHOST_VERSION_NUM", &numbers)
            .replace("SATISHOST_VERSION_TEXT", &version)
            .replace("SATISHOST_ICONS", icons)
            .replace("SATISHOST_DESCRIPTION", description)
            .replace("SATISHOST_INTERNAL_NAME", name)
            .replace("SATISHOST_ORIGINAL_FILENAME", filename),
    )
    .expect("Write setup resource");
    let status = Command::new(rc)
        .current_dir("resources")
        .arg("/nologo")
        .arg("/fo")
        .arg(&dest)
        .arg(&source)
        .status()
        .expect("Start rc.exe");
    assert!(status.success(), "Compile setup icon and metadata");
    println!("cargo:rustc-link-arg={}", dest.display());
}
