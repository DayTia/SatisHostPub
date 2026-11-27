use super::*;
use crate::mod_staging::control::Change;
use std::{
    collections::{HashSet, VecDeque},
    io::{Cursor, Read},
    path::Path,
    sync::mpsc,
};

const PAGE_LEN: usize = 12;
const CACHE_LEN: usize = 64;
const MAX_SIDE: u32 = 2048;

#[derive(Default)]
pub(super) struct ModBrowser {
    profile: usize,
    filter: String,
    page: usize,
    previews: Previews,
    source: Source,
    layout: Layout,
    details: Option<ModDetails>,
    #[cfg(test)]
    pub(super) menu_rect: Option<egui::Rect>,
    #[cfg(test)]
    pub(super) list_rect: Option<egui::Rect>,
    #[cfg(test)]
    grid_rect: Option<egui::Rect>,
}

type Pixels = (usize, usize, Vec<u8>);
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct ArtworkKey {
    installed: Option<PathBuf>,
    id: String,
    version: String,
}

type Wire = (
    mpsc::SyncSender<(ArtworkKey, egui::Context)>,
    mpsc::Receiver<(ArtworkKey, Option<Pixels>)>,
);
#[derive(Default)]
struct Previews {
    wire: Option<Wire>,
    pending: HashSet<ArtworkKey>,
    textures: BTreeMap<ArtworkKey, Option<egui::TextureHandle>>,
    order: VecDeque<ArtworkKey>,
    fixture: BTreeMap<&'static str, egui::TextureHandle>,
}
fn thumbnail(path: &Path) -> anyhow::Result<Pixels> {
    // The inventory supplies a known packaged art path, never a path from metadata.
    let parent = path
        .parent()
        .ok_or_else(|| anyhow::anyhow!("No resource directory"))?;
    anyhow::ensure!(files::ensure_plain(parent)?.is_dir());
    if let Some(package) = parent.parent() {
        anyhow::ensure!(files::ensure_plain(package)?.is_dir());
    }
    let meta = files::ensure_plain(path)?;
    anyhow::ensure!(meta.is_file() && meta.len() <= files::MOD_ART_LIMIT);
    raster_art(std::fs::File::open(path)?)
}

fn raster_art(input: impl Read) -> anyhow::Result<Pixels> {
    use image::{ImageFormat, ImageReader};
    let mut bytes = Vec::new();
    input
        .take(files::MOD_ART_LIMIT + 1)
        .read_to_end(&mut bytes)?;
    anyhow::ensure!(bytes.len() as u64 <= files::MOD_ART_LIMIT);
    let reader = ImageReader::new(Cursor::new(&bytes)).with_guessed_format()?;
    let format = reader
        .format()
        .ok_or_else(|| anyhow::anyhow!("Unrecognized icon"))?;
    anyhow::ensure!(matches!(format, ImageFormat::Png | ImageFormat::Jpeg));
    let (w, h) = reader.into_dimensions()?;
    anyhow::ensure!(w > 0 && h > 0 && w <= MAX_SIDE && h <= MAX_SIDE);
    let image = image::load_from_memory_with_format(&bytes, format)?;
    let res = if w > 192 || h > 192 {
        image.thumbnail(192, 192)
    } else {
        image
    }
    .to_rgba8();
    anyhow::ensure!(
        res.pixels().any(|pixel| pixel[3] > 16),
        "The icon is fully transparent"
    );
    Ok((res.width() as usize, res.height() as usize, res.into_raw()))
}

fn cached_art(root: &Path, id: &str, version: &str) -> Option<Pixels> {
    const MAX_ARCHIVE: u64 = 64 * 1024 * 1024;
    let ordinary_name = |s: &str| {
        !s.is_empty()
            && s.len() <= 100
            && s.as_bytes()[0].is_ascii_alphanumeric()
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'+'))
    };
    if !ordinary_name(id) || !ordinary_name(version) {
        return None;
    }
    let ficsit = root.join("ficsit");
    let cache = ficsit.join("downloadCache");
    if ![root, &ficsit, &cache]
        .into_iter()
        .all(|p| files::ensure_plain(p).is_ok_and(|m| m.is_dir()))
    {
        return None;
    }
    for platform in ["Windows", "WindowsServer"] {
        let path = cache.join(format!("{id}_{version}_{platform}.zip"));
        let result = (|| {
            if !files::ensure_plain(&path).is_ok_and(|m| m.is_file() && m.len() <= MAX_ARCHIVE) {
                return None;
            }
            let mut archive = zip::ZipArchive::new(std::fs::File::open(path).ok()?).ok()?;
            if archive.len() > 4096 || archive.index_for_name(&format!("{id}.uplugin")).is_none() {
                return None;
            }
            let (_, entry) = archive
                .file_names()
                .filter_map(|name| {
                    let (folder, file) = name.split_once('/')?;
                    if !folder.eq_ignore_ascii_case("Resources") {
                        return None;
                    }
                    let rank = files::mod_art_rank(file)?;
                    Some((rank, name.to_owned()))
                })
                .min()?;
            // Read one tiny raster directly. Never extract an archive or resolve an entry as a path.
            let entry = archive.by_name(&entry).ok()?;
            if !entry.is_file() || entry.is_symlink() || entry.size() > files::MOD_ART_LIMIT {
                return None;
            }
            raster_art(entry).ok()
        })();
        if result.is_some() {
            return result;
        }
    }
    None
}
impl Previews {
    fn pump(&mut self, ctx: &egui::Context) {
        if let Some((_, replies)) = &self.wire {
            while let Ok((path, pixels)) = replies.try_recv() {
                self.pending.remove(&path);
                let texture = pixels.map(|(w, h, bytes)| {
                    ctx.load_texture(
                        "Packaged mod thumbnail",
                        egui::ColorImage::from_rgba_unmultiplied([w, h], &bytes),
                        egui::TextureOptions::LINEAR,
                    )
                });
                self.textures.insert(path.clone(), texture);
                self.order.push_back(path);
            }
        }
        while self.order.len() > CACHE_LEN {
            if let Some(path) = self.order.pop_front() {
                self.textures.remove(&path);
            }
        }
    }
    fn get(&mut self, key: &ArtworkKey, ctx: &egui::Context) -> Option<&egui::TextureHandle> {
        if self.textures.contains_key(key) {
            return self.textures.get(key).and_then(Option::as_ref);
        }
        if self.wire.is_none() {
            let (tx, requests) = mpsc::sync_channel::<(ArtworkKey, egui::Context)>(12);
            let (out, replies) = mpsc::channel();
            if std::thread::Builder::new()
                .name("satishost-mod-thumbnails".into())
                .spawn(move || {
                    while let Ok((key, ctx)) = requests.recv() {
                        let preview = key
                            .installed
                            .as_deref()
                            .and_then(|path| thumbnail(path).ok())
                            .or_else(|| cached_art(&files::local_dir(), &key.id, &key.version));
                        if out.send((key, preview)).is_err() {
                            break;
                        }
                        ctx.request_repaint();
                    }
                })
                .is_ok()
            {
                self.wire = Some((tx, replies));
            }
        }
        if let Some((tx, _)) = &self.wire
            && !self.pending.contains(key)
            && tx.try_send((key.clone(), ctx.clone())).is_ok()
        {
            self.pending.insert(key.clone());
        }
        None
    }
    fn sample(&mut self, id: &str, ctx: &egui::Context) -> Option<&egui::TextureHandle> {
        let (name, bytes): (&'static str, &[u8]) = match id {
            "InfiniteNudge" => (
                "InfiniteNudge",
                include_bytes!("../../assets/mods_preview/nudge.png"),
            ),
            "InfiniteZoop" => (
                "InfiniteZoop",
                include_bytes!("../../assets/mods_preview/zoop.png"),
            ),
            "InfiniteDismantle" => (
                "InfiniteDismantle",
                include_bytes!("../../assets/mods_preview/dismantle.png"),
            ),
            "InfiniteElevators" => (
                "InfiniteElevators",
                include_bytes!("../../assets/mods_preview/elevators.png"),
            ),
            "RefinedPower" => (
                "RefinedPower",
                include_bytes!("../../assets/mods_preview/refined-power.png"),
            ),
            _ => return None,
        };
        if !self.fixture.contains_key(name) {
            let pixels = image::load_from_memory_with_format(bytes, image::ImageFormat::Png)
                .ok()?
                .to_rgba8();
            let texture = ctx.load_texture(
                format!("Preview artwork · {name}"),
                egui::ColorImage::from_rgba_unmultiplied(
                    [pixels.width() as usize, pixels.height() as usize],
                    pixels.as_raw(),
                ),
                egui::TextureOptions::LINEAR,
            );
            self.fixture.insert(name, texture);
        }
        self.fixture.get(name)
    }

    fn refresh(&mut self) {
        // Keep the in-flight set: refresh is not a reason to queue duplicate file work.
        self.textures.clear();
        self.order.clear();
    }
}

struct Entry<'a> {
    name: &'a str,
    id: &'a str,
    version: &'a str,
    status: &'static str,
    image: Option<&'a Path>,
    targets: &'a [String],
    server_enabled: Option<bool>,
    required_by: Option<&'a str>,
    profile_only: bool,
    installable: bool,
}
impl Entry<'_> {
    fn matches(&self, filter: &str) -> bool {
        filter.split_whitespace().all(|part| {
            [self.name, self.id, self.version, self.status]
                .into_iter()
                .any(|content| content.to_lowercase().contains(part))
        })
    }
}

