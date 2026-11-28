use super::*;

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
