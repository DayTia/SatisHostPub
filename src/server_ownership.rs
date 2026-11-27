//! Paired receipts for removable Steam server payloads. Existing installations
//! are deliberately never adopted by an update or by merely selecting a folder.
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    fs::{self, File, Metadata},
    io::{Read, Write},
    path::{Component, Path, PathBuf},
};

const PRODUCT: &str = "SatisHost.OwnedSteamServer.1";
pub const MARKER: &str = ".satishost-server-owner.json";
pub const MANIFEST: &str = ".satishost-server-payload.json";
pub const INDEX: &str = "managed-servers";
pub const DEFAULT_SERVER_FOLDER: &str = "SatisHost Server";
pub const BUNDLE_STATE: &str = "state";
pub const BUNDLE_SERVER: &str = "server";
pub const INSTALL_MARKER: &str = ".satishost-install.json";
pub const INSTALL_PRODUCT: &str = "SatisHost.Windows.User.1";
const MAX_FILES: usize = 160_000;
const MAX_MANIFEST: u64 = 32 * 1024 * 1024;
const MAX_DEPTH: usize = 48;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Receipt {
    product: String,
    pub root: PathBuf,
    token: String,
}

pub fn ordinary(path: &Path) -> Result<Metadata> {
    let m = fs::symlink_metadata(path)?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        ensure!(
            m.file_attributes() & 0x400 == 0,
            "Redirected path: {}",
            path.display()
        );
    }
    ensure!(
        !m.file_type().is_symlink() && (m.is_file() || m.is_dir()),
        "Special path: {}",
        path.display()
    );
    Ok(m)
}

pub fn is_missing(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<std::io::Error>()
        .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound)
}

/// Return a stable ordinary local absolute path. Only the leaf can be absent.
pub fn local_path(path: &Path) -> Result<PathBuf> {
    use std::path::Prefix;
    ensure!(
        path.is_absolute()
            && path.parent().and_then(Path::parent).is_some()
            && path.file_name().is_some()
            && path.components().all(|part| match part {
                Component::Prefix(p) =>
                    matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)),
                Component::RootDir | Component::Normal(_) => true,
                _ => false,
            }),
        "Use an ordinary local subfolder."
    );
    let parent = path.parent().context("Path has no parent")?;
    for ancestor in parent.ancestors() {
        if !ancestor.as_os_str().is_empty() {
            ensure!(ordinary(ancestor)?.is_dir(), "Path is not a folder");
        }
    }
    match ordinary(path) {
        Ok(m) => ensure!(m.is_dir(), "Path is not a folder"),
        Err(error) if is_missing(&error) => {}
        Err(error) => return Err(error),
    }
    Ok(fs::canonicalize(parent)?.join(path.file_name().context("Path has no name")?))
}

pub fn key(path: &Path) -> String {
    path.to_string_lossy()
        .trim_start_matches(r"\\?\")
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_lowercase()
}

fn index_path(data: &Path, root: &Path) -> PathBuf {
    let name = Sha256::digest(key(root).as_bytes());
    data.join(INDEX).join(format!("{name:x}.json"))
}

pub fn read<T: serde::de::DeserializeOwned>(path: &Path, limit: u64) -> Result<T> {
    let m = ordinary(path)?;
    ensure!(m.is_file() && m.len() <= limit, "Invalid SatisHost receipt");
    let mut bytes = Vec::new();
    File::open(path)?.take(limit + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= limit, "Oversized SatisHost receipt");
    Ok(serde_json::from_slice(&bytes)?)
}

fn write<T: Serialize + ?Sized>(path: &Path, value: &T, replace: bool) -> Result<()> {
    let parent = path.parent().context("Missing receipt directory")?;
    ensure!(ordinary(parent)?.is_dir(), "Invalid receipt directory");
    if replace {
        ensure!(ordinary(path)?.is_file(), "Invalid existing receipt");
    }
    let mut staged = tempfile::NamedTempFile::new_in(parent)?;
    serde_json::to_writer(staged.as_file_mut(), value)?;
    staged.flush()?;
    staged.as_file().sync_all()?;
    if replace {
        staged.persist(path)?;
    } else {
        staged.persist_noclobber(path)?;
    }
    Ok(())
}

fn valid(receipt: &Receipt) -> bool {
    receipt.product == PRODUCT
        && (6..=48).contains(&receipt.token.len())
        && receipt
            .token
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'_')
}

