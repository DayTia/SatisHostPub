//! Official stable application releases, separate from Steam maintenance.
use anyhow::{Context, Result, ensure};
use reqwest::{Url, blocking::Client, redirect};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    io::{Read, Write},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
        mpsc::{self, Receiver, TryRecvError},
    },
    time::{Duration, Instant},
};

const REPO: &str = "DayTia/SatisHostPub";
const MAX_SETUP: u64 = 100 * 1024 * 1024;
const MAX_JSON: u64 = 1024 * 1024;
pub const CURRENT: &str = env!("SATISHOST_VERSION_DISPLAY");

fn version(s: &str) -> Option<[u16; 4]> {
    let mut result = [0; 4];
    let mut n = 0;
    for part in s.split('.') {
        if n == 4 || part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        result[n] = part.parse().ok()?;
        n += 1;
    }
    (n >= 3).then_some(result)
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
    size: u64,
    digest: Option<String>,
    state: String,
}

#[derive(Debug, Clone)]
pub struct Offer {
    pub version: String,
    pub size: u64,
    url: String,
    sha256: String,
}

fn select(release: Release, current: &str) -> Result<Option<Offer>> {
    ensure!(
        !release.draft && !release.prerelease,
        "No stable release returned."
    );
    let label = release
        .tag_name
        .strip_prefix('v')
        .context("Unknown release tag format.")?;
    let available = version(label).context("Unknown release version.")?;
    if available <= version(current).context("Unknown installed version.")? {
        return Ok(None);
    }
    let name = format!("SatisHost-Setup-v{label}-win-x64.exe");
    let url = format!("https://github.com/{REPO}/releases/download/v{label}/{name}");
    let mut assets = release.assets.into_iter().filter(|a| a.name == name);
    let asset = assets
        .next()
        .context("The release has no Windows x64 installer.")?;
    ensure!(
        assets.next().is_none()
            && asset.state == "uploaded"
            && asset.size > 0
            && asset.size <= MAX_SETUP
            && asset.browser_download_url == url,
        "The release installer metadata could not be verified."
    );
    let digest = asset
        .digest
        .as_deref()
        .and_then(|s| s.strip_prefix("sha256:"))
        .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .context("GitHub did not provide an installer SHA-256.")?;
    Ok(Some(Offer {
        version: label.to_owned(),
        size: asset.size,
        url,
        sha256: digest.to_ascii_lowercase(),
    }))
}

fn trusted_cdn(url: &Url) -> bool {
    url.scheme() == "https"
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && matches!(
            url.host_str(),
            Some(
                "release-assets.githubusercontent.com"
                    | "objects.githubusercontent.com"
                    | "github-releases.githubusercontent.com"
            )
        )
}

fn client(download: bool) -> Result<Client> {
    Client::builder()
        .https_only(true)
        .user_agent(format!("SatisHost/{CURRENT}"))
        .connect_timeout(Duration::from_secs(8))
        .timeout(Duration::from_secs(if download { 180 } else { 15 }))
        .redirect(if download {
            redirect::Policy::custom(|attempt| {
                if attempt.previous().len() < 4 && trusted_cdn(attempt.url()) {
                    attempt.follow()
                } else {
                    attempt.error("Unexpected release download redirect")
                }
            })
        } else {
            redirect::Policy::none()
        })
        .build()
        .context("Could not prepare GitHub connection.")
}

fn check() -> Result<Option<Offer>> {
    check_for(CURRENT)
}

fn check_for(current: &str) -> Result<Option<Offer>> {
    let mut response = client(false)?
        .get(format!(
            "https://api.github.com/repos/{REPO}/releases/latest"
        ))
        .header("Accept", "application/vnd.github+json")
        .send()
        .map_err(|err| err.without_url())
        .context("Could not check GitHub Releases.")?;
    if matches!(response.status().as_u16(), 403 | 429) {
        anyhow::bail!("GitHub is limiting update checks. Try again later.");
    }
    ensure!(
        response.status().is_success(),
        "GitHub returned {}.",
        response.status()
    );
    let mut body = Vec::new();
    (&mut response).take(MAX_JSON + 1).read_to_end(&mut body)?;
    ensure!(
        body.len() as u64 <= MAX_JSON,
        "Release response was too large."
    );
    select(
        serde_json::from_slice(&body).context("Could not read the release details.")?,
        current,
    )
}

