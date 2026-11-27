use super::{dependency_matches, game_version_matches, safe_slug};
use crate::files::{self, InstalledMod};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};

const VAULT: &str = "SatisHostDisabledMods";
const MANIFEST: &str = "state.json";
const JOURNAL: &str = "pending.json";
const MAX_PACKAGES: usize = 256;
const MAX_TREE_ITEMS: usize = 32_768;

#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    pub revision: String,
    pub disabled: Vec<InstalledMod>,
    pub can_restore: bool,
    pub interrupted: bool,
    pub required_by: BTreeMap<String, String>,
}

#[derive(Clone, Debug)]
pub enum Change {
    Toggle { id: String, enable: bool },
    EnableSet(Vec<String>),
    DisableAll,
    Restore,
    Resume,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct State {
    previous: BTreeSet<String>,
    #[serde(default)]
    bulk_restore: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Transition {
    before: BTreeSet<String>,
    next: BTreeSet<String>,
    state: State,
    identity: String,
}

#[derive(Clone)]
struct Package {
    info: InstalledMod,
    name: String,
    feature: bool,
    enabled: bool,
    metadata: Value,
}

struct Inventory {
    factory: PathBuf,
    packages: BTreeMap<String, Package>,
    state: Option<State>,
    pending: Option<Transition>,
}

impl Inventory {
    fn read(root: &Path) -> Result<Self> {
        ensure!(
            files::ensure_plain(root)?.is_dir(),
            "Choose a normal local server directory"
        );
        let factory = root.join("FactoryGame");
        ensure!(
            files::ensure_plain(&factory)?.is_dir(),
            "The server FactoryGame directory is not available"
        );
        let vault = factory.join(VAULT);
        directory(&vault)?;
        let state = json_file(&vault.join(MANIFEST))?;
        let pending = json_file(&vault.join(JOURNAL))?;
        let mut packages = BTreeMap::new();
        scan(&factory.join("Mods"), true, false, &mut packages)?;
        if directory(&vault.join("packages"))? {
            scan(&vault.join("packages"), false, false, &mut packages)?;
        }
        Ok(Self {
            factory,
            packages,
            state,
            pending,
        })
    }

    fn current(&self) -> BTreeSet<String> {
        self.packages
            .iter()
            .filter(|(_, package)| package.enabled)
            .map(|(id, _)| id.clone())
            .collect()
    }

    fn identity(&self) -> Result<String> {
        let packages: Vec<_> = self
            .packages
            .iter()
            .map(|(id, package)| (id, &package.name, package.feature, &package.metadata))
            .collect();
        Ok(format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&packages)?)
        ))
    }

    fn revision(&self) -> Result<String> {
        Ok(format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&(
                &self.factory,
                self.identity()?,
                self.current(),
                &self.state,
                &self.pending
            ))?)
        ))
    }

    fn validate(&self, active: &BTreeSet<String>, changelist: Option<u32>) -> Result<()> {
        for id in active {
            let package = self
                .packages
                .get(id)
                .with_context(|| format!("The previous package {id} is no longer installed"))?;
            let name = &package.info.id;
            if let Some(range) = package.metadata.get("GameVersion") {
                let range = range.as_str().context("Malformed game build constraint")?;
                ensure!(
                    game_version_matches(range, changelist.context("Unknown server game build")?)
                        .with_context(|| format!("Unsupported game build constraint for {name}"))?,
                    "{name} requires game build {range}"
                );
            }
            let Some(plugins) = package.metadata.get("Plugins") else {
                continue;
            };
            let plugins = plugins.as_array().context("Invalid plugin requirements")?;
            ensure!(
                plugins.len() <= MAX_PACKAGES,
                "Too many plugin requirements"
            );
            for dep in plugins {
                let name_of_dep = dep["Name"]
                    .as_str()
                    .filter(|name| safe_slug(name))
                    .context("Invalid plugin dependency name")?;
                if !flag(dep, "Enabled", true)? || flag(dep, "BasePlugin", false)? {
                    continue;
                }
                let key = name_of_dep.to_ascii_lowercase();
                if !active.contains(&key) {
                    ensure!(
                        flag(dep, "Optional", false)?,
                        "{name} needs {name_of_dep}. Disable {name} first or enable {name_of_dep}."
                    );
                    continue;
                }
                let version = self.packages[&key]
                    .metadata
                    .get("SemVersion")
                    .and_then(Value::as_str)
                    .context("An active dependency has no verifiable semantic version")?;
                let range = dep["SemVersion"]
                    .as_str()
                    .context("An active dependency has no verifiable version requirement")?;
                ensure!(
                    (range.trim() == version
                        || dependency_matches(range, version).with_context(|| {
                            format!("Unsupported dependency constraint: {name_of_dep} {range}")
                        })?),
                    "{name} needs {name_of_dep} {range}; installed version is {version}."
                );
            }
        }
        Ok(())
    }

    fn managed(&self) -> bool {
        self.state.is_some() || self.pending.is_some() || self.packages.values().any(|p| !p.enabled)
    }
}

