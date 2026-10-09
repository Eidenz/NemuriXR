//! Toasts: the floating event cards (auto-accepted invites, status changes, the
//! boot greeting), drawn on their own composition layer so they show whether or
//! not the dashboard is up. The model and the motion are Monadeck's, so the two
//! overlays' cards feel like one system:
//!
//! One card at a time, queued in arrival order, sitting just under the gaze. It
//! follows the head with a little drag rather than being glued to it, so a turn
//! of the head reads as the card catching up. A card unfolds from a thin accent
//! line — the line grows out from its centre, then the card opens up and down
//! from it — and folds back the same way when it's done; a hairline along the
//! bottom edge drains toward the centre while it dwells.
use std::collections::VecDeque;
use std::time::{Duration, Instant};

use egui_phosphor::regular as icon;
use nemurixr_core::SleepPhase;
use openxr as xr;

use crate::mathx;
use crate::theme;

/// Where a card sits: this far ahead of the head, this far below the gaze.
/// (Monadeck's cards sit lower, at 0.42 — the two never stack on each other.)
const DIST: f32 = 1.3;
const DROP: f32 = 0.20;
/// How far a card trails the head: the time constant (s) of its ease toward the
/// spot in front of you.
const FOLLOW_TAU: f32 = 0.12;
/// Entrance: the line grows, then the card unfolds (they overlap a little).
const LINE_IN: f32 = 0.14;
const OPEN_DELAY: f32 = 0.10;
const OPEN_IN: f32 = 0.24;
pub(crate) const ENTER: f32 = OPEN_DELAY + OPEN_IN;
/// Exit: the card folds shut, then the line shrinks away.
const FOLD_OUT: f32 = 0.16;
const LINE_OUT: f32 = 0.10;
pub(crate) const EXIT: f32 = FOLD_OUT + LINE_OUT;
/// With more cards waiting, the one on screen gets at most this long more.
const HURRY: f32 = 1.6;
const QUEUE_CAP: usize = 6;

/// What a toast is about — picks its glyph, accent colour and dwell.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    /// An invite request was accepted for you.
    Accepted,
    /// An invite request was declined (with your message).
    Declined,
    /// A status automation changed your VRChat status.
    Status,
    /// Anything else the engine reports.
    Info,
    /// The boot greeting.
    Welcome,
    /// Sleep mode changed from the dashboard (which then closes): what's now
    /// in effect, at a glance.
    Phase(SleepPhase),
}

impl Kind {
    fn glyph(self) -> &'static str {
        match self {
            Kind::Accepted => icon::ENVELOPE_OPEN,
            Kind::Declined => icon::PROHIBIT,
            Kind::Status => icon::USER_CIRCLE,
            Kind::Info => icon::INFO,
            Kind::Welcome => icon::MOON_STARS,
            Kind::Phase(SleepPhase::Awake) => icon::SUN_HORIZON,
            Kind::Phase(SleepPhase::Prepare) => icon::MOON_STARS,
            Kind::Phase(SleepPhase::Sleep) => icon::MOON,
        }
    }

    fn accent(self) -> egui::Color32 {
        match self {
            Kind::Accepted => theme::OK,
            Kind::Declined => egui::Color32::from_rgb(255, 140, 110),
            Kind::Status => theme::DUSK,
            Kind::Info | Kind::Welcome => theme::PRIMARY,
            Kind::Phase(p) => theme::phase_accent(p),
        }
    }

    /// Seconds fully open, between the unfold and the fold.
    fn dwell(self) -> f32 {
        match self {
            Kind::Welcome => 6.0,
            Kind::Phase(_) => 3.5,
            _ => 4.5,
        }
    }
}

pub struct Toast {
    pub kind: Kind,
    pub title: String,
    pub body: String,
    secs: f32,
    pose: xr::Posef,
    shown_at: Option<Instant>,
    until: Instant,
}

impl Toast {
    pub fn new(kind: Kind, title: impl Into<String>, body: impl Into<String>) -> Self {
        Self { kind, title: title.into(), body: body.into(), secs: kind.dwell(), pose: xr::Posef::IDENTITY, shown_at: None, until: Instant::now() }
    }