fn copy_verified(
    mut input: impl Read,
    mut output: impl Write,
    offer: &Offer,
    progress: &AtomicU64,
) -> Result<()> {
    let mut hasher = Sha256::new();
    let mut total = 0;
    let mut buf = [0u8; 32 * 1024];
    loop {
        let n = input.read(&mut buf)?;
        if n == 0 {
            break;
        }
        total += n as u64;
        ensure!(total <= offer.size, "Installer exceeded the expected size.");
        hasher.update(&buf[..n]);
        output.write_all(&buf[..n])?;
        progress.store(total, Ordering::Relaxed);
    }
    ensure!(
        total == offer.size,
        "The installer download was incomplete."
    );
    ensure!(
        format!("{:x}", hasher.finalize()) == offer.sha256,
        "Installer verification failed. Nothing was installed."
    );
    Ok(())
}

fn download(offer: &Offer, progress: &AtomicU64) -> Result<tempfile::TempPath> {
    let mut response = client(true)?
        .get(&offer.url)
        .send()
        .map_err(|err| err.without_url())
        .context("Could not download the installer.")?;
    ensure!(
        response.status().is_success(),
        "GitHub download returned {}.",
        response.status()
    );
    if let Some(size) = response.content_length() {
        ensure!(
            size == offer.size,
            "The installer size did not match GitHub."
        );
    }
    let mut setup = tempfile::Builder::new()
        .prefix("SatisHost-Update-")
        .suffix(".exe")
        .tempfile()
        .context("Could not stage the installer.")?;
    copy_verified(&mut response, &mut setup, offer, progress)?;
    setup.as_file().sync_all()?;
    Ok(setup.into_temp_path())
}

enum Message {
    Checked(Result<Option<Offer>>),
    Downloaded(Offer, Result<tempfile::TempPath>),
}

#[derive(Default)]
pub enum State {
    #[default]
    Idle,
    Checking,
    Current,
    Available(Offer),
    Downloading(Offer, Arc<AtomicU64>),
    Staged(Offer, tempfile::TempPath),
    Failed(String),
    DownloadFailed(Offer, String),
}

#[derive(Default)]
pub struct Updater {
    pub state: State,
    rx: Option<Receiver<Message>>,
    last: Option<Instant>,
    enabled: bool,
}