fn flag(value: &Value, key: &str, default: bool) -> Result<bool> {
    match value.get(key) {
        Some(value) => value
            .as_bool()
            .with_context(|| format!("Invalid {key} flag")),
        None => Ok(default),
    }
}

fn present(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(false),
        Err(err) => Err(err.into()),
    }
}

fn directory(path: &Path) -> Result<bool> {
    if !present(path)? {
        return Ok(false);
    }
    ensure!(
        files::ensure_plain(path)?.is_dir(),
        "{} is not a regular directory",
        path.display()
    );
    Ok(true)
}

fn json_file<T: serde::de::DeserializeOwned>(path: &Path) -> Result<Option<T>> {
    present(path)?
        .then(|| Ok(serde_json::from_value(files::read_metadata(path)?)?))
        .transpose()
}

fn scan(
    dir: &Path,
    enabled: bool,
    feature: bool,
    packages: &mut BTreeMap<String, Package>,
) -> Result<()> {
    if !directory(dir)? {
        return Ok(());
    }
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let name = name
            .to_str()
            .context("A mod has a nonstandard folder name")?;
        let path = entry.path();
        let kind = files::ensure_plain(&path)?;
        if !feature && name.eq_ignore_ascii_case("GameFeatures") {
            scan(&path, enabled, true, packages)?;
            continue;
        }
        if enabled
            && !feature
            && kind.is_file()
            && name.to_ascii_lowercase().ends_with("-lock.json")
        {
            continue;
        }
        ensure!(
            kind.is_dir() && safe_slug(name),
            "Unrecognized entry {name} in the server mod folders. No packages were moved."
        );
        let descriptor = path.join(format!("{name}.uplugin"));
        for child in fs::read_dir(&path)? {
            let path = child?.path();
            if path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("uplugin"))
            {
                ensure!(
                    path.file_name() == descriptor.file_name(),
                    "Package {name} must have one matching .uplugin descriptor"
                );
            }
        }
        let info = files::read_descriptor(&descriptor)
            .with_context(|| format!("Read the matching descriptor for {name}"))?;
        let metadata = files::read_metadata(&descriptor)?;
        ensure!(
            packages.len() < MAX_PACKAGES,
            "Too many packages to change safely in SatisHost"
        );
        ensure!(
            packages
                .insert(
                    name.to_ascii_lowercase(),
                    Package {
                        info,
                        name: name.to_owned(),
                        feature,
                        enabled,
                        metadata,
                    }
                )
                .is_none(),
            "Duplicate package {name}. Resolve it before changing mods."
        );
    }
    Ok(())
}

pub fn inspect(root: &Path) -> Result<Snapshot> {
    let inventory = Inventory::read(root)?;
    let mut required_by = BTreeMap::new();
    for package in inventory.packages.values().filter(|p| p.enabled) {
        for dependency in package.metadata["Plugins"].as_array().into_iter().flatten() {
            if !flag(dependency, "Enabled", true)?
                || flag(dependency, "BasePlugin", false)?
                || flag(dependency, "Optional", false)?
            {
                continue;
            }
            if let Some(id) = dependency["Name"].as_str() {
                required_by
                    .entry(id.to_ascii_lowercase())
                    .or_insert_with(|| package.info.label.clone());
            }
        }
    }
    Ok(Snapshot {
        revision: inventory.revision()?,
        required_by,
        disabled: inventory
            .packages
            .values()
            .filter(|package| !package.enabled)
            .map(|package| package.info.clone())
            .collect(),
        can_restore: inventory.state.as_ref().is_some_and(|state| {
            !state.previous.is_empty() && state.previous != inventory.current()
        }),
        interrupted: inventory.pending.is_some(),
    })
}

