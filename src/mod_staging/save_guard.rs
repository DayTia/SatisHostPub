use super::{Inventory, MAX_PACKAGES, directory, managed_inventory, safe_save_version, safe_slug};
use crate::files::{self, Config};
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

const SAVE_GUIDANCE: &str = "Restore the required mods, or use a new world in a separate Windows profile or VM. Test incompatible mods only on an isolated copy with the original kept outside its save paths.";

pub fn before_start(config: &Config, changelist: Option<u32>) -> Result<Option<String>> {
    before_start_in(config, changelist, &default_profile())
}

pub(super) fn before_start_in(
    config: &Config,
    changelist: Option<u32>,
    profile: &Path,
) -> Result<Option<String>> {
    let Some(inventory) = managed_inventory(&config.server)? else {
        return Ok(None);
    };
    inventory.validate(&inventory.current(), changelist)?;
    // The game can autoload a session and autosave before its API is ready. Its
    // exact choice is not available while stopped, so check all candidate .sav
    // files in both real Windows locations and the configured inventory location.
    for path in local_saves(config, profile)? {
        let save = path.file_name().unwrap_or_default().to_string_lossy();
        verify_save(&inventory, &path, None)
            .with_context(|| format!("Startup blocked to protect {save}. {SAVE_GUIDANCE}"))?;
    }
    Ok(Some(inventory.revision()?))
}

pub fn protection_enabled(config: &Config) -> Result<bool> {
    Ok(managed_inventory(&config.server)?.is_some())
}

pub fn before_load(
    config: &Config,
    header: &crate::api::SaveHeader,
    live_modded: bool,
    launch_revision: Option<&str>,
) -> Result<()> {
    before_load_in(
        config,
        header,
        live_modded,
        launch_revision,
        &default_profile(),
    )
}

pub(super) fn before_load_in(
    config: &Config,
    header: &crate::api::SaveHeader,
    live_modded: bool,
    launch_revision: Option<&str>,
    profile: &Path,
) -> Result<()> {
    let controlled = managed_inventory(&config.server)?;
    let managed = controlled.is_some();
    let inventory = match controlled {
        Some(inventory) => inventory,
        None if header.is_modded_save == Some(true) => {
            ensure!(
                live_modded,
                "This modded save needs a server running its mods. {SAVE_GUIDANCE}"
            );
            Inventory::read(&config.server).context("The installed mod set cannot be inspected")?
        }
        None => return Ok(()),
    };
    let mut matching = local_saves(config, profile)?.into_iter().filter(|path| {
        path.file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| save_matches(name, &header.save_name))
    });
    let path = matching
        .next()
        .filter(|_| matching.next().is_none())
        .with_context(|| {
            format!(
                "Cannot identify an unambiguous local copy of {}. {SAVE_GUIDANCE}",
                header.save_name
            )
        })?;
    let modded = verify_save(&inventory, &path, header.is_modded_save).with_context(|| {
        format!(
            "Load blocked to protect {}. {SAVE_GUIDANCE}",
            header.save_name
        )
    })?;
    ensure!(
        !modded
            || (live_modded
                && (!managed || launch_revision == Some(inventory.revision()?.as_str()))),
        "The running server mod set is not confirmed. Start it from SatisHost with its verified packages. {SAVE_GUIDANCE}"
    );
    Ok(())
}

pub fn save_matches(a: &str, b: &str) -> bool {
    fn stem(name: &str) -> &str {
        name.rsplit_once('.')
            .filter(|(_, suffix)| suffix.eq_ignore_ascii_case("sav"))
            .map_or(name, |(stem, _)| stem)
    }
    stem(a).eq_ignore_ascii_case(stem(b))
}

fn default_profile() -> PathBuf {
    files::local_dir().join("FactoryGame/Saved")
}