    /// Dress one of the engine's plain notice strings ("Accepted invite from
    /// Nyx", "Status → ask me") as a card.
    pub fn from_notice(text: &str) -> Self {
        if let Some(who) = text.strip_prefix("Accepted invite from ") {
            Self::new(Kind::Accepted, "Invite accepted", format!("{who} is on their way to you"))
        } else if let Some(who) = text.strip_prefix("Declined invite from ") {
            Self::new(Kind::Declined, "Invite declined", format!("{who} got your decline message"))
        } else if let Some(status) = text.strip_prefix("Status → ") {
            let mut s = status.to_string();
            if let Some(c) = s.get_mut(0..1) {
                c.make_ascii_uppercase();
            }
            Self::new(Kind::Status, "Status changed", format!("You're now set to “{s}”"))
        } else {
            Self::new(Kind::Info, text, "")
        }
    }

    /// The card shown as the dashboard closes on a sleep-mode change: what's
    /// now in effect, from the config.
    pub fn for_phase(phase: SleepPhase, cfg: &nemurixr_core::Config) -> Self {
        let profile = cfg.active_profile().map(|i| cfg.profiles[i].name.clone());
        let level = |l: &nemurixr_core::config::BrightnessLevel| format!("screen {}%", l.brightness);
        let mut parts: Vec<String> = Vec::new();
        let title = match phase {
            SleepPhase::Sleep => {
                parts.extend(profile);
                if cfg.brightness.enabled {
                    parts.push(level(&cfg.brightness.on_sleep));
                }
                if cfg.sleep.wake.enabled && cfg.sleep.wake.alarm_enabled && !cfg.sleep.wake_at.is_empty() {
                    parts.push(format!("alarm {}", cfg.sleep.wake_at));
                }
                "Sleep mode on"
            }
            SleepPhase::Prepare => {
                parts.extend(profile);
                if cfg.brightness.enabled {
                    parts.push(level(&cfg.brightness.on_prepare));
                }
                "Winding down"
            }
            SleepPhase::Awake => {
                if cfg.brightness.enabled {
                    parts.push(level(&cfg.brightness.on_wake));
                }
                "Awake"
            }
        };
        let body = if parts.is_empty() {
            match phase {
                SleepPhase::Sleep => "Sweet dreams.".to_string(),
                SleepPhase::Prepare => "Sleep whenever you're ready.".to_string(),
                SleepPhase::Awake => "Welcome back.".to_string(),
            }
        } else {
            parts.join("  ·  ")
        };
        Self::new(Kind::Phase(phase), title, body)
    }

    /// Full lifetime from the first frame: unfold + dwell + fold.
    fn lifetime(&self) -> f32 {
        ENTER + self.secs + EXIT
    }

    fn start(&mut self, now: Instant) {
        self.shown_at = Some(now);
        self.until = now + Duration::from_secs_f32(self.lifetime());
    }

    /// Animation state at `now`: (line width 0..1, card openness 0..1, dwell
    /// progress 0..1).
    fn phases(&self, now: Instant) -> (f32, f32, f32) {
        let age = self.shown_at.map_or(0.0, |t| now.saturating_duration_since(t).as_secs_f32());
        let remain = self.until.saturating_duration_since(now).as_secs_f32();
        let line_in = ease_out((age / LINE_IN).clamp(0.0, 1.0));
        let open_in = ease_out(((age - OPEN_DELAY) / OPEN_IN).clamp(0.0, 1.0));
        let open_out = ease_in(((remain - LINE_OUT) / FOLD_OUT).clamp(0.0, 1.0));
        let line_out = (remain / LINE_OUT).clamp(0.0, 1.0);
        let dwell = self.lifetime() - ENTER - EXIT;
        let progress = if dwell > 0.0 { ((age - ENTER) / dwell).clamp(0.0, 1.0) } else { 1.0 };
        (line_in.min(line_out), open_in.min(open_out), progress)
    }
}

fn ease_out(t: f32) -> f32 {
    1.0 - (1.0 - t).powi(3)
}

fn ease_in(t: f32) -> f32 {
    t * t * t
}

/// The queue: one card showing, the rest waiting in arrival order.
pub struct Toasts {
    current: Option<Toast>,
    queue: VecDeque<Toast>,
    /// Last `update` time, for the follow easing's frame delta.
    last_update: Option<Instant>,
}

