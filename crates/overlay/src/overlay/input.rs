// Controller input: an OpenXR action set (aim/grip poses, trigger, squeeze,
// system button, haptics) plus the per-frame interaction logic — raycast the
// laser onto a set of target panels, click via trigger, grab-to-move via grip
// squeeze, and detect the SYSTEM double-press that toggles the menu.
//
// Generalised from monado-frame: the loop takes a list of `Target`s (flat quads
// or segments of the dashboard cylinder) and returns where each panel was
// pointed at, what to move, and the laser ray to draw.
use std::time::Instant;

use anyhow::Result;
use openxr as xr;

use crate::mathx::{locate_pose, pose_compose, pose_invert, raycast, raycast_cylinder};

use super::panel::CylLayout;

const GRAB_START: f32 = 0.40; // grip FORCE to start grabbing a panel
const GRAB_RELEASE: f32 = 0.15;

/// Identifies an interactable panel for one frame (caller assigns the ids).
pub type TargetId = u32;

/// The surface a target is hit-tested against — the same shape it's drawn as.
#[derive(Clone, Copy)]
pub enum Hit {
    Flat { pose: xr::Posef, size: (f32, f32) },
    Cyl(CylLayout),
}

impl Hit {
    fn raycast(&self, aim: &xr::Posef) -> Option<(f32, f32, f32)> {
        match self {
            Hit::Flat { pose, size } => raycast(aim, pose, *size),
            Hit::Cyl(l) => raycast_cylinder(aim, &l.pose, l.radius, l.central_angle, l.height),
        }
    }
}

/// One interactable panel this frame.
#[derive(Clone, Copy)]
pub struct Target {
    pub id: TargetId,
    pub hit: Hit,
    /// What gripping this panel moves: `(group, pose)`. Panels laid out from one
    /// anchor share a group and hand in the anchor's pose, so grabbing any of
    /// them moves the set. `None` = not movable (head-locked cards).
    pub grab: Option<(TargetId, xr::Posef)>,
}

#[derive(Default)]
pub struct Interaction {
    /// Per-panel pointer hit in normalised (u, v, pressed) coordinates.
    pub pointers: Vec<(TargetId, (f32, f32, bool))>,
    /// The laser ray to draw this frame: (controller aim pose, length).
    pub laser: Option<(xr::Posef, f32)>,
    /// Grab groups moved this frame; caller applies the new (group) pose.
    pub moves: Vec<(TargetId, xr::Posef)>,
    /// True if a controller is interacting with any panel (for input blocking).
    pub pointing_panel: bool,
    /// The hand whose laser is on a panel (true = left) — where hover ticks go.
    pub hand_left: Option<bool>,
    /// A trigger press landed on a panel this frame.
    pub clicked: bool,
}

impl Interaction {
    pub fn pointer(&self, target: TargetId) -> Option<(f32, f32, bool)> {
        self.pointers.iter().find(|(t, _)| *t == target).map(|(_, p)| *p)
    }
}

pub struct Input {
    action_set: xr::ActionSet,
    left_path: xr::Path,
    right_path: xr::Path,
    select: xr::Action<f32>,
    grab: xr::Action<f32>,
    a_button: xr::Action<bool>,
    b_button: xr::Action<bool>,
    haptic: xr::Action<xr::Haptic>,
    aim_left: xr::Space,
    aim_right: xr::Space,
    grip_left: xr::Space,
    // A-button double-press detection state
    btn_prev: bool,
    last_press: Option<Instant>,
    btn_active_prev: bool,
    last_active_change: Option<Instant>,
    // grab state: (group, hand index, controller→group relative pose)
    grabbed: Option<(TargetId, usize, xr::Posef)>,
    prev_click: [bool; 2],
}

