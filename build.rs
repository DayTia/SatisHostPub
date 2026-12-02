mod build_version;

use std::{env, fs, path::PathBuf, process::Command};

fn main() {
    const ICON: &str = "packaging/setup/resources/app.ico";
    println!("cargo:rerun-if-changed={ICON}");
    let (version, numbers) = build_version::read(
        &env::current_dir().expect("Cargo package directory"), env!("CARGO_PKG_VERSION"),
    );
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows")
        || env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc")
        || !cfg!(windows)
    {
        return;
    }

    println!("cargo:rerun-if-env-changed=ProgramFiles(x86)");
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo output"));
    let kits = PathBuf::from(env::var_os("ProgramFiles(x86)").expect("Windows SDK location"))
        .join("Windows Kits/10/bin");
    let rc = fs::read_dir(kits)
        .expect("Windows SDK")
        .flatten()
        .map(|entry| entry.path().join("x64/rc.exe"))
        .filter(|candidate| candidate.is_file())
        .max()
        .expect("Install the Windows SDK resource compiler");
    let resource_source = out.join("satishost.rc");
    let resource = out.join("satishost.res");
    // Resolve the asset relative to the package, without embedding a physical
    // path (or a duplicate of the asset) into the repository.
    let rcinfo = format!(
        r#"101 ICON "{ICON}"
1 VERSIONINFO
 FILEVERSION {numbers}
 PRODUCTVERSION {numbers}
 FILEFLAGSMASK 0x3fL
 FILEFLAGS 0
 FILEOS 0x40004L
 FILETYPE 0x1L
BEGIN
 BLOCK "StringFileInfo"
 BEGIN
  BLOCK "040904B0"
  BEGIN
   VALUE "FileDescription", "SatisHost\0"
   VALUE "FileVersion", "{version}\0"
   VALUE "ProductVersion", "{version}\0"
   VALUE "ProductName", "SatisHost\0"
   VALUE "OriginalFilename", "SatisHost.exe\0"
  END
 END
 BLOCK "VarFileInfo"
 BEGIN
  VALUE "Translation", 0x409, 1200
 END
END
"#,
    );
    fs::write(&resource_source, rcinfo).expect("Write SatisHost resource");
    let status = Command::new(rc)
        .args(["/nologo", "/fo"])
        .arg(&resource)
        .arg(&resource_source)
        .status()
        .expect("Start rc.exe");
    assert!(status.success(), "Compile SatisHost executable icon");
    println!("cargo:rustc-link-arg-bin=satishost={}", resource.display());
}