fn paint_text_line(
    ui: &egui::Ui,
    position: egui::Pos2,
    clip: egui::Rect,
    value: &str,
    font: FontId,
    ink: Color32,
) {
    let mut job = egui::text::LayoutJob::simple_singleline(value.into(), font, ink);
    job.wrap.max_width = clip.width();
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let galley = ui.fonts(|fonts| fonts.layout_job(job));
    ui.painter_at(clip).galley(position, galley, ink);
}

const SHELF: Color32 = Color32::from_rgb(44, 44, 44);
const SELECTED: Color32 = Color32::from_rgb(73, 50, 30);

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Source {
    #[default]
    Server,
    Game,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Layout {
    #[default]
    Grid,
    List,
}

#[derive(Clone, Copy)]
enum Glyph {
    Grid,
    List,
    More,
    Chevron,
    Close,
    Folder,
    Package,
    Desktop,
}

impl Glyph {
    fn paint(self, p: &egui::Painter, at: egui::Pos2, ink: Color32) {
        let point = |x, y| at + egui::vec2(x, y);
        let stroke = Stroke::new(1.4_f32, ink);
        let path = |pts: &[(f32, f32)]| {
            p.add(egui::Shape::line(
                pts.iter().map(|&(x, y)| point(x, y)).collect(),
                stroke,
            ));
        };
        match self {
            Self::Grid => {
                for x in [-7., 1.] {
                    for y in [-7., 1.] {
                        p.rect_filled(
                            egui::Rect::from_min_size(point(x, y), Vec2::splat(6.)),
                            1.,
                            ink,
                        );
                    }
                }
            }
            Self::List => {
                for y in [-5., 0., 5.] {
                    p.circle_filled(point(-7., y), 1., ink);
                    path(&[(-2., y), (7., y)]);
                }
            }
            Self::More => {
                for x in [-5., 0., 5.] {
                    p.circle_filled(point(x, 0.), 1.1, ink);
                }
            }
            Self::Chevron => path(&[(-2., -4.), (2., 0.), (-2., 4.)]),
            Self::Close => {
                path(&[(-5., -5.), (5., 5.)]);
                path(&[(5., -5.), (-5., 5.)]);
            }
            Self::Folder => {
                p.rect_filled(
                    egui::Rect::from_center_size(at + egui::vec2(0., 2.), egui::vec2(15., 9.)),
                    2.,
                    ink,
                );
                path(&[(-7., -3.), (-7., -6.), (-2., -6.), (0., -4.), (6., -4.)]);
            }
            Self::Package => art::nav_icon(p, at, 3, ink),
            Self::Desktop => {
                p.rect_stroke(
                    egui::Rect::from_center_size(at - egui::vec2(0., 1.), egui::vec2(15., 9.)),
                    1.,
                    stroke,
                    egui::StrokeKind::Inside,
                );
                path(&[(0., 4.), (0., 7.), (-4., 7.), (4., 7.)]);
            }
        }
    }
}

const MOD_TOOL_SIZE: Vec2 = egui::vec2(34., 32.);
const VIEW_TOOL_GAP: f32 = 3.;

fn icon_button(
    ui: &mut egui::Ui,
    key: &'static str,
    icon: Glyph,
    selected: Option<bool>,
) -> egui::Response {
    let (rect, hit) = ui.allocate_exact_size(MOD_TOOL_SIZE, egui::Sense::click());
    hit.widget_info(|| match selected {
        Some(selected) => {
            egui::WidgetInfo::selected(egui::WidgetType::RadioButton, true, selected, key)
        }
        None => egui::WidgetInfo::labeled(egui::WidgetType::Button, true, key),
    });
    if hit.clicked() {
        hit.request_focus();
    }
    let is_selected = selected.unwrap_or_default();
    let t = eased(
        ui.ctx(),
        hit.id.with("hover"),
        hit.hovered() || hit.has_focus(),
    );
    let fade = eased(ui.ctx(), hit.id.with("selected"), is_selected);
    let fill = if t == 0. && fade == 0. && selected.is_some() {
        Color32::TRANSPARENT
    } else {
        RAIL.lerp_to_gamma(SELECTED, fade)
            .lerp_to_gamma(SHELF, t * 0.46)
    };
    ui.painter().rect_filled(rect, 8., fill);
    icon.paint(
        ui.painter(),
        rect.center(),
        MUTED.lerp_to_gamma(ORANGE, fade),
    );
    hit.on_hover_text(key)
}

fn source_button(ui: &mut egui::Ui, label: &str, glyph: Glyph, selected: bool) -> bool {
    let galley = ui
        .painter()
        .layout_no_wrap(label.into(), FontId::new(13., heading_font()), TEXT);
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(galley.size().x + 41., 34.), egui::Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::RadioButton, true, selected, label)
    });
    if response.clicked() {
        response.request_focus();
    }
    let t = eased(ui.ctx(), response.id.with("source"), selected);
    let hover = eased(
        ui.ctx(),
        response.id.with("hover"),
        response.hovered() || response.has_focus(),
    );
    ui.painter().rect_filled(
        rect,
        8.,
        RAIL.lerp_to_gamma(SELECTED, t)
            .lerp_to_gamma(SHELF, hover * 0.35),
    );
    let ink = MUTED.lerp_to_gamma(ORANGE, t);
    glyph.paint(
        ui.painter(),
        egui::pos2(
            rect.left() + 15.,
            rect.center().y + dashboard_art::optical_for_galley(ui.painter(), &galley),
        ),
        ink,
    );
    ui.painter().galley_with_override_text_color(
        egui::pos2(rect.left() + 31., rect.center().y - galley.size().y * 0.5),
        galley,
        ink,
    );
    response.clicked()
}

fn dock(ui: &mut egui::Ui, draw: impl FnOnce(&mut egui::Ui)) {
    Frame::new()
        .fill(RAIL)
        .corner_radius(10)
        .inner_margin(Margin::same(3))
        .show(ui, draw);
}

fn artwork_monogram(name: &str, id: &str) -> String {
    let name = if name.is_empty() { id } else { name };
    let words = name
        .split(|c: char| !c.is_alphanumeric())
        .filter_map(|word| word.chars().next())
        .take(2)
        .collect::<Vec<_>>();
    if words.len() > 1 {
        words
            .into_iter()
            .flat_map(char::to_uppercase)
            .take(2)
            .collect()
    } else {
        let capitals: String = name.chars().filter(|c| c.is_uppercase()).take(2).collect();
        if capitals.chars().count() == 2 {
            capitals
        } else {
            let letters: String = name
                .chars()
                .filter(|c| c.is_alphanumeric())
                .flat_map(char::to_uppercase)
                .take(2)
                .collect();
            if letters.is_empty() {
                "M".into()
            } else {
                letters
            }
        }
    }
}

fn fallback_mod_badge(ui: &mut egui::Ui, bounds: egui::Rect, row: &Entry<'_>, wait: bool) {
    const ACCENTS: [Color32; 6] = [
        Color32::from_rgb(235, 165, 94),
        Color32::from_rgb(138, 198, 211),
        Color32::from_rgb(153, 211, 166),
        Color32::from_rgb(202, 165, 230),
        Color32::from_rgb(227, 146, 132),
        Color32::from_rgb(226, 201, 141),
    ];
    let pattern = row.id.bytes().fold(5381usize, |hash, c| {
        hash.wrapping_mul(33) ^ usize::from(c.to_ascii_lowercase())
    });
    let accent = ACCENTS[pattern % ACCENTS.len()];
    let side = (bounds.height() - 6.)
        .min(bounds.width() - 6.)
        .min(72.)
        .max(0.);
    if side < 8. {
        return;
    }
    let center = bounds.center();
    let face = egui::Rect::from_center_size(center, Vec2::splat(side));
    let painter = ui.painter_at(bounds);
    painter.rect_filled(face.translate(egui::vec2(0., 1.5)), 7., WELL);
    painter.rect_filled(face, 7., Color32::from_gray(50).lerp_to_gamma(accent, 0.18));
    let tab = egui::Rect::from_center_size(
        face.center_top() + egui::vec2(0., side * 0.15),
        egui::vec2(side * 0.36, side * 0.061),
    );
    painter.rect_filled(tab, 2., accent);
    painter.text(
        center + egui::vec2(0., if side > 58. { -2. } else { 2. }),
        egui::Align2::CENTER_CENTER,
        artwork_monogram(row.name, row.id),
        FontId::new(side * 0.39, heading_font()),
        TEXT,
    );
    if side > 58. {
        painter.text(
            face.left_bottom().lerp(face.right_bottom(), 0.5) - egui::vec2(0., 12.),
            egui::Align2::CENTER_CENTER,
            if wait {
                "Loading artwork"
            } else {
                "Mod package"
            },
            FontId::proportional(8.5),
            accent,
        );
    }
}

fn art_plane(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    row: &Entry<'_>,
    previews: &mut Previews,
    demo: bool,
) {
    ui.painter().rect_filled(rect, 8., SHELF);
    if demo {
        // These are deliberate example covers. A live runtime never substitutes
        // a sample image for a missing local mod thumbnail.
        if let Some(tex) = previews.sample(row.id, ui.ctx()) {
            let side = (rect.height() - 5.).min(rect.width());
            let image = egui::Rect::from_center_size(rect.center(), Vec2::splat(side));
            egui::Image::new(tex).corner_radius(7).paint_at(ui, image);
        } else {
            fallback_mod_badge(ui, rect, row, false);
        }
        return;
    }
    let key = ArtworkKey {
        installed: row.image.map(Path::to_path_buf),
        id: row.id.to_owned(),
        version: row.version.to_owned(),
    };
    if let Some(tex) = previews.get(&key, ui.ctx()) {
        let src = tex.size_vec2();
        let factor = ((rect.width() - 5.) / src.x).min((rect.height() - 5.) / src.y);
        if factor > 0. {
            let image = egui::Rect::from_center_size(rect.center(), src * factor);
            egui::Image::new(tex).corner_radius(7).paint_at(ui, image);
        }
    } else {
        fallback_mod_badge(ui, rect, row, previews.pending.contains(&key));
    }
}