fn local_saves(config: &Config, profile: &Path) -> Result<Vec<PathBuf>> {
    let mut roots = Vec::<PathBuf>::new();
    for location in [
        profile.to_path_buf(),
        config.server.join("FactoryGame/Saved"),
        config.saved.clone(),
    ] {
        if !roots
            .iter()
            .any(|observed| files::same_path(observed, &location))
        {
            roots.push(location);
        }
    }
    let mut saves = Vec::new();
    let mut entries = 0_usize;
    for root in roots {
        if !directory(&root)? {
            continue;
        }
        let save_games = root.join("SaveGames");
        if !directory(&save_games)? {
            continue;
        }
        for dir in [save_games.join("server"), save_games.clone()] {
            if !directory(&dir)? {
                continue;
            }
            for item in fs::read_dir(&dir)? {
                entries += 1;
                ensure!(entries <= 8_192, "Too many save entries to verify");
                let path = item?.path();
                if path
                    .extension()
                    .is_none_or(|ext| !ext.eq_ignore_ascii_case("sav"))
                {
                    continue;
                }
                let name = path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .context("A save name cannot be validated")?;
                // The client stores its server list next to world saves, but
                // ServerManager_V2.sav is not a world the engine can load.
                // Do not exempt a similarly named world in SaveGames/server.
                if (dir == save_games && name.eq_ignore_ascii_case("ServerManager_V2.sav"))
                    || name.to_ascii_lowercase().starts_with("serversettings.")
                {
                    continue;
                }
                ensure!(
                    files::ensure_plain(&path)?.is_file(),
                    "A save entry is not a regular file"
                );
                ensure!(saves.len() < 1024, "Too many saves to verify");
                saves.push(path);
            }
        }
    }
    saves.sort();
    Ok(saves)
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct SaveMod {
    reference: String,
    version: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct SaveMetadata {
    version: u32,
    mods: Vec<SaveMod>,
}

fn verify_save(inventory: &Inventory, path: &Path, api_modded: Option<bool>) -> Result<bool> {
    let reader = std::io::BufReader::new(File::open(path)?).take(512 * 1024);
    let (modded, metadata) = header(reader).context("Save header is unknown or malformed")?;
    ensure!(
        api_modded.is_none_or(|api| api == modded),
        "The game's IsModdedSave flag disagrees with the file header"
    );
    if !modded {
        ensure!(
            metadata.is_empty(),
            "The save says vanilla but contains mod metadata"
        );
        return Ok(false);
    }
    let metadata: SaveMetadata = serde_json::from_str(&metadata)
        .context("This modded save does not have supported SML metadata")?;
    ensure!(
        metadata.version == 1 && (1..=MAX_PACKAGES).contains(&metadata.mods.len()),
        "The modded save has no verifiable mod set"
    );
    let mut seen = BTreeSet::new();
    for required in metadata.mods {
        let id = required.reference.to_ascii_lowercase();
        ensure!(
            safe_slug(&required.reference)
                && safe_save_version(&required.version)
                && seen.insert(id.clone()),
            "The save has malformed or ambiguous mod references"
        );
        ensure!(
            inventory.packages.get(&id).is_some_and(|package| {
                package.enabled
                    && package.metadata["SemVersion"].as_str() == Some(required.version.as_str())
            }),
            "The save requires {} {} which is not enabled at that version.",
            required.reference,
            required.version
        );
    }
    Ok(true)
}

pub(super) fn header(mut reader: impl Read) -> Result<(bool, String)> {
    // Only the uncompressed FSaveHeader, never the object data. Based on the
    // game's FGSaveManagerInterface.h field order as documented by the
    // satisfactory-3d-map save structure and the SML save metadata docs.
    fn u32le(reader: &mut impl Read) -> Result<u32> {
        let mut bytes = [0; 4];
        reader.read_exact(&mut bytes)?;
        Ok(u32::from_le_bytes(bytes))
    }
    fn logical(reader: &mut impl Read) -> Result<bool> {
        match u32le(reader)? {
            0 => Ok(false),
            1 => Ok(true),
            _ => bail!("Malformed Unreal boolean"),
        }
    }
    fn string(reader: &mut impl Read) -> Result<String> {
        let count = u32le(reader)? as i32;
        let n = count.unsigned_abs() as usize;
        ensure!(n <= 64 * 1024, "Save header text is too large");
        if n == 0 {
            return Ok(String::new());
        }
        let mut bytes = vec![0; n * if count < 0 { 2 } else { 1 }];
        reader.read_exact(&mut bytes)?;
        if count < 0 {
            let mut code_units: Vec<_> = bytes
                .as_chunks::<2>()
                .0
                .iter()
                .map(|chunk| u16::from_le_bytes([chunk[0], chunk[1]]))
                .collect();
            ensure!(code_units.pop() == Some(0), "Unterminated Unreal string");
            Ok(String::from_utf16(&code_units)?)
        } else {
            ensure!(bytes.pop() == Some(0), "Unterminated Unreal string");
            Ok(String::from_utf8(bytes)?)
        }
    }
    let version = u32le(&mut reader)?;
    ensure!(
        (13..=14).contains(&version),
        "Unsupported save header version"
    );
    let save_version = u32le(&mut reader)?;
    ensure!(
        (41..=60).contains(&save_version),
        "Unsupported save payload version"
    );
    let _build = u32le(&mut reader)?;
    if version == 14 {
        let _name = string(&mut reader)?;
    }
    let map = string(&mut reader)?;
    let _options = string(&mut reader)?;
    let session = string(&mut reader)?;
    ensure!(
        !map.is_empty() && !session.is_empty(),
        "No map or session name"
    );
    let mut scalar_fields = [0; 17]; // Play time, date, visibility, editor object version.
    reader.read_exact(&mut scalar_fields)?;
    let metadata = string(&mut reader)?;
    let modded = logical(&mut reader)?;
    let _save_identifier = string(&mut reader)?;
    let _partitioned = logical(&mut reader)?;
    if logical(&mut reader)? {
        reader.read_exact(&mut [0; 16])?;
    }
    let _creative = logical(&mut reader)?;
    ensure!(
        u32le(&mut reader)? == 0x9E2A_83C1,
        "The save header does not end at a recognized compressed chunk"
    );
    Ok((modded, metadata))
}
