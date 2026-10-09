// NemuriXR desktop backend — this process hosts the always-on automation engine
// (config + live state, and the automation logic added in later milestones) and
// an IPC server so the in-headset overlay can read state and send commands.
//
// The Svelte frontend talks to this engine in-process via Tauri commands; the VR
// overlay talks to it over the Unix socket. Keep this app running (it can sit in
// the background) for automations to work — in VR or in desktop VRChat.
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{Manager, WindowEvent};

use nemurixr_core::config::{AudioLevel, BrightnessLevel, OscMessage};
use nemurixr_core::ipc::{self, Request, Response};
use nemurixr_core::{Config, SleepPhase, SleepPosition, SleepTrigger, State};

mod audio;
mod brightness;
mod osc;
mod oscquery;
mod overlay_launcher;
mod safety_net;
mod schedule;
mod sound;
mod trackers;
mod udev;
mod update;
mod vrchat;
mod vrchat_api;
mod vrchat_feature;

use overlay_launcher::OverlayChild;

use vrchat_api::{Api, Friend, InviteMessage, LoginOutcome, LoginStatus, SharedApi};

/// The in-process engine. Owns the source-of-truth config + live state.
pub(crate) struct Engine {
    config: Config,
    state: State,
    /// Last time the VR overlay talked to us (for the "overlay connected" status).
    last_overlay_seen: Option<Instant>,
    brightness: brightness::Backend,
    /// VRChat OSC target discovered via OSCQuery (mDNS), if any.
    osc_target: Option<SocketAddr>,
    /// Current VRChat instance location ("wrld_…:…"), for accepting invites.
    vrchat_instance: Option<String>,
    /// Last applied (brightness%, fan%) — the "from" point for the next fade.
    bright_current: Arc<Mutex<Option<(u8, u8)>>>,
    /// Bumped on each brightness transition; an in-flight fade aborts when it changes.
    fade_gen: Arc<AtomicU64>,
    /// Last audio output device an automation controlled (for the UI).
    audio_target: Arc<Mutex<Option<String>>>,
    // Auto-sleep safety net runtime state (what it did this sleep, to revert).
    safety_net_acted: bool,
    safety_net_pose: bool,
    safety_net_muted_device: bool,
    safety_net_muted_ingame: bool,
    /// Last lying position the overlay reported (so the safety net can pose you
    /// the instant it activates, without waiting for the next position change).
    last_position: SleepPosition,
    /// Cached friends list — shared by the join-notifications "friends only"
    /// filter and the auto-accept friend picker. `None` = not signed in / unknown.
    friends: Option<Vec<Friend>>,
    /// The currently-ringing wake-up alarm, if any (dropping it stops the sound).
    alarm: Option<sound::Alarm>,
}

impl Engine {
    fn new() -> Self {
        let backend = brightness::detect();
        let mut state = State::default();
        state.brightness_backend = brightness::name(backend);
        log::info!("brightness backend: {}", brightness::name(backend).unwrap_or_else(|| "none".into()));
        Engine {
            config: Config::load(),
            state,
            last_overlay_seen: None,
            brightness: backend,
            osc_target: None,
            vrchat_instance: None,
            bright_current: Arc::new(Mutex::new(None)),
            fade_gen: Arc::new(AtomicU64::new(0)),
            audio_target: Arc::new(Mutex::new(None)),
            safety_net_acted: false,
            safety_net_pose: false,
            safety_net_muted_device: false,
            safety_net_muted_ingame: false,
            last_position: SleepPosition::Upright,
            friends: None,
            alarm: None,
        }
    }

    fn brightness_level(&self, phase: SleepPhase) -> BrightnessLevel {
        match phase {
            SleepPhase::Awake => self.config.brightness.on_wake,
            SleepPhase::Prepare => self.config.brightness.on_prepare,
            SleepPhase::Sleep => self.config.brightness.on_sleep,
        }
    }

    pub(crate) fn set_osc_target(&mut self, target: Option<SocketAddr>) {
        self.osc_target = target;
    }