fn mod_checkbox(ui: &mut egui::Ui, row: &Entry<'_>, can_change: bool) -> bool {
    let Some(enabled) = row.server_enabled else {
        return false;
    };
    let active = can_change && row.required_by.is_none() && (!row.profile_only || row.installable);
    let label = if row.profile_only && row.installable {
        "Add to server"
    } else if row.profile_only {
        "Unavailable"
    } else if enabled {
        "Active"
    } else {
        "Inactive"
    };
    ui.add_enabled_ui(active, |ui| {
        let text_color = if enabled { ORANGE } else { MUTED };
        let galley =
            ui.painter()
                .layout_no_wrap(label.into(), FontId::new(12., heading_font()), text_color);
        let (rect, hit) =
            ui.allocate_exact_size(egui::vec2(galley.size().x + 28., 28.), egui::Sense::click());
        hit.widget_info(|| {
            egui::WidgetInfo::selected(
                egui::WidgetType::Checkbox,
                active,
                enabled,
                format!("{}: {label}", row.name),
            )
        });
        if hit.clicked() {
            hit.request_focus();
        }
        let axis = rect.center().y + dashboard_art::optical_for_galley(ui.painter(), &galley);
        let square =
            egui::Rect::from_min_size(egui::pos2(rect.left(), axis - 9.5), Vec2::splat(19.));
        let t = eased(
            ui.ctx(),
            hit.id.with("hover"),
            hit.hovered() || hit.has_focus(),
        );
        let p = ui.painter();
        p.rect_filled(
            square,
            5.,
            if enabled { SELECTED } else { STEEL }.lerp_to_gamma(SHELF, t),
        );
        if enabled {
            p.add(egui::Shape::line(
                vec![
                    square.min + egui::vec2(4., 9.5),
                    square.min + egui::vec2(8., 13.),
                    square.min + egui::vec2(15., 6.),
                ],
                Stroke::new(1.8_f32, ORANGE),
            ));
        } else {
            p.rect_stroke(
                square,
                5.,
                Stroke::new(1_f32, MUTED),
                egui::StrokeKind::Inside,
            );
        }
        p.galley(
            egui::pos2(rect.left() + 28., rect.center().y - galley.size().y * 0.5),
            galley,
            text_color,
        );
        let clicked = hit.clicked();
        if let Some(dependent) = row.required_by {
            hit.on_disabled_hover_text(format!("Required by {dependent}. Disable it first."));
        } else if row.profile_only && !row.installable {
            hit.on_disabled_hover_text(row.status);
        } else if !can_change {
            hit.on_disabled_hover_text("Stop the managed server before changing its mod set.");
        }
        clicked
    })
    .inner
}

#[derive(Default)]
struct ItemHit {
    details: bool,
    toggle: bool,
}

fn tile(
    ui: &mut egui::Ui,
    row: &Entry<'_>,
    previews: &mut Previews,
    can_change: bool,
    layout: Layout,
    demo: bool,
) -> ItemHit {
    let width = ui.available_width().max(0.);
    let height = if layout == Layout::Grid { 198. } else { 55. };
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());
    if !ui.is_rect_visible(rect) {
        return ItemHit::default();
    }
    let (icon, text, check, detail) = if layout == Layout::Grid {
        (
            egui::Rect::from_min_size(
                rect.min + egui::vec2(10., 10.),
                egui::vec2(width - 20., 93.),
            ),
            egui::Rect::from_min_max(
                rect.min + egui::vec2(12., 112.),
                rect.right_bottom() - egui::vec2(26., 41.),
            ),
            egui::pos2(rect.left() + 12., rect.bottom() - 42.),
            egui::Rect::from_min_max(rect.min, egui::pos2(rect.right(), rect.top() + 151.)),
        )
    } else {
        let action_width = if row.profile_only { 132. } else { 100. };
        (
            egui::Rect::from_min_size(rect.min + egui::vec2(10., 8.), Vec2::splat(39.)),
            egui::Rect::from_min_max(
                rect.min + egui::vec2(61., 8.),
                rect.right_bottom() - egui::vec2(action_width + 11., 8.),
            ),
            egui::pos2(rect.right() - action_width, rect.center().y - 14.),
            egui::Rect::from_min_max(
                rect.min,
                egui::pos2(rect.right() - action_width - 6., rect.bottom()),
            ),
        )
    };
    let hit = ui.interact(detail, ui.id().with("mod-info"), egui::Sense::click());
    let label = format!("Details for {}", row.name);
    hit.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &label));
    if hit.clicked() {
        hit.request_focus();
    }
    let hovering = eased(
        ui.ctx(),
        hit.id.with("highlight"),
        hit.hovered() || hit.has_focus(),
    );
    ui.painter().rect_filled(
        rect,
        if layout == Layout::Grid { 12. } else { 10. },
        STEEL.lerp_to_gamma(SHELF, hovering * 0.82),
    );
    art_plane(ui, icon, row, previews, demo);
    let (name, name_clip, version, version_clip) = if layout == Layout::List && width >= 560. {
        let name = egui::pos2(text.left(), rect.center().y - 9.);
        let version = egui::pos2(text.left() + text.width() * 0.7, rect.center().y - 7.5);
        let name_clip =
            egui::Rect::from_min_max(text.min, egui::pos2(version.x - 12., text.bottom()));
        let version_clip = egui::Rect::from_min_max(version, text.max);
        (name, name_clip, version, version_clip)
    } else {
        (text.min, text, text.min + egui::vec2(0., 20.), text)
    };
    paint_text_line(
        ui,
        name,
        name_clip,
        row.name,
        FontId::new(14., heading_font()),
        TEXT,
    );
    paint_text_line(
        ui,
        version,
        version_clip,
        &format_version(row.version),
        FontId::proportional(11.5),
        MUTED,
    );
    let p = ui.painter();
    if layout == Layout::Grid {
        p.hline(
            rect.left() + 12. ..=rect.right() - 12.,
            rect.bottom() - 46.,
            Stroke::new(1_f32, LINE),
        );
        let title_font = FontId::new(14., heading_font());
        let sample = p.layout_no_wrap("Hx".into(), title_font.clone(), TEXT);
        let axis = name.y + sample.size().y * 0.5 + dashboard_art::optical_offset(p, title_font);
        Glyph::Chevron.paint(p, egui::pos2(rect.right() - 17., axis), MUTED);
    }
    let details = hit.clicked();
    hit.on_hover_text(format!("{} · {}\n{}", row.name, row.id, row.status));
    let check_area = egui::Rect::from_min_max(check, rect.right_bottom() - egui::vec2(6., 5.));
    let toggle = ui
        .scope_builder(egui::UiBuilder::new().max_rect(check_area), |ui| {
            ui.set_clip_rect(ui.clip_rect().intersect(check_area));
            mod_checkbox(ui, row, can_change)
        })
        .inner;
    ItemHit { details, toggle }
}

fn format_version(version: &str) -> String {
    if version.starts_with(|c: char| c.is_ascii_digit()) {
        format!("v{version}")
    } else {
        version.into()
    }
}

fn columns_for(width: f32) -> usize {
    if width >= 950. {
        5
    } else if width >= 760. {
        4
    } else if width >= 565. {
        3
    } else if width >= 365. {
        2
    } else {
        1
    }
}

fn mod_slug(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 100
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

#[derive(Default)]
struct ModDetails {
    id: String,
    author: Option<String>,
    description: Option<String>,
    folder: Option<PathBuf>,
    opener: Option<egui::Id>,
    motion: DrawerMotion,
}

#[derive(Clone, Copy, Default)]
enum DrawerMotion {
    #[default]
    Open,
    Opening(f64),
    Closing {
        at: f64,
        from: f32,
    },
}

#[derive(Clone, Copy)]
struct DrawerPosition {
    shown: f32,
    moving: bool,
    closing: bool,
}

impl DrawerMotion {
    fn position(self, now: f64, transition: f32) -> DrawerPosition {
        let progress = |at, duration: f32| {
            if duration <= 0. {
                1.
            } else {
                ((now - at) as f32 / duration).clamp(0., 1.)
            }
        };
        match self {
            Self::Open => DrawerPosition {
                shown: 1.,
                moving: false,
                closing: false,
            },
            Self::Opening(at) => {
                let t = progress(at, transition);
                // Ease out: the drawer settles naturally without overshoot.
                DrawerPosition {
                    shown: 1. - (1. - t).powi(3),
                    moving: t < 1.,
                    closing: false,
                }
            }
            Self::Closing { at, from } => {
                let t = progress(at, transition * 0.8 * from.max(0.35));
                DrawerPosition {
                    shown: from * (1. - t * t),
                    moving: t < 1. && from > 0.,
                    closing: true,
                }
            }
        }
    }
}

impl DrawerPosition {
    fn input_ready(self) -> bool {
        !self.moving && !self.closing
    }
    fn dismissed(self) -> bool {
        self.closing && !self.moving
    }
    fn offset(self, width: f32) -> f32 {
        width * (1. - self.shown)
    }
}

fn package_folder(root: &Path, row: &Entry<'_>) -> Option<PathBuf> {
    if !root.is_absolute() || row.profile_only || !mod_slug(row.id) {
        return None;
    }
    let base = if row.server_enabled == Some(true) {
        "FactoryGame/Mods"
    } else {
        "FactoryGame/SatisHostDisabledMods/packages"
    };
    [
        root.join(base).join(row.id),
        root.join(base).join("GameFeatures").join(row.id),
    ]
    .into_iter()
    .find(|path| valid_package(root, path, row.id))
}

fn valid_package(root: &Path, path: &Path, id: &str) -> bool {
    path.starts_with(root)
        && path
            .ancestors()
            .take_while(|p| *p != root)
            .all(|p| files::ensure_plain(p).is_ok_and(|meta| meta.is_dir()))
        && files::ensure_plain(root).is_ok_and(|meta| meta.is_dir())
        && files::ensure_plain(&path.join(format!("{id}.uplugin"))).is_ok_and(|meta| meta.is_file())
}

fn metadata_text(value: &serde_json::Value, key: &str, limit: usize) -> Option<String> {
    value[key]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| {
            s.chars()
                .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
                .take(limit)
                .collect()
        })
        .filter(|s: &String| !s.is_empty())
}

