// The in-headset dashboard: TOGGLES + status only. Detailed value editing
// (brightness levels, whitelists, OSC, schedule times) lives in the desktop app.
//
// Three composition layers laid out from one anchor, like Monadeck's dashboard:
//  - the rail (left): page navigation;
//  - the main panel: Home (Sleep Mode + live status), Automations (feature
//    switches), Detection (motion sleep detection + sleep-pose calibration),
//    About (controls reference);
//  - the status bar (bottom): engine link, VRChat world, phase, clock, close.
use egui::{Align2, Color32, CornerRadius, FontId, Pos2, Rect, Sense, Stroke, StrokeKind};
use egui_phosphor::regular as icons;
use nemurixr_core::config::{Config, ProfileIcon, Sensitivity};
use nemurixr_core::{SleepPhase, State};

use super::widgets::{self as w, Tone};
use crate::theme;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Page {
    Home,
    Automations,
    Detection,
    About,
}

pub enum MenuAction {
    None,
    SetPhase(SleepPhase),
    /// Begin the capture countdown for a new sleep pose.
    CapturePose,
    /// Forget all calibrated sleep poses.
    ClearPoses,
    /// Copy night profile `i` into the live settings.
    ApplyProfile(usize),
}

/// The glyph a profile icon shows as.
pub fn profile_glyph(icon: ProfileIcon) -> &'static str {
    match icon {
        ProfileIcon::House => icons::HOUSE,
        ProfileIcon::Users => icons::USERS_THREE,
        ProfileIcon::Star => icons::STAR,
        ProfileIcon::Heart => icons::HEART,
        ProfileIcon::Lock => icons::LOCK,
        ProfileIcon::Moon => icons::MOON,
    }
}

/// UI state that outlives a frame.
pub struct UiState {
    pub page: Page,
    /// The page the main panel last drew, and when (its clock) it switched —
    /// drives the view fade. The rail changes `page`; the main panel notices.
    shown_page: Page,
    page_at: f64,
    /// "Clear all poses" is armed until this time (second tap confirms).
    clear_armed_until: f64,
    /// The status bar's close button was tapped.
    pub close_request: bool,
}

impl UiState {
    pub fn new() -> Self {
        Self { page: Page::Home, shown_page: Page::Home, page_at: f64::MIN, clear_armed_until: f64::MIN, close_request: false }
    }

    /// Back to Home with nothing armed — called when the dashboard is summoned.
    pub fn reset(&mut self) {
        *self = Self::new();
    }
}

/// What the panels show this frame (read-only).
pub struct Snapshot<'a> {
    pub phase: SleepPhase,
    /// The desktop-hosted engine is reachable.
    pub connected: bool,
    pub clock: &'a str,
    /// Local hour (0–23), for the greeting.
    pub hour: u32,
    pub state: &'a State,
    /// A sleep-pose capture is counting down: (whole seconds left, fraction left).
    pub capture: Option<(u32, f32)>,
    /// Summon fade: 1 → 0 over the first moments after the dashboard appears.
    pub fade_in: f32,
    /// Panel surface opacity (glass).
    pub alpha: u8,
}

fn surface(alpha: u8, c: Color32) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), alpha)
}

/// The rounded floating surface every dashboard panel sits on.
fn shell(alpha: u8, fill: Color32, radius: u8, margin: egui::Margin) -> egui::Frame {
    egui::Frame::default()
        .fill(surface(alpha, fill))
        .stroke(Stroke::new(1.0f32, theme::alpha(Color32::WHITE, 0.07)))
        .corner_radius(radius)
        .outer_margin(2)
        .inner_margin(margin)
}

// --- main panel ------------------------------------------------------------------