/// Only relative game payload paths. Saves, configs, mods, backups and
/// bookkeeping are specifically excluded, even if a receipt claims them.
pub fn safe_payload_path(path: &Path) -> bool {
    let mut count = 0;
    for part in path.components() {
        let Component::Normal(part) = part else {
            return false;
        };
        let Some(s) = part.to_str() else { return false };
        let lower = s.to_ascii_lowercase();
        let stem = lower.split('.').next().unwrap_or_default().trim_end();
        let reserved = matches!(stem, "con" | "prn" | "aux" | "nul" | "conin$" | "conout$")
            || ["com", "lpt"].iter().any(|prefix| {
                stem.strip_prefix(*prefix).is_some_and(|tail| {
                    matches!(
                        tail,
                        "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                    )
                })
            });
        if reserved
            || s.is_empty()
            || s.len() > 255
            || s.chars().any(|c| {
                c.is_control() || matches!(c, ':' | '\\' | '/' | '*' | '?' | '"' | '<' | '>' | '|')
            })
            || s.ends_with(['.', ' '])
            || matches!(
                lower.as_str(),
                "saved" | "savegames" | "saves" | "backups" | "configs" | "mods"
            )
            || [".sav", ".save", ".bak", ".backup"]
                .iter()
                .any(|suffix| lower.ends_with(suffix))
            || s.starts_with(".satishost-")
        {
            return false;
        }
        count += 1;
    }
    (1..=MAX_DEPTH).contains(&count)
}

fn scan_payload(root: &Path) -> Result<BTreeSet<PathBuf>> {
    ensure!(ordinary(root)?.is_dir(), "Invalid server folder");
    let mut out = BTreeSet::new();
    let mut pending = vec![PathBuf::new()];
    let mut visited = 0;
    while let Some(current) = pending.pop() {
        for entry in fs::read_dir(root.join(&current))? {
            let entry = entry?;
            visited += 1;
            ensure!(visited <= MAX_FILES, "Server inventory is too large");
            let child = current.join(entry.file_name());
            if !safe_payload_path(&child) {
                continue;
            }
            let meta = ordinary(&entry.path())?;
            if meta.is_dir() {
                pending.push(child);
            } else {
                out.insert(child);
            }
        }
    }
    Ok(out)
}

pub fn receipt_at(dir: &Path, root: &Path, expected: &Receipt) -> Result<()> {
    local_path(dir)?;
    let actual: Receipt = read(&dir.join(MARKER), 16 * 1024)?;
    ensure!(
        valid(&actual) && actual == *expected && key(&actual.root) == key(root),
        "This copy is not a SatisHost-managed server."
    );
    Ok(())
}

pub fn payload(dir: &Path) -> Result<BTreeSet<PathBuf>> {
    let paths: BTreeSet<PathBuf> = read(&dir.join(MANIFEST), MAX_MANIFEST)?;
    ensure!(
        !paths.is_empty() && paths.len() <= MAX_FILES && paths.iter().all(|p| safe_payload_path(p)),
        "Invalid managed server payload"
    );
    Ok(paths)
}

pub fn claim(data: &Path, root: &Path, staged: &Path) -> Result<()> {
    let root = local_path(root)?;
    let data = local_path(data)?;
    let r = key(&root);
    let d = key(&data);
    ensure!(
        r != d && !r.starts_with(&(d.clone() + "/")) && !d.starts_with(&(r + "/")),
        "Store the server and SatisHost application data in separate folders."
    );
    match ordinary(&root) {
        Ok(m) => ensure!(
            m.is_dir() && fs::read_dir(&root)?.next().is_none(),
            "Server ownership requires a new or empty folder."
        ),
        Err(error) if is_missing(&error) => {}
        Err(error) => return Err(error),
    }
    let staged = local_path(staged)?;
    let paths = scan_payload(&staged)?;
    ensure!(
        paths.contains(Path::new("FactoryServer.exe")),
        "Managed server payload is incomplete"
    );
    let index_dir = data.join(INDEX);
    if !index_dir.exists() {
        fs::create_dir(&index_dir)?;
    }
    ensure!(
        ordinary(&index_dir)?.is_dir(),
        "Invalid server ownership index"
    );
    let record_path = index_path(&data, &root);
    let nonce = tempfile::Builder::new()
        .prefix("server_")
        .tempfile_in(&index_dir)?;
    let token = nonce
        .path()
        .file_name()
        .and_then(|v| v.to_str())
        .context("Missing ownership token")?
        .into();
    let receipt = Receipt {
        product: PRODUCT.into(),
        root,
        token,
    };
    write(&staged.join(MANIFEST), &paths, false)?;
    write(&staged.join(MARKER), &receipt, false)?;
    // A failed final activation can leave an old safe index. The replacement
    // is permitted only while the target is still verified absent or pristine.
    write(&record_path, &receipt, record_path.exists())
}

/// Learn only new Steam payload paths on a normal update. Files supplied by a
/// user in the existing folder do not become ours when copied into staging.
pub fn refresh(data: &Path, root: &Path, staged: &Path) -> Result<()> {
    let canonical = local_path(root)?;
    let index = index_path(data, &canonical);
    let receipt: Receipt = match read(&index, 16 * 1024) {
        Ok(receipt) => receipt,
        Err(error) if is_missing(&error) => return Ok(()),
        Err(error) => return Err(error),
    };
    let index_dir = data.join(INDEX);
    local_path(&index_dir)?;
    receipt_at(root, &canonical, &receipt)?;
    receipt_at(staged, &canonical, &receipt)?;
    let established = payload(staged)?;
    let old = scan_payload(root)?;
    let new = scan_payload(staged)?;
    let paths: BTreeSet<_> = new
        .into_iter()
        .filter(|p| established.contains(p) || !old.contains(p))
        .collect();
    write(&staged.join(MANIFEST), &paths, true)
}

/// Bounded index enumeration for the uninstaller. Confirm each stored path
/// against its on-disk marker before ever selecting a payload for deletion.
#[cfg(windows)]
#[allow(dead_code)] // Compiled into both the hub and the setup crate; used by setup.
pub fn roots(data: &Path) -> Result<Vec<Receipt>> {
    let mut result = Vec::new();
    let index = data.join(INDEX);
    match ordinary(&index) {
        Ok(m) => ensure!(m.is_dir(), "Invalid server ownership index"),
        Err(error) if is_missing(&error) => return Ok(result),
        Err(error) => return Err(error),
    }
    local_path(&index)?;
    for entry in fs::read_dir(&index)?.take(129) {
        let entry = entry?;
        if entry.path().extension().is_none_or(|x| x != "json") {
            continue;
        }
        let receipt: Receipt = read(&entry.path(), 16 * 1024)?;
        ensure!(
            valid(&receipt) && entry.path() == index_path(data, &receipt.root),
            "Invalid server ownership record"
        );
        if ordinary(&receipt.root).is_err_and(|e| is_missing(&e)) {
            continue;
        }
        receipt_at(&receipt.root, &receipt.root, &receipt)?;
        payload(&receipt.root)?;
        result.push(receipt);
        ensure!(result.len() <= 128, "Too many server ownership records");
    }
    result.sort_unstable_by(|a, b| a.root.cmp(&b.root));
    Ok(result)
}

#[cfg(windows)]
#[allow(dead_code)] // Used by setup, not by the hub which creates this receipt.
pub fn forget(data: &Path, receipt: &Receipt) -> Result<()> {
    let index = index_path(data, &receipt.root);
    ensure!(
        read::<Receipt>(&index, 16 * 1024)? == *receipt,
        "Server ownership record changed"
    );
    fs::remove_file(index)?;
    let _ = fs::remove_dir(data.join(INDEX));
    Ok(())
}