impl Toasts {
    pub fn new() -> Self {
        Self { current: None, queue: VecDeque::new(), last_update: None }
    }

    /// Queue a card (a flood keeps only the newest few).
    pub fn push(&mut self, t: Toast) {
        self.queue.push_back(t);
        while self.queue.len() > QUEUE_CAP {
            self.queue.pop_front();
        }
    }

    /// Expire the showing card, start the next. Cards wait for a head pose to be
    /// placed.
    pub fn tick(&mut self, now: Instant, hmd: Option<&xr::Posef>) {
        if self.current.as_ref().is_some_and(|c| now >= c.until) {
            self.current = None;
        }
        if let Some(c) = &mut self.current {
            if !self.queue.is_empty() {
                let soonest = now + Duration::from_secs_f32(HURRY + EXIT);
                if c.until > soonest {
                    c.until = soonest;
                }
            }
            return;
        }
        let Some(h) = hmd else { return };
        let Some(mut t) = self.queue.pop_front() else { return };
        t.pose = mathx::head_pose(h, DIST, DROP);
        t.start(now);
        self.current = Some(t);
    }

    /// Per-frame upkeep for the showing card: ease it after the head. Returns
    /// its pose and how many more are waiting, or `None` when nothing shows.
    pub fn update(&mut self, now: Instant, hmd: Option<&xr::Posef>) -> Option<(xr::Posef, usize)> {
        let dt = self.last_update.map_or(0.0, |t| now.saturating_duration_since(t).as_secs_f32()).min(0.1);
        self.last_update = Some(now);
        let queued = self.queue.len();
        let t = self.current.as_mut()?;
        if let Some(h) = hmd {
            // Exponential ease toward the spot in front of the head (frame-rate
            // independent), always facing the head from wherever it is now.
            let target = mathx::head_pose(h, DIST, DROP);
            let k = 1.0 - (-dt / FOLLOW_TAU).exp();
            t.pose.position.x += (target.position.x - t.pose.position.x) * k;
            t.pose.position.y += (target.position.y - t.pose.position.y) * k;
            t.pose.position.z += (target.position.z - t.pose.position.z) * k;
            t.pose.orientation = mathx::facing_head(&t.pose.position, h);
        }
        Some((t.pose, queued))
    }

    /// Draw the showing card into the toast panel at `opacity` (0..1) — cards
    /// are turned well down while sleep mode is on, so a late invite doesn't
    /// light the room.
    pub fn draw(&self, ctx: &egui::Context, now: Instant, queued: usize, opacity: f32) {
        if let Some(t) = &self.current {
            draw(ctx, t, now, queued, opacity);
        }
    }
}

// --- drawing -----------------------------------------------------------------

const MAX_W: f32 = 572.0;
const MIN_W: f32 = 340.0;
const PAD_X: f32 = 18.0;
const PAD_Y: f32 = 14.0;
const CHIP: f32 = 54.0;
const GAP: f32 = 15.0;
const RADIUS: u8 = 20;

