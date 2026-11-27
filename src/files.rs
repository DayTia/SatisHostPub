use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};

#[path = "files/network.rs"]
pub mod network;

use network::{AccessMode, GAME_PORT, RELIABLE_MIN_CL, RELIABLE_PORT};

pub const SERVER_EXE: &str = "FactoryServer.exe";
pub const SERVER_BIN: &str = "Engine/Binaries/Win64";
pub const APP_ID: &str = "1690800";
pub const ACF: &str = "steamapps/appmanifest_1690800.acf";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Config {
    pub server: PathBuf,
    pub steam: Option<PathBuf>,
    pub saved: PathBuf,
    pub port: u16,
    pub max_players: Option<u8>,
    pub reliable_port: Option<u16>,
    pub external_reliable_port: Option<u16>,
    pub bind: Option<Ipv4Addr>,
    pub access_mode: Option<AccessMode>,
    pub disable_packet_routing: bool,
    pub auto_restart: bool,
    pub auto_update: bool,
    pub beta: Option<String>,
    pub pins: BTreeMap<u16, String>,
    #[serde(flatten)]
    pub other: BTreeMap<String, Value>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            server: default_server_folder(),
            steam: None,
            saved: local_dir().join("FactoryGame/Saved"),
            port: GAME_PORT,
            max_players: None,
            reliable_port: None,
            external_reliable_port: None,
            bind: None,
            access_mode: None,
            disable_packet_routing: false,
            auto_restart: false,
            auto_update: false,
            beta: None,
            pins: BTreeMap::new(),
            other: BTreeMap::new(),
        }
    }
}

impl Config {
    pub fn load(dir: &Path, server_override: Option<PathBuf>) -> Result<Self> {
        let mut config: Self = match fs::read(dir.join("settings.json")) {
            Ok(bytes) => serde_json::from_slice(&bytes).context("Read SatisHost settings")?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Self::default(),
            Err(error) => return Err(error.into()),
        };
        if let Some(server) = server_override {
            if !same_path(&config.server, &server) {
                config.pins.clear();
                config.saved = dir.join("fixture-saved");
                config.auto_restart = false;
                config.auto_update = false;
            }
            config.server = server;
        }
        config.validate()?;
        Ok(config)
    }

    /// A new hub installation does not remove the game's per-port server settings.
    /// Check only metadata: the saved credentials and world files are never read here.
    pub fn has_saved_server_profile(&self) -> bool {
        let filename = format!("ServerSettings.{}.sav", self.port);
        fs::symlink_metadata(self.saved.join("SaveGames").join(filename))
            .is_ok_and(|metadata| metadata.file_type().is_file())
    }

    pub fn access_mode(&self) -> AccessMode {
        self.access_mode.unwrap_or_else(|| {
            if self.bind.is_some_and(|address| address.is_loopback()) {
                AccessMode::ThisPc
            } else {
                AccessMode::Lan
            }
        })
    }

    pub fn effective_bind(&self) -> Option<Ipv4Addr> {
        match self.access_mode() {
            AccessMode::ThisPc => Some(Ipv4Addr::LOCALHOST),
            AccessMode::Lan | AccessMode::Internet => self.bind.filter(|ip| !ip.is_unspecified()),
        }
    }