fn location(factory: &Path, enabled: bool, package: &Package) -> PathBuf {
    let base = if enabled {
        factory.join("Mods")
    } else {
        factory.join(VAULT).join("packages")
    };
    if package.feature {
        base.join("GameFeatures").join(&package.name)
    } else {
        base.join(&package.name)
    }
}

fn validate_tree(path: &Path, depth: usize, count: &mut usize) -> Result<()> {
    *count += 1;
    ensure!(
        depth <= 32 && *count <= MAX_TREE_ITEMS,
        "A mod directory is too large to inspect safely"
    );
    let kind = files::ensure_plain(path)?;
    if kind.is_dir() {
        for child in fs::read_dir(path)? {
            validate_tree(&child?.path(), depth + 1, count)?;
        }
    } else {
        ensure!(kind.is_file(), "Unsupported package file type");
    }
    Ok(())
}

/// Copy only missing verified packages into the disabled vault; the active
/// set is not changed until the ordinary journaled loadout operation runs.
pub(super) fn cache_verified(
    root: &Path,
    stage: &Path,
    plan: &super::Plan,
    revision: &str,
    mut guard: impl FnMut() -> Result<()>,
) -> Result<()> {
    let inventory = Inventory::read(root)?;
    ensure!(
        inventory.pending.is_none() && inventory.revision()? == revision,
        "Server mods changed. Review the selection again."
    );
    let mut packaged = BTreeMap::new();
    scan(&stage.join("FactoryGame/Mods"), false, false, &mut packaged)?;
    let mut missing = Vec::new();
    for wanted in &plan.packages {
        let key = wanted.id.to_ascii_lowercase();
        let verified = packaged.get(&key).context("Missing verified package")?;
        ensure!(
            verified.info.version == wanted.version,
            "Verified package version changed"
        );
        if let Some(existing) = inventory.packages.get(&key) {
            ensure!(
                existing.info.version == wanted.version,
                "{} already exists at {}. No installed packages are replaced.",
                wanted.id,
                existing.info.version
            );
        } else {
            missing.push(verified);
        }
    }
    ensure!(
        inventory.packages.len() + missing.len() <= MAX_PACKAGES,
        "Too many server packages"
    );
    let mut items = 0;
    let staged = stage.join("FactoryGame/Mods");
    for pkg in missing {
        let parent = if pkg.feature {
            staged.join("GameFeatures")
        } else {
            staged.clone()
        };
        let source = parent.join(&pkg.name);
        let destination = location(&inventory.factory, false, pkg);
        validate_tree(&source, 0, &mut items)?;
        guard()?;
        let parent = destination.parent().context("Missing vault parent")?;
        let vault = inventory.factory.join(VAULT);
        for dir in [vault.clone(), vault.join("packages"), parent.to_path_buf()] {
            if !directory(&dir)? {
                fs::create_dir(&dir)?;
            }
        }
        ensure!(
            !present(&destination)?,
            "A server package appeared during the download"
        );
        // Copy onto the destination volume before publication; source stays
        // isolated even when app data and the server use different drives.
        let scratch = tempfile::Builder::new()
            .prefix(".satishost-cache-")
            .tempdir_in(&inventory.factory)?;
        let prepared = scratch.path().join("package");
        files::copy_tree(&source, &prepared)?;
        guard()?;
        ensure!(
            !present(&destination)?,
            "A server package appeared during verification"
        );
        fs::rename(prepared, destination).context("Store the verified disabled server package")?;
    }
    Ok(())
}

