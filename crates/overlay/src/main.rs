// NemuriXR in-headset overlay — a thin remote for the desktop-hosted engine.
//
// An OpenXR overlay session (XR_EXTX_overlay) rendering a grabbable egui
// dashboard — nav rail, main panel, status bar, wrapped around you on one
// cylinder — plus the cards that pop up on their own (event toasts, the
// going-to-sleep countdown, the wake-up alarm), built on the monado-frame
// overlay foundation. It does not run the automations itself: it connects to
// the always-on engine in the NemuriXR desktop app over a Unix socket (see
// `client`), shows its live state, and sends toggle/sleep commands. Keep the
// desktop app running (it lives in the tray) for this to do anything. See
// README.md.
//
// `nemurixr-overlay --preview [dir]` renders every panel to PNGs without a GPU
// or a headset (see `preview`), to check a design change from the desk.

// The overlay foundation is a small reusable toolkit consumed incrementally
// across milestones, so some of its API is intentionally unused in v1.
#![allow(dead_code)]

mod blocker;
mod client;
mod detector;
mod layout;
mod mathx;
mod overlay;
mod preview;
mod theme;
mod toast;
mod ui;

use std::env;
use std::time::{Duration, Instant};

use anyhow::Result;
use chrono::Timelike;
use openxr as xr;

use blocker::Blocker;
use client::{Detection, EngineLink};
use detector::{classify_position, nearest_pose_deg, Detector, Tick};
use layout::{card_size, Dashboard, Follow, ALARM, ALARM_PX, ALARM_W, BOTTOM, COUNTDOWN_PX, COUNTDOWN_W, DASH, DIST, MAIN, RAIL, TOAST_PX, TOAST_W};
use mathx::{gravity_local, head_pose, locate_pose};
use nemurixr_core::config::SleepPose;
use nemurixr_core::{SleepPhase, SleepPosition, SleepTrigger};
use overlay::{posef, Hit, Input, Laser, Panel, Target};
use toast::{Kind, Toast, Toasts};
use ui::{build_alarm, build_bottom, build_countdown, build_main, build_rail, MenuAction, Page, Snapshot, UiState};

/// Delay between pressing "Capture a pose" and recording it — time to settle in.
const CALIB_DELAY: Duration = Duration::from_secs(5);
/// The dashboard fades up over this long when summoned.
const SUMMON_FADE: f32 = 0.22;
/// After a sleep-mode tap the dashboard lingers this long (the hero's cross-fade
/// plays), then fades out over `DISMISS_FADE`.
const DISMISS_HOLD: Duration = Duration::from_millis(550);
const DISMISS_FADE: f32 = 0.2;
/// Toast opacity while winding down / asleep, and how long a change takes.
const TOAST_DIM_PREPARE: f32 = 0.7;
const TOAST_DIM_SLEEP: f32 = 0.4;
const TOAST_DIM_TAU: f32 = 0.8;
/// The dashboard closes on its own after this long without a laser on it — a
/// menu left open would otherwise light the room and hold off sleep detection
/// all night.
const IDLE_CLOSE: Duration = Duration::from_secs(60);

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let mut args = env::args().skip(1);
    if args.next().as_deref() == Some("--preview") {
        let dir = args.next().unwrap_or_else(|| "overlay-preview".to_string());
        if let Err(e) = preview::run(std::path::Path::new(&dir)) {
            log::error!("preview failed: {e:?}");
            std::process::exit(1);
        }
        return;
    }
    if let Err(e) = run() {
        log::error!("NemuriXR exited with error: {e:?}");
        std::process::exit(1);
    }
}

/// Single-instance guard (flock): if another overlay holds the lock, exit. The
/// returned file must stay alive for the process lifetime to hold the lock.
fn acquire_singleton() -> Option<std::fs::File> {
    use std::os::unix::io::AsRawFd;
    let dir = env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/tmp".to_string());
    let path = format!("{dir}/nemurixr-overlay.lock");
    let file = std::fs::OpenOptions::new().create(true).write(true).open(&path).ok()?;
    let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
    if rc == 0 {
        Some(file)
    } else {
        None
    }
}

