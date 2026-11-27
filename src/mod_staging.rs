use crate::files::{self, ClientProfile};
use anyhow::{Context, Result, ensure};
use reqwest::{Url, blocking::Client, redirect::Policy};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::{BTreeSet, HashSet};
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::Duration;

#[path = "mod_staging/control.rs"]
pub mod control;

const MAX_ARCHIVE: u64 = 256 * 1024 * 1024;
const MAX_TOTAL: u64 = 2 * 1024 * 1024 * 1024;
const MAX_FILES: usize = 8_192;

#[derive(Clone, Debug, Serialize)]
pub struct Package {
    pub id: String,
    pub version: String,
    url: String,
    sha256: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct Plan {
    pub id: String,
    pub profile: String,
    pub packages: Vec<Package>,
}

pub fn review(profile: &ClientProfile) -> Result<Plan> {
    let mut required = profile
        .mods
        .iter()
        .filter(|entry| entry.enabled)
        .map(|entry| entry.id.clone())
        .collect::<Vec<_>>();
    review_packages(profile, &mut required)
}

pub fn review_selected(profile: &ClientProfile, selected: &[String]) -> Result<Plan> {
    ensure!(
        selected.iter().all(|id| profile
            .mods
            .iter()
            .any(|m| &m.id == id && m.windows_server_package)),
        "Selected profile mod has no confirmed Windows server package"
    );
    review_packages(profile, &mut selected.to_vec())
}

fn review_packages(profile: &ClientProfile, required: &mut Vec<String>) -> Result<Plan> {
    ensure!(
        !required.is_empty(),
        "Select at least one mod from the game profile"
    );
    required.push("SML".to_owned());
    let mut seen = BTreeSet::new();
    let mut packages = Vec::new();
    while let Some(id) = required.pop() {
        ensure!(seen.len() < 128, "Too many packages in this profile");
        if !seen.insert(id.to_ascii_lowercase()) {
            continue;
        }
        ensure!(
            safe_slug(&id),
            "A mod reference in the lock is not supported"
        );
        let lock = profile.packages.get(&id)
            .with_context(|| format!("{id} is not resolved in this client profile. Apply it in Satisfactory Mod Manager first."))?;
        let target = lock.targets.get("WindowsServer")
            .with_context(|| format!("{id} {} has no WindowsServer package in the installed profile. Use a separate compatible server profile.", lock.version))?;
        ensure!(safe_version(&lock.version), "Invalid version for {id}");
        ensure!(
            target.hash.len() == 64 && target.hash.bytes().all(|byte| byte.is_ascii_hexdigit()),
            "Invalid WindowsServer SHA-256 for {id}"
        );
        let url = Url::parse(&target.link)
            .with_context(|| format!("Invalid package URL for {id} in the client lock"))?;
        ensure!(registry_url(&url), "Unrecognized registry address for {id}");
        if let Some(dependencies) = &lock.dependencies {
            required.extend(dependencies.keys().cloned());
        }
        packages.push(Package {
            id,
            version: lock.version.clone(),
            url: url.to_string(),
            sha256: target.hash.to_ascii_lowercase(),
        });
    }
    packages.sort_by(|a, b| a.id.cmp(&b.id));
    let id = format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&(&profile.name, &packages))?)
    );
    Ok(Plan {
        id,
        profile: profile.name.clone(),
        packages,
    })
}

fn safe_slug(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 100
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        && safe_component(value)
}

fn safe_version(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 100
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-+".contains(&b))
        && safe_component(value)
}

fn endpoint(url: &Url) -> bool {
    url.scheme() == "https"
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none()
}

fn registry_url(url: &Url) -> bool {
    endpoint(url)
        && url.host_str() == Some("api.ficsit.app")
        && url
            .path()
            .strip_prefix("/v1/version/")
            .is_some_and(|segments| {
                segments
                    .strip_suffix("/WindowsServer/download")
                    .is_some_and(|id| {
                        !id.is_empty()
                            && id.len() <= 80
                            && id.bytes().all(|byte| byte.is_ascii_alphanumeric())
                    })
            })
}

