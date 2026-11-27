use super::save_guard::header;
use super::*;
use crate::files::Config;
use serde_json::json;

fn fixture() -> Result<(tempfile::TempDir, Config)> {
    let temp = tempfile::tempdir()?;
    let config = Config {
        server: temp.path().join("dedicated"),
        saved: temp.path().join("profile/FactoryGame/Saved"),
        ..Config::default()
    };
    fs::create_dir_all(config.server.join("FactoryGame/Mods"))?;
    fs::create_dir_all(config.saved.join("SaveGames/server"))?;
    fs::write(config.server.join(files::SERVER_EXE), [])?;
    for (id, feature, dependencies) in [
        ("SML", false, json!([])),
        (
            "Decor",
            true,
            json!([{"Name":"SML","Enabled":true,"SemVersion":"^3.12.0"}]),
        ),
        (
            "Recipes",
            false,
            json!([{"Name":"Decor","Enabled":true,"Optional":true,"SemVersion":"3.12.0"}]),
        ),
    ] {
        let parent = config.server.join("FactoryGame/Mods");
        let package = if feature {
            parent.join("GameFeatures").join(id)
        } else {
            parent.join(id)
        };
        fs::create_dir_all(&package)?;
        files::atomic_json(
            &package.join(format!("{id}.uplugin")),
            &json!({"SemVersion":"3.12.0","Plugins":dependencies,"GameVersion":">=415558"}),
        )?;
        fs::write(package.join("contents.pak"), id.as_bytes())?;
    }
    Ok((temp, config))
}

fn before_start(config: &Config, cl: Option<u32>) -> Result<Option<String>> {
    super::save_guard::before_start_in(config, cl, &config.saved)
}

fn before_load(
    config: &Config,
    header: &crate::api::SaveHeader,
    live_modded: bool,
    launch_revision: Option<&str>,
) -> Result<()> {
    super::save_guard::before_load_in(config, header, live_modded, launch_revision, &config.saved)
}
fn apply_change(config: &Config, change: Change) -> Result<()> {
    let revision = inspect(&config.server)?.revision;
    apply(&config.server, Some(520_140), &revision, change, || Ok(()))
}

fn save_bytes(require: Option<&str>, version: u32) -> Vec<u8> {
    fn string(bytes: &mut Vec<u8>, value: &str) {
        if value.is_empty() {
            bytes.extend(0_u32.to_le_bytes());
        } else {
            bytes.extend(u32::try_from(value.len() + 1).unwrap().to_le_bytes());
            bytes.extend(value.as_bytes());
            bytes.push(0);
        }
    }
    let mut bytes = Vec::new();
    for number in [version, 60, 520_140] {
        bytes.extend(number.to_le_bytes());
    }
    if version == 14 {
        string(&mut bytes, "Existing world");
    }
    string(&mut bytes, "Persistent_Level");
    string(&mut bytes, "");
    string(&mut bytes, "Current Session");
    bytes.extend([0; 17]);
    let metadata = require
        .map(|id| {
            json!({"Version":1,"Mods":[
                {"Reference":id,"Version":"3.12.0"},
                {"Reference":"SML","Version":"3.12.0"}]
            })
            .to_string()
        })
        .unwrap_or_default();
    string(&mut bytes, &metadata);
    bytes.extend(u32::from(require.is_some()).to_le_bytes());
    string(&mut bytes, "");
    bytes.extend(1_u32.to_le_bytes()); // partitioned
    bytes.extend(1_u32.to_le_bytes()); // hash present
    bytes.extend([0; 16]);
    bytes.extend(0_u32.to_le_bytes()); // not creative
    bytes.extend(0x9E2A_83C1_u32.to_le_bytes());
    bytes
}