    pub fn reliable_port_for(&self, changelist: Option<u32>) -> Option<u16> {
        // The engine can choose a fallback; this is the expected port, not an observation.
        changelist
            .is_some_and(|cl| cl >= RELIABLE_MIN_CL)
            .then_some(self.reliable_port.unwrap_or(RELIABLE_PORT))
    }

    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.server.is_absolute() && self.server.file_name().is_some(),
            "Choose an absolute installation folder below a drive root"
        );
        ensure!(
            self.steam.as_ref().is_none_or(|path| path.is_absolute()),
            "Choose an absolute path to SteamCMD"
        );
        ensure!(
            self.saved.is_absolute(),
            "Choose an absolute FactoryGame Saved path"
        );
        ensure!(
            self.port > 0
                && self.reliable_port != Some(0)
                && self.external_reliable_port != Some(0),
            "Ports must be in the range 1–65535"
        );
        ensure!(
            self.reliable_port != Some(self.port),
            "The game/API port and reliable port must differ"
        );
        ensure!(
            self.external_reliable_port.is_none() || self.reliable_port.is_some(),
            "Set the reliable port before its external mapping"
        );
        ensure!(
            self.external_reliable_port != Some(self.port),
            "The external reliable port and game/API port must differ"
        );
        if let Some(address) = self
            .effective_bind()
            .filter(|_| self.access_mode() != AccessMode::ThisPc)
        {
            ensure!(
                !address.is_loopback() && !address.is_multicast() && !address.is_broadcast(),
                "Enter an IPv4 address assigned to this PC, or leave the bind address blank"
            );
        }
        ensure!(
            self.max_players.is_none_or(|n| (1..=127).contains(&n)),
            "Player limit must be between 1 and 127"
        );
        if let Some(beta) = &self.beta {
            ensure!(
                beta != "public"
                    && !beta.is_empty()
                    && beta.len() <= 64
                    && beta
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')),
                "Use a branch name from the Steam branch list"
            );
        }
        Ok(())
    }

    pub fn launch_args(&self, changelist: Option<u32>) -> Result<Vec<String>> {
        self.validate()?;
        let mut args = vec![
            "-unattended".into(),
            "-stdout".into(),
            "-FullStdOutLogOutput".into(),
            format!("-Port={}", self.port),
        ];
        if let Some(max) = self.max_players {
            args.push(format!(
                "-ini:Game:[/Script/Engine.GameSession]:MaxPlayers={max}"
            ));
        }
        if let Some(bind) = self.effective_bind() {
            args.push(format!("-multihome={bind}"));
        }
        if self.disable_packet_routing {
            args.push("-DisablePacketRouting".into());
        }
        if self.reliable_port.is_some() || self.external_reliable_port.is_some() {
            // 1.1 added these. Builds from before 1.1 are known not to support them.
            ensure!(
                changelist.is_some_and(|cl| cl >= RELIABLE_MIN_CL),
                "Reliable-port flags require a known 1.1 or later server build"
            );
        }
        if let Some(port) = self.reliable_port {
            args.push(format!("-ReliablePort={port}"));
        }
        if let Some(port) = self.external_reliable_port {
            args.push(format!("-ExternalReliablePort={port}"));
        }
        Ok(args)
    }
}

pub fn atomic_json(path: &Path, value: &impl Serialize) -> Result<()> {
    let parent = path.parent().context("File has no parent")?;
    fs::create_dir_all(parent)?;
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    serde_json::to_writer_pretty(file.as_file_mut(), value)?;
    file.write_all(b"\n")?;
    file.as_file().sync_all()?;
    file.persist(path)?;
    Ok(())
}

/// Locate a Setup-installed executable without following a symlinked receipt.
pub fn installed_root() -> Option<PathBuf> {
    use crate::server_ownership as storage;
    let exe = std::env::current_exe().ok()?;
    if !exe
        .file_name()?
        .to_str()?
        .eq_ignore_ascii_case("SatisHost.exe")
    {
        return None;
    }
    let dir = exe.parent()?;
    let receipt: Value = storage::read(&dir.join(storage::INSTALL_MARKER), 16384).ok()?;
    (receipt["product"].as_str() == Some(storage::INSTALL_PRODUCT)).then(|| dir.to_path_buf())
}

pub fn managed_root_for_data(data: &Path) -> Option<PathBuf> {
    use crate::server_ownership as storage;
    let root = installed_root()?;
    same_path(data, &root.join(storage::BUNDLE_STATE)).then_some(root)
}

pub fn validate_managed_storage(data: &Path, config: Option<&Config>) -> Result<()> {
    use crate::server_ownership as storage;
    if let Some(root) = managed_root_for_data(data) {
        let state = root.join(storage::BUNDLE_STATE);
        let server = root.join(storage::BUNDLE_SERVER);
        storage::local_path(&state)?;
        storage::local_path(&server)?;
        if let Some(config) = config {
            ensure!(
                same_path(&config.server, &server),
                "This installation keeps its server in {}. Import a save through Worlds instead of pointing to an old installation.",
                server.display()
            );
            if let Some(steam) = &config.steam {
                let parent = steam.parent().context("Invalid SteamCMD directory")?;
                let parent = storage::local_path(parent)?;
                ensure!(
                    storage::key(&parent).starts_with(&(storage::key(&state) + "/"))
                        && steam
                            .file_name()
                            .is_some_and(|n| n.eq_ignore_ascii_case("steamcmd.exe")),
                    "This installation uses only the SteamCMD copy inside {}.",
                    state.display()
                );
            }
        }
    }
    Ok(())
}