/// Build the main panel. Toggles mutate `cfg`; `changed` is set if any did.
pub fn build_main(ctx: &egui::Context, st: &mut UiState, snap: &Snapshot, cfg: &mut Config, changed: &mut bool) -> MenuAction {
    let mut action = MenuAction::None;
    let now = ctx.input(|i| i.time);
    if st.shown_page != st.page {
        st.shown_page = st.page;
        st.page_at = now;
    }
    // The page eases in: fades up while settling a few points into place.
    let view_t = (((now - st.page_at) / 0.2) as f32).clamp(0.0, 1.0);
    let view_t = 1.0 - (1.0 - view_t).powi(3);

    egui::CentralPanel::default().frame(egui::Frame::NONE).show(ctx, |ui| {
        ui.set_opacity(1.0 - snap.fade_in);
        shell(snap.alpha, theme::SURFACE, 28, egui::Margin::same(26)).show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            ui.set_opacity((1.0 - snap.fade_in) * view_t);
            ui.add_space((1.0 - view_t) * 10.0);
            match st.page {
                Page::Home => home(ui, snap, cfg, &mut action),
                Page::Automations => automations(ui, snap, cfg, changed),
                Page::Detection => detection(ui, st, snap, cfg, changed, &mut action),
                Page::About => about(ui, snap),
            }
        });
    });
    action
}

fn greeting(hour: u32) -> &'static str {
    match hour {
        5..=11 => "Good morning",
        12..=17 => "Good afternoon",
        18..=21 => "Good evening",
        _ => "Good night",
    }
}

fn home(ui: &mut egui::Ui, snap: &Snapshot, cfg: &Config, action: &mut MenuAction) {
    let sub = match snap.phase {
        _ if !snap.connected => "The desktop app isn't running.",
        SleepPhase::Awake => "Sleep mode is off.",
        SleepPhase::Prepare => "Winding down — getting ready to sleep.",
        SleepPhase::Sleep => "Sleep mode is on. Sweet dreams.",
    };
    ui.label(egui::RichText::new(greeting(snap.hour)).size(28.0).strong().color(Color32::WHITE));
    ui.add_space(-6.0);
    ui.label(egui::RichText::new(sub).size(14.5).color(theme::ON_SURFACE_VAR));
    ui.add_space(6.0);

    // The big card turns sleep on (from Awake or Prepare); only an active sleep
    // toggles back to Awake.
    if sleep_hero(ui, snap.phase, snap.connected) {
        let target = if snap.phase == SleepPhase::Sleep { SleepPhase::Awake } else { SleepPhase::Sleep };
        *action = MenuAction::SetPhase(target);
    }

    // Prepare-to-sleep (lit while preparing); tapping it again wakes.
    let preparing = snap.phase == SleepPhase::Prepare;
    let (label, sub, tone) = if preparing {
        ("Preparing to sleep", "Tap to cancel and stay awake", Tone::Active(theme::DUSK))
    } else {
        ("Prepare to sleep", "Wind down first: dim the headset, run your pre-sleep automations", Tone::Neutral)
    };
    let size = egui::vec2(ui.available_width(), 62.0);
    if w::wide_button(ui, size, icons::BED, label, sub, tone, snap.connected).clicked() {
        *action = MenuAction::SetPhase(if preparing { SleepPhase::Awake } else { SleepPhase::Prepare });
    }

    ui.add_space(6.0);
    if !snap.connected {
        offline_card(ui);
        return;
    }
    if !cfg.profiles.is_empty() {
        tonight_row(ui, cfg, action);
        ui.add_space(6.0);
    }
    w::section_label(ui, "Right now");
    status_grid(ui, snap.state, cfg);
}

/// Tonight's night profile: one chip per profile, the one matching the live
/// settings lit. A tap copies that profile in.
fn tonight_row(ui: &mut egui::Ui, cfg: &Config, action: &mut MenuAction) {
    let active = cfg.active_profile();
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
        let (rect, _) = ui.allocate_exact_size(egui::vec2(72.0, 44.0), Sense::hover());
        let label = if active.is_some() { "TONIGHT" } else { "CUSTOM" };
        ui.painter().text(Pos2::new(rect.left(), rect.center().y - 8.0), Align2::LEFT_CENTER, label, FontId::proportional(12.0), theme::ON_SURFACE_VAR);
        ui.painter().text(Pos2::new(rect.left(), rect.center().y + 9.0), Align2::LEFT_CENTER, "profile", FontId::proportional(12.0), theme::alpha(theme::ON_SURFACE_VAR, 0.6));
        for (i, p) in cfg.profiles.iter().enumerate() {
            if w::choice_chip(ui, profile_glyph(p.icon), &p.name, active == Some(i), true).clicked() && active != Some(i) {
                *action = MenuAction::ApplyProfile(i);
            }
        }
    });
}