    /// Fire the OSC message list for a phase (non-blocking).
    fn send_osc(&self, phase: SleepPhase) {
        let msgs = match phase {
            SleepPhase::Awake => self.config.osc.on_wake.clone(),
            SleepPhase::Prepare => self.config.osc.on_prepare.clone(),
            SleepPhase::Sleep => self.config.osc.on_sleep.clone(),
        };
        if msgs.is_empty() {
            return;
        }
        match osc::resolve_target(&self.config.osc, self.osc_target) {
            Some(t) => osc::send_sequence(t, msgs),
            None => log::warn!("OSC: no target resolved; skipping"),
        }
    }

    /// Send the avatar OSC for a lying position (unlock feet → pose → re-lock
    /// after a release window, so the pose change registers without sliding).
    /// Gated pose application (continuous feature, or an active safety net).
    fn apply_sleeping_pose(&self, position: SleepPosition) {
        if !self.config.vrchat.sleeping_pose.enabled && !self.safety_net_pose {
            return;
        }
        self.send_pose(position);
    }

    /// Build + send the avatar OSC for a position, ungated (also used by the
    /// "Test" buttons so you can preview without enabling the feature).
    fn send_pose(&self, position: SleepPosition) {
        let sp = &self.config.vrchat.sleeping_pose;
        let pose = match position {
            SleepPosition::Back => &sp.on_back,
            SleepPosition::Front => &sp.on_front,
            SleepPosition::Left => &sp.on_left,
            SleepPosition::Right => &sp.on_right,
            SleepPosition::Upright => return, // not lying down — leave the avatar
        };
        let mut seq: Vec<OscMessage> = Vec::new();
        if sp.lock_feet {
            seq.extend(sp.foot_unlock.iter().cloned());
        }
        seq.extend(pose.iter().cloned());
        if sp.lock_feet && !sp.foot_lock.is_empty() {
            let mut lock = sp.foot_lock.clone();
            lock[0].delay_ms = lock[0].delay_ms.max(600); // re-lock after a window
            seq.extend(lock);
        }
        if seq.is_empty() {
            return;
        }
        match osc::resolve_target(&self.config.osc, self.osc_target) {
            Some(t) => osc::send_sequence(t, seq),
            None => log::warn!("sleeping pose: no OSC target; skipping"),
        }
    }

    /// Undo whatever the auto-sleep safety net did (mic unmute, foot unlock).
    fn revert_safety_net(&mut self) {
        if !self.safety_net_acted {
            return;
        }
        if self.safety_net_muted_device {
            audio::set_mic_muted(false);
        }
        if self.safety_net_muted_ingame {
            if let Some(t) = osc::resolve_target(&self.config.osc, self.osc_target) {
                osc::voice_toggle(t);
            }
        }
        // Release feet if the safety net posed you (the continuous path unlocks
        // itself via set_phase, but the safety net may have run with it off).
        if self.safety_net_pose && self.config.vrchat.sleeping_pose.lock_feet {
            let unlock = self.config.vrchat.sleeping_pose.foot_unlock.clone();
            if !unlock.is_empty() {
                if let Some(t) = osc::resolve_target(&self.config.osc, self.osc_target) {
                    osc::send_sequence(t, unlock);
                }
            }
        }
        self.safety_net_acted = false;
        self.safety_net_pose = false;
        self.safety_net_muted_device = false;
        self.safety_net_muted_ingame = false;
    }

    /// Lock/unlock the avatar's feet (on sleep enter / wake), if configured.
    fn sleeping_pose_feet(&self, lock: bool) {
        let sp = &self.config.vrchat.sleeping_pose;
        if !sp.enabled || !sp.lock_feet {
            return;
        }
        let msgs = if lock { sp.foot_lock.clone() } else { sp.foot_unlock.clone() };
        if msgs.is_empty() {
            return;
        }
        if let Some(t) = osc::resolve_target(&self.config.osc, self.osc_target) {
            osc::send_sequence(t, msgs);
        }
    }