fn default_server_folder() -> PathBuf {
    // Only an explicit setting selects an existing standalone/Steam server.
    // A clean install must not silently take over an unrelated server.
    use crate::server_ownership as storage;
    installed_root().map_or_else(
        || local_dir().join(storage::DEFAULT_SERVER_FOLDER),
        |root| root.join(storage::BUNDLE_SERVER),
    )
}

pub fn local_dir() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
}

pub fn data_dir() -> PathBuf {
    installed_root().map_or_else(
        || local_dir().join("SatisHost"),
        |root| root.join(crate::server_ownership::BUNDLE_STATE),
    )
}

pub fn ficsit_records() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|p| PathBuf::from(p).join("ficsit/installations.json"))
}

pub fn same_path(a: &Path, b: &Path) -> bool {
    fn normalized(path: &Path) -> String {
        let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        path.to_string_lossy()
            .trim_start_matches(r"\\?\")
            .replace('/', "\\")
            .trim_end_matches('\\')
            .to_lowercase()
    }
    normalized(a) == normalized(b)
}

#[derive(Debug, Clone, Default)]
pub struct Install {
    pub present: bool,
    pub build: Option<String>,
    pub changelist: Option<u32>,
    pub state_flags: Option<u32>,
    pub branch: Option<String>,
}

impl Install {
    pub fn ready(&self) -> bool {
        self.present && self.state_flags.is_none_or(|flags| flags == 4)
    }
}

pub fn inspect(root: &Path) -> Install {
    let mut result = Install {
        present: root.join(SERVER_EXE).is_file(),
        ..Default::default()
    };
    if let Ok(raw) = fs::read_to_string(root.join(ACF))
        && let Ok(vdf) = keyvalues_parser::parse(&raw).map(keyvalues_parser::Vdf::from)
        && let Some(values) = vdf.value.get_obj()
    {
        let entry = |key: &str| values.get(key).and_then(|v| v.first());
        let text = |key| entry(key).and_then(|v| v.get_str());
        if text("appid").is_some_and(|id| id == APP_ID) {
            result.build = text("buildid")
                .filter(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()))
                .map(ToString::to_string);
            result.state_flags = text("StateFlags").and_then(|value| value.parse().ok());
            result.branch = entry("UserConfig")
                .and_then(|v| v.get_obj())
                .and_then(|obj| {
                    obj.iter()
                        .find(|(key, _)| key.eq_ignore_ascii_case("betakey"))
                })
                .and_then(|(_, v)| v.first())
                .and_then(|v| v.get_str())
                .filter(|v| !v.is_empty())
                .map(ToString::to_string)
                .or_else(|| Some("public".into()));
        }
    }
    result.changelist = fs::read(
        root.join(SERVER_BIN)
            .join("FactoryServer-Win64-Shipping.version"),
    )
    .ok()
    .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
    .and_then(|data| data["Changelist"].as_u64())
    .and_then(|value| value.try_into().ok());
    result
}