/// The Sleep Mode hero: a night sky that deepens with the phase. Returns true on
/// click.
fn sleep_hero(ui: &mut egui::Ui, phase: SleepPhase, enabled: bool) -> bool {
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 170.0), sense);
    w::note_hover(ui, &resp);
    let h = if enabled { w::hover_t(ui, &resp) } else { 0.0 };
    let time = ui.input(|i| i.time) as f32;
    // 0 = awake, 1 = preparing, 2 = asleep — eased, so phases cross-fade.
    let target = match phase {
        SleepPhase::Awake => 0.0,
        SleepPhase::Prepare => 1.0,
        SleepPhase::Sleep => 2.0,
    };
    let t = ui.ctx().animate_value_with_time(resp.id.with("phase"), target, 0.45);
    let blend = |a: Color32, b: Color32, c: Color32| if t <= 1.0 { theme::mix(a, b, t) } else { theme::mix(b, c, t - 1.0) };
    let top = blend(Color32::from_rgb(50, 48, 76), Color32::from_rgb(64, 84, 162), Color32::from_rgb(108, 80, 204));
    let bottom = blend(Color32::from_rgb(32, 31, 50), Color32::from_rgb(34, 40, 92), Color32::from_rgb(46, 32, 108));
    let accent = blend(theme::DAY, theme::DUSK, Color32::WHITE);
    let dim = if enabled { 1.0 } else { 0.5 };

    let rect = rect.expand(h * 2.0);
    let p = ui.painter().with_clip_rect(rect);
    let lift = |c: Color32| theme::alpha(theme::mix(c, Color32::WHITE, h * 0.07), dim);
    w::gradient_rect(&p, rect, 24.0, lift(top), lift(bottom));
    p.rect_stroke(rect, CornerRadius::same(24), Stroke::new(1.0f32, theme::alpha(Color32::WHITE, 0.10 + 0.10 * h)), StrokeKind::Inside);

    // Stars come out as the night deepens (a fixed sky, each twinkling on its own).
    let night = (t / 2.0).clamp(0.0, 1.0) * dim;
    if night > 0.01 {
        let mut seed = 0x9e37_79b9u32;
        let mut rnd = || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) as f32 / (1u32 << 24) as f32
        };
        // Keep the sky clear of the disc, the text block and the action pill.
        let busy = [
            Rect::from_center_size(Pos2::new(rect.left() + 82.0, rect.center().y), egui::vec2(140.0, 140.0)),
            Rect::from_min_max(Pos2::new(rect.left() + 150.0, rect.center().y - 58.0), Pos2::new(rect.left() + 420.0, rect.center().y + 50.0)),
            Rect::from_min_max(Pos2::new(rect.right() - 170.0, rect.center().y - 30.0), Pos2::new(rect.right() - 18.0, rect.center().y + 30.0)),
        ];
        for _ in 0..56 {
            let (fx, fy, size, speed, phase_off) = (rnd(), rnd(), rnd(), rnd(), rnd());
            let pos = Pos2::new(rect.left() + 14.0 + fx * (rect.width() - 28.0), rect.top() + 10.0 + fy * (rect.height() - 20.0));
            if busy.iter().any(|b| b.contains(pos)) {
                continue;
            }
            let twinkle = 0.45 + 0.55 * (0.5 + 0.5 * (time * (0.5 + speed * 1.4) + phase_off * std::f32::consts::TAU).sin());
            p.circle_filled(pos, 0.7 + size * 1.1, theme::alpha(Color32::WHITE, 0.75 * night * twinkle));
        }
    }

    // The sun by day, the moon by night, in a softly glowing disc.
    let disc = Pos2::new(rect.left() + 82.0, rect.center().y);
    for (r, a) in [(62.0, 0.05), (50.0, 0.07), (39.0, 0.10)] {
        p.circle_filled(disc, r, theme::alpha(accent, a * dim));
    }
    let glyph = if t < 0.5 { icons::SUN } else if t < 1.5 { icons::MOON_STARS } else { icons::MOON };
    p.text(disc, Align2::CENTER_CENTER, glyph, FontId::proportional(50.0), theme::alpha(accent, dim));

    let tx = rect.left() + 162.0;
    let (title, hint) = match phase {
        _ if !enabled => ("Unavailable", "Open NemuriXR on your desktop"),
        SleepPhase::Awake => ("Awake", "Tap when you're ready to sleep"),
        SleepPhase::Prepare => ("Winding down", "Tap to go to sleep now"),
        SleepPhase::Sleep => ("Sleeping", "Tap to wake up"),
    };
    p.text(Pos2::new(tx, rect.center().y - 44.0), Align2::LEFT_CENTER, "SLEEP MODE", FontId::proportional(12.5), theme::alpha(Color32::WHITE, 0.62 * dim));
    p.text(Pos2::new(tx, rect.center().y - 8.0), Align2::LEFT_CENTER, title, FontId::proportional(38.0), theme::alpha(Color32::WHITE, dim));
    p.text(Pos2::new(tx, rect.center().y + 34.0), Align2::LEFT_CENTER, hint, FontId::proportional(14.5), theme::alpha(Color32::WHITE, 0.72 * dim));

    // What a tap does, as a pill on the right.
    if enabled {
        let (pg, pl) = if phase == SleepPhase::Sleep { (icons::SUN_HORIZON, "Wake up") } else { (icons::MOON, "Sleep") };
        let g = ui.fonts(|f| f.layout_no_wrap(format!("{pg}  {pl}"), FontId::proportional(16.0), Color32::WHITE));
        let pill = Rect::from_center_size(Pos2::new(rect.right() - 30.0 - (g.size().x + 36.0) / 2.0, rect.center().y), g.size() + egui::vec2(36.0, 22.0));
        p.rect_filled(pill, CornerRadius::same((pill.height() / 2.0) as u8), theme::alpha(Color32::WHITE, 0.13 + 0.12 * h));
        p.rect_stroke(pill, CornerRadius::same((pill.height() / 2.0) as u8), Stroke::new(1.0f32, theme::alpha(Color32::WHITE, 0.18)), StrokeKind::Inside);
        p.galley(pill.min + egui::vec2(18.0, 11.0), g, Color32::WHITE);
    }
    resp.clicked()
}