    /// Fade brightness/fan into `level` over its transition time (cancelable).
    fn fade_brightness(&mut self, level: BrightnessLevel) {
        self.brightness = brightness::detect();
        self.state.brightness_backend = brightness::name(self.brightness);
        let backend = self.brightness;
        let gen = self.fade_gen.fetch_add(1, Ordering::SeqCst) + 1;
        let current = self.bright_current.clone();
        let fade_gen = self.fade_gen.clone();
        let to = (level.brightness, level.fan);
        let dur = level.transition_seconds;
        std::thread::spawn(move || brightness::transition(backend, current, fade_gen, gen, to, dur));
    }

    fn audio_level(&self, phase: SleepPhase) -> AudioLevel {
        match phase {
            SleepPhase::Awake => self.config.audio.on_wake,
            SleepPhase::Prepare => self.config.audio.on_prepare,
            SleepPhase::Sleep => self.config.audio.on_sleep,
        }
    }

    /// Apply a phase's audio level on a background thread (pactl spawns several
    /// short-lived processes; don't hold the engine lock for that).
    fn apply_audio(&self, level: AudioLevel) {
        let target = self.audio_target.clone();
        std::thread::spawn(move || {
            if let Some(desc) = audio::apply(&level) {
                *target.lock().unwrap() = Some(desc);
            }
        });
    }

    /// Apply `level` immediately (no fade) — used for previews.
    fn preview_brightness(&mut self, level: BrightnessLevel) {
        self.brightness = brightness::detect();
        self.state.brightness_backend = brightness::name(self.brightness);
        self.fade_gen.fetch_add(1, Ordering::SeqCst); // cancel any in-flight fade
        brightness::set_now(self.brightness, level.brightness, level.fan);
        *self.bright_current.lock().unwrap() = Some((level.brightness, level.fan));
    }

    fn apply_config(&mut self, config: Config) {
        self.config = config;
        self.config.save();
    }

    /// Start ringing the wake-up alarm (replacing any current one) and flag it so
    /// the overlay and desktop show a Stop button.
    fn start_alarm(&mut self) {
        let custom = self.config.sleep.wake.alarm_sound.clone();
        self.alarm = Some(sound::Alarm::start(&custom));
        self.state.alarm_active = true;
        log::info!("wake-up alarm ringing");
    }

    /// Stop the wake-up alarm if it's ringing (idempotent).
    fn stop_alarm(&mut self) {
        if self.alarm.take().is_some() {
            log::info!("wake-up alarm stopped");
        }
        self.state.alarm_active = false;
    }

    fn set_phase(&mut self, phase: SleepPhase, _trigger: SleepTrigger) {
        let prev_phase = self.state.sleep_phase;
        if prev_phase == phase {
            return;
        }
        self.state.sleep_phase = phase;
        log::info!("sleep phase -> {phase:?} ({_trigger:?})");
        // A genuine phase change silences any ringing wake-up alarm.
        self.stop_alarm();
        // Undo any safety-net actions when leaving sleep (however we wake).
        if phase == SleepPhase::Awake {
            self.revert_safety_net();
        }
        if self.config.brightness.enabled {
            // Seed the fade's "from" point when we don't yet know the live level
            // (e.g. the first transition after launch), using the brightness of
            // the phase we're leaving. Without this the fade has no start point
            // and snaps instantly — which is why a direct Awake→Sleep skipped its
            // fade while Awake→Prepare→Sleep didn't (Prepare had primed the level).
            if self.bright_current.lock().unwrap().is_none() {
                let from = self.brightness_level(prev_phase);
                *self.bright_current.lock().unwrap() = Some((from.brightness, from.fan));
            }
            let level = self.brightness_level(phase);
            self.fade_brightness(level);
        }
        if self.config.audio.enabled {
            let level = self.audio_level(phase);
            self.apply_audio(level);
        }
        self.send_osc(phase);
        self.run_command(phase);
        // Sleeping-pose feet: lock on sleep, unlock on wake.
        match phase {
            SleepPhase::Sleep => self.sleeping_pose_feet(true),
            SleepPhase::Awake => self.sleeping_pose_feet(false),
            SleepPhase::Prepare => {}
        }
        // Future: VRChat status automations also fire here.
    }

