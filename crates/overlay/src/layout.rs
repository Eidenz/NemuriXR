// The dashboard's three panels — rail, main, status bar — laid out from one
// anchor, the way Monadeck's dashboard is: segments of a single cylinder whose
// axis runs through the viewer, so the set wraps around you and grabbing any
// piece moves all of it. Falls back to flat quads on runtimes without
// XR_KHR_composition_layer_cylinder.
use anyhow::Result;
use openxr as xr;

use crate::mathx::{head_pose, offset_pose, qf, quat_rotate};
use crate::overlay::{cyl_layout, front_pose, posef, CylLayout, Gpu, Hit, Panel, Target, TargetId};

pub const MAIN: TargetId = 0;
pub const RAIL: TargetId = 1;
pub const BOTTOM: TargetId = 2;
pub const ALARM: TargetId = 3;
/// The grab group the three dashboard panels share.
pub const DASH: TargetId = 100;

/// Where the dashboard appears: this far ahead of the head. Also the cylinder's
/// radius, which puts its axis at the viewer.
pub const DIST: f32 = 0.8;

pub const MAIN_PX: (u32, u32) = (1040, 860);
pub const RAIL_PX: (u32, u32) = (132, 860);
pub const BOTTOM_PX: (u32, u32) = (1040, 112);
/// The cards that pop up on their own: pixels, and width in metres.
pub const COUNTDOWN_PX: (u32, u32) = (760, 360);
pub const COUNTDOWN_W: f32 = 0.48;
pub const ALARM_PX: (u32, u32) = (760, 540);
pub const ALARM_W: f32 = 0.5;
pub const TOAST_PX: (u32, u32) = (960, 280);
pub const TOAST_W: f32 = 0.56;
/// Metres per pixel — one density for all three, so type matches across them.
const M_PER_PX: f32 = 0.55 / 1040.0;
/// Space between the panels.
const GAP: f32 = 0.014;
/// The rail and the status bar float this far in front of the main panel.
const PANEL_FWD: f32 = 0.02;

/// A card's size in metres from its pixel size and its width.
pub fn card_size(px: (u32, u32), width_m: f32) -> (f32, f32) {
    (width_m, width_m * px.1 as f32 / px.0 as f32)
}

const fn metres(px: (u32, u32)) -> (f32, f32) {
    (px.0 as f32 * M_PER_PX, px.1 as f32 * M_PER_PX)
}

pub struct Dashboard {
    pub main: Panel,
    pub rail: Panel,
    pub bottom: Panel,
    /// The layout's centre (the main panel's flat pose). Moved by grabbing any
    /// panel and by summoning.
    pub anchor: xr::Posef,
}

/// This frame's curved placements (hit-test + layers).
pub struct Placement {
    pub main: CylLayout,
    pub rail: CylLayout,
    pub bottom: CylLayout,
}

impl Dashboard {
    pub fn new(gpu: &Gpu, session: &xr::Session<xr::Vulkan>) -> Result<Self> {
        let anchor = posef([0.0, 0.0, -DIST]);
        Ok(Self {
            main: Panel::new(gpu, session, MAIN_PX, metres(MAIN_PX), anchor)?,
            rail: Panel::new(gpu, session, RAIL_PX, metres(RAIL_PX), anchor)?,
            bottom: Panel::new(gpu, session, BOTTOM_PX, metres(BOTTOM_PX), anchor)?,
            anchor,
        })
    }

    /// Put the dashboard in front of the head. Upright while you're upright;
    /// once the head is well off level (lying down, reclined) it squares up to
    /// your gaze instead, so the text reads upright from the pillow too.
    pub fn summon(&mut self, hmd: &xr::Posef) {
        self.anchor = summon_pose(hmd);
    }

    /// Derive every panel's placement from the anchor.
    pub fn place(&mut self) -> Placement {
        let (main_w, main_h) = self.main.size_m;
        let (rail_w, rail_h) = self.rail.size_m;
        let (bottom_w, bottom_h) = self.bottom.size_m;
        let r = DIST;
        let rail_dx = -(main_w / 2.0 + GAP + rail_w / 2.0);
        let bottom_dy = -(main_h / 2.0 + GAP + bottom_h / 2.0);
        // Flat poses (the quad fallback).
        self.main.pose = self.anchor;
        self.rail.pose = offset_pose(&self.anchor, rail_dx, 0.0, PANEL_FWD);
        self.bottom.pose = offset_pose(&self.anchor, 0.0, bottom_dy, PANEL_FWD);
        // Curved: arc lengths become angles around the shared axis.
        let rail_yaw = main_w / (2.0 * r) + GAP / r + rail_w / (2.0 * (r - PANEL_FWD));
        Placement {
            main: cyl_layout(&self.anchor, r, r, 0.0, 0.0, main_w, main_h),
            rail: cyl_layout(&self.anchor, r, r - PANEL_FWD, rail_yaw, 0.0, rail_w, rail_h),
            bottom: cyl_layout(&self.anchor, r, r - PANEL_FWD, 0.0, bottom_dy, bottom_w, bottom_h),
        }
    }