fn offline_card(ui: &mut egui::Ui) {
    egui::Frame::default()
        .fill(theme::alpha(theme::WARN, 0.08))
        .stroke(Stroke::new(1.0f32, theme::alpha(theme::WARN, 0.35)))
        .corner_radius(18)
        .inner_margin(egui::Margin::symmetric(20, 18))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(icons::PLUGS).size(34.0).color(theme::WARN));
                ui.add_space(8.0);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 4.0;
                    ui.label(egui::RichText::new("Desktop app offline").size(18.0).strong().color(Color32::WHITE));
                    ui.label(
                        egui::RichText::new("NemuriXR's automations run in the desktop app — this overlay is its remote. Open NemuriXR on your desktop (it can stay in the tray) and this menu reconnects by itself.")
                            .size(13.5)
                            .color(theme::ON_SURFACE_VAR),
                    );
                });
            });
        });
}

fn status_grid(ui: &mut egui::Ui, state: &State, cfg: &Config) {
    let gap = 10.0;
    // Two rows sharing whatever height the page has left (the Tonight row above
    // may or may not be there).
    let tile_h = ((ui.available_height() - gap) / 2.0).clamp(62.0, 80.0);
    let size = egui::vec2((ui.available_width() - gap) / 2.0, tile_h);

    let (world, players, world_accent) = match &state.vrchat_world {
        Some(name) => {
            let n = state.player_count;
            let who = if n <= 1 { "Just you".to_string() } else { format!("{n} players") };
            (name.clone(), who, Some(theme::DUSK))
        }
        None => ("Not in a world".to_string(), String::new(), None),
    };

    let mut plan = Vec::new();
    if cfg.sleep.schedule_enabled {
        plan.push(format!("Sleep {}", cfg.sleep.sleep_at));
    }
    if cfg.sleep.wake.enabled {
        // The alarm rides along as a glyph, so the tile reads in one line.
        let bell = if cfg.sleep.wake.alarm_enabled { format!("  {}", icons::ALARM) } else { String::new() };
        plan.push(format!("Wake {}{bell}", cfg.sleep.wake_at));
    }
    let scheduled = !plan.is_empty();
    let plan_value = if scheduled { plan.join("  ·  ") } else { "Off".to_string() };

    let s = &cfg.sleep;
    let (det_value, det_detail) = if s.detection_enabled {
        let poses = match s.detection_poses.len() {
            0 => "Any posture".to_string(),
            1 => "1 pose calibrated".to_string(),
            n => format!("{n} poses calibrated"),
        };
        (format!("After {} min still", s.detection_minutes), poses)
    } else {
        ("Off".to_string(), String::new())
    };

    let (hmd_value, hmd_detail, hmd_accent) = match &state.brightness_backend {
        Some(b) if cfg.brightness.enabled => (b.clone(), format!("{}% asleep", cfg.brightness.on_sleep.brightness), Some(theme::DAY)),
        Some(b) => (b.clone(), "Not dimming".to_string(), None),
        None => ("No brightness control".to_string(), String::new(), None),
    };

    ui.spacing_mut().item_spacing = egui::vec2(gap, gap);
    ui.horizontal(|ui| {
        w::status_tile(ui, size, icons::GLOBE_HEMISPHERE_WEST, "VRChat", &world, &players, world_accent);
        w::status_tile(ui, size, icons::CLOCK_COUNTDOWN, "Schedule", &plan_value, "", scheduled.then_some(theme::PRIMARY));
    });
    ui.horizontal(|ui| {
        w::status_tile(ui, size, icons::PERSON_SIMPLE_TAI_CHI, "Sleep detection", &det_value, &det_detail, s.detection_enabled.then_some(theme::PRIMARY));
        w::status_tile(ui, size, icons::SUN_DIM, "Headset", &hmd_value, &hmd_detail, hmd_accent);
    });
}