    /// Run the user's command for `phase` (via `sh -c`), if enabled and non-empty.
    /// Spawned on a thread so a slow script never blocks the engine.
    fn run_command(&self, phase: SleepPhase) {
        if !self.config.commands.enabled {
            return;
        }
        let cmd = match phase {
            SleepPhase::Awake => &self.config.commands.on_wake,
            SleepPhase::Prepare => &self.config.commands.on_prepare,
            SleepPhase::Sleep => &self.config.commands.on_sleep,
        }
        .trim()
        .to_string();
        if cmd.is_empty() {
            return;
        }
        log::info!("running {phase:?} command");
        std::thread::spawn(move || match std::process::Command::new("sh").arg("-c").arg(&cmd).spawn() {
            Ok(mut child) => {
                let _ = child.wait();
            }
            Err(e) => log::warn!("command failed to start: {e}"),
        });
    }


    /// Push a transient notice for the in-headset toast (auto-accept, status…).
    pub(crate) fn notify(&mut self, text: impl Into<String>) {
        self.state.notice = Some(text.into());
        self.state.notice_seq = self.state.notice_seq.wrapping_add(1);
    }

    /// A state snapshot with the derived `overlay_running` flag filled in.
    fn snapshot(&self) -> State {
        let mut s = self.state.clone();
        s.overlay_running = self.last_overlay_seen.is_some_and(|t| t.elapsed().as_secs() < 3);
        s.osc_target = osc::resolve_target(&self.config.osc, self.osc_target).map(|a| a.to_string());
        s.audio_target = self.audio_target.lock().unwrap().clone();
        s
    }

    // --- used by the VRChat watcher (crate-internal) ---

    pub(crate) fn vrchat_log_dir(&self) -> String {
        self.config.vrchat.log_dir.clone()
    }

    pub(crate) fn auto_launch_overlay(&self) -> bool {
        self.config.auto_launch_overlay
    }

    fn close_to_tray(&self) -> bool {
        self.config.close_to_tray
    }

    /// Start minimized needs the tray to come back from, so it follows close-to-tray.
    fn start_minimized(&self) -> bool {
        self.config.close_to_tray && self.config.start_minimized
    }

    pub(crate) fn set_vrchat(&mut self, world: Option<String>, instance: Option<String>, player_count: u32) {
        self.state.vrchat_world = world;
        self.vrchat_instance = instance;
        self.state.player_count = player_count;
    }

    /// Decide whether to play a join/leave sound, returning the configured sound
    /// path ("" = bundled default) when it should play. `alone_condition` is
    /// "were you alone before this join" / "are you alone after this leave".
    /// `key` is the player's usr id (or display name) for the friends filter.
    pub(crate) fn join_notify_sound(&self, is_join: bool, alone_condition: bool, key: &str) -> Option<String> {
        let n = &self.config.vrchat.join_notifications;
        if !n.enabled {
            return None;
        }
        if n.only_when_alone && !alone_condition {
            return None;
        }
        if n.only_when_sleep && !self.state.sleep_phase.is_active() {
            return None;
        }
        // Friends-only: filter when we have a friends list (signed in). When we
        // don't (signed out), we can't tell, so we don't suppress.
        if n.friends_only {
            if let Some(friends) = &self.friends {
                let is_friend = friends.iter().any(|f| f.id == key || f.display_name.eq_ignore_ascii_case(key));
                if !is_friend {
                    return None;
                }
            }
        }
        Some(if is_join { n.join_sound.clone() } else { n.leave_sound.clone() })
    }

    /// Update the cached friends list; `None` = signed out / unknown.
    pub(crate) fn set_friends(&mut self, friends: Option<Vec<Friend>>) {
        self.friends = friends;
    }

    /// The cached friends list, if any (for the picker, without a fetch).
    pub(crate) fn friends_list(&self) -> Option<Vec<Friend>> {
        self.friends.clone()
    }
}

type Shared = Arc<Mutex<Engine>>;

#[tauri::command]
fn get_config(engine: tauri::State<Shared>) -> Config {
    engine.lock().unwrap().config.clone()
}

#[tauri::command]
fn set_config(engine: tauri::State<Shared>, config: Config) {
    engine.lock().unwrap().apply_config(config);
}

#[tauri::command]
fn get_state(engine: tauri::State<Shared>) -> State {
    engine.lock().unwrap().snapshot()
}