    /// The three panels as laser targets sharing one grab group.
    pub fn targets(&self, placed: &Placement, curved: bool) -> [Target; 3] {
        let grab = Some((DASH, self.anchor));
        let hit = |panel: &Panel, cyl: &CylLayout| if curved { Hit::Cyl(*cyl) } else { Hit::Flat { pose: panel.pose, size: panel.size_m } };
        [
            Target { id: MAIN, hit: hit(&self.main, &placed.main), grab },
            Target { id: RAIL, hit: hit(&self.rail, &placed.rail), grab },
            Target { id: BOTTOM, hit: hit(&self.bottom, &placed.bottom), grab },
        ]
    }
}

/// How far the head's own up has swung from world up before a summoned panel
/// squares up to the gaze instead of standing upright.
const TILT_AFTER_DEG: f32 = 35.0;

pub fn summon_pose(hmd: &xr::Posef) -> xr::Posef {
    let up = quat_rotate(qf(&hmd.orientation), [0.0, 1.0, 0.0]);
    if up[1] < TILT_AFTER_DEG.to_radians().cos() {
        head_pose(hmd, DIST, 0.0)
    } else {
        front_pose(hmd, DIST, 0.0)
    }
}

/// Eases a head-locked card after the head (frame-rate independent), so a turn
/// of the head reads as the card catching up rather than being glued on.
pub struct Follow {
    pose: Option<xr::Posef>,
    last: std::time::Instant,
}

impl Follow {
    pub fn new() -> Self {
        Self { pose: None, last: std::time::Instant::now() }
    }

    /// Forget the current spot: the next `toward` starts at its target.
    pub fn reset(&mut self) {
        self.pose = None;
    }

    /// Step toward `target` with time constant `tau` (s), facing `hmd`.
    pub fn toward(&mut self, target: xr::Posef, hmd: &xr::Posef, tau: f32) -> xr::Posef {
        let now = std::time::Instant::now();
        let dt = now.duration_since(self.last).as_secs_f32().min(0.1);
        self.last = now;
        let mut pose = self.pose.unwrap_or(target);
        let k = 1.0 - (-dt / tau).exp();
        pose.position.x += (target.position.x - pose.position.x) * k;
        pose.position.y += (target.position.y - pose.position.y) * k;
        pose.position.z += (target.position.z - pose.position.z) * k;
        pose.orientation = crate::mathx::facing_head(&pose.position, hmd);
        self.pose = Some(pose);
        pose
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mathx::{quat_from_axis_angle, quatf, raycast_cylinder, vec3f};

    #[test]
    fn upright_heads_get_an_upright_panel_lying_heads_a_tilted_one() {
        let level = xr::Posef::IDENTITY;
        let p = summon_pose(&level);
        let up = quat_rotate(qf(&p.orientation), [0.0, 1.0, 0.0]);
        assert!(up[1] > 0.999, "level head: panel stands upright");
        // On your back: the head pitched 90° up, looking at the ceiling.
        let lying = xr::Posef { orientation: quatf(quat_from_axis_angle([1.0, 0.0, 0.0], std::f32::consts::FRAC_PI_2)), position: vec3f([0.0, 0.3, 0.0]) };
        let p = summon_pose(&lying);
        assert!((p.position.y - (0.3 + DIST)).abs() < 1e-4, "panel hangs above the face");
        let up = quat_rotate(qf(&p.orientation), [0.0, 1.0, 0.0]);
        let head_up = quat_rotate(qf(&lying.orientation), [0.0, 1.0, 0.0]);
        let d = up[0] * head_up[0] + up[1] * head_up[1] + up[2] * head_up[2];
        assert!(d > 0.999, "its up follows the head's, so text reads upright");
    }

    /// The panels must tile the cylinder without overlapping: aiming from the
    /// axis at the middle of each lands on that panel and no other.
    #[test]
    fn panels_tile_without_overlap() {
        let anchor = posef([0.0, 0.0, -DIST]);
        let (mw, mh) = metres(MAIN_PX);
        let (rw, rh) = metres(RAIL_PX);
        let (bw, bh) = metres(BOTTOM_PX);
        let r = DIST;
        let rail_yaw = mw / (2.0 * r) + GAP / r + rw / (2.0 * (r - PANEL_FWD));
        let bottom_dy = -(mh / 2.0 + GAP + bh / 2.0);
        let layouts = [
            cyl_layout(&anchor, r, r, 0.0, 0.0, mw, mh),
            cyl_layout(&anchor, r, r - PANEL_FWD, rail_yaw, 0.0, rw, rh),
            cyl_layout(&anchor, r, r - PANEL_FWD, 0.0, bottom_dy, bw, bh),
        ];
        let hits = |aim: &xr::Posef| -> Vec<bool> { layouts.iter().map(|l| raycast_cylinder(aim, &l.pose, l.radius, l.central_angle, l.height).is_some()).collect() };
        let aim = |yaw: f32, y: f32| xr::Posef { orientation: quatf(quat_from_axis_angle([0.0, 1.0, 0.0], yaw)), position: vec3f([0.0, y, 0.0]) };
        assert_eq!(hits(&aim(0.0, 0.0)), [true, false, false]);
        assert_eq!(hits(&aim(rail_yaw, 0.0)), [false, true, false], "the rail sits to the LEFT (positive yaw about +Y)");
        assert_eq!(hits(&aim(0.0, bottom_dy)), [false, false, true]);
        // The gap between main and rail belongs to neither.
        let gap_yaw = mw / (2.0 * r) + GAP / (2.0 * r);
        assert_eq!(hits(&aim(gap_yaw, 0.0)), [false, false, false]);
    }
}