#[derive(Clone, Debug, Default)]
pub struct ModInventory {
    pub mods: Vec<InstalledMod>,
    pub association: Vec<Association>,
    pub client_profiles: Vec<ClientProfile>,
    pub has_entries: bool,
    pub issues: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct InstalledMod {
    pub id: String,
    pub label: String,
    pub version: String,
    pub targets: Vec<String>,
    pub sml: bool,
    pub thumbnail: Option<PathBuf>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Association {
    pub profile: String,
    pub vanilla: bool,
}

#[derive(Clone, Debug)]
pub struct ClientProfile {
    pub name: String,
    pub mods: Vec<ProfileMod>,
    pub installed: Vec<InstalledMod>,
    pub(crate) packages: BTreeMap<String, LockMod>,
}

#[derive(Clone, Debug)]
pub struct ProfileMod {
    pub id: String,
    pub version: String,
    pub enabled: bool,
    pub windows_server_package: bool,
}

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct LockMod {
    pub version: String,
    #[serde(default)]
    pub dependencies: Option<BTreeMap<String, String>>,
    #[serde(default)]
    pub targets: BTreeMap<String, PackageTarget>,
}

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct PackageTarget {
    pub hash: String,
    pub link: String,
}

const MAX_MOD_METADATA: u64 = 4 * 1024 * 1024;

pub(crate) fn read_metadata(file: &Path) -> Result<Value> {
    use std::io::Read;
    let meta = ensure_plain(file)?;
    ensure!(
        meta.is_file() && meta.len() <= MAX_MOD_METADATA,
        "Invalid mod metadata file"
    );
    let mut raw = String::new();
    fs::File::open(file)?
        .take(MAX_MOD_METADATA + 1)
        .read_to_string(&mut raw)?;
    ensure!(
        raw.len() as u64 <= MAX_MOD_METADATA,
        "Mod metadata is too large"
    );
    Ok(serde_json::from_str(raw.trim_start_matches('\u{feff}'))?)
}

#[derive(Default)]
struct Descriptors {
    mods: Vec<InstalledMod>,
    has_entries: bool,
    issues: Vec<String>,
}

fn scan_descriptors(dir: &Path) -> Descriptors {
    fn scan_layer(dir: &Path, nested: bool, result: &mut Descriptors) -> Result<()> {
        match fs::symlink_metadata(dir) {
            Ok(_) => ensure!(
                ensure_plain(dir)?.is_dir(),
                "A mod location is not a normal directory"
            ),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error.into()),
        }
        for entry in fs::read_dir(dir)? {
            let entry = match entry {
                Ok(entry) => entry,
                Err(_) => {
                    result.has_entries = true;
                    result
                        .issues
                        .push("A mod folder entry could not be read".into());
                    continue;
                }
            };
            let path = entry.path();
            // SMM lock files are bookkeeping, not installed mods.
            if entry
                .file_name()
                .to_string_lossy()
                .to_ascii_lowercase()
                .ends_with("-lock.json")
            {
                continue;
            }
            if !nested && entry.file_name().eq_ignore_ascii_case("GameFeatures") {
                if scan_layer(&path, true, result).is_err() {
                    result.has_entries = true;
                    result
                        .issues
                        .push("The GameFeatures mod folder could not be inspected".into());
                }
                continue;
            }
            result.has_entries = true;
            let Ok(kind) = ensure_plain(&path) else {
                result
                    .issues
                    .push("A mod entry is not a regular local file or directory".into());
                continue;
            };
            if !kind.is_dir() {
                continue;
            }
            let Ok(children) = fs::read_dir(&path) else {
                result
                    .issues
                    .push("A mod directory could not be read".into());
                continue;
            };
            for file in children {
                let Ok(file) = file else {
                    result
                        .issues
                        .push("A mod descriptor entry could not be read".into());
                    continue;
                };
                let file = file.path();
                if !file
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("uplugin"))
                {
                    continue;
                }
                match read_descriptor(&file) {
                    Ok(plugin) => result.mods.push(plugin),
                    Err(_) => result.issues.push(format!(
                        "Unreadable descriptor {}",
                        file.file_name().unwrap_or_default().to_string_lossy()
                    )),
                }
            }
        }
        Ok(())
    }
    let mut result = Descriptors::default();
    if scan_layer(dir, false, &mut result).is_err() {
        result.has_entries = true;
        result
            .issues
            .push("The installed mod folder could not be inspected".into());
    }
    result.mods.sort_by(|a, b| a.id.cmp(&b.id));
    result
}