#[tauri::command]
fn set_phase(engine: tauri::State<Shared>, phase: SleepPhase) {
    engine.lock().unwrap().set_phase(phase, SleepTrigger::Manual);
}

fn phase_from_str(s: &str) -> SleepPhase {
    match s {
        "prepare" => SleepPhase::Prepare,
        "sleep" => SleepPhase::Sleep,
        _ => SleepPhase::Awake,
    }
}

/// Apply a phase's brightness/fan level now (preview). `which` is awake/prepare/sleep.
#[tauri::command]
fn apply_brightness(engine: tauri::State<Shared>, which: String) {
    let mut g = engine.lock().unwrap();
    let level = g.brightness_level(phase_from_str(&which));
    g.preview_brightness(level);
}

/// Send a phase's OSC message list now (preview). `which` is awake/prepare/sleep.
#[tauri::command]
fn send_osc(engine: tauri::State<Shared>, which: String) {
    engine.lock().unwrap().send_osc(phase_from_str(&which));
}

/// Apply a phase's audio level now (preview). `which` is awake/prepare/sleep.
#[tauri::command]
fn apply_audio(engine: tauri::State<Shared>, which: String) {
    let g = engine.lock().unwrap();
    let level = g.audio_level(phase_from_str(&which));
    g.apply_audio(level);
}

/// Send a sleeping-pose now (preview). `which` is back/front/left/right.
#[tauri::command]
fn test_sleeping_pose(engine: tauri::State<Shared>, which: String) {
    let pos = match which.as_str() {
        "back" => SleepPosition::Back,
        "front" => SleepPosition::Front,
        "left" => SleepPosition::Left,
        "right" => SleepPosition::Right,
        _ => SleepPosition::Upright,
    };
    engine.lock().unwrap().send_pose(pos);
}

/// Run a phase's command now (preview). `which` is awake/prepare/sleep.
#[tauri::command]
fn test_command(engine: tauri::State<Shared>, which: String) {
    engine.lock().unwrap().run_command(phase_from_str(&which));
}

/// Preview the wake-up alarm sound (custom file if set, else the default chime).
#[tauri::command]
fn test_alarm(engine: tauri::State<Shared>) {
    let custom = engine.lock().unwrap().config.sleep.wake.alarm_sound.clone();
    sound::play_notification("alarm", &custom);
}

/// Stop the currently-ringing wake-up alarm.
#[tauri::command]
fn stop_alarm(engine: tauri::State<Shared>) {
    engine.lock().unwrap().stop_alarm();
}

/// Preview a notification sound. `kind` is "join" or "leave".
#[tauri::command]
fn test_sound(engine: tauri::State<Shared>, kind: String) {
    let custom = {
        let g = engine.lock().unwrap();
        let n = &g.config.vrchat.join_notifications;
        if kind == "leave" {
            n.leave_sound.clone()
        } else {
            n.join_sound.clone()
        }
    };
    sound::play_notification(if kind == "leave" { "leave" } else { "join" }, &custom);
}

// --- VRChat account (auth) ---

// All of these touch the network and/or the keyring, so they run async via
// spawn_blocking — a sync command would block the main (UI) thread.
#[tauri::command]
async fn vrchat_login(vrc: tauri::State<'_, SharedApi>, username: String, password: String) -> Result<LoginOutcome, String> {
    let api = vrc.inner().clone();
    tauri::async_runtime::spawn_blocking(move || api.lock().unwrap().login(&username, &password))
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn vrchat_verify_2fa(vrc: tauri::State<'_, SharedApi>, method: String, code: String) -> Result<LoginOutcome, String> {
    let api = vrc.inner().clone();
    tauri::async_runtime::spawn_blocking(move || api.lock().unwrap().verify_2fa(&method, &code))
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn vrchat_logout(vrc: tauri::State<'_, SharedApi>) -> Result<LoginStatus, String> {
    let api = vrc.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let mut a = api.lock().unwrap();
        a.logout();
        a.login_status()
    })
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn vrchat_status(vrc: tauri::State<'_, SharedApi>) -> Result<LoginStatus, String> {
    let api = vrc.inner().clone();
    tauri::async_runtime::spawn_blocking(move || api.lock().unwrap().login_status())
        .await
        .map_err(|e| e.to_string())
}

/// Manually launch the in-headset overlay now.
#[tauri::command]
fn launch_overlay(child: tauri::State<OverlayChild>) -> bool {
    overlay_launcher::launch_now(&child)
}

/// The app version (for display in the UI).
#[tauri::command]
fn app_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

/// Check GitHub for a newer release (None if up to date / offline).
#[tauri::command]
async fn check_update() -> Result<Option<update::UpdateInfo>, String> {
    tauri::async_runtime::spawn_blocking(update::check).await.map_err(|e| e.to_string())
}

/// Beyond HID access status: "absent" | "needs_rule" | "ready".
#[tauri::command]
fn beyond_status() -> &'static str {
    brightness::beyond_status()
}