impl ModDetails {
    fn new(root: &Path, row: &Entry<'_>, opener: Option<egui::Id>) -> Self {
        let folder = package_folder(root, row);
        let local_resource = row
            .profile_only
            .then(|| {
                let package = row.image?.parent()?.parent()?;
                files::ensure_plain(package)
                    .ok()
                    .filter(std::fs::Metadata::is_dir)?;
                Some(package)
            })
            .flatten();
        let metadata = (mod_slug(row.id))
            .then(|| folder.as_deref().or(local_resource))
            .flatten()
            .and_then(|p| files::read_metadata(&p.join(format!("{}.uplugin", row.id))).ok());
        Self {
            id: row.id.into(),
            author: metadata
                .as_ref()
                .and_then(|v| metadata_text(v, "CreatedBy", 100)),
            description: metadata
                .as_ref()
                .and_then(|v| metadata_text(v, "Description", 600)),
            folder,
            opener,
            motion: DrawerMotion::Open,
        }
    }
}

fn open_package_folder(path: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    let program = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .filter(|root| root.is_absolute())
        .map(|root| root.join("explorer.exe"))
        .ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "Windows Explorer is unavailable",
            )
        })?;
    #[cfg(not(windows))]
    let program = "xdg-open";
    std::process::Command::new(program)
        .arg(path)
        .spawn()
        .map(|_| ())
}

pub(super) fn can_edit(v: &View) -> bool {
    dashboard::stopped(v)
        && v.install.present
        && v.mod_controls.is_some()
        && v.inventory.association.is_empty()
        && !v.interrupted
}

pub(super) fn can_activate(v: &View) -> bool {
    can_edit(v)
        && !v.inventory.has_entries
        && v.mod_controls
            .as_ref()
            .is_some_and(|state| !state.interrupted && state.disabled.is_empty())
}

impl Hub {
    fn confirm_mod_change(&mut self, v: &View, change: Change, name: &str) {
        let Some(state) = &v.mod_controls else { return };
        let (title, text, button) = match &change {
            Change::Toggle { enable: true, .. } => (
                "Enable this server mod?",
                format!("{name} will be enabled on the next server start."),
                "Enable mod",
            ),
            Change::Toggle { enable: false, .. } => (
                "Disable this server mod?",
                format!("{name} will stay installed. A world that needs it may be blocked from loading."),
                "Disable mod",
            ),
            Change::EnableSet(_) => unreachable!("Enabling uses a reviewed selection"),
            Change::DisableAll => (
                "Disable all server mods?",
                "Packages and saves stay on disk. The current enabled set can be restored. Incompatible saves will be blocked from loading.".into(),
                "Disable all",
            ),
            Change::Restore => (
                "Restore the previous enabled set?",
                "Restore the previous enabled selection. Saves will not be changed.".into(),
                "Restore set",
            ),
            Change::Resume => (
                "Resume the interrupted change?",
                "Finish applying the previously reviewed mod set. The server remains stopped.".into(),
                "Resume change",
            ),
        };
        self.ask(
            title,
            text,
            button,
            Action::ChangeMods(change, state.revision.clone()),
        );
    }

    fn confirm_enable_list(
        &mut self,
        v: &View,
        mut ids: Vec<String>,
        mut profile_ids: Vec<String>,
        profile: Option<&files::ClientProfile>,
        all: bool,
        name: &str,
    ) {
        let Some(state) = &v.mod_controls else { return };
        // Review each candidate independently so a broken dependency cannot
        // block unrelated installed mods or candidates from a bulk selection.
        let mut skipped = Vec::new();
        if !profile_ids.is_empty() {
            let Some(profile) = profile else {
                self.input_error =
                    "The game profile is no longer available. Refresh the inventory.".into();
                return;
            };
            profile_ids.retain(|id| {
                match crate::mod_staging::review_selected(profile, std::slice::from_ref(id)) {
                    Ok(_) => true,
                    Err(error) => {
                        ids.retain(|selected| selected != id);
                        skipped.push(format!("{id}: {error}"));
                        false
                    }
                }
            });
        }
        if ids.is_empty() {
            self.input_error = if let Some(first) = skipped.first() {
                if skipped.len() == 1 {
                    first.clone()
                } else {
                    format!(
                        "No mods could be enabled ({} blocked). First issue: {first}",
                        skipped.len()
                    )
                }
            } else {
                "No mods to enable.".into()
            };
            return;
        }
        let packages = match (profile, profile_ids.is_empty()) {
            (Some(profile), false) => {
                match crate::mod_staging::review_selected(profile, &profile_ids) {
                    Ok(plan) => Some(plan),
                    Err(error) => {
                        self.input_error = format!(
                            "Cannot enable this selection together: {error}. Try enabling individual mods."
                        );
                        return;
                    }
                }
            }
            _ => None,
        };
        let skipped_note = skipped.first().map_or_else(String::new, |first| {
            if skipped.len() == 1 {
                format!("\n\nSkipped: {first}")
            } else {
                format!("\n\nSkipped {} mods. First issue: {first}\nSelect an individual mod to see why it was skipped.", skipped.len())
            }
        });
        let extra = packages.as_ref().map_or(String::new(), |plan| {
            let names: Vec<_> = plan
                .packages
                .iter()
                .map(|p| format!("{} {}", p.id, p.version))
                .collect();
            format!(
                "\n\nWindows server packages to verify: {}.",
                names.join(", ")
            )
        });
        let title = if all {
            "Enable all compatible server mods?"
        } else {
            "Enable this server mod?"
        };
        let what = if all {
            "Enable all compatible mods in this list".into()
        } else {
            format!("Enable {name}")
        };
        self.ask(
            title,
            format!("{what} and its required dependencies for the next server start. This does not replace existing versions or change your saves.{extra}{skipped_note}"),
            if all { "Enable compatible mods" } else { "Enable mod" },
            Action::EnableServerMods {
                ids,
                profile_ids,
                packages,
                revision: state.revision.clone(),
            },
        );
    }