fn storage_url(url: &Url) -> bool {
    endpoint(url)
        && url.host_str() == Some("storage.ficsit.app")
        && url.path().starts_with("/file/smr-prod-s3/mods/")
        && url.path().ends_with(".smod")
}

pub fn stage(base: &Path, plan: &Plan, mut progress: impl FnMut(&Package)) -> Result<PathBuf> {
    let client = Client::builder()
        .https_only(true)
        .connect_timeout(Duration::from_secs(12))
        .timeout(Duration::from_secs(45))
        .redirect(Policy::custom(|attempt| {
            if attempt.previous().len() == 1
                && registry_url(&attempt.previous()[0])
                && storage_url(attempt.url())
            {
                attempt.follow()
            } else {
                attempt.error("Unexpected redirect from the FICSIT mod registry")
            }
        }))
        .build()?;
    let cache = files::local_dir().join("ficsit/downloadCache");
    stage_with(base, plan, |package, target| {
        progress(package);
        let cached = cache.join(format!(
            "{}_{}_WindowsServer.zip",
            package.id, package.version
        ));
        if cached.is_file()
            && let Ok(metadata) = files::ensure_plain(&cached)
            && metadata.len() <= MAX_ARCHIVE
            && let Ok(mut source) = File::open(&cached)
            && verified(&mut source, &package.sha256).is_ok()
        {
            source.rewind()?;
            write_bounded(&mut source, target)?;
            return Ok(());
        }
        let mut response = client
            .get(&package.url)
            .send()
            .map_err(|_| {
                anyhow::anyhow!("Could not download {} from the FICSIT registry", package.id)
            })?
            .error_for_status()
            .map_err(|_| {
                anyhow::anyhow!(
                    "FICSIT registry did not return {} {}",
                    package.id,
                    package.version
                )
            })?;
        ensure!(
            response
                .content_length()
                .is_none_or(|size| size <= MAX_ARCHIVE),
            "Package is larger than 256 MiB"
        );
        write_bounded(&mut response, target)
    })
}

pub fn activate(
    root: &Path,
    plan: &Plan,
    mut progress: impl FnMut(&Package),
    guard: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let factory = activation_factory(root)?;
    let tmp = tempfile::Builder::new()
        .prefix(".satishost-mod-install-")
        .tempdir_in(&factory)?;
    // Build a new validated tree on the server volume. Never trust editable staging output.
    let stage = stage(tmp.path(), plan, &mut progress)?;
    let changelist = files::inspect(root)
        .changelist
        .context("The dedicated server game build is unknown")?;
    verify_activation_packages(&stage, plan, changelist)?;
    guard()?;
    publish_activation(root, &stage)
}

pub fn cache_for_server(
    root: &Path,
    data: &Path,
    plan: &Plan,
    changelist: u32,
    revision: &str,
    mut guard: impl FnMut() -> Result<()>,
) -> Result<()> {
    let tmp = tempfile::Builder::new()
        .prefix(".satishost-mod-cache-")
        .tempdir_in(data)?;
    guard()?;
    let staged = stage(tmp.path(), plan, |_| {})?;
    verify_activation_packages(&staged, plan, changelist)?;
    control::cache_verified(root, &staged, plan, revision, guard)
}