/// A one-line strip shown atop the editing pages while the engine is away.
fn offline_strip(ui: &mut egui::Ui) {
    egui::Frame::default()
        .fill(theme::alpha(theme::WARN, 0.10))
        .corner_radius(12)
        .inner_margin(egui::Margin::symmetric(14, 9))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(egui::RichText::new(format!("{}  Desktop app offline — changes can't be saved right now", icons::PLUGS)).size(14.0).color(theme::WARN));
        });
}

fn automations(ui: &mut egui::Ui, snap: &Snapshot, cfg: &mut Config, changed: &mut bool) {
    w::page_header(ui, icons::SLIDERS_HORIZONTAL, "Automations", "Switch features on and off here — fine-tune them in the desktop app.");
    if !snap.connected {
        offline_strip(ui);
    }
    let gap = 12.0;
    // Three rows sharing whatever height the page has left.
    let tile_h = ((ui.available_height() - 2.0 * gap) / 3.0).clamp(104.0, 140.0);
    let size = egui::vec2((ui.available_width() - gap) / 2.0, tile_h);
    let on = snap.connected;
    ui.spacing_mut().item_spacing = egui::vec2(gap, gap);
    ui.horizontal(|ui| {
        *changed |= w::toggle_tile(ui, size, icons::PERSON_SIMPLE_TAI_CHI, "Sleep Detection", "Sleep when you stay still", &mut cfg.sleep.detection_enabled, on);
        *changed |= w::toggle_tile(ui, size, icons::SUN_DIM, "Brightness", "Dim the headset as you sleep", &mut cfg.brightness.enabled, on);
    });
    ui.horizontal(|ui| {
        *changed |= w::toggle_tile(ui, size, icons::PERSON_ARMS_SPREAD, "Sleeping Pose", "Lay your avatar down with you", &mut cfg.vrchat.sleeping_pose.enabled, on);
        *changed |= w::toggle_tile(ui, size, icons::ENVELOPE_OPEN, "Auto-Accept Invites", "Accept invite requests for you", &mut cfg.vrchat.auto_accept.enabled, on);
    });
    ui.horizontal(|ui| {
        *changed |= w::toggle_tile(ui, size, icons::BELL, "Join Notifications", "A sound when players come and go", &mut cfg.vrchat.join_notifications.enabled, on);
        *changed |= w::toggle_tile(ui, size, icons::USERS_THREE, "Status Automations", "Set your status by player count", &mut cfg.vrchat.status_automations.enabled, on);
    });
}

