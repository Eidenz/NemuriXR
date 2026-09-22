// Shared reactive state (Svelte 5 runes). Polls the overlay/core over the Tauri
// IPC bridge; edits flow back via `save()` (debounced).
import { getConfig, setConfig, getState, setPhase, stopAlarm, vrchatStatus, vrchatFriends, vrchatRefreshFriends, beyondStatus, appVersion, checkUpdate } from "./api";
import type { BeyondStatus, UpdateInfo } from "./api";
import type { Config, Friend, LoginStatus, SleepPhase, State } from "./types";

const ls = typeof localStorage !== "undefined" ? localStorage : null;
const NAMES_KEY = "nemurixr.friendNames";
function loadNames(): Record<string, string> {
  try {
    return JSON.parse(ls?.getItem(NAMES_KEY) ?? "{}");
  } catch {
    return {};
  }
}

export const app = $state<{
  config: Config | null;
  state: State | null;
  connected: boolean;
  vrchatLogin: LoginStatus;
  vrchatFriends: Friend[];
  /** id → display name cache, so whitelisted friends show names without a fetch. */
  friendNames: Record<string, string>;
  /** Bigscreen Beyond HID access status (for the udev-rule prompt). */
  beyondStatus: BeyondStatus;
  /** App version string (e.g. "0.3.0"). */
  version: string;
  /** A newer release, if one is available. */
  update: UpdateInfo | null;
  /** A section another view asked to open ({ tab, section }); the page shell consumes it. */
  navRequest: { tab: string; section?: string } | null;
}>({
  config: null,
  state: null,
  connected: false,
  vrchatLogin: { logged_in: false, username: null },
  vrchatFriends: [],
  friendNames: loadNames(),
  beyondStatus: "absent",
  version: "",
  update: null,
  navRequest: null,
});

/** Ask the page shell to show a tab (and sub-section) — e.g. a "Save as profile" link. */
export function goTo(tab: string, section?: string) {
  app.navRequest = { tab, section };
}

function persistNames() {
  ls?.setItem(NAMES_KEY, JSON.stringify(app.friendNames));
}
/** Remember a friend's display name (persisted) for the whitelist chips. */
export function cacheFriendName(id: string, name: string) {
  app.friendNames[id] = name;
  persistNames();
}

let friendsLoaded = false;
/** Fetch the friends list once (cached across tab switches); `force` re-fetches.
 * Both share the backend's friends cache (also used by join notifications). */
export async function loadVrchatFriends(force = false) {
  if (!force && (friendsLoaded || app.vrchatFriends.length > 0)) return;
  try {
    app.vrchatFriends = force ? await vrchatRefreshFriends() : await vrchatFriends();
    friendsLoaded = true;
    for (const f of app.vrchatFriends) app.friendNames[f.id] = f.display_name;
    persistNames();
  } catch (e) {
    console.error("vrchatFriends failed", e);
  }
}

export async function loadVrchatLogin() {
  try {
    app.vrchatLogin = await vrchatStatus();
  } catch (e) {
    console.error("vrchatStatus failed", e);
  }
}

let timer: ReturnType<typeof setInterval> | undefined;
let beyondTimer: ReturnType<typeof setInterval> | undefined;
let saveTimer: ReturnType<typeof setTimeout> | undefined;

/** Refresh the Bigscreen Beyond access status (drives the udev-rule prompt). */
export async function checkBeyond() {
  try {
    app.beyondStatus = await beyondStatus();
  } catch {
    // ignore — leave the last known status
  }
}

/** Load the app version, and check GitHub for a newer release (best-effort). */
export async function loadVersion() {
  try {
    app.version = await appVersion();
  } catch {
    /* ignore */
  }
}
export async function checkForUpdate() {
  try {
    app.update = await checkUpdate();
  } catch {
    app.update = null;
  }
}

export async function load() {
  try {
    app.config = await getConfig();
    app.connected = true;
  } catch (e) {
    console.error("getConfig failed", e);
    app.connected = false;
  }
}

/** Persist the current config now. */
export async function save() {
  if (!app.config) return;
  try {
    await setConfig($state.snapshot(app.config) as Config);
  } catch (e) {
    console.error("setConfig failed", e);
  }
}

/** Persist after a short idle (coalesces slider drags). */
export function saveSoon() {
  if (saveTimer) clearTimeout(saveTimer);
  saveTimer = setTimeout(save, 300);
}

export async function setSleepPhase(phase: SleepPhase) {
  try {
    await setPhase(phase);
    if (app.state) app.state.sleep_phase = phase;
  } catch (e) {
    console.error("setPhase failed", e);
  }
}

/** Stop the ringing wake-up alarm (reflects locally so the banner hides at once). */
export async function stopAlarmNow() {
  if (app.state) app.state.alarm_active = false;
  try {
    await stopAlarm();
  } catch (e) {
    console.error("stopAlarm failed", e);
  }
}

async function tick() {
  try {
    app.state = await getState();
    app.connected = true;
    if (!app.config) app.config = await getConfig();
    // Cheap in-process command; keeps login state fresh (e.g. after the
    // startup session restore validates).
    app.vrchatLogin = await vrchatStatus();
  } catch {
    app.connected = false;
  }
}

export function startPolling() {
  stopPolling();
  load();
  tick();
  timer = setInterval(tick, 1000);
  // Beyond status changes rarely (plug/unplug) — poll it slowly.
  checkBeyond();
  beyondTimer = setInterval(checkBeyond, 5000);
  // One-shot on launch.
  loadVersion();
  checkForUpdate();
}

export function stopPolling() {
  if (timer) clearInterval(timer);
  timer = undefined;
  if (beyondTimer) clearInterval(beyondTimer);
  beyondTimer = undefined;
}