fn verify_activation_packages(stage: &Path, plan: &Plan, changelist: u32) -> Result<()> {
    let mods = stage.join("FactoryGame/Mods");
    for package in &plan.packages {
        let name = format!("{}.uplugin", package.id);
        let standard = mods.join(&package.id).join(&name);
        let feature = mods.join("GameFeatures").join(&package.id).join(name);
        let desc = files::read_metadata(if standard.is_file() {
            &standard
        } else {
            &feature
        })?;
        let range = desc["GameVersion"]
            .as_str()
            .context("Package does not declare support for a Satisfactory build")?;
        let compatible = game_version_matches(range, changelist)
            .with_context(|| format!("{} {} declares an unsupported game-version range. Review this package in Satisfactory Mod Manager.", package.id, package.version))?;
        ensure!(
            compatible,
            "{} {} requires game build {range}; this server is CL {changelist}",
            package.id,
            package.version
        );
        for dep in desc["Plugins"].as_array().into_iter().flatten() {
            if dep["Enabled"].as_bool() != Some(true) || dep["Optional"].as_bool() == Some(true) {
                continue;
            }
            let Some(required) = dep["SemVersion"].as_str() else {
                continue;
            };
            let dependency = dep["Name"].as_str().context("Malformed mod dependency")?;
            let found = plan
                .packages
                .iter()
                .find(|item| item.id.eq_ignore_ascii_case(dependency))
                .with_context(|| {
                    format!(
                        "{} requires {dependency}; it is not in the reviewed WindowsServer bundle",
                        package.id
                    )
                })?;
            ensure!(
                dependency_matches(required, &found.version).with_context(|| format!(
                    "Unsupported dependency constraint for {dependency}: {required}"
                ))?,
                "{} requires {dependency} {required}, but the WindowsServer bundle contains {}",
                package.id,
                found.version
            );
        }
    }
    Ok(())
}