/// The udev rule text (for the manual-install fallback shown in Settings).
#[tauri::command]
fn beyond_rule_text() -> String {
    udev::rule_text()
}

/// Install the Beyond udev rule (prompts for authorization via pkexec).
#[tauri::command]
async fn install_beyond_rule() -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(udev::install).await.map_err(|e| e.to_string())?
}

/// Fetch the full friends list (off the main thread) and store it in the engine
/// cache shared with the join-notifications filter. Empty on logout/rate-limit
/// (the cache is left untouched then).
fn fetch_and_cache_friends(engine: &Shared, api: &SharedApi) -> Vec<Friend> {
    let req = api.lock().unwrap().friends_request();
    let list = match req {
        Some((client, cookie)) => vrchat_api::fetch_friends(&client, &cookie),
        None => Vec::new(),
    };
    if !list.is_empty() {
        engine.lock().unwrap().set_friends(Some(list.clone()));
    }
    list
}

/// Friends list for the auto-accept picker — returns the shared cache when it's
/// already populated (e.g. by the background refresh), otherwise fetches once.
#[tauri::command]
async fn vrchat_friends(engine: tauri::State<'_, Shared>, vrc: tauri::State<'_, SharedApi>) -> Result<Vec<Friend>, String> {
    if let Some(list) = engine.lock().unwrap().friends_list() {
        if !list.is_empty() {
            return Ok(list);
        }
    }
    let (e, api) = (engine.inner().clone(), vrc.inner().clone());
    tauri::async_runtime::spawn_blocking(move || fetch_and_cache_friends(&e, &api)).await.map_err(|e| e.to_string())
}

/// Force a fresh friends fetch (the picker's ↻), updating the shared cache.
#[tauri::command]
async fn vrchat_refresh_friends(engine: tauri::State<'_, Shared>, vrc: tauri::State<'_, SharedApi>) -> Result<Vec<Friend>, String> {
    let (e, api) = (engine.inner().clone(), vrc.inner().clone());
    tauri::async_runtime::spawn_blocking(move || fetch_and_cache_friends(&e, &api)).await.map_err(|e| e.to_string())
}

/// Message templates for the picker. `kind` is "message" (accept) or
/// "requestResponse" (decline).
#[tauri::command]
async fn vrchat_messages(vrc: tauri::State<'_, SharedApi>, kind: String) -> Result<Vec<InviteMessage>, String> {
    let api = vrc.inner().clone();
    tauri::async_runtime::spawn_blocking(move || api.lock().unwrap().messages(&kind))
        .await
        .map_err(|e| e.to_string())?
}