pub fn apply(
    root: &Path,
    changelist: Option<u32>,
    expected_revision: &str,
    change: Change,
    mut guard: impl FnMut() -> Result<()>,
) -> Result<()> {
    guard()?;
    let inventory = Inventory::read(root)?;
    ensure!(
        inventory.revision()? == expected_revision,
        "Server mod files changed. Refresh the inventory and review again."
    );
    let vault = inventory.factory.join(VAULT);
    if !directory(&vault)? {
        fs::create_dir(&vault)?;
    }
    let lock_path = vault.join("control.lock");
    if present(&lock_path)? {
        ensure!(
            files::ensure_plain(&lock_path)?.is_file(),
            "Invalid mod control lock"
        );
    }
    let lock = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(lock_path)?;
    fs2::FileExt::try_lock_exclusive(&lock).context("Server mod controls are in use")?;
    let inventory = Inventory::read(root)?;
    ensure!(
        inventory.revision()? == expected_revision,
        "Server mod files changed. Refresh the inventory and review again."
    );
    let current = inventory.current();
    let identity = inventory.identity()?;
    let transition = match change {
        Change::Resume => inventory
            .pending
            .clone()
            .context("No interrupted mod change to resume")?,
        _ => {
            ensure!(
                inventory.pending.is_none(),
                "Resume the interrupted mod change first"
            );
            let mut next = current.clone();
            let state = match change {
                Change::Toggle { id, enable } => {
                    let id = id.to_ascii_lowercase();
                    ensure!(
                        inventory.packages.contains_key(&id),
                        "This package is no longer installed"
                    );
                    if enable {
                        next.insert(id);
                    } else {
                        next.remove(&id);
                    }
                    inventory
                        .state
                        .clone()
                        .filter(|saved| saved.bulk_restore)
                        .unwrap_or_else(|| State {
                            previous: current.clone(),
                            bulk_restore: false,
                        })
                }
                Change::EnableSet(ids) => {
                    let mut pending: Vec<_> =
                        ids.into_iter().map(|id| id.to_ascii_lowercase()).collect();
                    while let Some(id) = pending.pop() {
                        let package = inventory
                            .packages
                            .get(&id)
                            .context("A selected server package is missing")?;
                        if !next.insert(id) {
                            continue;
                        }
                        if let Some(plugins) = package.metadata.get("Plugins") {
                            for dep in plugins.as_array().context("Invalid plugin requirements")? {
                                if flag(dep, "Enabled", true)?
                                    && !flag(dep, "BasePlugin", false)?
                                    && !flag(dep, "Optional", false)?
                                {
                                    pending.push(
                                        dep["Name"]
                                            .as_str()
                                            .filter(|name| safe_slug(name))
                                            .context("Invalid dependency name")?
                                            .to_ascii_lowercase(),
                                    );
                                }
                            }
                        }
                    }
                    inventory
                        .state
                        .clone()
                        .filter(|saved| saved.bulk_restore)
                        .unwrap_or_else(|| State {
                            previous: current.clone(),
                            bulk_restore: false,
                        })
                }
                Change::DisableAll => {
                    next.clear();
                    State {
                        previous: current.clone(),
                        bulk_restore: true,
                    }
                }
                Change::Restore => {
                    next = inventory
                        .state
                        .as_ref()
                        .map(|s| s.previous.clone())
                        .filter(|s| !s.is_empty())
                        .context("No previous enabled set to restore")?;
                    State::default()
                }
                Change::Resume => unreachable!(),
            };
            if current == next {
                return Ok(());
            }
            Transition {
                before: current.clone(),
                next,
                state,
                identity: identity.clone(),
            }
        }
    };
    ensure!(
        identity == transition.identity
            && transition
                .before
                .intersection(&transition.next)
                .all(|id| current.contains(id))
            && current
                .iter()
                .all(|id| transition.before.contains(id) || transition.next.contains(id)),
        "The mod files changed outside SatisHost. No further packages were moved."
    );
    inventory.validate(&transition.next, changelist)?;
    let mut items = 0;
    for (id, package) in &inventory.packages {
        if transition.next.contains(id) != package.enabled {
            validate_tree(
                &location(&inventory.factory, package.enabled, package),
                0,
                &mut items,
            )?;
        }
    }
    guard()?;
    ensure!(
        Inventory::read(root)?.revision()? == expected_revision,
        "Server mod files changed before the update. Review again."
    );
    let journal = vault.join(JOURNAL);
    if inventory.pending.is_none() {
        files::atomic_json(&journal, &transition)?;
    }
    for (id, package) in &inventory.packages {
        let enable = transition.next.contains(id);
        if package.enabled == enable {
            continue;
        }
        guard()?;
        let before = location(&inventory.factory, package.enabled, package);
        let after = location(&inventory.factory, enable, package);
        let parent = after
            .parent()
            .context("Package destination has no parent")?;
        let mut path = inventory.factory.clone();
        for part in parent.strip_prefix(&inventory.factory)? {
            path.push(part);
            if !directory(&path)? {
                fs::create_dir(&path)?;
            }
        }
        ensure!(
            files::ensure_plain(&before)?.is_dir() && !present(&after)?,
            "Package {} moved externally. Nothing was overwritten.",
            package.info.id
        );
        fs::rename(&before, &after).with_context(|| {
            format!(
                "Move {}. Resume the mod change once resolved.",
                package.info.id
            )
        })?;
    }
    let applied = Inventory::read(root)?;
    ensure!(
        applied.current() == transition.next && applied.identity()? == transition.identity,
        "Mod set changed while applying. Startup remains blocked."
    );
    files::atomic_json(&vault.join(MANIFEST), &transition.state)?;
    fs::remove_file(journal).context("Finalize the mod change")?;
    Ok(())
}