#[test]
fn mod_toggles_preserve_packages_and_protect_existing_world_across_disable_and_restore()
-> Result<()> {
    let (_temp, config) = fixture()?;
    let save = config.saved.join("SaveGames/server/Existing world.sav");
    let original = save_bytes(Some("Decor"), 14);
    fs::write(&save, &original)?;
    let header: crate::api::SaveHeader =
        serde_json::from_value(json!({"SaveName":"Existing world", "IsModdedSave":true}))?;
    let before = inspect(&config.server)?;
    assert!(!before.can_restore);
    assert!(
        apply_change(
            &config,
            Change::Toggle {
                id: "SML".into(),
                enable: false
            }
        )
        .is_err()
    );
    assert_eq!(inspect(&config.server)?.revision, before.revision);
    apply_change(
        &config,
        Change::Toggle {
            id: "Decor".into(),
            enable: false,
        },
    )?;
    assert!(before_start(&config, Some(520_140)).is_err());
    assert!(before_load(&config, &header, true, None).is_err());
    let inventory = Inventory::read(&config.server)?;
    assert_eq!(
        inventory.current(),
        BTreeSet::from(["recipes".into(), "sml".into()])
    );
    assert_eq!(inspect(&config.server)?.disabled[0].id, "Decor");
    let decor = inventory.packages.get("decor").unwrap();
    assert_eq!(
        fs::read(location(&inventory.factory, false, decor).join("contents.pak"))?,
        b"Decor"
    );
    apply_change(
        &config,
        Change::Toggle {
            id: "Decor".into(),
            enable: true,
        },
    )?;
    let revision = before_start(&config, Some(520_140))?.unwrap();
    before_load(&config, &header, true, Some(&revision))?;
    assert!(before_load(&config, &header, false, Some(&revision)).is_err());
    assert!(before_load(&config, &header, true, None).is_err());
    apply_change(&config, Change::DisableAll)?;
    assert_eq!(inspect(&config.server)?.disabled.len(), 3);
    assert!(inspect(&config.server)?.can_restore);
    let error = before_start(&config, Some(520_140)).unwrap_err();
    assert!(format!("{error:#}").contains("requires Decor"));
    apply_change(
        &config,
        Change::Toggle {
            id: "SML".into(),
            enable: true,
        },
    )?;
    apply_change(&config, Change::Restore)?;
    assert!(inspect(&config.server)?.disabled.is_empty());
    assert!(!inspect(&config.server)?.can_restore);
    assert_eq!(fs::read(save)?, original);
    assert!(before_start(&config, Some(520_140))?.is_some());
    Ok(())
}

#[test]
fn partial_change_is_persisted_blocked_and_resumable() -> Result<()> {
    let (_temp, config) = fixture()?;
    let original = inspect(&config.server)?;
    let mut checks = 0;
    assert!(
        apply(
            &config.server,
            Some(520_140),
            &original.revision,
            Change::DisableAll,
            || {
                checks += 1;
                ensure!(checks < 4, "Test interruption after moving one package");
                Ok(())
            }
        )
        .is_err()
    );
    let interrupted = inspect(&config.server)?;
    assert!(interrupted.interrupted);
    assert_eq!(interrupted.disabled.len(), 1);
    assert!(before_start(&config, Some(520_140)).is_err());
    assert!(
        apply(
            &config.server,
            Some(520_140),
            &original.revision,
            Change::Resume,
            || Ok(())
        )
        .is_err()
    );
    apply_change(&config, Change::Resume)?;
    let finished = inspect(&config.server)?;
    assert!(!finished.interrupted);
    assert_eq!(finished.disabled.len(), 3);
    assert!(finished.can_restore);
    apply_change(&config, Change::Restore)?;
    assert!(inspect(&config.server)?.disabled.is_empty());
    Ok(())
}

#[test]
fn vanilla_is_distinct_from_unknown_and_conflicting_api_metadata() -> Result<()> {
    let (_temp, config) = fixture()?;
    let save_root = config.saved.join("SaveGames/server");
    let f = save_root.join("World.sav");
    fs::write(save_root.join("ServerSettings.7777.sav"), b"not a world")?;
    fs::write(
        config.saved.join("SaveGames/ServerManager_V2.sav"),
        b"client server list, not a world",
    )?;
    fs::write(&f, save_bytes(None, 13))?;
    apply_change(&config, Change::DisableAll)?;
    assert!(before_start(&config, Some(520_140))?.is_some());
    let world_with_reserved_name = save_root.join("ServerManager_V2.sav");
    fs::write(&world_with_reserved_name, b"unsupported world header")?;
    assert!(before_start(&config, Some(520_140)).is_err());
    fs::remove_file(world_with_reserved_name)?;
    let mut h: crate::api::SaveHeader = serde_json::from_value(json!({"SaveName":"World.sav"}))?;
    before_load(&config, &h, false, None)?;
    h.is_modded_save = Some(true);
    assert!(before_load(&config, &h, true, None).is_err());
    fs::write(&f, save_bytes(None, 15))?;
    assert!(before_start(&config, Some(520_140)).is_err());
    h.is_modded_save = None;
    assert!(before_load(&config, &h, false, None).is_err());
    Ok(())
}

#[test]
#[ignore = "requires an external directory of known vanilla Satisfactory saves"]
fn real_vanilla_save_header_fixtures() -> Result<()> {
    let path = std::env::var_os("SATISHOST_VANILLA_SAVE_FIXTURES").context("Set fixture path")?;
    for name in ["sample.sav", "sample2.sav", "sample3.sav"] {
        let path = Path::new(&path).join(name);
        let data = std::io::BufReader::new(File::open(&path)?).take(512 * 1024);
        let (modded, metadata) =
            header(data).with_context(|| format!("Decode {}", path.display()))?;
        assert!(!modded, "{name}");
        assert!(metadata.is_empty(), "{name}");
    }
    Ok(())
}