/// The card: `open` scales its unfold (clip height + content alpha), `line` the
/// accent line it unfolds from. The panel is cleared transparent, so the rounded
/// card floats centred, with a soft shadow for depth over a game.
fn draw(ctx: &egui::Context, t: &Toast, now: Instant, queued: usize, opacity: f32) {
    let (line, open, progress) = t.phases(now);
    let accent = t.kind.accent();
    let centre = ctx.screen_rect().center();
    // Every colour goes through this, so the whole card dims as one.
    let alpha = |c: egui::Color32, a: f32| theme::alpha(c, a * opacity);

    // --- layout --------------------------------------------------------------
    let text_w = MAX_W - PAD_X * 2.0 - CHIP - GAP;
    let text_a = ease_out(open);
    let job = |text: &str, px: f32, color: egui::Color32, rows: usize| {
        // Hard row caps so a long world or player name can't spill past the card.
        let one_line: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
        let mut job = egui::text::LayoutJob::simple(one_line, egui::FontId::proportional(px), alpha(color, text_a), text_w);
        job.wrap = egui::text::TextWrapping { max_width: text_w, max_rows: rows, break_anywhere: false, overflow_character: Some('…') };
        job
    };
    let eyebrow = ctx.fonts(|f| f.layout_job(job(&format!("{}  NemuriXR", icon::MOON), 13.0, accent, 1)));
    let title = ctx.fonts(|f| f.layout_job(job(&t.title, 20.0, egui::Color32::WHITE, 2)));
    let body = (!t.body.is_empty()).then(|| ctx.fonts(|f| f.layout_job(job(&t.body, 15.0, theme::ON_SURFACE_VAR, 2))));

    let text_h = eyebrow.size().y + 3.0 + title.size().y + body.as_ref().map_or(0.0, |g| g.size().y + 3.0);
    let content_w = eyebrow.size().x.max(title.size().x).max(body.as_ref().map_or(0.0, |g| g.size().x));
    let w = (content_w + CHIP + GAP + PAD_X * 2.0).clamp(MIN_W, MAX_W);
    let h = text_h.max(CHIP) + PAD_Y * 2.0;
    let rect = egui::Rect::from_center_size(centre, egui::vec2(w, h));
    let radius = egui::CornerRadius::same(RADIUS);

    // Painted straight onto the background layer: no widgets, no Area (whose
    // first frame is a hidden sizing pass).
    let full = ctx.layer_painter(egui::LayerId::background());

    // --- the card, unfolding from its centre line ---------------------------
    if open > 0.001 {
        // A little room for the "+N" tab and the shadow, which hang past the card.
        let clip = egui::Rect::from_center_size(centre, egui::vec2(w + 70.0, (h + 22.0) * open));
        let p = full.with_clip_rect(clip);
        let card_a = ease_out(open);
        p.add(egui::epaint::Shadow { offset: [0, 4], blur: 16, spread: 0, color: alpha(egui::Color32::from_black_alpha(130), card_a) }.as_shape(rect, radius));
        // Fill carries a whisper of the accent; the stroke a little more.
        p.rect_filled(rect, radius, alpha(theme::mix(egui::Color32::from_rgb(22, 21, 36), accent, 0.06), card_a));
        p.rect_stroke(rect, radius, egui::Stroke::new(1.0f32, alpha(theme::mix(theme::OUTLINE, accent, 0.35), card_a)), egui::StrokeKind::Inside);

        // Tinted icon chip with the kind's glyph.
        let chip = egui::Rect::from_min_size(egui::pos2(rect.left() + PAD_X, rect.center().y - CHIP / 2.0), egui::vec2(CHIP, CHIP));
        p.rect_filled(chip, egui::CornerRadius::same(15), alpha(accent, 0.16 * card_a));
        p.text(chip.center(), egui::Align2::CENTER_CENTER, t.kind.glyph(), egui::FontId::proportional(28.0), alpha(accent, card_a));

        let mut y = rect.center().y - text_h / 2.0;
        let x = chip.right() + GAP;
        p.galley(egui::pos2(x, y), eyebrow.clone(), accent);
        y += eyebrow.size().y + 3.0;
        p.galley(egui::pos2(x, y), title.clone(), egui::Color32::WHITE);
        y += title.size().y + 3.0;
        if let Some(g) = &body {
            p.galley(egui::pos2(x, y), g.clone(), theme::ON_SURFACE_VAR);
        }

        // Dwell hairline along the bottom edge, draining toward the centre (the
        // entrance line, in reverse).
        let half = (w / 2.0 - RADIUS as f32) * (1.0 - progress);
        if half > 0.5 {
            let y = (rect.bottom() - 5.0).round();
            let bar = egui::Rect::from_min_max(egui::pos2(rect.center().x - half, y), egui::pos2(rect.center().x + half, y + 3.0));
            p.rect_filled(bar, egui::CornerRadius::ZERO, alpha(accent, 0.6 * card_a));
        }

        // More waiting: a "+N" tab on the top-right corner.
        if queued > 0 {
            let g = ctx.fonts(|f| f.layout_no_wrap(format!("+{queued}"), egui::FontId::proportional(12.0), alpha(theme::ON_PRIMARY, 1.0)));
            let tab = egui::Rect::from_center_size(egui::pos2(rect.right() - 26.0, rect.top() + 1.0), g.size() + egui::vec2(14.0, 6.0));
            p.rect_filled(tab, egui::CornerRadius::same(9), alpha(accent, card_a));
            p.galley(tab.min + egui::vec2(7.0, 3.0), g, alpha(theme::ON_PRIMARY, 1.0));
        }
    }

    // --- the accent line the card unfolds from / folds back into -------------
    let line_a = (1.0 - open * 1.4).clamp(0.0, 1.0);
    if line > 0.001 && line_a > 0.001 {
        let half = (w / 2.0) * line;
        let seg = egui::Rect::from_center_size(centre, egui::vec2(half * 2.0, 2.5));
        full.rect_filled(seg.expand2(egui::vec2(0.0, 5.0)), egui::CornerRadius::same(6), alpha(accent, 0.18 * line_a));
        full.rect_filled(seg, egui::CornerRadius::same(2), alpha(accent, line_a));
        full.rect_filled(seg.shrink2(egui::vec2(half * 0.55, 0.0)), egui::CornerRadius::same(2), alpha(egui::Color32::WHITE, 0.6 * line_a));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn card_lifecycle_and_queue() {
        let mut ts = Toasts::new();
        let hmd = xr::Posef::IDENTITY;
        let t0 = Instant::now();
        ts.push(Toast::new(Kind::Info, "a", ""));
        ts.push(Toast::new(Kind::Info, "b", ""));
        // Nothing shows without a head pose.
        ts.tick(t0, None);
        assert!(ts.current.is_none());
        ts.tick(t0, Some(&hmd));
        assert_eq!(ts.current.as_ref().unwrap().title, "a");
        let (line, open, _) = ts.current.as_ref().unwrap().phases(t0);
        assert!(line < 0.01 && open < 0.01);
        let (line, open, _) = ts.current.as_ref().unwrap().phases(t0 + Duration::from_secs_f32(1.0));
        assert!(line > 0.99 && open > 0.99);
        // With one waiting, the showing card is hurried along; then "b" starts.
        ts.tick(t0 + Duration::from_millis(10), Some(&hmd));
        let until = ts.current.as_ref().unwrap().until;
        assert!(until <= t0 + Duration::from_secs_f32(HURRY + EXIT + 0.02));
        ts.tick(until, Some(&hmd));
        assert_eq!(ts.current.as_ref().unwrap().title, "b");
    }

    #[test]
    fn engine_notices_become_cards() {
        let t = Toast::from_notice("Accepted invite from Nyx");
        assert_eq!((t.kind, t.title.as_str()), (Kind::Accepted, "Invite accepted"));
        assert!(t.body.starts_with("Nyx"));
        let t = Toast::from_notice("Status → ask me");
        assert_eq!(t.kind, Kind::Status);
        assert!(t.body.contains("Ask me"));
        let t = Toast::from_notice("Something else");
        assert_eq!((t.kind, t.title.as_str(), t.body.as_str()), (Kind::Info, "Something else", ""));
    }

    #[test]
    fn phase_cards_summarise_the_config() {
        let mut cfg = nemurixr_core::Config::default();
        let t = Toast::for_phase(SleepPhase::Sleep, &cfg);
        assert_eq!((t.kind, t.title.as_str(), t.body.as_str()), (Kind::Phase(SleepPhase::Sleep), "Sleep mode on", "Sweet dreams."));
        cfg.brightness.enabled = true;
        cfg.sleep.wake.enabled = true;
        cfg.sleep.wake.alarm_enabled = true;
        cfg.sleep.wake_at = "07:30".into();
        cfg.profiles.push(nemurixr_core::config::NightProfile::from_config(&cfg, "Open house", Default::default()));
        let t = Toast::for_phase(SleepPhase::Sleep, &cfg);
        assert_eq!(t.body, "Open house  ·  screen 10%  ·  alarm 07:30");
        assert_eq!(Toast::for_phase(SleepPhase::Awake, &cfg).body, "screen 100%");
    }

    #[test]
    fn flood_keeps_the_newest() {
        let mut ts = Toasts::new();
        for i in 0..20 {
            ts.push(Toast::new(Kind::Info, format!("n{i}"), ""));
        }
        assert_eq!(ts.queue.len(), QUEUE_CAP);
        assert_eq!(ts.queue.back().unwrap().title, "n19");
    }
}