impl Input {
    pub fn new(instance: &xr::Instance, session: &xr::Session<xr::Vulkan>) -> Result<Self> {
        let action_set = instance.create_action_set("nemurixr", "NemuriXR controls", 0)?;
        let left_path = instance.string_to_path("/user/hand/left")?;
        let right_path = instance.string_to_path("/user/hand/right")?;
        let aim = action_set.create_action::<xr::Posef>("aim", "Aim pose", &[left_path, right_path])?;
        let grip = action_set.create_action::<xr::Posef>("grippose", "Grip pose", &[left_path, right_path])?;
        let select = action_set.create_action::<f32>("select", "Select", &[left_path, right_path])?;
        let grab = action_set.create_action::<f32>("grab", "Grab", &[left_path, right_path])?;
        // A toggles the menu (right hand). A/B on either hand also cancel sleep
        // detection — so both are bound on both hands.
        let a_button = action_set.create_action::<bool>("abutton", "A button (show/hide)", &[left_path, right_path])?;
        let b_button = action_set.create_action::<bool>("bbutton", "B button (cancel)", &[left_path, right_path])?;
        let haptic = action_set.create_action::<xr::Haptic>("haptic", "Haptic tick", &[left_path, right_path])?;
        let index_profile = instance.string_to_path("/interaction_profiles/valve/index_controller")?;
        instance.suggest_interaction_profile_bindings(
            index_profile,
            &[
                xr::Binding::new(&aim, instance.string_to_path("/user/hand/left/input/aim/pose")?),
                xr::Binding::new(&aim, instance.string_to_path("/user/hand/right/input/aim/pose")?),
                xr::Binding::new(&grip, instance.string_to_path("/user/hand/left/input/grip/pose")?),
                xr::Binding::new(&grip, instance.string_to_path("/user/hand/right/input/grip/pose")?),
                xr::Binding::new(&select, instance.string_to_path("/user/hand/left/input/trigger/value")?),
                xr::Binding::new(&select, instance.string_to_path("/user/hand/right/input/trigger/value")?),
                xr::Binding::new(&grab, instance.string_to_path("/user/hand/left/input/squeeze/force")?),
                xr::Binding::new(&grab, instance.string_to_path("/user/hand/right/input/squeeze/force")?),
                xr::Binding::new(&a_button, instance.string_to_path("/user/hand/left/input/a/click")?),
                xr::Binding::new(&a_button, instance.string_to_path("/user/hand/right/input/a/click")?),
                xr::Binding::new(&b_button, instance.string_to_path("/user/hand/left/input/b/click")?),
                xr::Binding::new(&b_button, instance.string_to_path("/user/hand/right/input/b/click")?),
                xr::Binding::new(&haptic, instance.string_to_path("/user/hand/left/output/haptic")?),
                xr::Binding::new(&haptic, instance.string_to_path("/user/hand/right/output/haptic")?),
            ],
        )?;
        session.attach_action_sets(&[&action_set])?;
        let aim_left = aim.create_space(session, left_path, xr::Posef::IDENTITY)?;
        let aim_right = aim.create_space(session, right_path, xr::Posef::IDENTITY)?;
        let grip_left = grip.create_space(session, left_path, xr::Posef::IDENTITY)?;

        Ok(Self {
            action_set,
            left_path,
            right_path,
            select,
            grab,
            a_button,
            b_button,
            haptic,
            aim_left,
            aim_right,
            grip_left,
            btn_prev: false,
            last_press: None,
            btn_active_prev: false,
            last_active_change: None,
            grabbed: None,
            prev_click: [false, false],
        })
    }

    pub fn sync(&self, session: &xr::Session<xr::Vulkan>) -> Result<()> {
        session.sync_actions(&[(&self.action_set).into()])?;
        Ok(())
    }

    pub fn clear_grab(&mut self) {
        self.grabbed = None;
    }

    /// Left grip pose in `space` (for hand-locked panels, e.g. a wrist card).
    pub fn grip_left_pose(&self, space: &xr::Space, time: xr::Time) -> Option<xr::Posef> {
        locate_pose(&self.grip_left, space, time)
    }

    /// True on the frame a double-tap of the right controller's A button
    /// completes. Ignores edges briefly around an action active-state flip (a
    /// controller waking otherwise fakes a press).
    pub fn a_double_press(&mut self, session: &xr::Session<xr::Vulkan>) -> Result<bool> {
        let s = self.a_button.state(session, self.right_path)?;
        let active = s.is_active;
        let down = s.is_active && s.current_state;
        if active != self.btn_active_prev {
            self.btn_active_prev = active;
            self.last_active_change = Some(Instant::now());
        }
        let settled = self.last_active_change.is_none_or(|t| t.elapsed().as_millis() > 150);
        let mut toggled = false;
        if down && !self.btn_prev && settled {
            let now = Instant::now();
            if self.last_press.is_some_and(|t| now.duration_since(t).as_millis() < 400) {
                toggled = true;
                self.last_press = None;
            } else {
                self.last_press = Some(now);
            }
        }
        self.btn_prev = down;
        Ok(toggled)
    }