#[test]
fn steam_staging_can_only_swap_an_exact_managed_loadout() -> Result<()> {
    let (temp, config) = fixture()?;
    assert!(maintenance_receipt(&config.server)?.is_none());
    apply_change(
        &config,
        Change::Toggle {
            id: "Decor".into(),
            enable: false,
        },
    )?;
    let receipt = maintenance_receipt(&config.server)?.unwrap();
    let stage = temp.path().join("steam-staging");
    files::copy_tree(&config.server, &stage)?;
    assert_eq!(maintenance_receipt(&stage)?, Some(receipt));
    let retained = stage
        .join("FactoryGame")
        .join(VAULT)
        .join("packages/GameFeatures/Decor/contents.pak");
    // Same-length payload modification must still invalidate the verified staging.
    fs::write(&retained, b"other")?;
    assert_ne!(maintenance_receipt(&stage)?, Some(receipt));
    assert_eq!(maintenance_receipt(&config.server)?, Some(receipt));
    Ok(())
}

#[test]
#[ignore = "requires the published Modding-Testing-MLB-003.sav fixture"]
fn real_modded_save_is_guarded_and_preserved_across_disable_and_restore() -> Result<()> {
    let (_temp, config) = fixture()?;
    let fixture = std::env::var_os("SATISHOST_MODDED_SAVE_FIXTURE").context("Set fixture path")?;
    let original = fs::read(fixture)?;
    let save = config.saved.join("SaveGames/server/MLB.sav");
    fs::write(&save, &original)?;
    for (id, version) in [("MLBAlternates", "1.2.0"), ("LoadBalancers", "1.15.12")] {
        let package = config.server.join("FactoryGame/Mods").join(id);
        files::atomic_json(
            &package.join(format!("{id}.uplugin")),
            &json!({
                "SemVersion": version,
                "Plugins":[{"Name":"SML","Enabled":true,"SemVersion":"^3.12.0"}],
            }),
        )?;
    }
    let observed: crate::api::SaveHeader =
        serde_json::from_value(json!({"saveName":"MLB.sav", "isModdedSave":true}))?;
    before_load(&config, &observed, true, None)?;
    apply_change(
        &config,
        Change::Toggle {
            id: "LoadBalancers".into(),
            enable: false,
        },
    )?;
    let error = before_start(&config, Some(520_140)).unwrap_err();
    assert!(format!("{error:#}").contains("LoadBalancers 1.15.12"));
    assert!(before_load(&config, &observed, true, None).is_err());
    assert_eq!(fs::read(&save)?, original);
    apply_change(&config, Change::Restore)?;
    let revision = before_start(&config, Some(520_140))?.unwrap();
    before_load(&config, &observed, true, Some(&revision))?;
    assert_eq!(fs::read(&save)?, original);
    Ok(())
}

#[test]
fn verified_profile_package_joins_the_unified_loadout_without_overwriting() -> Result<()> {
    let (temp, config) = fixture()?;
    apply_change(&config, Change::DisableAll)?;
    let stage = temp.path().join("stage");
    let mods = stage.join("FactoryGame/Mods");
    let new = mods.join("Extra");
    fs::create_dir_all(&new)?;
    files::atomic_json(
        &new.join("Extra.uplugin"),
        &json!({
            "SemVersion":"3.12.0", "GameVersion":">=415558",
            "Plugins":[{"Name":"SML","Enabled":true,"SemVersion":"^3.12.0"}]
        }),
    )?;
    fs::write(new.join("contents.pak"), b"verified-extra")?;
    let plan = super::super::Plan {
        id: "fixture".into(),
        profile: "Game".into(),
        packages: vec![super::super::Package {
            id: "Extra".into(),
            version: "3.12.0".into(),
            url: String::new(),
            sha256: String::new(),
        }],
    };
    assert!(cache_verified(&config.server, &stage, &plan, "stale", || Ok(())).is_err());
    let revision = inspect(&config.server)?.revision;
    cache_verified(&config.server, &stage, &plan, &revision, || Ok(()))?;
    assert!(Inventory::read(&config.server)?.current().is_empty());
    apply_change(&config, Change::EnableSet(vec!["Extra".into()]))?;
    assert_eq!(
        Inventory::read(&config.server)?.current(),
        BTreeSet::from(["extra".into(), "sml".into()])
    );
    let live = config.server.join("FactoryGame/Mods/Extra/contents.pak");
    assert_eq!(fs::read(&live)?, b"verified-extra");
    fs::write(new.join("contents.pak"), b"different")?;
    let revision = inspect(&config.server)?.revision;
    cache_verified(&config.server, &stage, &plan, &revision, || Ok(()))?;
    assert_eq!(fs::read(live)?, b"verified-extra");
    Ok(())
}