/// Edit one message slot (rate-limited by VRChat to ~once/hour/slot).
#[tauri::command]
async fn vrchat_update_message(vrc: tauri::State<'_, SharedApi>, kind: String, slot: u32, text: String) -> Result<Vec<InviteMessage>, String> {
    let api = vrc.inner().clone();
    tauri::async_runtime::spawn_blocking(move || api.lock().unwrap().update_message(&kind, slot, &text))
        .await
        .map_err(|e| e.to_string())?
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();

    let engine: Shared = Arc::new(Mutex::new(Engine::new()));

    // VRChat log watcher: live player count + join/leave sounds (works without VR).
    vrchat::spawn(engine.clone());
    // OSCQuery discovery of VRChat's OSC port.
    osc::spawn_discovery(engine.clone());
    // Time-based sleep schedule.
    schedule::spawn(engine.clone());

    // VRChat account: validate any restored session in the background.
    let vrc: SharedApi = Arc::new(Mutex::new(Api::new()));
    {
        let v = vrc.clone();
        std::thread::spawn(move || v.lock().unwrap().restore());
    }
    // VRChat automation engine: pipeline websocket (auto-accept) + status automations.
    vrchat_feature::spawn(engine.clone(), vrc.clone());

    // Auto-launch the in-headset overlay when a Monado session starts.
    let overlay_child: OverlayChild = Arc::new(Mutex::new(None));
    overlay_launcher::spawn_watcher(engine.clone(), overlay_child.clone());

    // IPC server for the VR overlay (reads state, sends sleep/config commands).
    {
        let e = engine.clone();
        if let Err(err) = ipc::serve(move |req| {
            let mut g = e.lock().unwrap();
            g.last_overlay_seen = Some(Instant::now());
            match req {
                Request::GetConfig => Response::Config { config: g.config.clone() },
                Request::GetState => Response::State { state: g.snapshot() },
                Request::SetConfig { config } => {
                    g.apply_config(config);
                    Response::Ok
                }
                Request::SetPhase { phase, trigger } => {
                    g.set_phase(phase, trigger);
                    // Auto-sleep safety net runs only when you doze off (detection).
                    if phase == SleepPhase::Sleep && trigger == SleepTrigger::Detection {
                        safety_net::run(e.clone());
                    }
                    Response::Ok
                }
                Request::SetSleepingPosition { position } => {
                    g.last_position = position;
                    g.apply_sleeping_pose(position);
                    Response::Ok
                }
                Request::StopAlarm => {
                    g.stop_alarm();
                    Response::Ok
                }
            }
        }) {
            log::warn!("IPC server failed to start: {err} (overlay won't be able to connect)");
        }
    }

    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .manage(engine)
        .manage(vrc)
        .manage(overlay_child)
        .invoke_handler(tauri::generate_handler![
            get_config,
            set_config,
            get_state,
            set_phase,
            apply_brightness,
            send_osc,
            apply_audio,
            test_sound,
            test_command,
            test_alarm,
            stop_alarm,
            test_sleeping_pose,
            launch_overlay,
            app_version,
            check_update,
            beyond_status,
            beyond_rule_text,
            install_beyond_rule,
            vrchat_login,
            vrchat_verify_2fa,
            vrchat_logout,
            vrchat_status,
            vrchat_friends,
            vrchat_refresh_friends,
            vrchat_messages,
            vrchat_update_message
        ])
        .setup(|app| {
            // System tray: left-click opens the window; the menu has Open + Quit.
            let open = MenuItem::with_id(app, "open", "Open NemuriXR", true, None::<&str>)?;
            let quit = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&open, &quit])?;
            TrayIconBuilder::new()
                .icon(app.default_window_icon().unwrap().clone())
                .tooltip("NemuriXR")
                .menu(&menu)
                .show_menu_on_left_click(false)
                .on_menu_event(|app, event| match event.id.as_ref() {
                    "open" => show_main(app),
                    "quit" => {
                        overlay_launcher::kill(&app.state::<OverlayChild>());
                        app.exit(0);
                    }
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event {
                        show_main(tray.app_handle());
                    }
                })
                .build(app)?;

            // The window starts hidden; show it unless we start in the tray.
            if !app.state::<Shared>().lock().unwrap().start_minimized() {
                show_main(app.handle());
            }
            Ok(())
        })
        // With close-to-tray on, closing the window hides it to the tray (the
        // engine keeps running) and full quit is via the tray's Quit item.
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                let app = window.app_handle();
                if app.state::<Shared>().lock().unwrap().close_to_tray() {
                    api.prevent_close();
                    let _ = window.hide();
                } else {
                    overlay_launcher::kill(&app.state::<OverlayChild>());
                    app.exit(0);
                }
            }
        })
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

fn show_main(app: &tauri::AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
}