fn managed_inventory(root: &Path) -> Result<Option<Inventory>> {
    let stored = root.join("FactoryGame").join(VAULT);
    if !present(&stored)? {
        return Ok(None);
    }
    let inventory = Inventory::read(root)?;
    ensure!(
        inventory.pending.is_none(),
        "Resume the interrupted change in Mods before loading or starting."
    );
    Ok(inventory.managed().then_some(inventory))
}

/// Verify that Steam did not remove, edit or relocate controlled active/retained packages.
pub fn maintenance_receipt(root: &Path) -> Result<Option<[u8; 32]>> {
    let Some(inventory) = managed_inventory(root)? else {
        return Ok(None);
    };
    let mut digest = Sha256::new();
    digest.update(serde_json::to_vec(&inventory.state)?);
    let mut count = 0;
    let mut total = 0;
    for folder in ["Mods", VAULT] {
        let path = inventory.factory.join(folder);
        if directory(&path)? {
            digest_tree(
                &inventory.factory,
                &path,
                &mut digest,
                0,
                &mut count,
                &mut total,
            )?;
        }
    }
    Ok(Some(digest.finalize().into()))
}

fn digest_tree(
    base: &Path,
    path: &Path,
    digest: &mut Sha256,
    depth: usize,
    count: &mut usize,
    total: &mut u64,
) -> Result<()> {
    *count += 1;
    ensure!(
        depth <= 32 && *count <= MAX_TREE_ITEMS,
        "Too many mod files for safe maintenance"
    );
    let rel = path
        .strip_prefix(base)?
        .to_str()
        .context("A mod filename is not valid Unicode")?;
    if path == base.join(VAULT).join("control.lock") {
        return Ok(());
    }
    let metadata = files::ensure_plain(path)?;
    digest.update((rel.len() as u64).to_le_bytes());
    digest.update(rel.as_bytes());
    if metadata.is_dir() {
        digest.update([0]);
        let mut children = fs::read_dir(path)?
            .map(|entry| Ok(entry?.path()))
            .collect::<Result<Vec<_>>>()?;
        children.sort();
        for child in children {
            digest_tree(base, &child, digest, depth + 1, count, total)?;
        }
    } else {
        ensure!(metadata.is_file(), "Unrecognized mod file type");
        digest.update([1]);
        digest.update(metadata.len().to_le_bytes());
        *total = total
            .checked_add(metadata.len())
            .context("Mod byte limit exceeded")?;
        ensure!(
            *total <= 64 * 1024 * 1024 * 1024,
            "Too much mod data for verified maintenance"
        );
        let mut buffer = [0; 64 * 1024];
        let mut file = File::open(path)?.take(metadata.len().saturating_add(1));
        let mut read = 0_u64;
        loop {
            let len = file.read(&mut buffer)?;
            if len == 0 {
                break;
            }
            read += len as u64;
            digest.update(&buffer[..len]);
        }
        ensure!(
            read == metadata.len(),
            "A mod file changed during verification"
        );
    }
    Ok(())
}

fn safe_save_version(version: &str) -> bool {
    if version.is_empty()
        || version.len() > 100
        || !version
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".+-".contains(&b))
    {
        return false;
    }
    let (without_build, build) = version
        .split_once('+')
        .map_or((version, None), |(base, build)| (base, Some(build)));
    let (core, prerelease) = without_build
        .split_once('-')
        .map_or((without_build, None), |(core, pre)| (core, Some(pre)));
    let core_parts = core.split('.').collect::<Vec<_>>();
    core_parts.len() == 3
        && core_parts
            .iter()
            .all(|part| (part.len() == 1 || !part.starts_with('0')) && part.parse::<u32>().is_ok())
        && [prerelease, build].into_iter().flatten().all(|extension| {
            extension.split('.').all(|part| {
                !part.is_empty() && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            })
        })
}

#[path = "save_guard.rs"]
mod save_guard;
pub use save_guard::{before_load, before_start, protection_enabled, save_matches};

#[cfg(test)]
#[path = "control_tests.rs"]
mod tests;