fn dependency_matches(range: &str, found: &str) -> Result<bool> {
    fn stable_version(text: &str) -> Result<[u32; 3]> {
        let parts = text.split('.').collect::<Vec<_>>();
        ensure!(
            parts.len() == 3
                && parts.iter().all(|part| {
                    !part.is_empty()
                        && part.bytes().all(|byte| byte.is_ascii_digit())
                        && (part.len() == 1 || !part.starts_with('0'))
                }),
            "Unknown mod version expression"
        );
        Ok([parts[0].parse()?, parts[1].parse()?, parts[2].parse()?])
    }

    // Handle the stable, single-comparator forms used by SMM archives. Unsupported
    // prerequisites must be resolved in SMM, not approximated by the hub.
    let found = stable_version(found)?;
    let range = range.trim();
    if range == "*" {
        return Ok(true);
    }
    let (operator, boundary) = [">=", "<=", "==", "^", "~", ">", "<", "="]
        .into_iter()
        .find_map(|op| range.strip_prefix(op).map(|value| (op, value)))
        .unwrap_or(("=", range));
    let expected = stable_version(boundary.trim())?;
    Ok(match operator {
        ">=" => found >= expected,
        "<=" => found <= expected,
        ">" => found > expected,
        "<" => found < expected,
        "^" => {
            found >= expected
                && if expected[0] > 0 {
                    found[0] == expected[0]
                } else if expected[1] > 0 {
                    found[..2] == expected[..2]
                } else {
                    found == expected
                }
        }
        "~" => found >= expected && found[..2] == expected[..2],
        _ => found == expected,
    })
}
fn game_version_matches(range: &str, found: u32) -> Result<bool> {
    // SMR documents changelist ranges such as >=502094. Fail closed on expressions
    // outside this narrow numeric syntax instead of guessing at dependency rules.
    let range = range.trim();
    let (operator, boundary) = [">=", "<=", "==", ">", "<", "="]
        .into_iter()
        .find_map(|op| range.strip_prefix(op).map(|value| (op, value)))
        .unwrap_or(("=", range));
    let boundary = boundary.trim();
    ensure!(
        !boundary.is_empty() && boundary.bytes().all(|byte| byte.is_ascii_digit()),
        "Unknown game version expression"
    );
    let expected = boundary.parse::<u32>()?;
    Ok(match operator {
        ">=" => found >= expected,
        "<=" => found <= expected,
        ">" => found > expected,
        "<" => found < expected,
        _ => found == expected,
    })
}
fn activation_factory(root: &Path) -> Result<PathBuf> {
    ensure!(
        files::ensure_plain(root)?.is_dir(),
        "Choose a normal local server directory"
    );
    ensure!(
        files::ensure_plain(&root.join(files::SERVER_EXE))?.is_file(),
        "Server executable is missing"
    );
    let factory = root.join("FactoryGame");
    ensure!(
        files::ensure_plain(&factory)?.is_dir(),
        "The FactoryGame directory is missing"
    );
    let mods = factory.join("Mods");
    match fs::symlink_metadata(&mods) {
        Ok(_) => {
            ensure!(
                files::ensure_plain(&mods)?.is_dir(),
                "The server Mods location is not a regular directory"
            );
            ensure!(
                fs::read_dir(mods)?.next().is_none(),
                "This server already has mod files. Use Satisfactory Mod Manager to maintain an existing set."
            );
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    Ok(factory)
}

fn publish_activation(root: &Path, stage: &Path) -> Result<()> {
    let mods = activation_factory(root)?.join("Mods");
    let validated = stage.join("FactoryGame/Mods");
    ensure!(
        files::ensure_plain(&validated)?.is_dir(),
        "Verified server mod tree is missing"
    );
    let mut was_empty_directory = false;
    match fs::remove_dir(&mods) {
        Ok(()) => was_empty_directory = true,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(error).context("The server Mods directory changed before activation");
        }
    }
    if let Err(error) = fs::rename(validated, &mods) {
        if was_empty_directory {
            let _ = fs::create_dir(&mods); // Do not replace anything a different process just created.
        }
        return Err(error).context("Publish the verified WindowsServer mods");
    }
    Ok(())
}
fn stage_with(
    base: &Path,
    plan: &Plan,
    mut fetch: impl FnMut(&Package, &mut File) -> Result<()>,
) -> Result<PathBuf> {
    use std::io::{Seek, Write};
    let staging = base.join("mod-staging");
    ensure!(
        files::ensure_plain(base)?.is_dir(),
        "Choose a normal local application data directory"
    );
    if let Err(error) = fs::create_dir(&staging)
        && error.kind() != io::ErrorKind::AlreadyExists
    {
        return Err(error.into());
    }
    ensure!(
        files::ensure_plain(base)?.is_dir() && files::ensure_plain(&staging)?.is_dir(),
        "Choose a normal local application data directory"
    );
    let tmp = tempfile::Builder::new()
        .prefix(".windows-server-partial-")
        .tempdir_in(&staging)?;
    let content = tmp.path().join("FactoryGame/Mods");
    fs::create_dir_all(&content)?;
    let mut unpack_budget = MAX_TOTAL;
    let mut download_budget = MAX_TOTAL;
    for package in &plan.packages {
        let mut archive = tempfile::tempfile_in(tmp.path())?;
        fetch(package, &mut archive)?;
        archive.flush()?;
        let archive_size = archive.metadata()?.len();
        download_budget = download_budget
            .checked_sub(archive_size)
            .context("WindowsServer download bundle exceeds 2 GiB")?;
        archive.rewind()?;
        verified(&mut archive, &package.sha256).with_context(|| {
            format!(
                "{} {} package integrity check failed",
                package.id, package.version
            )
        })?;
        archive.rewind()?;
        unpack(archive, &content, package, &mut unpack_budget)?;
    }
    files::atomic_json(&tmp.path().join("staged-windows-server-mods.json"), plan)?;
    // Fresh unique directory on every run; never reuse editable staging output.
    let basename = tmp
        .path()
        .file_name()
        .context("Staging folder name")?
        .to_string_lossy();
    let nonce = basename
        .strip_prefix(".windows-server-partial-")
        .context("Staging folder name")?;
    let destination = staging.join(format!("windows-server-{}-{nonce}", &plan.id[..16]));
    ensure!(
        !destination.exists(),
        "The staging destination already exists"
    );
    fs::rename(tmp.path(), &destination).context("Publish the verified staging folder")?;
    Ok(destination)
}

use std::io::Seek;

fn write_bounded(source: &mut impl Read, target: &mut File) -> Result<()> {
    let size = io::copy(&mut source.take(MAX_ARCHIVE + 1), target)?;
    ensure!(
        (1..=MAX_ARCHIVE).contains(&size),
        "Expected a WindowsServer package of 1 byte to 256 MiB"
    );
    Ok(())
}

fn verified(archive: &mut File, expected: &str) -> Result<()> {
    let mut digest = Sha256::new();
    let size = io::copy(&mut archive.take(MAX_ARCHIVE + 1), &mut digest)?;
    ensure!((1..=MAX_ARCHIVE).contains(&size), "Invalid package size");
    ensure!(
        format!("{:x}", digest.finalize()) == expected,
        "SHA-256 did not match the installed mod-manager lock"
    );
    Ok(())
}

fn safe_component(part: &str) -> bool {
    if part.is_empty()
        || part.len() > 160
        || part.ends_with([' ', '.'])
        || part
            .chars()
            .any(|ch| ch.is_control() || "<>:\"/\\|?*".contains(ch))
    {
        return false;
    }
    let prefix = part
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    !matches!(
        prefix.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) && !["COM", "LPT"].iter().any(|p| {
        prefix.strip_prefix(p).is_some_and(|n| {
            n.len() == 1 && n.as_bytes()[0].is_ascii_digit() || matches!(n, "¹" | "²" | "³")
        })
    })
}

fn archive_path(name: &str) -> Result<PathBuf> {
    let parts: Vec<_> = name.trim_end_matches('/').split('/').collect();
    ensure!(
        name.len() <= 220 && parts.len() <= 12 && parts.iter().all(|part| safe_component(part)),
        "Archive contains an unsupported path"
    );
    Ok(parts.into_iter().collect())
}

fn unpack(archive: File, root: &Path, package: &Package, budget: &mut u64) -> Result<()> {
    let mut zip = zip::ZipArchive::new(archive).context("Decode WindowsServer package archive")?;
    ensure!(
        (1..=MAX_FILES).contains(&zip.len()),
        "Archive contains too many entries"
    );
    let descriptor_name = format!("{}.uplugin", package.id);
    let descriptor: serde_json::Value = {
        let entry = zip
            .by_name(&descriptor_name)
            .context("Missing package descriptor")?;
        ensure!(
            !entry.is_symlink() && entry.size() <= 1_048_576,
            "Invalid package descriptor"
        );
        let mut raw = String::new();
        entry.take(1_048_577).read_to_string(&mut raw)?;
        ensure!(raw.len() <= 1_048_576, "Package descriptor is too large");
        serde_json::from_str(raw.trim_start_matches('\u{feff}'))
            .context("Read package descriptor")?
    };
    let version = descriptor["SemVersion"]
        .as_str()
        .or_else(|| descriptor["VersionName"].as_str());
    ensure!(
        version == Some(package.version.as_str()),
        "Descriptor version differs from the reviewed package"
    );
    let destination = if descriptor["GameFeature"].as_bool() == Some(true) {
        root.join("GameFeatures").join(&package.id)
    } else {
        root.join(&package.id)
    };
    ensure!(!destination.exists(), "Duplicate package reference");
    fs::create_dir_all(&destination)?;
    let mut seen = HashSet::new();
    for index in 0..zip.len() {
        let mut entry = zip.by_index(index)?;
        ensure!(!entry.is_symlink(), "Archive includes a symbolic link");
        let path = archive_path(entry.name())?;
        ensure!(
            entry.enclosed_name().is_some(),
            "Archive entry escapes the package"
        );
        ensure!(
            seen.insert(entry.name().trim_end_matches('/').to_lowercase()),
            "Archive repeats an entry"
        );
        let dest = destination.join(path);
        if entry.is_dir() {
            fs::create_dir_all(&dest)?;
            continue;
        }
        let size = entry.size();
        *budget = budget
            .checked_sub(size)
            .context("Unpacked bundle exceeds 2 GiB")?;
        let parent = dest.parent().context("Archive entry has no parent")?;
        fs::create_dir_all(parent)?;
        let mut output = File::options().write(true).create_new(true).open(dest)?;
        let written = io::copy(&mut entry.by_ref().take(size + 1), &mut output)?;
        ensure!(written == size, "Invalid archive entry length");
    }
    ensure!(
        destination.join(&descriptor_name).is_file(),
        "Exported package descriptor is missing"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::{LockMod, PackageTarget, ProfileMod};
    use std::collections::BTreeMap;
    use std::io::{Cursor, Write};
    use zip::write::SimpleFileOptions;

    #[test]
    fn archives_are_verified_limited_and_separated_from_server() -> Result<()> {
        let root = tempfile::tempdir()?;
        let server = root.path().join("server");
        fs::create_dir(&server)?;
        let marker = server.join("keep.txt");
        fs::write(&marker, b"unchanged")?;
        let bytes = {
            let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
            writer.start_file("Example.uplugin", SimpleFileOptions::default())?;
            writer.write_all(br#"{"SemVersion":"1.2.0","GameFeature":true}"#)?;
            writer.start_file(
                "Content/Paks/WindowsServer/data.pak",
                SimpleFileOptions::default(),
            )?;
            writer.write_all(b"package")?;
            writer.finish()?.into_inner()
        };
        let package = Package {
            id: "Example".into(),
            version: "1.2.0".into(),
            url: "https://api.ficsit.app/v1/version/AB123/WindowsServer/download".into(),
            sha256: format!("{:x}", Sha256::digest(&bytes)),
        };
        let mut plan = Plan {
            id: "01".repeat(32),
            profile: "Default".into(),
            packages: vec![package],
        };
        let output = stage_with(root.path(), &plan, |_, target| {
            target.write_all(&bytes)?;
            Ok(())
        })?;
        assert!(output.join("staged-windows-server-mods.json").is_file());
        assert_eq!(
            fs::read(output.join(
                "FactoryGame/Mods/GameFeatures/Example/Content/Paks/WindowsServer/data.pak"
            ))?,
            b"package"
        );
        plan.packages[0].sha256 = "0".repeat(64);
        let output_err = stage_with(root.path(), &plan, |_, target| {
            target.write_all(&bytes)?;
            Ok(())
        });
        assert!(output_err.is_err());
        assert_eq!(fs::read_dir(root.path().join("mod-staging"))?.count(), 1);
        assert_eq!(fs::read(marker)?, b"unchanged");
        Ok(())
    }

    #[test]
    fn review_requires_sml_and_a_verified_server_target_for_each_enabled_mod() -> Result<()> {
        let lock = LockMod {
            version: "1.2.0".into(),
            dependencies: None,
            targets: BTreeMap::from([(
                "WindowsServer".into(),
                PackageTarget {
                    hash: "1".repeat(64),
                    link: "https://api.ficsit.app/v1/version/AB123/WindowsServer/download".into(),
                },
            )]),
        };
        let mut profile = ClientProfile {
            name: "Default".into(),
            installed: Vec::new(),
            mods: vec![ProfileMod {
                id: "Example".into(),
                version: "1.2.0".into(),
                enabled: true,
                windows_server_package: true,
            }],
            packages: BTreeMap::from([("Example".into(), lock.clone())]),
        };
        assert!(review(&profile).is_err(), "SML is not optional");
        profile.packages.insert("SML".into(), lock);
        assert_eq!(review(&profile)?.packages.len(), 2);
        profile.packages.get_mut("Example").unwrap().targets.clear();
        assert!(review(&profile).is_err(), "Never silently omit a mod");
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "Uses the local client SMM profile and official online WindowsServer packages; requires SATISHOST_REAL_MOD_CHECK_DIR"]
    fn verifies_real_client_selection_and_stages_ficsit_packages() -> Result<()> {
        let base = std::env::var_os("SATISHOST_REAL_MOD_CHECK_DIR")
            .context("Specify a disposable application-data directory")?;
        let base = PathBuf::from(base);
        fs::create_dir_all(&base)?;
        let inventory = files::mods(
            Path::new(r"D:\satisfactory_server"),
            files::ficsit_records().as_deref(),
        );
        let profile = inventory
            .client_profiles
            .iter()
            .find(|profile| profile.mods.iter().any(|entry| entry.enabled))
            .context("No enabled local SMM profile")?;
        let plan = review(profile)?;
        for package in &plan.packages {
            println!("FICSIT WindowsServer {} {}", package.id, package.version);
        }
        for installed in &profile.installed {
            println!("Client plugin {} {}", installed.id, installed.version);
        }
        let directory = stage(&base, &plan, |_| ())?;
        let installed = files::mods(&directory, None);
        assert!(installed.issues.is_empty(), "{:?}", installed.issues);
        assert_eq!(installed.mods.len(), plan.packages.len());
        assert!(installed.mods.iter().any(|package| package.sml));
        let server_cl = files::inspect(Path::new(r"D:\satisfactory_server"))
            .changelist
            .context("Dedicated-server build is unknown")?;
        verify_activation_packages(&directory, &plan, server_cl)?;
        println!("All five WindowsServer packages permit CL {server_cl}");
        println!("Verified archive export: {}", directory.display());
        Ok(())
    }
    #[test]
    fn activation_never_overwrites_an_existing_mods_or_saved_file() -> Result<()> {
        let base = tempfile::tempdir()?;
        let root = base.path().join("server");
        let mods = root.join("FactoryGame/Mods");
        let save = root.join("FactoryGame/Saved/Keep.sav");
        fs::create_dir_all(&mods)?;
        fs::create_dir_all(save.parent().unwrap())?;
        fs::write(&save, b"saved data")?;
        fs::write(root.join(files::SERVER_EXE), b"test stand-in")?;
        let stages = base.path().join("stage");
        let staged = stages.join("FactoryGame/Mods/Example");
        fs::create_dir_all(&staged)?;
        fs::write(staged.join("Example.uplugin"), b"staged")?;
        let keep = mods.join("keep.txt");
        fs::write(&keep, b"existing entry")?;
        assert!(publish_activation(&root, &stages).is_err());
        assert_eq!(fs::read(&keep)?, b"existing entry");
        assert!(staged.exists());
        fs::remove_file(keep)?;
        publish_activation(&root, &stages)?;
        assert_eq!(fs::read(mods.join("Example/Example.uplugin"))?, b"staged");
        assert_eq!(fs::read(save)?, b"saved data");
        Ok(())
    }
    #[test]
    fn mod_game_version_checks_reject_old_and_unknown_ranges() -> Result<()> {
        assert!(game_version_matches(">=502094", 520140)?);
        assert!(dependency_matches("^3.12.0", "3.12.0")?);
        assert!(!dependency_matches("^3.12.0", "3.11.1")?);
        assert!(!game_version_matches(">=502094", 491125)?);
        assert!(game_version_matches("=502094", 502094)?);
        assert!(game_version_matches("<520140", 502094)?);
        assert!(game_version_matches("anything", 520140).is_err());
        assert!(game_version_matches(">=0 || ==520140", 520140).is_err());
        Ok(())
    }
    #[test]
    fn registry_and_archive_allowlists_fail_closed() -> Result<()> {
        for unsafe_path in [
            "../escape",
            "/escape",
            "C:/escape",
            "some\\other",
            "NUL.txt",
            "com¹.txt",
            "trailing. ",
            "entry:stream",
            "double//part",
        ] {
            assert!(archive_path(unsafe_path).is_err(), "{unsafe_path}");
        }
        for insecure_registry in [
            "http://api.ficsit.app/v1/version/ABC/WindowsServer/download",
            "https://api.ficsit.app.other.example/v1/version/ABC/WindowsServer/download",
            "https://username@api.ficsit.app/v1/version/ABC/WindowsServer/download",
            "https://api.ficsit.app/v1/version/ABC/Windows/download",
        ] {
            assert!(!registry_url(&Url::parse(insecure_registry)?));
        }
        assert!(storage_url(&Url::parse(
            "https://storage.ficsit.app/file/smr-prod-s3/mods/Example/X.smod"
        )?));
        Ok(())
    }
}
