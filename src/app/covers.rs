//! Optional real screenshots for a save session. The dedicated API does not provide thumbnail images.
use super::*;
use anyhow::{Context, Result, bail, ensure};
use sha2::{Digest, Sha256};
use std::{io::Cursor, path::Path, sync::mpsc};

#[derive(Default)]
pub(super) struct Covers {
    pub current: BTreeMap<String, Option<egui::TextureHandle>>,
    inflight: std::collections::HashSet<String>,
    worker: Option<(mpsc::SyncSender<Request>, mpsc::Receiver<Reply>)>,
    pub notice: Option<String>,
}
type Pixels = (usize, usize, Vec<u8>);
struct Request {
    key: String,
    store: PathBuf,
    source: Option<PathBuf>,
    ctx: egui::Context,
}
struct Reply {
    key: String,
    result: Result<Option<Pixels>>,
    import: bool,
}
pub(super) fn key(server: &Path, session: &str) -> String {
    let mut hash = Sha256::new();
    hash.update(server.to_string_lossy().as_bytes());
    hash.update([0]);
    hash.update(session.as_bytes());
    format!("{:x}", hash.finalize())
}
fn read(request: &Request) -> Result<Option<Pixels>> {
    use image::{ImageFormat, ImageReader};
    let target = request.store.join(format!("{}.png", request.key));
    let input = request.source.as_deref().unwrap_or(&target);
    let file = match std::fs::File::open(input) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && request.source.is_none() => {
            return Ok(None);
        }
        Err(e) => return Err(e.into()),
    };
    let mut buf = Vec::new();
    use std::io::Read;
    file.take(16 * 1024 * 1024 + 1).read_to_end(&mut buf)?;
    ensure!(
        buf.len() <= 16 * 1024 * 1024,
        "Choose an image smaller than 16 MiB."
    );
    let reader = ImageReader::new(Cursor::new(&buf)).with_guessed_format()?;
    let format = reader.format().context("Unrecognized screenshot format.")?;
    if !matches!(format, ImageFormat::Png | ImageFormat::Jpeg) {
        bail!("Choose a PNG or JPEG screenshot.")
    }
    let (w, h) = reader.into_dimensions()?;
    ensure!(
        w > 0 && h > 0 && u64::from(w) * u64::from(h) <= 34_000_000 && w <= 8192 && h <= 8192,
        "Screenshot is too large. Choose an image up to 8K."
    );
    let src = image::load_from_memory_with_format(&buf, format)?;
    let preview = src.thumbnail(560, 320).to_rgba8();
    if request.source.is_some() {
        std::fs::create_dir_all(&request.store)?;
        let mut temp = tempfile::NamedTempFile::new_in(&request.store)?;
        preview.write_to(temp.as_file_mut(), ImageFormat::Png)?;
        temp.as_file().sync_all()?;
        temp.persist(target)?;
    }
    Ok(Some((
        preview.width() as usize,
        preview.height() as usize,
        preview.into_raw(),
    )))
}
impl Covers {
    pub fn pump(&mut self, ctx: &egui::Context) {
        let Some((_, rx)) = &self.worker else { return };
        while let Ok(reply) = rx.try_recv() {
            self.inflight.remove(&reply.key);
            match reply.result {
                Ok(raw) => {
                    let tex = raw.map(|(w, h, r)| {
                        ctx.load_texture(
                            "Saved session screenshot",
                            egui::ColorImage::from_rgba_unmultiplied([w, h], &r),
                            egui::TextureOptions::LINEAR,
                        )
                    });
                    self.current.insert(reply.key, tex);
                    if reply.import {
                        self.notice = Some("Session screenshot saved on this PC.".into());
                    }
                }
                Err(error) => {
                    self.current.entry(reply.key).or_insert(None);
                    if reply.import {
                        self.notice = Some(format!("Screenshot unavailable: {error}"));
                    }
                }
            }
        }
    }
    pub fn request(
        &mut self,
        data: &Path,
        session_key: &str,
        source: Option<PathBuf>,
        ctx: &egui::Context,
    ) {
        if data.as_os_str().is_empty()
            || self.inflight.contains(session_key)
            || (source.is_none() && self.current.contains_key(session_key))
        {
            return;
        }
        if self.worker.is_none() {
            let (tx, rx) = mpsc::sync_channel::<Request>(12);
            let (out, replies) = mpsc::channel();
            if std::thread::Builder::new()
                .name("satishost-covers".into())
                .spawn(move || {
                    while let Ok(req) = rx.recv() {
                        let result = read(&req);
                        let _ = out.send(Reply {
                            key: req.key,
                            result,
                            import: req.source.is_some(),
                        });
                        req.ctx.request_repaint();
                    }
                })
                .is_err()
            {
                self.notice = Some("Screenshot worker unavailable.".into());
                return;
            }
            self.worker = Some((tx, replies));
        }
        if let Some((tx, _)) = &self.worker
            && tx
                .try_send(Request {
                    key: session_key.to_owned(),
                    store: data.join("session-previews"),
                    source,
                    ctx: ctx.clone(),
                })
                .is_ok()
        {
            self.inflight.insert(session_key.to_owned());
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn session_names_cannot_escape_cover_storage_and_images_are_bounded() {
        let tmp = tempfile::tempdir().unwrap();
        let install = std::path::Path::new(r"D:\Test_Server");
        let k = key(install, "../../arbitrary");
        assert!(k.len() == 64 && k.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(k, key(install, "a"));
        let mut r = Request {
            key: k,
            store: tmp.path().join("covers"),
            source: None,
            ctx: Default::default(),
        };
        assert!(read(&r).unwrap().is_none());
        let input = tmp.path().join("capture.png");
        std::fs::write(
            &input,
            include_bytes!("../../assets/worlds/dune-desert.png"),
        )
        .unwrap();
        r.source = Some(input.clone());
        let p = read(&r).unwrap().unwrap();
        assert!(p.0 <= 560 && p.1 <= 320);
        r.source = None;
        assert!(read(&r).unwrap().is_some());
        std::fs::write(input, b"not an image").unwrap();
        r.source = Some(tmp.path().join("capture.png"));
        assert!(read(&r).is_err());
    }
}