fn run() -> Result<()> {
    let _singleton = match acquire_singleton() {
        Some(f) => f,
        None => {
            log::info!("another NemuriXR overlay is already running; exiting");
            return Ok(());
        }
    };

    let (mut xr, gpu) = overlay::session::init("NemuriXR")?;
    let curved = xr.curved;

    let opacity: f32 = env::var("NEMURI_OPACITY").ok().and_then(|s| s.parse().ok()).unwrap_or(0.94);
    let alpha_mode = env::var("NEMURI_NO_ALPHA").is_err();
    let laser_on = env::var("NEMURI_NO_LASER").is_err();
    let panel_alpha = (opacity.clamp(0.0, 1.0) * 255.0) as u8;
    log::info!("alpha_mode={alpha_mode} opacity={opacity} laser={laser_on} curved={curved}");

    // The summoned dashboard: rail + main + status bar on one anchor.
    let mut dash = Dashboard::new(&gpu, &xr.session)?;
    let mut ui_state = UiState::new();
    let mut laser = Laser::new(&gpu, &xr.session)?;
    let mut input = Input::new(&xr.instance, &xr.session)?;
    let mut blocker = Blocker::new();

    // Motion-based sleep detection + its own (non-interactive) countdown card.
    let mut detector = Detector::new();
    let mut countdown = Panel::new(&gpu, &xr.session, COUNTDOWN_PX, card_size(COUNTDOWN_PX, COUNTDOWN_W), posef([0.0, 0.0, -1.0]))?;
    let mut countdown_follow = Follow::new();

    // Transient event toasts (auto-accept, status changes…), just under the gaze.
    let mut toast_panel = Panel::new(&gpu, &xr.session, TOAST_PX, card_size(TOAST_PX, TOAST_W), posef([0.0, 0.0, -1.0]))?;
    let mut toasts = Toasts::new();
    // Toast brightness, eased: full while awake, turned down while sleep mode is
    // on (a phase change dims a showing card over a second or so).
    let mut toast_dim = 1.0f32;

    // The ringing wake-up alarm card (a big interactive Stop button), kept in
    // front of you whenever the alarm goes off.
    let mut alarm_panel = Panel::new(&gpu, &xr.session, ALARM_PX, card_size(ALARM_PX, ALARM_W), posef([0.0, 0.0, -1.0]))?;
    let mut alarm_follow = Follow::new();

    // Cards that appear on their own can't afford egui's throwaway first frame.
    for p in [&mut countdown, &mut toast_panel, &mut alarm_panel] {
        p.warm_up(&gpu)?;
    }

    // The link to the desktop-hosted engine (background thread; never blocks us).
    let link = EngineLink::spawn();

    let started = Instant::now();
    let mut last_frame = started;
    let mut menu_visible = false;
    let mut summoned_at: Option<Instant> = None;
    // Set when the dashboard is on its way out: it fades from this instant.
    let mut dismiss_at: Option<Instant> = None;
    // The last moment a laser was on the dashboard (idle auto-close).
    let mut last_pointed = Instant::now();
    // NEMURI_START_OPEN: summon the dashboard as soon as there's a head pose —
    // for looking at it in Monado's simulated HMD + debug window, where there
    // is no controller to double-tap.
    let mut start_open = env::var("NEMURI_START_OPEN").is_ok();
    // When set, a sleep-pose capture is counting down to this instant; the
    // dashboard trails the head meanwhile.
    let mut capture_at: Option<Instant> = None;
    let mut capture_follow = Follow::new();
    // Event-toast state: the last engine notice seq we've shown.
    let mut last_notice_seq: Option<u64> = None;
    // The control under the laser last frame (a light haptic tick on change).
    let mut hover_prev: Option<egui::Id> = None;
    // Sleeping-pose: last reported position + a debounce candidate so boundary
    // jitter / rolling over doesn't thrash the avatar pose.
    let mut last_position: Option<SleepPosition> = None;
    let mut pending_position: Option<(SleepPosition, Instant)> = None;

    toasts.push(Toast::new(Kind::Welcome, "NemuriXR is ready", "Double-tap A on your right controller to open the menu"));
    log::info!("NemuriXR overlay ready. Double-tap A (right) to open the menu; point to interact, grip to move it.");

    let mut events = xr::EventDataBuffer::new();
    let mut running = false;
    let mut focused = false;

    loop {
        while let Some(event) = xr.instance.poll_event(&mut events)? {
            use xr::Event::*;
            match event {
                SessionStateChanged(e) => {
                    log::info!("session state -> {:?}", e.state());
                    focused = e.state() == xr::SessionState::FOCUSED;
                    match e.state() {
                        xr::SessionState::READY => {
                            xr.session.begin(xr::ViewConfigurationType::PRIMARY_STEREO)?;
                            running = true;
                        }
                        xr::SessionState::STOPPING => {
                            xr.session.end()?;
                            running = false;
                        }
                        xr::SessionState::EXITING | xr::SessionState::LOSS_PENDING => return Ok(()),
                        _ => {}
                    }
                }
                InstanceLossPending(_) => return Ok(()),
                _ => {}
            }
        }
        if !running {
            std::thread::sleep(std::time::Duration::from_millis(100));
            continue;
        }

        let frame_state = xr.frame_waiter.wait()?;
        xr.frame_stream.begin()?;
        if !frame_state.should_render {
            xr.frame_stream.end(frame_state.predicted_display_time, xr.blend_mode, &[])?;
            continue;
        }
        let time = frame_state.predicted_display_time;
        let hmd = locate_pose(&xr.view_space, &xr.space, time);
        let now = Instant::now();
        let frame_dt = now.duration_since(last_frame).as_secs_f32().min(0.1);
        last_frame = now;
        // egui's clock: monotonic seconds, shared by every panel's animations.
        let ui_time = started.elapsed().as_secs_f64();

        let engine_state = link.state();
        let connected = link.connected();
        let phase = engine_state.sleep_phase;
        let alarm_active = engine_state.alarm_active;
        let local = chrono::Local::now();
        let clock = local.format("%H:%M").to_string();

        // Keep the alarm card in front of you while it's ringing, so the Stop
        // button is always reachable wherever you're looking.
        if alarm_active {
            if let Some(h) = hmd {
                alarm_panel.pose = alarm_follow.toward(head_pose(&h, 0.9, 0.0), &h, 0.22);
            }
        } else {
            alarm_follow.reset();
        }

        // Event toasts: show a new notice once (ignore any that predate launch).
        match last_notice_seq {
            None => last_notice_seq = Some(engine_state.notice_seq),
            Some(prev) if prev != engine_state.notice_seq => {
                last_notice_seq = Some(engine_state.notice_seq);
                if let Some(text) = &engine_state.notice {
                    toasts.push(Toast::from_notice(text));
                }
            }
            _ => {}
        }
        toasts.tick(now, hmd.as_ref());

        // While a pose capture counts down, keep the dashboard in view as the
        // user moves into their sleeping position.
        if capture_at.is_some() {
            if let Some(h) = hmd {
                dash.anchor = capture_follow.toward(head_pose(&h, DIST, 0.0), &h, 0.18);
            }
        } else {
            capture_follow.reset();
        }
        if let (true, Some(h)) = (start_open, hmd) {
            start_open = false;
            menu_visible = true;
            summoned_at = Some(now);
            last_pointed = now;
            dash.summon(&h);
        }
        let mut placed = dash.place();

        // Input: toggle the dashboard, then point/grab the interactable panels
        // (the dashboard when open, and the alarm's Stop button while it rings).
        let mut it = overlay::Interaction::default();
        let mut controller_active = false;
        if focused {
            input.sync(&xr.session)?;
            controller_active = input.any_input(&xr.session)?;
            if input.a_double_press(&xr.session)? {
                menu_visible = !menu_visible;
                input.clear_grab();
                if menu_visible {
                    ui_state.reset();
                    summoned_at = Some(now);
                    dismiss_at = None;
                    last_pointed = now;
                    if let Some(h) = hmd {
                        dash.summon(&h);
                        placed = dash.place();
                    }
                }
                log::info!("menu {}", if menu_visible { "shown" } else { "hidden" });
            }
            let mut targets: Vec<Target> = Vec::new();
            if alarm_active {
                targets.push(Target { id: ALARM, hit: Hit::Flat { pose: alarm_panel.pose, size: alarm_panel.size_m }, grab: None });
            }
            if menu_visible && dismiss_at.is_none() {
                targets.extend(dash.targets(&placed, curved));
            }
            if !targets.is_empty() {
                it = input.process(&xr.session, &xr.space, time, &targets)?;
                for (group, pose) in &it.moves {
                    // (While a capture counts down the dashboard trails the head.)
                    if *group == DASH && capture_at.is_none() {
                        dash.anchor = *pose;
                        placed = dash.place();
                    }
                }
            }
        }

        blocker.set(it.pointing_panel && link.block_game_input());

        // Gravity direction in head-local space — yaw-invariant pose descriptor.
        let g_local = hmd.map(|h| gravity_local(&h.orientation));

        // Motion-based sleep detection. Only while awake, connected, and (if a
        // window is set) inside it; the open menu pauses it. When sleep poses are
        // calibrated the head must also be near one (else stillness alone arms it).
        // Any controller input or head movement cancels the countdown; reaching
        // zero enters Sleep.
        let det = link.detection();
        let pose_ok = det.poses.is_empty()
            || g_local
                .and_then(|g| nearest_pose_deg(g, &det.poses))
                .is_some_and(|a| a <= det.pose_tolerance as f32);
        let det_active = connected
            && det.enabled
            && phase == SleepPhase::Awake
            && !menu_visible
            && hmd.is_some()
            && pose_ok
            && within_window(&det);
        let hmd_ref = hmd.unwrap_or(xr::Posef::IDENTITY);
        let mut counting: Option<(u32, f32)> = None;
        match detector.update(det_active, &hmd_ref, controller_active, det.sensitivity, det.minutes) {
            Tick::Sleep => link.set_phase(SleepPhase::Sleep, SleepTrigger::Detection),
            Tick::Counting { secs, frac } => counting = Some((secs, frac)),
            Tick::Idle => {}
        }

        // Sleeping-pose: while asleep, report which way you're lying so the engine
        // can pose the avatar. A new position must hold ~1.5s before it commits,
        // so rolling over / boundary jitter doesn't thrash the pose.
        if link.report_position() && phase == SleepPhase::Sleep {
            if let Some(g) = g_local {
                let pos = classify_position(g);
                if last_position == Some(pos) {
                    pending_position = None;
                } else {
                    let stable = match pending_position {
                        Some((p, since)) if p == pos => since.elapsed() >= Duration::from_millis(1500),
                        _ => {
                            pending_position = Some((pos, Instant::now()));
                            false
                        }
                    };
                    if stable {
                        last_position = Some(pos);
                        pending_position = None;
                        link.set_sleeping_position(pos);
                    }
                }
            }
        } else {
            last_position = None;
            pending_position = None;
        }

        // An in-progress pose capture only makes sense on the Detection page.
        if !menu_visible || ui_state.page != Page::Detection {
            capture_at = None;
        }

        // Render the dashboard (when open) and forward its actions to the engine.
        let mut hovered: Option<egui::Id> = None;
        let mut laser_ready = false;
        if menu_visible {
            let capture = capture_at.map(|t| {
                let left = t.saturating_duration_since(now);
                (left.as_secs() as u32 + u32::from(!left.is_zero()), left.as_secs_f32() / CALIB_DELAY.as_secs_f32())
            });
            // Idle auto-close: no laser on the dashboard for a while (a grab or a
            // running pose capture counts as attention).
            if it.pointers.iter().any(|(t, _)| matches!(*t, MAIN | RAIL | BOTTOM)) || !it.moves.is_empty() || capture_at.is_some() {
                last_pointed = now;
            } else if dismiss_at.is_none() && now.duration_since(last_pointed) >= IDLE_CLOSE {
                dismiss_at = Some(now);
                log::info!("menu idle — closing");
            }
            // The summon fade (1 → 0) and the dismiss fade (0 → 1) share one knob.
            let fade_in = summoned_at.map_or(0.0, |t| (1.0 - t.elapsed().as_secs_f32() / SUMMON_FADE).clamp(0.0, 1.0));
            let fade_out = dismiss_at.map_or(0.0, |t| (now.duration_since(t).as_secs_f32() / DISMISS_FADE).clamp(0.0, 1.0));
            let snap = Snapshot { phase, connected, clock: &clock, hour: local.hour(), state: &engine_state, capture, fade_in: fade_in.max(fade_out), alpha: panel_alpha };

            let mut action = MenuAction::None;
            let mut cfg = link.config();
            let mut cfg_changed = false;
            dash.main.render(&gpu, alpha_mode, it.pointer(MAIN), ui_time, |ctx| {
                action = build_main(ctx, &mut ui_state, &snap, &mut cfg, &mut cfg_changed);
            })?;
            dash.rail.render(&gpu, alpha_mode, it.pointer(RAIL), ui_time, |ctx| build_rail(ctx, &mut ui_state, &snap))?;
            dash.bottom.render(&gpu, alpha_mode, it.pointer(BOTTOM), ui_time, |ctx| build_bottom(ctx, &mut ui_state, &snap))?;
            for panel in [&dash.main, &dash.rail, &dash.bottom] {
                hovered = hovered.or(ui::widgets::take_hover(panel.ctx()));
            }

            match action {
                MenuAction::SetPhase(p) => {
                    link.set_phase(p, SleepTrigger::Manual);
                    // The job's done: let the hero's cross-fade play, then get out
                    // of the way, leaving a card that says what's now in effect.
                    dismiss_at = Some(now + DISMISS_HOLD);
                    toasts.push(Toast::for_phase(p, &cfg));
                }
                MenuAction::ApplyProfile(i) => {
                    cfg.apply_profile(i);
                    cfg_changed = true;
                    input.pulse(&xr.session, it.hand_left.unwrap_or(false));
                }
                MenuAction::CapturePose => capture_at = Some(now + CALIB_DELAY),
                MenuAction::ClearPoses => {
                    cfg.sleep.detection_poses.clear();
                    cfg_changed = true;
                }
                MenuAction::None => {}
            }
            if cfg_changed {
                link.set_config(cfg);
            }
            if std::mem::take(&mut ui_state.close_request) {
                dismiss_at = Some(now);
            }
            if dismiss_at.is_some_and(|t| now.duration_since(t).as_secs_f32() >= DISMISS_FADE) {
                menu_visible = false;
                dismiss_at = None;
                input.clear_grab();
                log::info!("menu hidden");
            }

            // Capture finished? Record the current head-local gravity as a pose.
            if let Some(t) = capture_at {
                if Instant::now() >= t {
                    capture_at = None;
                    if let Some(g) = g_local {
                        let mut c = link.config();
                        let n = c.sleep.detection_poses.len() + 1;
                        c.sleep.detection_poses.push(SleepPose { name: format!("Pose {n}"), gravity: g });
                        link.set_config(c);
                        input.pulse(&xr.session, false);
                        input.pulse(&xr.session, true);
                    }
                }
            }
        }

        // The cancelable sleep countdown, trailing the gaze.
        let mut cd_ready = false;
        if let (Some((secs, frac)), Some(h)) = (counting, hmd) {
            countdown.pose = countdown_follow.toward(head_pose(&h, 1.0, 0.0), &h, 0.18);
            countdown.render(&gpu, alpha_mode, None, ui_time, |ctx| build_countdown(ctx, secs, frac, panel_alpha))?;
            cd_ready = true;
        } else {
            countdown_follow.reset();
        }

        // Event toast: unfolds under the gaze and trails the head.
        let mut toast_ready = false;
        let dim_target = match phase {
            SleepPhase::Awake => 1.0,
            SleepPhase::Prepare => TOAST_DIM_PREPARE,
            SleepPhase::Sleep => TOAST_DIM_SLEEP,
        };
        toast_dim += (dim_target - toast_dim) * (1.0 - (-frame_dt / TOAST_DIM_TAU).exp());
        if let Some((pose, queued)) = toasts.update(now, hmd.as_ref()) {
            toast_panel.pose = pose;
            toast_panel.render(&gpu, alpha_mode, None, ui_time, |ctx| toasts.draw(ctx, now, queued, toast_dim))?;
            toast_ready = true;
        }

        // The ringing wake-up alarm: a big Stop button in front of you. Tapping
        // Stop tells the engine to silence the alarm.
        if alarm_active {
            let mut stop = false;
            alarm_panel.render(&gpu, alpha_mode, it.pointer(ALARM), ui_time, |ctx| {
                stop = build_alarm(ctx, &clock, panel_alpha);
            })?;
            hovered = hovered.or(ui::widgets::take_hover(alarm_panel.ctx()));
            if stop {
                link.stop_alarm();
            }
        }

        // A light tick when the laser lands on a new control (the firm click
        // tick comes from `Input::process`).
        if hovered != hover_prev {
            if let (Some(_), Some(left)) = (hovered, it.hand_left) {
                if !it.clicked {
                    input.pulse_hover(&xr.session, left);
                }
            }
            hover_prev = hovered;
        }

        if let (true, Some(_)) = (laser_on, it.laser) {
            laser_ready = laser.fill(&gpu).is_ok();
        }

        // Layers composite in submission order, with no depth between them: the
        // dashboard first, then the cards that must never be covered, and the
        // laser last — a card submitted after the beam would hide the very beam
        // that's pointing at it.
        let (mut main_q, mut rail_q, mut bottom_q) = (None, None, None);
        let (mut main_c, mut rail_c, mut bottom_c) = (None, None, None);
        if menu_visible {
            if curved {
                main_c = Some(dash.main.cylinder(&xr.space, &placed.main, alpha_mode));
                rail_c = Some(dash.rail.cylinder(&xr.space, &placed.rail, alpha_mode));
                bottom_c = Some(dash.bottom.cylinder(&xr.space, &placed.bottom, alpha_mode));
            } else {
                main_q = Some(dash.main.quad(&xr.space, alpha_mode));
                rail_q = Some(dash.rail.quad(&xr.space, alpha_mode));
                bottom_q = Some(dash.bottom.quad(&xr.space, alpha_mode));
            }
        }
        let laser_q = match (laser_ready, it.laser, hmd) {
            (true, Some((aim, t)), Some(h)) => Some(laser.quad(&xr.space, &aim, t, &h)),
            _ => None,
        };
        let cd_q = cd_ready.then(|| countdown.quad(&xr.space, alpha_mode));
        let toast_q = toast_ready.then(|| toast_panel.quad(&xr.space, alpha_mode));
        let alarm_q = alarm_active.then(|| alarm_panel.quad(&xr.space, alpha_mode));

        let mut layers: Vec<&xr::CompositionLayerBase<xr::Vulkan>> = Vec::new();
        for c in [&main_c, &rail_c, &bottom_c].into_iter().flatten() {
            layers.push(c);
        }
        for q in [&main_q, &rail_q, &bottom_q, &cd_q, &toast_q, &alarm_q, &laser_q].into_iter().flatten() {
            layers.push(q);
        }
        xr.frame_stream.end(time, xr.blend_mode, &layers)?;
    }
}

/// Is "now" inside the detection window? Always-on or unset times => always true.
fn within_window(det: &Detection) -> bool {
    if det.always || det.start.is_empty() || det.end.is_empty() {
        return true;
    }
    let parse = |s: &str| -> Option<chrono::NaiveTime> {
        let mut it = s.split(':');
        let h: u32 = it.next()?.trim().parse().ok()?;
        let m: u32 = it.next()?.trim().parse().ok()?;
        chrono::NaiveTime::from_hms_opt(h, m, 0)
    };
    let (Some(start), Some(end)) = (parse(&det.start), parse(&det.end)) else {
        return true;
    };
    let now = chrono::Local::now().time();
    if start <= end {
        now >= start && now < end
    } else {
        // Window crosses midnight (e.g. 23:00 -> 07:00).
        now >= start || now < end
    }
}