    pub(super) fn mods(&mut self, ui: &mut egui::Ui, v: &View, ready: bool) {
        let width = ui
            .available_rect_before_wrap()
            .intersect(ui.clip_rect())
            .width();
        ui.set_max_width(width);
        let demo = self.simulated_power;
        self.mod_browser.previews.pump(ui.ctx());
        if v.mod_controls
            .as_ref()
            .is_some_and(|state| state.interrupted)
            || v.interrupted
        {
            self.mod_browser.details = None;
        }
        let editable = ready && can_edit(v);
        let interrupted = v.mod_controls.as_ref().is_some_and(|s| s.interrupted);
        let action_ready = editable && !interrupted;
        let stopped = dashboard::stopped(v);
        let owned_elsewhere = !v.inventory.association.is_empty();
        let active_controls = v.mod_controls.as_ref();
        let active_count = v.inventory.mods.iter().filter(|m| !m.sml).count();
        let disabled_count =
            active_controls.map_or(0, |state| state.disabled.iter().filter(|m| !m.sml).count());
        let package_count = active_count + disabled_count;
        let mut change = None;
        let mut enable = None;
        let mut saw_refresh = false;
        card(ui, |ui| {
            mod_section_label(
                ui,
                Glyph::Package,
                ORANGE,
                "Server mods",
                FontId::new(16., heading_font()),
                TEXT,
            );
            ui.add_space(5.);
            ui.horizontal_wrapped(|ui| {
                let live = if stopped {
                    "Server stopped"
                } else {
                    v.query.as_ref().map_or_else(
                        || match v.link {
                            Link::Starting => "Server starting",
                            Link::Loading => "Loading world",
                            Link::Connected => "Server running",
                            _ if v.owned || !v.processes.exact.is_empty() => {
                                "Server process present"
                            }
                            _ => "Server state unverified",
                        },
                        |query| {
                            if query.modded {
                                "Server running · modded"
                            } else {
                                "Server running · vanilla"
                            }
                        },
                    )
                };
                ui.label(display(live, 20.));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(display(
                        &format!("{active_count} of {package_count} active"),
                        18.,
                    ));
                });
            });
            ui.horizontal_wrapped(|ui| {
                let next = if !v.inventory.mods.is_empty() {
                    "Next start: Modded"
                } else if package_count > 0 {
                    "Next start: vanilla · packages retained"
                } else {
                    "Next start: Vanilla"
                };
                Frame::new()
                    .fill(SHELF)
                    .corner_radius(7)
                    .inner_margin(Margin::symmetric(9, 5))
                    .show(ui, |ui| {
                        mod_section_label(
                            ui,
                            Glyph::Package,
                            ORANGE,
                            next,
                            FontId::new(12., heading_font()),
                            ORANGE,
                        );
                    });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    muted(ui, "At next start");
                });
            });
            if owned_elsewhere {
                ui.add_space(4.);
                muted(
                    ui,
                    "Satisfactory Mod Manager controls this server. Enable or disable mods in its server profile.",
                );
                if let Some(profile) = v.inventory.association.first() {
                    muted(
                        ui,
                        format!(
                            "Profile: {} · {}",
                            profile.profile,
                            if profile.vanilla { "Vanilla" } else { "Modded" }
                        ),
                    );
                }
            } else if let Some(issue) = &v.mod_controls_issue {
                ui.add_space(4.);
                ui.label(RichText::new(issue).color(ORANGE));
            } else if !stopped {
                muted(
                    ui,
                    "Stop the server to change mods. Changes apply on its next start.",
                );
            }
            if interrupted && primary(ui, editable, "Resume change") {
                change = Some((Change::Resume, String::new()));
            }
        });
        ui.add_space(7.);
        dock(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                for (source, name, glyph) in [
                    (Source::Server, "Installed on server", Glyph::Package),
                    (Source::Game, "From your game", Glyph::Desktop),
                ] {
                    if source_button(ui, name, glyph, self.mod_browser.source == source) {
                        self.mod_browser.source = source;
                        self.mod_browser.page = 0;
                        self.mod_browser.filter.clear();
                    }
                }
            });
        });
        let from_game = self.mod_browser.source == Source::Game;
        if from_game && v.inventory.client_profiles.len() > 1 {
            let labels: Vec<_> = v
                .inventory
                .client_profiles
                .iter()
                .enumerate()
                .map(|(i, p)| (i, p.name.as_str()))
                .collect();
            let previous = self.mod_browser.profile;
            ui.horizontal_wrapped(|ui| {
                muted(ui, "Game profile");
                choices(ui, "mod-profiles", &mut self.mod_browser.profile, &labels);
            });
            if previous != self.mod_browser.profile {
                self.mod_browser.page = 0;
            }
        }
        let index = self
            .mod_browser
            .profile
            .min(v.inventory.client_profiles.len().saturating_sub(1));
        let profile = v.inventory.client_profiles.get(index);
        let mut rows = Vec::new();
        let mut seen = HashSet::new();
        let artwork = |id: &str| {
            profile.and_then(|p| {
                p.installed
                    .iter()
                    .find(|item| item.id.eq_ignore_ascii_case(id))
            })
        };
        for m in &v.inventory.mods {
            if !seen.insert(m.id.to_ascii_lowercase()) || m.sml {
                continue;
            }
            rows.push(Entry {
                name: &m.label,
                id: &m.id,
                version: &m.version,
                status: "Enabled on server",
                image: m
                    .thumbnail
                    .as_deref()
                    .or_else(|| artwork(&m.id).and_then(|i| i.thumbnail.as_deref())),
                targets: &m.targets,
                server_enabled: Some(true),
                required_by: active_controls.and_then(|s| {
                    s.required_by
                        .get(&m.id.to_ascii_lowercase())
                        .map(String::as_str)
                }),
                profile_only: false,
                installable: true,
            });
        }
        if let Some(state) = active_controls {
            for m in &state.disabled {
                if !seen.insert(m.id.to_ascii_lowercase()) || m.sml {
                    continue;
                }
                rows.push(Entry {
                    name: &m.label,
                    id: &m.id,
                    version: &m.version,
                    status: "Inactive · package kept",
                    image: m
                        .thumbnail
                        .as_deref()
                        .or_else(|| artwork(&m.id).and_then(|i| i.thumbnail.as_deref())),
                    targets: &m.targets,
                    server_enabled: Some(false),
                    required_by: None,
                    profile_only: false,
                    installable: true,
                });
            }
        }
        if let Some(profile) = profile {
            for m in &profile.mods {
                if !seen.insert(m.id.to_ascii_lowercase()) || m.id.eq_ignore_ascii_case("SML") {
                    continue;
                }
                let local = artwork(&m.id);
                rows.push(Entry {
                    name: local.map_or(m.id.as_str(), |i| i.label.as_str()),
                    id: &m.id,
                    version: &m.version,
                    status: if m.windows_server_package {
                        "Compatible package · not installed on this server"
                    } else if profile.packages.contains_key(&m.id) {
                        "No Windows server package for this version"
                    } else {
                        "Not resolved in this game profile"
                    },
                    image: local.and_then(|i| i.thumbnail.as_deref()),
                    targets: &[],
                    server_enabled: Some(false),
                    required_by: None,
                    profile_only: true,
                    installable: m.windows_server_package,
                });
            }
        }
        if demo {
            const REFERENCE_ORDER: [&str; 5] = [
                "InfiniteNudge",
                "InfiniteZoop",
                "InfiniteDismantle",
                "InfiniteElevators",
                "RefinedPower",
            ];
            rows.sort_by_key(|row| {
                REFERENCE_ORDER
                    .iter()
                    .position(|id| *id == row.id)
                    .unwrap_or(REFERENCE_ORDER.len())
            });
        } else {
            rows.sort_by(|a, b| {
                a.name
                    .to_lowercase()
                    .cmp(&b.name.to_lowercase())
                    .then_with(|| a.id.cmp(b.id))
            });
        }
        let eligible: Vec<_> = rows
            .iter()
            .filter(|r| r.server_enabled == Some(false) && r.installable)
            .collect();
        let enable_ids = || eligible.iter().map(|r| r.id.to_owned()).collect::<Vec<_>>();
        let import_ids = || {
            eligible
                .iter()
                .filter(|r| r.profile_only)
                .map(|r| r.id.to_owned())
                .collect::<Vec<_>>()
        };

        ui.add_space(5.);
        ui.horizontal_wrapped(|ui| {
            mod_section_label(
                ui,
                Glyph::Folder,
                ORANGE,
                if from_game {
                    "From your game profile"
                } else {
                    "Installed server packages"
                },
                FontId::new(19., heading_font()),
                TEXT,
            );
            ui.allocate_ui_with_layout(
                egui::vec2(
                    ui.available_width().max(MOD_TOOL_SIZE.x * 3. + 17.),
                    MOD_TOOL_SIZE.y,
                ),
                egui::Layout::right_to_left(egui::Align::Center),
                |ui| {
                    let menu = icon_button(ui, "Mod actions", Glyph::More, None);
                    #[cfg(test)]
                    {
                        self.mod_browser.menu_rect = Some(menu.rect);
                    }
                    let popup = menu.id.with("mod-overflow");
                    if menu.clicked() {
                        ui.memory_mut(|m| m.toggle_popup(popup));
                    }
                    egui::popup_below_widget(
                        ui,
                        popup,
                        &menu,
                        egui::PopupCloseBehavior::CloseOnClickOutside,
                        |ui| {
                            ui.set_min_width(183.);
                            if button(ui, action_ready && !eligible.is_empty(), "Enable all") {
                                ui.memory_mut(|m| m.close_popup());
                                enable = Some((enable_ids(), import_ids(), true, String::new()));
                            }
                            if button(
                                ui,
                                action_ready && !v.inventory.mods.is_empty(),
                                "Disable all",
                            ) {
                                ui.memory_mut(|m| m.close_popup());
                                change = Some((Change::DisableAll, String::new()));
                            }
                            if active_controls.is_some_and(|s| s.can_restore && !s.interrupted)
                                && button(ui, editable, "Restore previous set")
                            {
                                ui.memory_mut(|m| m.close_popup());
                                change = Some((Change::Restore, String::new()));
                            }
                            if button(ui, ready, "Refresh inventory") {
                                ui.memory_mut(|m| m.close_popup());
                                saw_refresh = true;
                            }
                            if !stopped && button(ui, true, "Open stop controls") {
                                ui.memory_mut(|m| m.close_popup());
                                self.go(Page::Overview);
                            }
                        },
                    );
                    // Single optical axis across the three affordances. Only the
                    // ends of the segmented view selector have padding; padding
                    // its height would shift it relative to the overflow button.
                    Frame::new()
                        .fill(RAIL)
                        .corner_radius(9)
                        .inner_margin(Margin::symmetric(3, 0))
                        .show(ui, |ui| {
                            ui.allocate_ui_with_layout(
                                egui::vec2(MOD_TOOL_SIZE.x * 2. + VIEW_TOOL_GAP, MOD_TOOL_SIZE.y),
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    ui.spacing_mut().item_spacing.x = VIEW_TOOL_GAP;
                                    for (layout, glyph, label) in [
                                        (Layout::Grid, Glyph::Grid, "Grid view"),
                                        (Layout::List, Glyph::List, "List view"),
                                    ] {
                                        let response = icon_button(
                                            ui,
                                            label,
                                            glyph,
                                            Some(self.mod_browser.layout == layout),
                                        );
                                        #[cfg(test)]
                                        if layout == Layout::List {
                                            self.mod_browser.list_rect = Some(response.rect);
                                        } else {
                                            self.mod_browser.grid_rect = Some(response.rect);
                                        }
                                        if response.clicked() {
                                            self.mod_browser.layout = layout;
                                        }
                                    }
                                },
                            );
                        });
                },
            );
        });
        muted(
            ui,
            if from_game {
                "Install compatible packages from your selected local game profile."
            } else {
                "Disabled mods stay installed. Changes apply at the next start."
            },
        );
        if saw_refresh {
            self.mod_browser.previews.refresh();
            self.send(Action::Refresh);
        }
        let source_rows: Vec<_> = rows
            .iter()
            .filter(|row| row.profile_only == from_game)
            .collect();
        if source_rows.len() > PAGE_LEN || !self.mod_browser.filter.is_empty() {
            ui.horizontal_wrapped(|ui| {
                let response = ui.add(
                    egui::TextEdit::singleline(&mut self.mod_browser.filter)
                        .desired_width(250.0_f32.min((width - 104.).max(98.)))
                        .hint_text("Search mods by name or version"),
                );
                if response.changed() {
                    self.mod_browser.page = 0;
                }
                if button(ui, !self.mod_browser.filter.is_empty(), "Clear search") {
                    self.mod_browser.filter.clear();
                    self.mod_browser.page = 0;
                }
            });
        }
        let normalized = self.mod_browser.filter.to_lowercase();
        let visible: Vec<_> = source_rows
            .iter()
            .copied()
            .filter(|r| r.matches(&normalized))
            .collect();
        if visible.is_empty() {
            dock(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.add_space(7.);
                muted(
                    ui,
                    if !source_rows.is_empty() {
                        "No mods match this search."
                    } else if from_game && profile.is_none() {
                        "No local game profile was detected. Open a profile in Satisfactory Mod Manager, then refresh the inventory."
                    } else if from_game {
                        "No additional packages were found in this game profile."
                    } else {
                        "No server packages are installed. Switch to From your game to find compatible mods."
                    },
                );
                ui.add_space(7.);
            });
        } else {
            let pages = visible.len().div_ceil(PAGE_LEN);
            self.mod_browser.page = self.mod_browser.page.min(pages - 1);
            let page = self.mod_browser.page;
            let start = page * PAGE_LEN;
            let end = (start + PAGE_LEN).min(visible.len());
            if pages > 1 {
                ui.horizontal_wrapped(|ui| {
                    muted(
                        ui,
                        format!("{}–{} of {} mods", start + 1, end, visible.len()),
                    );
                    if button(ui, page > 0, "Previous") {
                        self.mod_browser.page -= 1;
                    }
                    if button(ui, page + 1 < pages, "Next") {
                        self.mod_browser.page += 1;
                    }
                });
            }
            let layout = if width < 365. {
                Layout::List
            } else {
                self.mod_browser.layout
            };
            let count = if layout == Layout::List {
                1
            } else {
                columns_for(width)
            };
            ui.add_space(5.);
            for row in visible[start..end].chunks(count) {
                let mut render = |ui: &mut egui::Ui, entry: &Entry<'_>| {
                    ui.push_id(entry.id, |ui| {
                        let hit = tile(
                            ui,
                            entry,
                            &mut self.mod_browser.previews,
                            action_ready,
                            layout,
                            demo,
                        );
                        if hit.details {
                            let mut detail = ModDetails::new(
                                &v.config.server,
                                entry,
                                ui.ctx().memory(|m| m.focused()),
                            );
                            if demo && detail.description.is_none() {
                                detail.description =
                                    preview_description(entry.id).map(str::to_owned);
                            }
                            detail.motion = DrawerMotion::Opening(ui.input(|input| input.time));
                            self.mod_browser.details = Some(detail);
                        }
                        if hit.toggle {
                            capture_change(entry, &mut change, &mut enable);
                        }
                    });
                };
                if count == 1 {
                    render(ui, row[0]);
                } else {
                    ui.columns(count, |cells| {
                        for (entry, cell) in row.iter().zip(cells.iter_mut()) {
                            render(cell, entry);
                        }
                    });
                }
                ui.add_space(4.);
            }
        }
        ui.add_space(2.);
        Frame::new()
            .fill(RAIL)
            .corner_radius(10)
            .inner_margin(Margin::symmetric(14, 10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    let loader = v.inventory.mods.iter().find(|m| m.sml);
                    mod_section_label(
                        ui,
                        Glyph::Package,
                        MUTED,
                        if loader.is_some() {
                            "Mod loader: SML"
                        } else {
                            "No active mod loader"
                        },
                        FontId::proportional(13.),
                        MUTED,
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        muted(
                            ui,
                            format!(
                                "{package_count} packages · {active_count} active at next start"
                            ),
                        );
                    });
                });
            });
        self.mod_workflow(ui, v, ready);
        if !v.inventory.issues.is_empty() {
            disclosure(ui, "mod-issues", "Inventory warnings", true, |ui| {
                for issue in &v.inventory.issues {
                    ui.label(RichText::new(issue).color(ORANGE));
                }
            });
        }
        let mut dismissed = false;
        if let Some(state) = self.mod_browser.details.as_mut() {
            if let Some(row) = rows.iter().find(|m| m.id == state.id) {
                if self.confirm.is_none() {
                    let now = ui.input(|input| input.time);
                    let transition = ui.style().animation_time * 2.;
                    let position = state.motion.position(now, transition);
                    if position.moving {
                        ui.ctx().request_repaint();
                    }
                    if position.dismissed() {
                        dismissed = true;
                    } else {
                        let (close, toggle) = details_drawer(
                            ui.ctx(),
                            v,
                            row,
                            state,
                            &mut self.mod_browser.previews,
                            action_ready,
                            demo,
                        );
                        if toggle {
                            capture_change(row, &mut change, &mut enable);
                        }
                        if close && !position.closing {
                            if transition <= 0. || position.shown <= 0. {
                                dismissed = true;
                            } else {
                                state.motion = DrawerMotion::Closing {
                                    at: now,
                                    from: position.shown,
                                };
                                ui.ctx().request_repaint();
                            }
                        } else if position.input_ready() {
                            state.motion = DrawerMotion::Open;
                        }
                    }
                }
            } else {
                dismissed = true;
            }
        }
        if dismissed
            && let Some(state) = self.mod_browser.details.take()
            && let Some(id) = state.opener
        {
            ui.ctx().memory_mut(|m| m.request_focus(id));
        }
        if change.is_some() || enable.is_some() {
            self.mod_browser.details = None;
        }
        if let Some((change, name)) = change {
            self.confirm_mod_change(v, change, &name);
        }
        if let Some((ids, incoming, all, name)) = enable {
            self.confirm_enable_list(v, ids, incoming, profile, all, &name);
        }
    }
}