/// Motion sleep detection + the in-headset sleep-pose calibration. Capturing a
/// pose records how your head is tilted (relative to gravity) while you lie the
/// way you sleep, so detection only arms in that posture. With none saved,
/// stillness alone arms it.
fn detection(ui: &mut egui::Ui, st: &mut UiState, snap: &Snapshot, cfg: &mut Config, changed: &mut bool, action: &mut MenuAction) {
    if let Some((secs, frac)) = snap.capture {
        capture_countdown(ui, secs, frac);
        return;
    }
    w::page_header(ui, icons::PERSON_SIMPLE_TAI_CHI, "Sleep detection", "Falls asleep with you: stay still long enough and sleep mode turns on.");
    if !snap.connected {
        offline_strip(ui);
    }

    w::card(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 8.0;
        *changed |= w::switch_row(ui, "Detect when I fall asleep", "A 30-second countdown you can cancel comes first", &mut cfg.sleep.detection_enabled, snap.connected);
        w::divider(ui);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
            let s = &cfg.sleep;
            w::chip(ui, icons::TIMER, &format!("{} min still", s.detection_minutes));
            let sens = match s.detection_sensitivity {
                Sensitivity::Low => "Low sensitivity",
                Sensitivity::Medium => "Medium sensitivity",
                Sensitivity::High => "High sensitivity",
            };
            w::chip(ui, icons::GAUGE, sens);
            if s.detection_always || s.detect_start.is_empty() || s.detect_end.is_empty() {
                w::chip(ui, icons::CLOCK, "Any time of day");
            } else {
                w::chip(ui, icons::CLOCK, &format!("{} – {}", s.detect_start, s.detect_end));
            }
        });
        ui.add_space(2.0);
    });

    ui.add_space(4.0);
    w::section_label(ui, "Sleep poses");
    let count = cfg.sleep.detection_poses.len();
    w::card(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 8.0;
        ui.add_space(2.0);
        let blurb = if count == 0 {
            "No poses saved, so stillness alone triggers sleep. Lie down the way you sleep and capture it — detection then only arms in that posture."
        } else {
            "Detection only arms while you lie in one of these. Add one for every position you sleep in (back, side…)."
        };
        ui.label(egui::RichText::new(blurb).size(13.5).color(theme::ON_SURFACE_VAR));
        if count > 0 {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
                // Two rows' worth at most; the desktop app has the full list.
                const SHOWN: usize = 8;
                for pose in cfg.sleep.detection_poses.iter().take(SHOWN) {
                    w::chip(ui, icons::BED, &pose.name);
                }
                if count > SHOWN {
                    w::chip(ui, icons::PLUS_CIRCLE, &format!("{} more", count - SHOWN));
                }
            });
        }
        ui.add_space(2.0);
    });

    let now = ui.input(|i| i.time);
    let armed = now < st.clear_armed_until;
    let gap = 12.0;
    let size = egui::vec2((ui.available_width() - gap) / 2.0, 60.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        if w::wide_button(ui, size, icons::PLUS_CIRCLE, "Capture a pose", "5 seconds to settle in", Tone::Primary, snap.connected).clicked() {
            *action = MenuAction::CapturePose;
        }
        if count > 0 {
            // Two taps, so a stray laser click can't wipe a calibration.
            let (label, sub, tone) = if armed { ("Tap again to clear", "This forgets every pose", Tone::DangerArmed) } else { ("Clear all poses", "", Tone::Danger) };
            if w::wide_button(ui, size, icons::TRASH, label, sub, tone, snap.connected).clicked() {
                if armed {
                    st.clear_armed_until = f64::MIN;
                    *action = MenuAction::ClearPoses;
                } else {
                    st.clear_armed_until = now + 3.0;
                }
            }
        }
    });
}