impl Updater {
    pub fn enable(&mut self) {
        self.enabled = true;
    }
    pub fn enabled(&self) -> bool {
        self.enabled
    }
    pub fn tick(&mut self, foreground: bool) {
        let result = self.rx.as_ref().map(|r| r.try_recv());
        match result {
            Some(Ok(message)) => {
                self.rx = None;
                self.state = match message {
                    Message::Checked(Ok(Some(offer))) => State::Available(offer),
                    Message::Checked(Ok(None)) => State::Current,
                    Message::Checked(Err(err)) => State::Failed(err.to_string()),
                    Message::Downloaded(offer, Ok(path)) => State::Staged(offer, path),
                    Message::Downloaded(offer, Err(err)) => {
                        State::DownloadFailed(offer, err.to_string())
                    }
                };
            }
            Some(Err(TryRecvError::Disconnected)) => {
                self.rx = None;
                self.state = State::Failed("The update check could not finish.".into());
            }
            _ => {}
        }
        if foreground
            && matches!(
                self.state,
                State::Idle | State::Current | State::Available(_) | State::Failed(_)
            )
            && self
                .last
                .is_none_or(|t| t.elapsed() >= Duration::from_secs(6 * 3600))
        {
            self.check_now();
        }
    }
    fn run(&mut self, task: impl FnOnce() -> Message + Send + 'static) {
        let (tx, rx) = mpsc::channel();
        match std::thread::Builder::new()
            .name("satishost-update".into())
            .spawn(move || {
                let _ = tx.send(task());
            }) {
            Ok(_) => self.rx = Some(rx),
            Err(_) => self.state = State::Failed("Could not start the update worker.".into()),
        }
    }
    pub fn check_now(&mut self) {
        if !self.enabled || self.rx.is_some() {
            return;
        }
        self.last = Some(Instant::now());
        self.state = State::Checking;
        self.run(|| Message::Checked(check()));
    }
    pub fn download(&mut self) {
        if self.rx.is_some()
            || !cfg!(all(windows, target_arch = "x86_64"))
            || crate::files::installed_root().is_none()
        {
            return;
        }
        let offer = match &self.state {
            State::Available(offer) | State::DownloadFailed(offer, _) => offer.clone(),
            _ => return,
        };
        let progress = Arc::new(AtomicU64::new(0));
        self.state = State::Downloading(offer.clone(), progress.clone());
        self.run(move || {
            let outcome = download(&offer, &progress);
            Message::Downloaded(offer, outcome)
        });
    }
    #[cfg(windows)]
    pub fn install(&mut self) -> Result<()> {
        use std::{os::windows::process::CommandExt, process::Command};
        let dir = crate::files::installed_root().context("Install SatisHost with Setup first.")?;
        let State::Staged(offer, path) = &self.state else {
            anyhow::bail!("No verified update is ready.");
        };
        let file = std::fs::File::open(path).context("Could not reopen the verified installer.")?;
        copy_verified(file, std::io::sink(), offer, &AtomicU64::new(0))?;
        Command::new(&**path)
            .arg("--app-update")
            .arg(&dir)
            .arg(offer.version.as_str())
            .creation_flags(0x08000000)
            .spawn()
            .context("Could not open SatisHost Setup.")?;
        // The running Setup owns an executable in TEMP until it exits.
        if let State::Staged(_, file) = std::mem::take(&mut self.state) {
            let _ = file.keep();
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release() -> Release {
        serde_json::from_value(serde_json::json!({
          "tag_name":"v0.1.9", "draft":false, "prerelease":false,
          "assets":[{"name":"SatisHost-Setup-v0.1.9-win-x64.exe",
            "browser_download_url":"https://github.com/DayTia/SatisHostPub/releases/download/v0.1.9/SatisHost-Setup-v0.1.9-win-x64.exe",
            "size":3,"state":"uploaded",
            "digest":"sha256:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"}]
        })).unwrap()
    }

    #[test]
    fn compares_stable_release_and_build_revision() {
        assert!(select(release(), "0.1.8.99").unwrap().is_some());
        assert!(select(release(), "0.1.9.00").unwrap().is_none());
        assert!(select(release(), "0.1.9.01").unwrap().is_none());
        assert!(version("0.1.9-preview").is_none());
    }

    #[test]
    fn refuses_untrusted_or_unverified_release_assets() {
        let mut r = release();
        r.prerelease = true;
        assert!(select(r, "0.1.8").is_err());
        let mut r = release();
        r.assets[0].browser_download_url = "https://example.org/setup.exe".into();
        assert!(select(r, "0.1.8").is_err());
        let mut r = release();
        r.assets[0].digest = None;
        assert!(select(r, "0.1.8").is_err());
        let url = |value| Url::parse(value).unwrap();
        assert!(trusted_cdn(&url(
            "https://release-assets.githubusercontent.com/a"
        )));
        assert!(!trusted_cdn(&url(
            "https://release-assets.githubusercontent.com.example.org/a"
        )));
        assert!(!trusted_cdn(&url(
            "https://user@release-assets.githubusercontent.com/a"
        )));
    }

    #[test]
    fn checks_byte_count_and_sha_before_staging() {
        let offer = select(release(), "0.1.8").unwrap().unwrap();
        let progress = AtomicU64::new(0);
        let copy = |buf: &[u8]| copy_verified(buf, std::io::sink(), &offer, &progress);
        assert!(copy(b"abc").is_ok());
        assert_eq!(progress.load(Ordering::Relaxed), 3);
        assert!(copy(b"ab").is_err());
        assert!(copy(b"abcd").is_err());
        assert!(copy(b"xyz").is_err());
    }

    #[test]
    #[ignore = "needs access to GitHub; never executes the downloaded Setup"]
    fn live_official_release_can_be_staged() {
        let offer = check_for("0.1.7").unwrap().expect("Newer official release");
        let path = download(&offer, &AtomicU64::new(0)).unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().len(), offer.size);
    }
}