type EnableRequest = (Vec<String>, Vec<String>, bool, String);

fn capture_change(
    row: &Entry<'_>,
    change: &mut Option<(Change, String)>,
    enable: &mut Option<EnableRequest>,
) {
    if row.server_enabled == Some(true) {
        *change = Some((
            Change::Toggle {
                id: row.id.into(),
                enable: false,
            },
            row.name.into(),
        ));
    } else {
        let ids = vec![row.id.to_owned()];
        *enable = Some((
            ids.clone(),
            if row.profile_only { ids } else { Vec::new() },
            false,
            row.name.into(),
        ));
    }
}

fn mod_section_label(
    ui: &mut egui::Ui,
    icon: Glyph,
    ink: Color32,
    label: &str,
    font: FontId,
    text: Color32,
) {
    dashboard_art::labelled_icon(ui, 17., font, label, text, |ui, center| {
        icon.paint(ui.painter(), center, ink);
    });
}

const GUIDE_TITLE: &str = "Satisfactory Mod Manager setup guide";
const GUIDE_URL: &str =
    "https://docs.ficsit.app/satisfactory-modding/latest/ForUsers/DedicatedServerSetup.html";

fn guide_action(ui: &mut egui::Ui, clickable: bool) -> egui::Response {
    let front =
        ui.painter()
            .layout_no_wrap(GUIDE_TITLE.into(), FontId::new(13., heading_font()), TEXT);
    let width = (front.size().x + 47.).min(ui.available_width().max(20.));
    let text = if front.size().x + 47. > width {
        let mut job = egui::text::LayoutJob::simple_singleline(
            GUIDE_TITLE.into(),
            FontId::new(13., heading_font()),
            TEXT,
        );
        job.wrap.max_width = (width - 47.).max(12.);
        ui.fonts(|fonts| fonts.layout_job(job))
    } else {
        front
    };
    let (rect, action) = ui.allocate_exact_size(
        Vec2::new(width, (text.size().y + 16.).max(36.)),
        if clickable {
            egui::Sense::click()
        } else {
            egui::Sense::hover()
        },
    );
    action
        .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Link, clickable, GUIDE_TITLE));
    let hover = eased(
        ui.ctx(),
        action.id.with("hover"),
        clickable && (action.hovered() || action.has_focus()),
    );
    let push = eased(
        ui.ctx(),
        action.id.with("push"),
        clickable && action.is_pointer_button_down_on(),
    );
    let p = ui.painter_at(rect);
    p.rect_filled(
        rect,
        8.,
        SHELF
            .lerp_to_gamma(ORANGE, 0.08 * hover)
            .lerp_to_gamma(WELL, 0.25 * push),
    );
    let y = rect.center().y + dashboard_art::optical_for_galley(&p, &text);
    let at = egui::pos2(rect.right() - 17., y);
    let point = |x, y| at + Vec2::new(x, y);
    let stroke = Stroke::new(1.3_f32, MUTED.lerp_to_gamma(ORANGE, hover * 0.65));
    p.add(egui::Shape::line(
        vec![point(1., -4.), point(5., -4.), point(5., 0.)],
        stroke,
    ));
    p.line_segment([point(-1., 2.), point(5., -4.)], stroke);
    p.add(egui::Shape::line(
        vec![
            point(-1., -3.),
            point(-5., -3.),
            point(-5., 5.),
            point(4., 5.),
            point(4., 2.),
        ],
        stroke,
    ));
    p.galley(
        rect.left_center() + Vec2::new(13., -text.size().y * 0.5),
        text,
        TEXT,
    );
    if clickable && action.clicked() {
        action.request_focus();
        ui.ctx().open_url(egui::OpenUrl::new_tab(GUIDE_URL));
    }
    action.on_hover_text("Open the setup guide on docs.ficsit.app")
}