pub fn mods(root: &Path, record: Option<&Path>) -> ModInventory {
    let Descriptors {
        mods,
        has_entries,
        issues,
    } = scan_descriptors(&root.join("FactoryGame/Mods"));
    let mut result = ModInventory {
        mods,
        has_entries,
        issues,
        ..Default::default()
    };
    let Some(record) = record else {
        return result;
    };
    if !record.exists() {
        return result;
    }
    let rows = match read_metadata(record) {
        Ok(rows) if rows["installations"].is_array() => rows,
        _ => {
            result
                .issues
                .push("The mod-manager installation list could not be read".into());
            return result;
        }
    };
    let profiles = record
        .parent()
        .and_then(|parent| read_metadata(&parent.join("profiles.json")).ok());
    for row in rows["installations"].as_array().into_iter().flatten() {
        let Some(path) = row["path"].as_str().filter(|path| !path.contains("://")) else {
            continue;
        };
        let path = Path::new(path);
        if !path.is_absolute() {
            continue;
        }
        if same_path(path, root) {
            match serde_json::from_value::<Association>(row.clone()) {
                Ok(profile) => result.association.push(profile),
                Err(_) => result
                    .issues
                    .push("The matched mod-manager record has an unsupported format".into()),
            }
            continue;
        }
        // Local server roots and remote registrations must not be shown as client installs.
        if !path
            .join("FactoryGame/Binaries/Win64/FactoryGameSteam-Win64-Shipping.exe")
            .is_file()
            && !path
                .join("FactoryGame/Binaries/Win64/FactoryGameEGS-Win64-Shipping.exe")
                .is_file()
            && !path
                .join("FactoryGame/Binaries/Win64/FactoryGame-Win64-Shipping.exe")
                .is_file()
            && !path.join("FactoryGame.exe").is_file()
            && !path.join("FactoryGameSteam.exe").is_file()
            && !path.join("FactoryGameEGS.exe").is_file()
            && !path
                .join("Engine/Binaries/Win64/FactoryGameSteam-Win64-Shipping.exe")
                .is_file()
            && !path
                .join("Engine/Binaries/Win64/FactoryGameEGS-Win64-Shipping.exe")
                .is_file()
        {
            continue;
        }
        let Some(name) = row["profile"].as_str() else {
            continue;
        };
        let location = path.join("FactoryGame/Mods");
        let installed = scan_descriptors(&location).mods;
        let selection = profiles
            .as_ref()
            .and_then(|profiles| profiles["profiles"][name]["mods"].as_object());
        let packages = profile_lock(&location, name);
        let mods = selection
            .into_iter()
            .flatten()
            .map(|(id, entry)| ProfileMod {
                id: id.clone(),
                version: packages
                    .get(id)
                    .map(|item| item.version.clone())
                    .or_else(|| entry["version"].as_str().map(str::to_owned))
                    .unwrap_or_else(|| "Unknown".into()),
                enabled: entry["enabled"].as_bool().unwrap_or(false)
                    && !row["vanilla"].as_bool().unwrap_or(true),
                windows_server_package: packages
                    .get(id)
                    .is_some_and(|item| item.targets.contains_key("WindowsServer")),
            })
            .collect();
        result.client_profiles.push(ClientProfile {
            name: name.into(),
            mods,
            installed,
            packages,
        });
    }
    result.client_profiles.sort_by(|a, b| a.name.cmp(&b.name));
    result
}

