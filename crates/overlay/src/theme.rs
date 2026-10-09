// Visual theme. Structure (surface ladder, radii, type scale) is shared with
// Monadeck's overlay so the two read as one family in the headset; the skin is
// NemuriXR's own — the desktop app's iris accent over deep night-indigo
// surfaces — so you can tell at a glance whose panel you're pointing at.
use egui::Color32;

use nemurixr_core::SleepPhase;

/// Brand accent: the desktop app's iris (`hsl(258 80% 72%)`), lifted a touch so
/// it holds up through the headset's lenses.
pub const PRIMARY: Color32 = Color32::from_rgb(168, 138, 246);
/// A deeper iris for filled surfaces that carry white text.
pub const PRIMARY_DEEP: Color32 = Color32::from_rgb(98, 72, 190);
/// Ink for text/icons sitting on a PRIMARY fill.
pub const ON_PRIMARY: Color32 = Color32::from_rgb(16, 13, 30);

pub const SURFACE: Color32 = Color32::from_rgb(17, 17, 27);
pub const SURFACE_DIM: Color32 = Color32::from_rgb(13, 13, 21);
pub const SURFACE_CONTAINER: Color32 = Color32::from_rgb(27, 27, 41);
pub const SURFACE_CONTAINER_HIGH: Color32 = Color32::from_rgb(40, 40, 58);
pub const HOVER: Color32 = Color32::from_rgb(52, 50, 78);
pub const OUTLINE: Color32 = Color32::from_rgb(50, 50, 72);
pub const ON_SURFACE: Color32 = Color32::from_rgb(232, 230, 242);
pub const ON_SURFACE_VAR: Color32 = Color32::from_rgb(164, 166, 190);

pub const OK: Color32 = Color32::from_rgb(112, 222, 158);
pub const WARN: Color32 = Color32::from_rgb(255, 192, 96);
pub const DANGER: Color32 = Color32::from_rgb(236, 94, 104);
/// Daylight: the Awake phase, and the wake-up alarm's sunrise.
pub const DAY: Color32 = Color32::from_rgb(255, 196, 108);
/// Dusk: the Prepare phase.
pub const DUSK: Color32 = Color32::from_rgb(122, 156, 246);

/// The accent a sleep phase is shown in.
pub fn phase_accent(phase: SleepPhase) -> Color32 {
    match phase {
        SleepPhase::Awake => DAY,
        SleepPhase::Prepare => DUSK,
        SleepPhase::Sleep => PRIMARY,
    }
}

/// `c` at opacity `a` (0..1), premultiplied the way egui wants it.
pub fn alpha(c: Color32, a: f32) -> Color32 {
    c.gamma_multiply(a.clamp(0.0, 1.0))
}

/// Blend `a` toward `b` by `t` (0 keeps `a`).
pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgba_premultiplied(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()), l(a.a(), b.a()))
}

pub fn apply_style(ctx: &egui::Context) {
    use egui::{CornerRadius, FontFamily, FontId, Stroke, TextStyle};
    let mut style = (*ctx.style()).clone();
    let mut v = egui::Visuals::dark();
    v.panel_fill = SURFACE;
    v.window_fill = SURFACE_CONTAINER;
    v.faint_bg_color = SURFACE_CONTAINER;
    v.extreme_bg_color = SURFACE_DIM;
    v.override_text_color = Some(ON_SURFACE);
    v.selection.bg_fill = PRIMARY_DEEP;
    v.selection.stroke = Stroke::new(1.0f32, PRIMARY);
    v.hyperlink_color = PRIMARY;
    v.widgets.noninteractive.bg_fill = SURFACE;
    v.widgets.inactive.bg_fill = SURFACE_CONTAINER_HIGH;
    v.widgets.inactive.weak_bg_fill = SURFACE_CONTAINER_HIGH;
    v.widgets.hovered.bg_fill = HOVER;
    v.widgets.hovered.weak_bg_fill = HOVER;
    v.widgets.hovered.fg_stroke = Stroke::new(1.0f32, Color32::WHITE);
    v.widgets.active.bg_fill = PRIMARY;
    v.widgets.active.weak_bg_fill = PRIMARY;
    // NOTE: `RichText::strong()` takes this colour, so a strong label without an
    // explicit `.color(..)` renders in ink — always colour headings explicitly.
    v.widgets.active.fg_stroke = Stroke::new(1.0f32, ON_PRIMARY);
    for w in [
        &mut v.widgets.noninteractive,
        &mut v.widgets.inactive,
        &mut v.widgets.hovered,
        &mut v.widgets.active,
        &mut v.widgets.open,
    ] {
        w.corner_radius = CornerRadius::same(12);
        w.bg_stroke = Stroke::NONE;
    }
    style.visuals = v;
    style.spacing.item_spacing = egui::vec2(10.0, 12.0);
    style.spacing.button_padding = egui::vec2(14.0, 9.0);
    style.spacing.interact_size.y = 30.0;
    // Plain text is never selectable in VR: otherwise every label senses clicks
    // (text selection) and steals the laser from the row behind it.
    style.interaction.selectable_labels = false;
    style.text_styles.insert(TextStyle::Heading, FontId::new(26.0, FontFamily::Proportional));
    style.text_styles.insert(TextStyle::Body, FontId::new(17.0, FontFamily::Proportional));
    style.text_styles.insert(TextStyle::Button, FontId::new(17.0, FontFamily::Proportional));
    style.text_styles.insert(TextStyle::Small, FontId::new(13.0, FontFamily::Proportional));
    ctx.set_style(style);
}