fn drawer_modal(ctx: &egui::Context, position: DrawerPosition) -> (egui::Modal, f32, f32) {
    let screen = ctx.screen_rect();
    let width = (screen.width() - 28.).clamp(240., 473.);
    let height = screen.height().max(78.);
    let area = egui::Modal::default_area(egui::Id::new("satishost-mod-details"))
        .anchor(
            egui::Align2::RIGHT_TOP,
            Vec2::new(position.offset(width), 0.),
        )
        .constrain(false)
        .default_size(Vec2::new(width, height))
        .fade_in(false);
    // Let egui move the actual modal area, including hit targets. The
    // full-screen backdrop stays in place and blocks the underlying Mods view.
    let modal = egui::Modal::new(area.layer().id)
        .area(area)
        .frame(
            Frame::new()
                .fill(RAIL)
                .corner_radius(14)
                .inner_margin(Margin::same(19)),
        )
        .backdrop_color(Color32::from_black_alpha(
            (104. * position.shown).round() as u8
        ));
    (modal, width, height)
}

fn details_drawer(
    ctx: &egui::Context,
    v: &View,
    row: &Entry<'_>,
    details: &ModDetails,
    previews: &mut Previews,
    action_ready: bool,
    demo: bool,
) -> (bool, bool) {
    let now = ctx.input(|input| input.time);
    let position = details
        .motion
        .position(now, ctx.style().animation_time * 2.);
    let interactive = position.input_ready();
    let (modal, width, height) = drawer_modal(ctx, position);
    let mut toggle = false;
    let mut close = false;
    let response = modal.show(ctx, |ui| {
        ui.set_width(width - 38.);
        ui.set_min_height(height - 38.);
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("MOD DETAILS")
                    .size(11.5)
                    .family(heading_font())
                    .color(MUTED),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                close = icon_button(ui, "Close mod details", Glyph::Close, None).clicked();
            });
        });
        ui.add_space(7.);
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .max_height((height - 84.).max(30.))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let (thumb, _) = ui.allocate_exact_size(Vec2::splat(70.), egui::Sense::hover());
                    art_plane(ui, thumb, row, previews, demo);
                    ui.vertical(|ui| {
                        ui.add(egui::Label::new(display(row.name, 23.)).wrap());
                        let version = format_version(row.version);
                        muted(
                            ui,
                            if let Some(author) = &details.author {
                                format!("{version} · {author}")
                            } else {
                                version
                            },
                        );
                    });
                });
                ui.add_space(7.);
                card(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        toggle = mod_checkbox(ui, row, action_ready && interactive);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            muted(ui, "At next server start");
                        });
                    });
                    if let Some(dependent) = row.required_by {
                        muted(ui, format!("Required by {dependent}"));
                    }
                });
                ui.add_space(5.);
                card(ui, |ui| {
                    ui.label(display("About this mod", 16.));
                    ui.add_space(4.);
                    let desc = details
                        .description
                        .as_deref()
                        .unwrap_or("No description is bundled with this package.");
                    ui.add(egui::Label::new(desc).wrap().selectable(true));
                    ui.add_space(4.);
                    ui.horizontal_wrapped(|ui| {
                        if details.description.is_some() {
                            muted(ui, "From the local package");
                        }
                        if mod_slug(row.id) {
                            ui.add_enabled_ui(interactive, |ui| {
                                ui.hyperlink_to(
                                    "View on ficsit.app",
                                    format!("https://ficsit.app/mod/{}", row.id),
                                );
                            });
                        }
                    });
                });
                ui.add_space(5.);
                card(ui, |ui| {
                    ui.label(display("Installation", 16.));
                    ui.add_space(3.);
                    let source = if row.profile_only {
                        "Detected in a local game profile"
                    } else if v.inventory.association.is_empty() {
                        "Detected on this server"
                    } else {
                        "Server profile in Satisfactory Mod Manager"
                    };
                    muted(ui, source);
                    if !row.targets.is_empty() {
                        ui.add(
                            egui::Label::new(format!("Targets: {}", row.targets.join(", "))).wrap(),
                        );
                    }
                    if !row.profile_only {
                        ui.add_space(6.);
                        muted(
                            ui,
                            if row.server_enabled == Some(true) {
                                "Server package folder"
                            } else {
                                "Retained package folder"
                            },
                        );
                        if let Some(folder) = &details.folder {
                            ui.add(
                                egui::Label::new(
                                    folder
                                        .strip_prefix(&v.config.server)
                                        .unwrap_or(folder)
                                        .display()
                                        .to_string(),
                                )
                                .wrap()
                                .selectable(true),
                            );
                            ui.horizontal_wrapped(|ui| {
                                if button(ui, interactive, "Open folder")
                                    && valid_package(&v.config.server, folder, row.id)
                                {
                                    if let Err(err) = open_package_folder(folder) {
                                        // Display only native error text; the path is already represented above.
                                        ui.label(
                                            RichText::new(format!("Could not open folder: {err}"))
                                                .color(ORANGE),
                                        );
                                    }
                                }
                                if button(ui, interactive, "Copy path") {
                                    ui.ctx().copy_text(folder.display().to_string());
                                }
                            });
                        } else {
                            muted(ui, "Package folder could not be verified.");
                        }
                    }
                });
                ui.add_space(7.);
                guide_action(ui, interactive);
            });
    });
    (close || response.should_close(), toggle)
}

fn preview_description(id: &str) -> Option<&'static str> {
    match id {
        "InfiniteNudge" => {
            Some("Sample overview: fine positioning for buildables with the nudge tools.")
        }
        "InfiniteZoop" => Some("Sample overview: expands the available Zoop construction range."),
        "InfiniteDismantle" => Some("Sample overview: expands batch dismantle selection."),
        "InfiniteElevators" => {
            Some("Sample overview: extends how tall conveyor lifts can be built.")
        }
        "RefinedPower" => Some("Sample overview: adds more ways to produce and manage power."),
        _ => None,
    }
}

#[cfg(test)]
pub(super) fn capture_mode(hub: &mut Hub, tab: u8) {
    hub.mod_browser.source = Source::Server;
    hub.mod_browser.layout = if tab == 1 { Layout::List } else { Layout::Grid };
    hub.mod_browser.details = (tab == 2).then(|| ModDetails {
        id: "InfiniteNudge".into(),
        description: preview_description("InfiniteNudge").map(str::to_owned),
        ..Default::default()
    });
}

