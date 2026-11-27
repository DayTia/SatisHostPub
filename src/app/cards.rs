use super::*;
use egui::{Align2, Sense, pos2, vec2};

// These are independent observations, not a guessed percentage or an elapsed-time estimate.
fn milestones(v: &View) -> [bool; 4] {
    let trusted_endpoint = matches!(
        v.link,
        Link::TokenNeeded | Link::TokenRejected | Link::Connected
    );
    [
        v.install.present && v.install.state_flags.is_none_or(|s| s == 4),
        v.owned || !v.processes.exact.is_empty(),
        trusted_endpoint,
        matches!(v.link, Link::Connected)
            && v.game.as_ref().and_then(|g| g.is_game_running) == Some(true),
    ]
}
fn short_status(v: &View) -> (&'static str, Color32) {
    if v.blocked {
        return ("Unavailable", RED);
    }
    if v.interrupted {
        return ("Recovery needed", ORANGE);
    }
    if v.stopping {
        return ("Stopping", ORANGE);
    }
    if v.retry.is_some() {
        return ("Restart scheduled", ORANGE);
    }
    match v.link {
        Link::Checking => ("Checking install", MUTED),
        Link::Offline if !v.install.present => ("Not installed", MUTED),
        Link::Offline => ("Offline", MUTED),
        Link::Starting => ("Starting", BLUE),
        Link::Loading => ("Loading world", BLUE),
        Link::Unreachable => ("Process online", ORANGE),
        Link::Unverified => ("Check endpoint", ORANGE),
        Link::NeedsPin => ("Verify certificate", ORANGE),
        Link::Untrusted => ("Check certificate", RED),
        Link::TokenNeeded => ("Sign in to API", ORANGE),
        Link::TokenRejected => ("Check access", RED),
        Link::Connected if v.game.as_ref().and_then(|g| g.is_game_paused) == Some(true) => {
            ("World paused", BLUE)
        }
        Link::Connected if v.game.as_ref().and_then(|g| g.is_game_running) == Some(true) => {
            ("World online", GREEN)
        }
        Link::Connected => ("Server ready", GREEN),
    }
}

pub(super) fn status_strip(ui: &mut egui::Ui, v: &View) {
    let (title, ink) = short_status(v);
    let available = ui.available_width();
    let tiny = available < 465.;
    let (rect, resp) = ui.allocate_exact_size(
        vec2(available, if tiny { 25. } else { 30. }),
        Sense::hover(),
    );
    let painter = ui.painter_at(rect);
    let label_width = if tiny { 106. } else { 145. };
    let left = rect.left() + 4.;
    if !tiny {
        painter.text(
            pos2(left, rect.top() + 1.),
            Align2::LEFT_TOP,
            "SERVER STATUS",
            FontId::new(9., heading_font()),
            MUTED,
        );
    }
    painter.text(
        pos2(
            left,
            if tiny {
                rect.center().y
            } else {
                rect.bottom() - 1.
            },
        ),
        if tiny {
            Align2::LEFT_CENTER
        } else {
            Align2::LEFT_BOTTOM
        },
        title,
        FontId::new(if tiny { 12. } else { 14. }, heading_font()),
        ink,
    );
    let stages = milestones(v);
    let names = ["Installed", "Process", "Secure API", "World"];
    let start = rect.left() + label_width;
    let width = ((rect.right() - start - 18.) / 4.).clamp(1., 195.);
    let gap = 5.;
    for i in 0..4 {
        let x = start + i as f32 * (width + gap);
        let y = rect.top() + 5.;
        let amount = eased(ui.ctx(), ui.make_persistent_id(("rail", i)), stages[i]);
        let cell = egui::Rect::from_min_size(pos2(x, y), vec2(width, 4.));
        painter.rect_filled(
            cell,
            2.,
            LINE.lerp_to_gamma(if i == 3 { GREEN } else { BLUE }, amount),
        );
        if !tiny || width >= 43. {
            painter.text(
                pos2(x, y + 6.),
                Align2::LEFT_TOP,
                if tiny && i == 2 { "API" } else { names[i] },
                FontId::proportional(if tiny { 9.5 } else { 11. }),
                MUTED.lerp_to_gamma(TEXT, amount),
            );
        }
    }
    resp.on_hover_text("Live milestones: installation ready; local process detected; verified secure management endpoint; a loaded world reported by the server. An unlit segment is not confirmed.");
}

pub(super) fn enter_page(ui: &mut egui::Ui, page_name: &str, tab: u8) {
    let key = egui::Id::new("page-enter-timestamp");
    let now = ui.input(|i| i.time);
    let start = ui.ctx().data_mut(|d| {
        if let Some((p, t, start)) = d.get_temp::<(String, u8, f64)>(key)
            && p == page_name
            && t == tab
        {
            return start;
        }
        d.insert_temp(key, (page_name.to_owned(), tab, now));
        now
    });
    let duration = ui.ctx().style().animation_time as f64;
    if duration > 0. && now - start < duration {
        let t = ((now - start) / duration).clamp(0., 1.) as f32;
        ui.multiply_opacity(0.72 + 0.28 * t * t * (3. - 2. * t));
        ui.ctx().request_repaint();
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn no_false_online_world_in_status() {
        let mut v = View::default();
        assert_eq!(milestones(&v), [false; 4]);
        v.link = Link::TokenNeeded;
        assert!(milestones(&v)[2] && !milestones(&v)[3]);
        v.link = Link::Connected;
        assert!(!milestones(&v)[3]);
        v.game = Some(crate::api::GameState {
            is_game_running: Some(true),
            ..Default::default()
        });
        assert!(milestones(&v)[3]);
        v.link = Link::Loading;
        assert!(!milestones(&v)[3]);
    }
}