    /// Any deliberate controller input this frame — used to cancel sleep
    /// detection. Deliberately excludes grip: it's easily squeezed while dozing
    /// off with controllers in hand. Trigger / A / B on either hand only.
    pub fn any_input(&self, session: &xr::Session<xr::Vulkan>) -> Result<bool> {
        for path in [self.left_path, self.right_path] {
            if self.select.state(session, path)?.current_state > 0.15 {
                return Ok(true);
            }
            let a = self.a_button.state(session, path)?;
            if a.is_active && a.current_state {
                return Ok(true);
            }
            let b = self.b_button.state(session, path)?;
            if b.is_active && b.current_state {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// A firm haptic tick on the given hand — a click (ignored if the controller
    /// is absent).
    pub fn pulse(&self, session: &xr::Session<xr::Vulkan>, hand_left: bool) {
        self.pulse_with(session, hand_left, 0.5, 28);
    }

    /// A light tick — the laser moved onto a new control.
    pub fn pulse_hover(&self, session: &xr::Session<xr::Vulkan>, hand_left: bool) {
        self.pulse_with(session, hand_left, 0.16, 9);
    }

    pub fn pulse_with(&self, session: &xr::Session<xr::Vulkan>, hand_left: bool, amplitude: f32, millis: i64) {
        let path = if hand_left { self.left_path } else { self.right_path };
        let v = xr::HapticVibration::new().amplitude(amplitude).frequency(0.0).duration(xr::Duration::from_nanos(millis * 1_000_000));
        let _ = self.haptic.apply_feedback(session, path, &v);
    }

    /// One frame of pointing/grabbing against `targets`.
    pub fn process(&mut self, session: &xr::Session<xr::Vulkan>, space: &xr::Space, time: xr::Time, targets: &[Target]) -> Result<Interaction> {
        let mut out = Interaction::default();
        let hands = [(self.left_path, &self.aim_left), (self.right_path, &self.aim_right)];

        // Continue an active grab (drop it if its group went away or grip released).
        if let Some((group, hand, rel)) = self.grabbed {
            if !targets.iter().any(|t| t.grab.is_some_and(|(g, _)| g == group)) {
                self.grabbed = None;
            } else {
                let (path, aim) = hands[hand];
                let held = self.grab.state(session, path)?.current_state > GRAB_RELEASE;
                match locate_pose(aim, space, time) {
                    Some(pose) if held => {
                        out.pointing_panel = true;
                        out.moves.push((group, pose_compose(&pose, &rel)));
                    }
                    _ => self.grabbed = None,
                }
            }
        }

        if self.grabbed.is_none() && !targets.is_empty() {
            for (i, (path, aim)) in hands.iter().enumerate() {
                let Some(pose) = locate_pose(aim, space, time) else {
                    self.prev_click[i] = false;
                    continue;
                };
                // Nearest target the ray hits.
                let mut best: Option<(&Target, f32, (f32, f32))> = None;
                for tgt in targets {
                    if let Some((u, v, t)) = tgt.hit.raycast(&pose) {
                        if best.is_none_or(|(_, bt, _)| t < bt) {
                            best = Some((tgt, t, (u, v)));
                        }
                    }
                }
                if let Some((tgt, t, (u, v))) = best {
                    out.laser = Some((pose, t));
                    out.pointing_panel = true;
                    out.hand_left = Some(*path == self.left_path);
                    let down = self.select.state(session, *path)?.current_state > 0.5;
                    if down && !self.prev_click[i] {
                        out.clicked = true;
                        self.pulse(session, *path == self.left_path);
                    }
                    self.prev_click[i] = down;
                    let grip = self.grab.state(session, *path)?.current_state;
                    match tgt.grab {
                        Some((group, gpose)) if self.grabbed.is_none() && grip > GRAB_START => {
                            self.grabbed = Some((group, i, pose_compose(&pose_invert(&pose), &gpose)));
                            out.laser = None;
                        }
                        _ => out.pointers.push((tgt.id, (u, v, down))),
                    }
                } else {
                    self.prev_click[i] = false;
                }
            }
        }

        Ok(out)
    }
}