pub(super) fn preview_inventory(v: &mut View) {
    let package = |id: &str, label: &str, version: &str, sml: bool| files::InstalledMod {
        id: id.into(),
        label: label.into(),
        version: version.into(),
        targets: vec!["WindowsServer".into()],
        sml,
        thumbnail: None,
    };
    v.inventory.mods = vec![
        package("InfiniteNudge", "Infinite Nudge", "1.6.3", false),
        package("InfiniteZoop", "Infinite Zoop", "1.0.9", false),
        package("InfiniteElevators", "Infinite Elevators", "1.1.1", false),
        package("SML", "Satisfactory Mod Loader", "3.12.0", true),
    ];
    v.inventory.has_entries = true;
    v.mod_controls = Some(crate::mod_staging::control::Snapshot {
        revision: "mod-preview".into(),
        disabled: vec![
            package("InfiniteDismantle", "Infinite Dismantle", "1.0.7", false),
            package("RefinedPower", "Refined Power", "4.0.0", false),
        ],
        ..Default::default()
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::process::Log;
    use std::sync::{Arc, Mutex};

    #[test]
    fn drawer_hit_bounds_slide_without_resizing_and_return_to_right_edge_on_close() {
        for screen_width in [480., 1200.] {
            let ctx = egui::Context::default();
            theme(&ctx);
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(screen_width, 700.));
            let move_drawer = |motion: DrawerMotion, time| {
                let step = motion.position(time, 0.24);
                let mut body = egui::Rect::NOTHING;
                let mut backdrop = egui::Rect::NOTHING;
                let _ = ctx.run(
                    egui::RawInput {
                        screen_rect: Some(screen),
                        time: Some(time),
                        ..Default::default()
                    },
                    |ctx| {
                        let (modal, width, height) = drawer_modal(ctx, step);
                        let draw = modal.show(ctx, |ui| {
                            ui.set_width(width - 38.);
                            ui.set_min_height(height - 38.);
                            ui.button("Detail content").rect
                        });
                        body = draw.inner;
                        backdrop = draw.backdrop_response.rect;
                    },
                );
                // egui initializes the backdrop's hit rectangle on its first
                // sizing pass. It must then stay independent of drawer travel.
                if step.shown > 0. {
                    assert_eq!(
                        backdrop, screen,
                        "Backdrop must stay in viewport coordinates"
                    );
                }
                body
            };
            let opening = DrawerMotion::Opening(2.);
            let first = move_drawer(opening, 2.);
            let mid = move_drawer(opening, 2.08);
            let ready = move_drawer(opening, 2.26);
            assert!(first.left() >= screen.right(), "{first:?}");
            assert!(first.left() > mid.left() && mid.left() > ready.left());
            assert_eq!(ready.width(), mid.width());
            assert_eq!(ready.top(), mid.top());
            let closing = DrawerMotion::Closing { at: 3., from: 1. };
            let midclose = move_drawer(closing, 3.10);
            assert!(midclose.left() > ready.left());
            assert!(closing.position(3.3, 0.24).dismissed());
            assert!(closing.position(3., 0.).dismissed());
            assert!(opening.position(2., 0.).input_ready());
            let partial = opening.position(2.035, 0.24).shown;
            let reversed = DrawerMotion::Closing {
                at: 2.035,
                from: partial,
            };
            assert_eq!(reversed.position(2.035, 0.24).shown, partial);
        }
    }

    #[test]
    fn guide_button_dispatches_only_the_existing_url_when_enabled() {
        let ctx = egui::Context::default();
        theme(&ctx);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(350., 200.));
        let draw = |events, clickable| {
            let mut button = egui::Rect::NOTHING;
            let out = ctx.run(
                egui::RawInput {
                    screen_rect: Some(screen),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default()
                        .show(ctx, |ui| button = guide_action(ui, clickable).rect);
                },
            );
            (button, out.platform_output.commands)
        };
        let (button, _) = draw(vec![], true);
        let pos = button.center();
        let pointer = |pressed| {
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ]
        };
        draw(pointer(true), true);
        let (_, actions) = draw(pointer(false), true);
        assert!(
            matches!(actions.as_slice(), [egui::OutputCommand::OpenUrl(url)] if url.url == GUIDE_URL && url.new_tab)
        );
        draw(pointer(true), false);
        let (_, actions) = draw(pointer(false), false);
        assert!(actions.is_empty());
    }
    #[test]
    fn list_grid_and_overflow_share_exact_axis_on_wide_and_compact_toolbars() {
        for width in [370., 560., 1050.] {
            let ctx = egui::Context::default();
            theme(&ctx);
            let (tx, _rx) = mpsc::channel();
            let view = power_preview::preview_view();
            let mut hub = Hub::with_worker(Handle {
                tx,
                view: Arc::new(Mutex::new(Arc::new(view.clone()))),
                log: Log::default(),
            });
            hub.simulated_power = true;
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width, 800.),
                    )),
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| hub.mods(ui, &view, true));
                },
            );
            let [list, grid, more] = [
                hub.mod_browser.list_rect.unwrap(),
                hub.mod_browser.grid_rect.unwrap(),
                hub.mod_browser.menu_rect.unwrap(),
            ];
            assert_eq!(list.center().y, grid.center().y);
            assert_eq!(grid.center().y, more.center().y);
            assert!(
                list.right() < grid.left() && grid.right() < more.left(),
                "{width}"
            );
            assert!(more.right() <= width, "{width}: {more:?}");
        }
    }

    #[test]
    fn private_preview_art_decodes_for_all_five_reference_mods() {
        let ctx = egui::Context::default();
        let mut previews = Previews::default();
        for id in [
            "InfiniteNudge",
            "InfiniteZoop",
            "InfiniteDismantle",
            "InfiniteElevators",
            "RefinedPower",
        ] {
            assert_eq!(
                previews
                    .sample(id, &ctx)
                    .expect("cached reference icon")
                    .size(),
                [128, 128]
            );
        }
        assert!(previews.sample("Unknown", &ctx).is_none());
        assert_eq!(previews.fixture.len(), 5);
    }

    #[test]
    fn only_bounded_real_png_or_jpeg_is_loaded() {
        let dir = tempfile::tempdir().unwrap();
        let res = dir.path().join("Plugin/Resources");
        std::fs::create_dir_all(&res).unwrap();
        let path = res.join("Icon128.png");
        assert!(thumbnail(&path).is_err());
        std::fs::write(&path, b"a file renamed to png").unwrap();
        assert!(thumbnail(&path).is_err());
        image::RgbaImage::from_pixel(620, 300, image::Rgba([246, 148, 61, 255]))
            .save(&path)
            .unwrap();
        let (w, h, pixels) = thumbnail(&path).unwrap();
        assert_eq!((w, h, pixels.len()), (192, 93, 192 * 93 * 4));
        image::RgbaImage::new(2049, 1).save(&path).unwrap();
        assert!(thumbnail(&path).is_err());
    }

    #[test]
    fn actual_local_package_and_cache_artwork_are_discovered_without_extraction() {
        use std::io::Write;
        let base = tempfile::tempdir().unwrap();
        let package = base.path().join("FoundationKit");
        let resources = package.join("Resources");
        std::fs::create_dir_all(&resources).unwrap();
        let descriptor = package.join("FoundationKit.uplugin");
        std::fs::write(
            &descriptor,
            br#"{"FriendlyName":"Foundation Kit","SemVersion":"1.2.3"}"#,
        )
        .unwrap();
        let art = resources.join("icon256.PNG");
        image::RgbaImage::from_pixel(64, 32, image::Rgba([125, 85, 55, 255]))
            .save_with_format(&art, image::ImageFormat::Png)
            .unwrap();
        assert_eq!(
            files::read_descriptor(&descriptor)
                .unwrap()
                .thumbnail
                .as_deref(),
            Some(art.as_path())
        );
        let cache = base.path().join("ficsit/downloadCache");
        std::fs::create_dir_all(&cache).unwrap();
        let archive = cache.join("FoundationKit_1.2.3_Windows.zip");
        let mut archive = zip::ZipWriter::new(std::fs::File::create(archive).unwrap());
        archive
            .start_file(
                "FoundationKit.uplugin",
                zip::write::SimpleFileOptions::default(),
            )
            .unwrap();
        archive
            .write_all(&std::fs::read(&descriptor).unwrap())
            .unwrap();
        archive
            .start_file(
                "Resources/ICON256.PNG",
                zip::write::SimpleFileOptions::default(),
            )
            .unwrap();
        archive.write_all(&std::fs::read(art).unwrap()).unwrap();
        archive.finish().unwrap();
        let (w, h, rgba) = cached_art(base.path(), "FoundationKit", "1.2.3").unwrap();
        assert_eq!((w, h), (64, 32));
        assert_eq!(&rgba[..4], &[125, 85, 55, 255]);
        assert!(cached_art(base.path(), "../FoundationKit", "1.2.3").is_none());
        assert!(cached_art(base.path(), "FoundationKit", "1.2.4").is_none());
        assert_eq!(std::fs::read_dir(cache).unwrap().count(), 1);
    }

    #[test]
    fn same_preview_cover_reaches_both_layouts_and_never_leaks_to_live_badges() {
        let ctx = egui::Context::default();
        theme(&ctx);
        let mut previews = Previews::default();
        let row = Entry {
            name: "Infinite Nudge",
            id: "InfiniteNudge",
            version: "1.6.3",
            image: None,
            status: "Fixture",
            targets: &[],
            server_enabled: Some(true),
            required_by: None,
            profile_only: false,
            installable: true,
        };
        let _ = ctx.run(egui::RawInput::default(), |_| {});
        let sample = previews.sample(row.id, &ctx).unwrap().id();
        for (demo, layout) in [
            (true, Layout::List),
            (true, Layout::Grid),
            (false, Layout::List),
            (false, Layout::Grid),
        ] {
            let out = ctx.run(egui::RawInput::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    tile(ui, &row, &mut previews, false, layout, demo);
                });
            });
            let paints = ctx.tessellate(out.shapes, out.pixels_per_point);
            let contains_sample = paints.iter().any(|paint| {
                matches!(&paint.primitive, egui::epaint::Primitive::Mesh(mesh) if mesh.texture_id == sample)
            });
            assert_eq!(contains_sample, demo);
        }
        assert_eq!(artwork_monogram("Infinite Nudge", row.id), "IN");
        assert_eq!(artwork_monogram("SatisfactoryModManager", "SMM"), "SM");
        assert_eq!(artwork_monogram("", ""), "M");
    }
    #[test]
    fn details_only_use_matching_plain_server_package_descriptors() {
        let temp = tempfile::tempdir().unwrap();
        let folder = temp
            .path()
            .join("FactoryGame/SatisHostDisabledMods/packages/GameFeatures/ExampleMod");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(
            folder.join("ExampleMod.uplugin"),
            br#"{"CreatedBy":"Package Author","Description":"Decoded from the local plugin."}"#,
        )
        .unwrap();
        let mut entry = Entry {
            name: "Example mod",
            id: "ExampleMod",
            version: "1.0.0",
            status: "Inactive",
            image: None,
            targets: &[],
            server_enabled: Some(false),
            required_by: None,
            profile_only: false,
            installable: true,
        };
        let details = ModDetails::new(temp.path(), &entry, None);
        assert_eq!(details.folder.as_ref(), Some(&folder));
        assert_eq!(details.author.as_deref(), Some("Package Author"));
        assert_eq!(
            details.description.as_deref(),
            Some("Decoded from the local plugin.")
        );
        entry.server_enabled = Some(true);
        assert!(package_folder(temp.path(), &entry).is_none());
        entry.id = "../ExampleMod";
        assert!(package_folder(temp.path(), &entry).is_none());
    }

    #[test]
    fn dense_grid_keeps_at_least_enough_width_for_mod_actions() {
        for (width, expected) in [(1000., 5), (825., 4), (600., 3), (424., 2), (300., 1)] {
            let columns = columns_for(width);
            assert_eq!(columns, expected);
            assert!((width - 8. * (columns as f32 - 1.)) / columns as f32 >= 150.);
        }
    }

    #[test]
    fn find_friendly_names_and_versions_across_metadata() {
        let item = Entry {
            name: "Infinite Zoop",
            id: "InfiniteZoop",
            version: "1.11.2",
            status: "Windows server package",
            image: None,
            targets: &[],
            server_enabled: None,
            required_by: None,
            profile_only: false,
            installable: false,
        };
        assert!(item.matches("zoop 1.11 windows"));
        assert!(!item.matches("zoop 4.0"));
    }
}