/// Counting down to a pose capture — time to settle into position.
fn capture_countdown(ui: &mut egui::Ui, secs: u32, frac: f32) {
    let rect = ui.available_rect_before_wrap();
    ui.allocate_rect(rect, Sense::hover());
    let p = ui.painter();
    let c = Pos2::new(rect.center().x, rect.center().y - 34.0);
    w::ring(p, c, 104.0, 13.0, frac, theme::PRIMARY);
    p.text(c, Align2::CENTER_CENTER, format!("{secs}"), FontId::proportional(92.0), Color32::WHITE);
    p.text(Pos2::new(c.x, c.y + 150.0), Align2::CENTER_CENTER, "Get into your sleeping position", FontId::proportional(24.0), Color32::WHITE);
    p.text(Pos2::new(c.x, c.y + 182.0), Align2::CENTER_CENTER, "Hold still — the menu follows you, and a buzz confirms the capture", FontId::proportional(14.5), theme::ON_SURFACE_VAR);
}

fn about(ui: &mut egui::Ui, snap: &Snapshot) {
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(64.0, 64.0), Sense::hover());
        let p = ui.painter();
        w::gradient_rect(p, rect, 20.0, Color32::from_rgb(120, 92, 214), Color32::from_rgb(58, 42, 130));
        p.text(rect.center(), Align2::CENTER_CENTER, icons::MOON_STARS, FontId::proportional(36.0), Color32::WHITE);
        ui.add_space(8.0);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                ui.label(egui::RichText::new("Nemuri").size(30.0).strong().color(Color32::WHITE));
                ui.label(egui::RichText::new("XR").size(30.0).strong().color(theme::PRIMARY));
            });
            let link = if snap.connected { "connected to the desktop app" } else { "desktop app offline" };
            ui.label(egui::RichText::new(format!("v{}  ·  in-headset remote  ·  {link}", env!("CARGO_PKG_VERSION"))).size(13.5).color(theme::ON_SURFACE_VAR));
        });
    });
    ui.add_space(6.0);

    w::section_label(ui, "Controls");
    w::card(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        for (keys, what) in [
            ("Double-tap A (right hand)", "open or close this menu, centred in front of you"),
            ("Trigger", "select whatever the laser is on"),
            ("Grip", "grab the menu and move it"),
            ("Trigger · A · B", "cancel the going-to-sleep countdown (so does moving your head)"),
            ("Stop alarm button", "silences the wake-up alarm — it follows your gaze while ringing"),
        ] {
            w::key_row(ui, keys, what);
        }
    });

    ui.add_space(4.0);
    w::section_label(ui, "Where things live");
    w::card(ui, |ui| {
        ui.add_space(2.0);
        ui.label(
            egui::RichText::new("This menu holds the switches you reach for in the headset. Brightness levels, schedules, the wake-up alarm, VRChat and OSC settings live in the NemuriXR desktop app, which also runs every automation — keep it open (the tray is fine).")
                .size(13.5)
                .color(theme::ON_SURFACE_VAR),
        );
        ui.add_space(2.0);
    });
}

// --- rail ------------------------------------------------------------------------

/// The left floating nav rail (its own composition layer).
pub fn build_rail(ctx: &egui::Context, st: &mut UiState, snap: &Snapshot) {
    egui::CentralPanel::default().frame(egui::Frame::NONE).show(ctx, |ui| {
        ui.set_opacity(1.0 - snap.fade_in);
        shell(snap.alpha, theme::SURFACE_DIM, 24, egui::Margin::symmetric(0, 14)).show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            ui.vertical_centered(|ui| {
                ui.spacing_mut().item_spacing.y = 8.0;
                // The brand mark.
                let (rect, _) = ui.allocate_exact_size(egui::vec2(52.0, 46.0), Sense::hover());
                ui.painter().text(rect.center(), Align2::CENTER_CENTER, icons::MOON_STARS, FontId::proportional(30.0), theme::PRIMARY);
                let (line, _) = ui.allocate_exact_size(egui::vec2(30.0, 9.0), Sense::hover());
                ui.painter().hline(line.x_range(), line.center().y, Stroke::new(1.0f32, theme::alpha(Color32::WHITE, 0.10)));

                for (glyph, page) in [(icons::HOUSE, Page::Home), (icons::SLIDERS_HORIZONTAL, Page::Automations), (icons::PERSON_SIMPLE_TAI_CHI, Page::Detection)] {
                    if w::icon_button(ui, 54.0, glyph, st.page == page).clicked() {
                        st.page = page;
                    }
                }
                // About pinned to the bottom (one 54 pt button + the shell's margin).
                let rest = ui.available_height();
                ui.add_space((rest - 54.0 - 8.0).max(0.0));
                if w::icon_button(ui, 54.0, icons::INFO, st.page == Page::About).clicked() {
                    st.page = Page::About;
                }
            });
        });
    });
}

