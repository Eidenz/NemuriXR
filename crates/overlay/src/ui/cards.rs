// The cards that pop up on their own, outside the dashboard: the cancelable
// going-to-sleep countdown and the ringing wake-up alarm. Each is its own
// composition layer cleared to transparent, so the rounded card is all you see.
use egui::{Align2, Color32, CornerRadius, FontId, Pos2, Rect, Sense, Stroke, StrokeKind};
use egui_phosphor::regular as icons;

use super::widgets as w;
use crate::theme;

/// The whole panel as a canvas to paint a card onto. (A `CentralPanel`, not an
/// `Area`: an Area spends its first frame on a hidden sizing pass, and these
/// cards pop up on their own — every frame counts.)
fn canvas(ctx: &egui::Context, add: impl FnOnce(&mut egui::Ui, Rect)) {
    egui::CentralPanel::default().frame(egui::Frame::NONE).show(ctx, |ui| {
        let rect = ctx.screen_rect().shrink(3.0);
        add(ui, rect);
    });
}

/// The cancelable auto-sleep countdown, shown when stillness is detected. Any
/// head movement or controller input cancels it (handled by the caller). `frac`
/// is the share of the countdown left (1 → 0); `alpha` the card's opacity.
pub fn build_countdown(ctx: &egui::Context, secs: u32, frac: f32, alpha: u8) {
    canvas(ctx, |ui, rect| {
        let p = ui.painter();
        let a = alpha as f32 / 255.0;
        w::gradient_rect(p, rect, 30.0, theme::alpha(Color32::from_rgb(40, 32, 84), a), theme::alpha(Color32::from_rgb(19, 17, 36), a));
        p.rect_stroke(rect, CornerRadius::same(30), Stroke::new(1.0f32, theme::alpha(theme::PRIMARY, 0.35)), StrokeKind::Inside);

        // The ring drains as the seconds run out.
        let c = Pos2::new(rect.left() + 118.0, rect.center().y);
        w::ring(p, c, 76.0, 11.0, frac, theme::PRIMARY);
        p.text(c, Align2::CENTER_CENTER, format!("{secs}"), FontId::proportional(64.0), Color32::WHITE);

        let tx = rect.left() + 226.0;
        let text_w = rect.right() - 26.0 - tx;
        let mut hint = egui::text::LayoutJob::simple(
            "You've been still for a while. Move your head or press a button to stay awake.".to_owned(),
            FontId::proportional(14.5),
            theme::ON_SURFACE_VAR,
            text_w,
        );
        hint.wrap = egui::text::TextWrapping { max_width: text_w, max_rows: 3, ..Default::default() };
        let hint = ui.fonts(|f| f.layout_job(hint));
        let block_h = 34.0 + 38.0 + hint.size().y;
        let top = rect.center().y - block_h / 2.0;
        p.text(Pos2::new(tx, top + 15.0), Align2::LEFT_CENTER, icons::MOON_STARS, FontId::proportional(30.0), theme::PRIMARY);
        p.text(Pos2::new(tx, top + 52.0), Align2::LEFT_CENTER, "Going to sleep", FontId::proportional(28.0), Color32::WHITE);
        p.galley(Pos2::new(tx, top + 74.0), hint, Color32::WHITE);
    });
}

/// The ringing wake-up alarm: a sunrise card with a big Stop button, shown in
/// front of you whenever the alarm goes off. Returns true on the frame Stop is
/// tapped.
pub fn build_alarm(ctx: &egui::Context, clock: &str, alpha: u8) -> bool {
    let mut stop = false;
    canvas(ctx, |ui, rect| {
        let time = ui.input(|i| i.time) as f32;
        let p = ui.painter().with_clip_rect(rect);
        let a = alpha as f32 / 255.0;
        w::gradient_rect(&p, rect, 32.0, theme::alpha(Color32::from_rgb(92, 56, 74), a), theme::alpha(Color32::from_rgb(24, 19, 36), a));
        p.rect_stroke(rect, CornerRadius::same(32), Stroke::new(1.0f32, theme::alpha(theme::DAY, 0.40)), StrokeKind::Inside);

        // Rings pulse out of the bell while it rings.
        let c = Pos2::new(rect.center().x, rect.top() + 84.0);
        for k in 0..3 {
            let t = (time * 0.55 + k as f32 / 3.0).fract();
            p.circle_stroke(c, 34.0 + t * 58.0, Stroke::new(2.5f32, theme::alpha(theme::DAY, (1.0 - t).powi(2) * 0.55)));
        }
        p.circle_filled(c, 40.0, theme::alpha(theme::DAY, 0.18));
        // The bell rocks a few degrees either way.
        let rock = (time * 9.0).sin() * 3.0;
        p.text(Pos2::new(c.x + rock, c.y), Align2::CENTER_CENTER, icons::ALARM, FontId::proportional(46.0), theme::DAY);

        p.text(Pos2::new(c.x, rect.top() + 168.0), Align2::CENTER_CENTER, clock, FontId::proportional(50.0), Color32::WHITE);
        p.text(Pos2::new(c.x, rect.top() + 208.0), Align2::CENTER_CENTER, "Good morning — time to wake up", FontId::proportional(16.0), theme::ON_SURFACE_VAR);

        let button = Rect::from_min_max(Pos2::new(rect.left() + 28.0, rect.bottom() - 28.0 - 92.0), Pos2::new(rect.right() - 28.0, rect.bottom() - 28.0));
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(button));
        stop = stop_button(&mut child, button.size());
    });
    stop
}

/// A large "Stop alarm" button. Returns true on click.
fn stop_button(ui: &mut egui::Ui, size: egui::Vec2) -> bool {
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    w::note_hover(ui, &resp);
    let h = w::hover_t(ui, &resp);
    let rect = rect.expand(h * 2.0);
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(24), theme::mix(theme::DANGER, Color32::WHITE, h * 0.14));
    p.text(rect.center(), Align2::CENTER_CENTER, format!("{}  Stop alarm", icons::STOP_CIRCLE), FontId::proportional(30.0), Color32::WHITE);
    resp.clicked()
}