fn profile_lock(location: &Path, name: &str) -> BTreeMap<String, LockMod> {
    if name.is_empty()
        || name.len() > 120
        || name
            .chars()
            .any(|ch| ch.is_control() || r#"<>:"/\|?*"#.contains(ch))
    {
        return BTreeMap::new();
    }
    let metadata = read_metadata(&location.join(format!("{}-lock.json", name.to_lowercase()))).ok();
    metadata
        .and_then(|mut body| serde_json::from_value(body["mods"].take()).ok())
        .unwrap_or_default()
}

pub(crate) const MOD_ART_LIMIT: u64 = 2 * 1024 * 1024;

/// Names are interpreted only within an installed package's resource folder
/// or a locally cached copy. A descriptor never supplies a filesystem path.
pub(crate) fn mod_art_rank(name: &str) -> Option<usize> {
    let (stem, ext) = name.rsplit_once('.')?;
    if !["png", "jpg", "jpeg"]
        .iter()
        .any(|t| ext.eq_ignore_ascii_case(t))
    {
        return None;
    }
    [
        "Icon128",
        "Icon256",
        "Icon512",
        "ModIcon",
        "Icon",
        "Logo",
        "Thumbnail",
        "Preview",
    ]
    .iter()
    .position(|expected| stem.eq_ignore_ascii_case(expected))
}

fn packaged_mod_art(package: &Path) -> Option<PathBuf> {
    for folder in ["Resources", "resources"] {
        let resources = package.join(folder);
        if !ensure_plain(&resources).is_ok_and(|m| m.is_dir()) {
            continue;
        }
        if let Some((_, path)) = fs::read_dir(resources)
            .ok()?
            .take(256)
            .flatten()
            .filter_map(|entry| {
                let rank = mod_art_rank(entry.file_name().to_str()?)?;
                let path = entry.path();
                ensure_plain(&path)
                    .is_ok_and(|m| m.is_file() && m.len() <= MOD_ART_LIMIT)
                    .then_some((rank, path))
            })
            .min()
        {
            return Some(path);
        }
    }
    None
}

pub(crate) fn read_descriptor(file: &Path) -> Result<InstalledMod> {
    let data = read_metadata(file)?;
    let id = file
        .file_stem()
        .context("Descriptor has no filename")?
        .to_string_lossy()
        .into_owned();
    let strings = |name: &str| {
        data[name]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    let targets = strings("SupportedTargetPlatforms");
    let thumbnail = file.parent().and_then(packaged_mod_art);
    Ok(InstalledMod {
        sml: id.eq_ignore_ascii_case("SML"),
        label: data["FriendlyName"].as_str().unwrap_or(&id).into(),
        version: data["SemVersion"]
            .as_str()
            .or_else(|| data["VersionName"].as_str())
            .or_else(|| data["Version"].as_str())
            .map(str::to_owned)
            .or_else(|| data["Version"].as_i64().map(|value| value.to_string()))
            .unwrap_or_else(|| "Unknown".into()),
        id,
        targets,
        thumbnail,
    })
}

pub fn ensure_plain(path: &Path) -> Result<fs::Metadata> {
    let meta = fs::symlink_metadata(path).with_context(|| format!("Inspect {}", path.display()))?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        ensure!(
            meta.file_attributes() & 0x400 == 0,
            "Reparse point needs manual handling: {}",
            path.display()
        );
    }
    if meta.file_type().is_symlink() {
        bail!("Symbolic link needs manual handling: {}", path.display());
    }
    Ok(meta)
}

pub fn tree_size(path: &Path) -> Result<u64> {
    let meta = ensure_plain(path)?;
    if meta.is_file() {
        return Ok(meta.len());
    }
    ensure!(meta.is_dir(), "Unsupported filesystem entry");
    let mut total = 0u64;
    for item in fs::read_dir(path)? {
        total = total.saturating_add(tree_size(&item?.path())?);
    }
    Ok(total)
}

pub fn copy_tree(from: &Path, to: &Path) -> Result<()> {
    let meta = ensure_plain(from)?;
    if to.exists() {
        ensure_plain(to)?;
    }
    if meta.is_file() {
        fs::copy(from, to).with_context(|| format!("Copy {}", from.display()))?;
    } else {
        ensure!(meta.is_dir(), "Unsupported filesystem entry");
        fs::create_dir_all(to)?;
        for entry in fs::read_dir(from)? {
            let entry = entry?;
            copy_tree(&entry.path(), &to.join(entry.file_name()))?;
        }
    }
    Ok(())
}

pub fn server_display_name(name: &str) -> Result<&str> {
    let name = name.trim();
    ensure!(
        (1..=64).contains(&name.chars().count()) && !name.chars().any(char::is_control),
        "Enter a server name from 1 to 64 characters, without line breaks"
    );
    Ok(name)
}

pub fn save_name(name: &str) -> Result<&str> {
    let name = name.trim();
    let device = name
        .split('.')
        .next()
        .unwrap_or_default()
        .to_ascii_uppercase();
    ensure!(
        !name.is_empty()
            && name.chars().count() <= 80
            && !name.ends_with('.')
            && !name.to_ascii_lowercase().ends_with(".sav")
            && !name
                .chars()
                .any(|ch| ch.is_control() || "<>:\"/\\|?*".contains(ch))
            && !matches!(device.as_str(), "CON" | "PRN" | "AUX" | "NUL")
            && !["COM", "LPT"]
                .iter()
                .any(
                    |prefix| device.strip_prefix(prefix).is_some_and(|suffix| matches!(
                        suffix,
                        "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                    ))
                ),
        "Use a plain name of 1–80 characters without a file extension or path"
    );
    Ok(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_and_unknown_preferences_round_trip() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fs::create_dir(root.join("steamapps"))?;
        fs::write(root.join(SERVER_EXE), [])?;
        fs::write(
            root.join(ACF),
            r#""AppState" { "appid" "1690800" "StateFlags" "4" "buildid" "16775547" "UserConfig" { "BetaKey" "experimental" } }"#,
        )?;
        let install = inspect(root);
        assert!(install.present);
        assert_eq!(install.build.as_deref(), Some("16775547"));
        assert_eq!(install.branch.as_deref(), Some("experimental"));

        let mut prefs = Config {
            server: root.join("server"),
            ..Default::default()
        };
        prefs
            .other
            .insert("futureOption".into(), serde_json::json!({"nested": 11}));
        atomic_json(&root.join("settings.json"), &prefs)?;
        assert_eq!(Config::load(root, None)?, prefs);
        Ok(())
    }

    #[test]
    fn legacy_steam_path_is_preserved_as_an_explicit_override() -> Result<()> {
        let old: Config = serde_json::from_value(serde_json::json!({
            "steam": r"C:\SteamCMD\steamcmd.exe",
        }))?;
        assert_eq!(
            old.steam.as_deref(),
            Some(Path::new(r"C:\SteamCMD\steamcmd.exe"))
        );
        let automatic: Config = serde_json::from_str("{}")?;
        assert_eq!(automatic.steam, None);
        Ok(())
    }

    #[test]
    fn finds_matching_profile_without_remote_credential_details() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let plugin = root.join("FactoryGame/Mods/SML");
        fs::create_dir_all(&plugin)?;
        fs::write(
            plugin.join("SML.uplugin"),
            r#"{"FriendlyName":"Satisfactory Mod Loader","SemVersion":"3.8.0","SupportedTargetPlatforms":["Win64"]}"#,
        )?;
        let records = root.join("installations.json");
        atomic_json(
            &records,
            &serde_json::json!({"installations":[
                {"path":"sftp://name:secret@example.invalid/root","profile":"Other","vanilla":false},
                {"path":root,"profile":"Factory","vanilla":false}
            ]}),
        )?;
        let inventory = mods(root, Some(&records));
        assert!(inventory.mods[0].sml);
        assert_eq!(inventory.association[0].profile, "Factory");
        assert_eq!(inventory.association.len(), 1);
        assert!(!format!("{inventory:?}").contains("secret"));
        Ok(())
    }

    #[test]
    fn player_capacity_is_an_optional_typed_startup_flag() -> Result<()> {
        let mut config = Config {
            server: std::env::temp_dir().join("satishost-capacity-fixture"),
            ..Config::default()
        };
        assert!(
            !config
                .launch_args(None)?
                .iter()
                .any(|a| a.contains("MaxPlayers"))
        );
        config.max_players = Some(8);
        assert!(
            config
                .launch_args(None)?
                .contains(&"-ini:Game:[/Script/Engine.GameSession]:MaxPlayers=8".to_owned())
        );
        for invalid in [0, 128, 255] {
            config.max_players = Some(invalid);
            assert!(config.launch_args(None).is_err());
        }
        assert_eq!(server_display_name("  Factory 2026  ")?, "Factory 2026");
        assert!(server_display_name("Bad\nName").is_err());
        Ok(())
    }

    #[test]
    fn validates_launch_flags_and_save_names() {
        let config = Config {
            reliable_port: Some(8888),
            ..Default::default()
        };
        assert!(config.launch_args(Some(385279)).is_err());
        assert!(
            config
                .launch_args(Some(500000))
                .unwrap()
                .contains(&"-ReliablePort=8888".into())
        );
        for value in ["../factory", "NUL", "COM1", "LPT²", "game.sav", "name."] {
            assert!(save_name(value).is_err(), "{value}");
        }
        assert_eq!(save_name(" Copper Works ").unwrap(), "Copper Works");
    }
}

#[cfg(test)]
mod saved_server_profile_tests {
    use super::*;

    #[test]
    fn detects_a_game_profile_only_for_the_selected_port_without_reading_it() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let saves = temp.path().join("SaveGames");
        fs::create_dir(&saves)?;
        fs::write(saves.join("ServerSettings.7777.sav"), b"opaque game settings")?;
        let mut config = Config { saved: temp.path().to_path_buf(), ..Config::default() };
        assert!(config.has_saved_server_profile());
        config.port = 7787;
        assert!(!config.has_saved_server_profile());
        fs::create_dir(saves.join("ServerSettings.7787.sav"))?;
        assert!(!config.has_saved_server_profile());
        assert_eq!(fs::read(saves.join("ServerSettings.7777.sav"))?, b"opaque game settings");
        Ok(())
    }
}