// --- status bar --------------------------------------------------------------------

/// The bottom floating bar (its own layer): engine link · VRChat world · phase ·
/// clock · close.
pub fn build_bottom(ctx: &egui::Context, st: &mut UiState, snap: &Snapshot) {
    egui::CentralPanel::default().frame(egui::Frame::NONE).show(ctx, |ui| {
        ui.set_opacity(1.0 - snap.fade_in);
        shell(snap.alpha, theme::SURFACE_DIM, 24, egui::Margin::symmetric(16, 0)).show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            let rect = ui.max_rect();
            let cy = rect.center().y;
            let p = ui.painter().clone();

            // Left: the link to the desktop-hosted engine.
            let (dot, text) = if snap.connected { (theme::OK, "Connected") } else { (theme::WARN, "Desktop app offline") };
            p.circle_filled(Pos2::new(rect.left() + 12.0, cy), 9.0, theme::alpha(dot, 0.22));
            p.circle_filled(Pos2::new(rect.left() + 12.0, cy), 4.5, dot);
            let link = p.text(Pos2::new(rect.left() + 30.0, cy), Align2::LEFT_CENTER, text, FontId::proportional(15.0), theme::ON_SURFACE);

            // Right: close · clock · phase (laid out right-to-left).
            let close = Rect::from_center_size(Pos2::new(rect.right() - 24.0, cy), egui::vec2(48.0, 48.0));
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(close));
            if w::icon_button(&mut child, 48.0, icons::X, false).clicked() {
                st.close_request = true;
            }
            let clock = p.text(Pos2::new(close.left() - 14.0, cy), Align2::RIGHT_CENTER, snap.clock, FontId::proportional(24.0), Color32::WHITE);
            let accent = theme::phase_accent(snap.phase);
            let (glyph, label) = match snap.phase {
                SleepPhase::Awake => (icons::SUN, "Awake"),
                SleepPhase::Prepare => (icons::MOON_STARS, "Winding down"),
                SleepPhase::Sleep => (icons::MOON, "Sleeping"),
            };
            let g = ui.fonts(|f| f.layout_no_wrap(format!("{glyph}  {label}"), FontId::proportional(14.5), accent));
            let pill = Rect::from_min_size(Pos2::new(clock.left() - 18.0 - g.size().x - 28.0, cy - 17.0), egui::vec2(g.size().x + 28.0, 34.0));
            p.rect_filled(pill, CornerRadius::same(17), theme::alpha(accent, 0.14));
            p.galley(Pos2::new(pill.left() + 14.0, cy - g.size().y / 2.0), g, accent);

            // Middle: where you are in VRChat, in whatever room is left.
            // The world name gives way to an ellipsis; the player count never does.
            if let Some(world) = &snap.state.vrchat_world {
                let (lo, hi) = (link.right() + 22.0, pill.left() - 22.0);
                let count = ui.fonts(|f| f.layout_no_wrap(format!("{}  {}", icons::USERS_THREE, snap.state.player_count), FontId::proportional(14.5), theme::ON_SURFACE_VAR));
                let room = hi - lo - count.size().x - 16.0;
                if room > 90.0 {
                    let name = w::fit_text(ui, &format!("{}  {world}", icons::GLOBE_HEMISPHERE_WEST), 14.5, theme::ON_SURFACE_VAR, room);
                    let x = (lo + hi - (name.size().x + 16.0 + count.size().x)) / 2.0;
                    p.galley(Pos2::new(x + name.size().x + 16.0, cy - count.size().y / 2.0), count, Color32::WHITE);
                    p.galley(Pos2::new(x, cy - name.size().y / 2.0), name, Color32::WHITE);
                }
            }
        });
    });
}
