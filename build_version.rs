use std::{fs, path::Path};

/// Cargo keeps its three-part SemVer. Both Windows executables share the fourth
/// component for maintenance comparisons; the display version zero-pads it.
pub fn read(manifest: &Path, base: &str) -> (String, String) {
    let path = manifest.join("BUILD_REVISION");
    println!("cargo:rerun-if-changed={}", path.display());
    let raw = fs::read_to_string(path).expect("Read shared BUILD_REVISION");
    let token = raw.trim();
    assert!(
        token.len() == 2 && token.bytes().all(|b| b.is_ascii_digit()),
        "BUILD_REVISION must contain two ASCII digits, e.g. 00 or 01"
    );
    let revision: u16 = token.parse().expect("numeric build revision");
    let parts: Vec<u16> = base
        .split('.')
        .map(|n| n.parse().expect("numeric Cargo version component"))
        .collect();
    let [major, minor, patch] = parts.as_slice() else {
        panic!("Cargo version must be a three-part release version");
    };
    let display = if revision == 0 {
        base.to_owned()
    } else {
        format!("{base}.{revision:02}")
    };
    println!("cargo:rustc-env=SATISHOST_VERSION_DISPLAY={display}");
    (display, format!("{major},{minor},{patch},{revision}"))
}
