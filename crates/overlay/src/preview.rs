//! `--preview [dir]`: renders every panel to PNGs with a tiny software
//! rasteriser — real egui layout and tessellation, no GPU or headset — so the
//! design can be checked (and screenshotted) outside VR. Same approach as
//! Monadeck's `--toast-preview`.
//!
//! Besides one PNG per panel/state, `dashboard-*.png` composes rail + main +
//! status bar the way they float in the headset (flattened).
use std::collections::HashMap;
use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::Result;
use nemurixr_core::config::{NightProfile, ProfileIcon, SleepPose};
use nemurixr_core::{Config, SleepPhase, State};

use crate::layout::{ALARM_PX, BOTTOM_PX, COUNTDOWN_PX, MAIN_PX, RAIL_PX, TOAST_PX};
use crate::overlay::{make_context, PPP};
use crate::toast::{Kind, Toast, Toasts};
use crate::ui::{self, Page, Snapshot, UiState};

/// The gap between dashboard panels, in pixels at the panels' density.
const GAP_PX: u32 = 26;

struct Tex {
    size: [usize; 2],
    px: Vec<egui::Color32>,
}

/// A premultiplied-alpha float image (a panel as the compositor receives it).
struct Layer {
    w: usize,
    h: usize,
    px: Vec<[f32; 4]>,
}

struct Shooter {
    ctx: egui::Context,
    textures: HashMap<egui::TextureId, Tex>,
    /// egui's clock, advanced well past every animation between frames.
    time: f64,
}

impl Shooter {
    fn new() -> Self {
        let ctx = make_context();
        if std::env::var_os("NEMURI_PREVIEW_NOFEATHER").is_some() {
            ctx.tessellation_options_mut(|o| o.feathering = false);
        }
        let mut s = Self { ctx, textures: HashMap::new(), time: 0.0 };
        // egui applies the pixel scale on its first pass (that frame lays out on
        // a default 10000-point screen): warm the context up like the overlay does.
        s.frame(MAIN_PX, None, |_| {});
        s
    }

    fn frame(&mut self, px: (u32, u32), pointer: Option<egui::Pos2>, build: impl FnMut(&egui::Context)) -> egui::FullOutput {
        self.time += 5.0;
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(px.0 as f32 / PPP, px.1 as f32 / PPP))),
            time: Some(self.time),
            events: pointer.map(egui::Event::PointerMoved).into_iter().collect(),
            ..Default::default()
        };
        let out = self.ctx.run(raw, build);
        for (id, delta) in &out.textures_delta.set {
            apply_delta(&mut self.textures, *id, delta);
        }
        out
    }

    /// Two passes (the first settles animations and page fades), then rasterise.
    fn shoot(&mut self, px: (u32, u32), pointer: Option<egui::Pos2>, mut build: impl FnMut(&egui::Context)) -> Layer {
        self.frame(px, pointer, &mut build);
        let out = self.frame(px, pointer, |ctx| {
            build(ctx);
            if let Some(p) = pointer {
                crate::overlay::panel::draw_cursor(ctx, p, false);
            }
        });
        let prims = self.ctx.tessellate(out.shapes, out.pixels_per_point);
        rasterise(&prims, &self.textures, out.pixels_per_point, (px.0 as usize, px.1 as usize))
    }
}

fn sample_state(phase: SleepPhase, in_world: bool) -> State {
    State {
        sleep_phase: phase,
        player_count: if in_world { 7 } else { 0 },
        vrchat_world: in_world.then(|| "Foliage Sleep — Rainy Cabin".to_string()),
        brightness_backend: Some("Bigscreen Beyond".to_string()),
        ..State::default()
    }
}

fn sample_config() -> Config {
    let mut cfg = Config::default();
    cfg.sleep.schedule_enabled = true;
    cfg.sleep.sleep_at = "23:30".into();
    cfg.sleep.wake.enabled = true;
    cfg.sleep.wake.alarm_enabled = true;
    cfg.sleep.wake_at = "07:30".into();
    cfg.sleep.detection_enabled = true;
    cfg.sleep.detection_poses = ["On my back", "Left side", "Right side"].iter().map(|n| SleepPose { name: n.to_string(), gravity: [0.0, 0.0, 1.0] }).collect();
    cfg.brightness.enabled = true;
    cfg.vrchat.sleeping_pose.enabled = true;
    cfg.vrchat.join_notifications.enabled = true;
    // Three night profiles; the live settings match the second.
    let mut open = cfg.clone();
    open.vrchat.auto_accept.enabled = true;
    open.vrchat.status_automations.enabled = true;
    cfg.profiles.push(NightProfile::from_config(&open, "Open house", ProfileIcon::House));
    cfg.profiles.push(NightProfile::from_config(&cfg, "Close friends", ProfileIcon::Star));
    let mut solo = cfg.clone();
    solo.vrchat.join_notifications.enabled = false;
    cfg.profiles.push(NightProfile::from_config(&solo, "Solo night", ProfileIcon::Moon));
    cfg
}

pub fn run(dir: &Path) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    let mut sh = Shooter::new();
    let save = |name: &str, layer: &Layer| -> Result<()> {
        let path = dir.join(format!("{name}.png"));
        over_backdrop(layer).save(&path)?;
        println!("{}", path.display());
        Ok(())
    };

    // --- the dashboard: every page and state -----------------------------------
    struct Case {
        name: &'static str,
        page: Page,
        phase: SleepPhase,
        connected: bool,
        in_world: bool,
        capture: Option<(u32, f32)>,
        poses: bool,
        hour: u32,
        /// Laser position on the main panel (points), to show a hover state.
        pointer: Option<egui::Pos2>,
        /// Night profiles: as sampled (the live settings match one), edited so
        /// none matches, or none saved at all.
        profiles: Profiles,
    }
    #[derive(Clone, Copy)]
    enum Profiles {
        Matching,
        Custom,
        None,
    }
    let base = Case { name: "", page: Page::Home, phase: SleepPhase::Awake, connected: true, in_world: true, capture: None, poses: true, hour: 22, pointer: None, profiles: Profiles::Matching };
    let cases = [
        Case { name: "home-awake", ..base },
        Case { name: "home-awake-custom", profiles: Profiles::Custom, ..base },
        Case { name: "home-awake-no-profiles", profiles: Profiles::None, ..base },
        Case { name: "home-awake-hover", pointer: Some(egui::pos2(420.0, 170.0)), ..base },
        Case { name: "home-prepare", phase: SleepPhase::Prepare, hour: 23, ..base },
        Case { name: "home-sleep", phase: SleepPhase::Sleep, hour: 2, ..base },
        Case { name: "home-offline", connected: false, in_world: false, hour: 9, ..base },
        Case { name: "automations", page: Page::Automations, ..base },
        Case { name: "automations-hover", page: Page::Automations, pointer: Some(egui::pos2(500.0, 300.0)), ..base },
        Case { name: "automations-offline", page: Page::Automations, connected: false, ..base },
        Case { name: "detection", page: Page::Detection, ..base },
        Case { name: "detection-no-poses", page: Page::Detection, poses: false, ..base },
        Case { name: "detection-capture", page: Page::Detection, capture: Some((3, 0.56)), ..base },
        Case { name: "about", page: Page::About, ..base },
    ];
    for c in cases {
        let state = sample_state(c.phase, c.in_world);
        let mut cfg = sample_config();
        if !c.poses {
            cfg.sleep.detection_poses.clear();
        }
        match c.profiles {
            Profiles::Matching => {}
            Profiles::Custom => cfg.vrchat.auto_accept.max_players = 3,
            Profiles::None => cfg.profiles.clear(),
        }
        let clock = format!("{:02}:41", c.hour);
        let snap = Snapshot { phase: c.phase, connected: c.connected, clock: &clock, hour: c.hour, state: &state, capture: c.capture, fade_in: 0.0, alpha: 240 };
        let mut st = UiState::new();
        st.page = c.page;
        let mut changed = false;
        let main = sh.shoot(MAIN_PX, c.pointer, |ctx| {
            ui::build_main(ctx, &mut st, &snap, &mut cfg, &mut changed);
        });
        save(&format!("main-{}", c.name), &main)?;
        // The whole dashboard, for the states that change the chrome too.
        if c.pointer.is_none() && c.capture.is_none() {
            let rail = sh.shoot(RAIL_PX, None, |ctx| ui::build_rail(ctx, &mut st, &snap));
            let bottom = sh.shoot(BOTTOM_PX, None, |ctx| ui::build_bottom(ctx, &mut st, &snap));
            let path = dir.join(format!("dashboard-{}.png", c.name));
            compose_dashboard(&rail, &main, &bottom).save(&path)?;
            println!("{}", path.display());
        }
    }

    // Mid-summon: the fade must take the panel's shell with it, not just its
    // contents (a half-faded card over a fully opaque slab would pop).
    {
        let state = sample_state(SleepPhase::Awake, true);
        let mut cfg = sample_config();
        let snap = Snapshot { phase: SleepPhase::Awake, connected: true, clock: "22:41", hour: 22, state: &state, capture: None, fade_in: 0.6, alpha: 240 };
        let mut st = UiState::new();
        let mut changed = false;
        let main = sh.shoot(MAIN_PX, None, |ctx| {
            ui::build_main(ctx, &mut st, &snap, &mut cfg, &mut changed);
        });
        save("main-home-summoning", &main)?;
    }

    // --- the cards that pop up on their own --------------------------------------
    for (name, secs, frac) in [("countdown-start", 29, 0.96), ("countdown-late", 7, 0.22)] {
        let layer = sh.shoot(COUNTDOWN_PX, None, |ctx| ui::build_countdown(ctx, secs, frac, 240));
        save(name, &layer)?;
    }
    let layer = sh.shoot(ALARM_PX, None, |ctx| {
        ui::build_alarm(ctx, "07:30", 240);
    });
    save("alarm", &layer)?;
    let layer = sh.shoot(ALARM_PX, Some(egui::pos2(250.0, 290.0)), |ctx| {
        ui::build_alarm(ctx, "07:30", 240);
    });
    save("alarm-hover", &layer)?;

    // --- toasts, through their unfold ----------------------------------------------
    let pose = openxr::Posef::IDENTITY;
    type Frames = &'static [(&'static str, f32)];
    let cases: [(&str, Toast, usize, Frames); 7] = [
        ("toast-welcome", Toast::new(Kind::Welcome, "NemuriXR is ready", "Double-tap A on your right controller to open the menu"), 0, &[("line", 0.07), ("opening", 0.2), ("open", 1.6), ("folding", 6.45)]),
        ("toast-accepted", Toast::from_notice("Accepted invite from Nyx"), 0, &[("open", 1.6)]),
        ("toast-accepted-queued", Toast::from_notice("Accepted invite from Nyx"), 2, &[("open", 1.0)]),
        ("toast-declined", Toast::from_notice("Declined invite from a_rather_long_player_name_that_keeps_going_and_going"), 0, &[("open", 1.6)]),
        ("toast-status", Toast::from_notice("Status → ask me"), 0, &[("open", 1.6)]),
        ("toast-sleep", Toast::for_phase(SleepPhase::Sleep, &sample_config()), 0, &[("open", 1.6)]),
        ("toast-awake", Toast::for_phase(SleepPhase::Awake, &sample_config()), 0, &[("open", 1.6)]),
    ];
    // The same card at the sleep-mode dim.
    {
        let mut toasts = Toasts::new();
        toasts.push(Toast::from_notice("Accepted invite from Nyx"));
        let start = Instant::now();
        toasts.tick(start, Some(&pose));
        let now = start + Duration::from_secs_f32(1.6);
        toasts.update(now, None);
        let layer = sh.shoot(TOAST_PX, None, |ctx| toasts.draw(ctx, now, 0, 0.4));
        save("toast-accepted-asleep", &layer)?;
    }
    for (name, toast, extra, frames) in cases {
        let mut toasts = Toasts::new();
        toasts.push(toast);
        let start = Instant::now();
        toasts.tick(start, Some(&pose));
        for i in 0..extra {
            toasts.push(Toast::new(Kind::Info, format!("queued {i}"), ""));
        }
        for (suffix, secs) in frames {
            let now = start + Duration::from_secs_f32(*secs);
            let queued = toasts.update(now, None).map_or(0, |(_, q)| q);
            let layer = sh.shoot(TOAST_PX, None, |ctx| toasts.draw(ctx, now, queued, 1.0));
            save(&format!("{name}-{suffix}"), &layer)?;
        }
    }
    Ok(())
}

/// Rail + main + status bar as they float in the headset, flattened.
fn compose_dashboard(rail: &Layer, main: &Layer, bottom: &Layer) -> image::RgbaImage {
    let gap = GAP_PX as usize;
    let pad = 60usize;
    let w = pad + rail.w + gap + main.w + pad;
    let h = pad + main.h + gap + bottom.h + pad;
    let mut canvas = backdrop(w, h);
    let main_x = pad + rail.w + gap;
    blit(&mut canvas, w, rail, pad, pad);
    blit(&mut canvas, w, main, main_x, pad);
    blit(&mut canvas, w, bottom, main_x, pad + main.h + gap);
    to_image(&canvas, w, h)
}

/// A soft, scene-like gradient standing in for whatever's behind the panels
/// (so glass opacity and rounded corners can be judged).
fn backdrop(w: usize, h: usize) -> Vec<[f32; 3]> {
    (0..w * h)
        .map(|i| {
            let (x, y) = ((i % w) as f32 / w as f32, (i / w) as f32 / h as f32);
            [0.16 + 0.10 * x - 0.04 * y, 0.17 + 0.05 * y, 0.24 + 0.10 * y - 0.05 * x]
        })
        .collect()
}

fn blit(canvas: &mut [[f32; 3]], cw: usize, layer: &Layer, x0: usize, y0: usize) {
    for y in 0..layer.h {
        for x in 0..layer.w {
            let s = layer.px[y * layer.w + x];
            let d = &mut canvas[(y0 + y) * cw + x0 + x];
            for i in 0..3 {
                d[i] = s[i] + d[i] * (1.0 - s[3]);
            }
        }
    }
}

fn to_image(canvas: &[[f32; 3]], w: usize, h: usize) -> image::RgbaImage {
    image::RgbaImage::from_fn(w as u32, h as u32, |x, y| {
        let c = canvas[y as usize * w + x as usize];
        let b = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        image::Rgba([b(c[0]), b(c[1]), b(c[2]), 255])
    })
}

fn over_backdrop(layer: &Layer) -> image::RgbaImage {
    let mut canvas = backdrop(layer.w, layer.h);
    blit(&mut canvas, layer.w, layer, 0, 0);
    to_image(&canvas, layer.w, layer.h)
}

fn apply_delta(textures: &mut HashMap<egui::TextureId, Tex>, id: egui::TextureId, delta: &egui::epaint::ImageDelta) {
    let (size, px): ([usize; 2], Vec<egui::Color32>) = match &delta.image {
        egui::ImageData::Color(c) => (c.size, c.pixels.clone()),
        egui::ImageData::Font(f) => (f.size, f.srgba_pixels(None).collect()),
    };
    match delta.pos {
        None => {
            textures.insert(id, Tex { size, px });
        }
        Some([x0, y0]) => {
            if let Some(t) = textures.get_mut(&id) {
                for y in 0..size[1] {
                    for x in 0..size[0] {
                        if let Some(dst) = t.px.get_mut((y0 + y) * t.size[0] + x0 + x) {
                            *dst = px[y * size[0] + x];
                        }
                    }
                }
            }
        }
    }
}

/// Premultiplied-alpha triangle rasteriser onto a transparent layer.
fn rasterise(prims: &[egui::ClippedPrimitive], textures: &HashMap<egui::TextureId, Tex>, ppp: f32, px: (usize, usize)) -> Layer {
    let (w, h) = px;
    let mut buf: Vec<[f32; 4]> = vec![[0.0; 4]; w * h];
    let sample = |tex: &Tex, u: f32, v: f32| -> [f32; 4] {
        let fx = (u * tex.size[0] as f32 - 0.5).max(0.0);
        let fy = (v * tex.size[1] as f32 - 0.5).max(0.0);
        let (x0, y0) = (fx.floor() as usize, fy.floor() as usize);
        let (tx, ty) = (fx - x0 as f32, fy - y0 as f32);
        let at = |x: usize, y: usize| {
            let c = tex.px[y.min(tex.size[1] - 1) * tex.size[0] + x.min(tex.size[0] - 1)];
            [c.r() as f32 / 255.0, c.g() as f32 / 255.0, c.b() as f32 / 255.0, c.a() as f32 / 255.0]
        };
        let (a, b, c, d) = (at(x0, y0), at(x0 + 1, y0), at(x0, y0 + 1), at(x0 + 1, y0 + 1));
        let mut out = [0.0; 4];
        for i in 0..4 {
            out[i] = (a[i] * (1.0 - tx) + b[i] * tx) * (1.0 - ty) + (c[i] * (1.0 - tx) + d[i] * tx) * ty;
        }
        out
    };
    for cp in prims {
        let egui::epaint::Primitive::Mesh(mesh) = &cp.primitive else { continue };
        let Some(tex) = textures.get(&mesh.texture_id) else { continue };
        let clip = cp.clip_rect;
        let (cx0, cy0) = ((clip.min.x * ppp).floor().max(0.0) as usize, (clip.min.y * ppp).floor().max(0.0) as usize);
        let (cx1, cy1) = ((clip.max.x * ppp).ceil().min(w as f32) as usize, (clip.max.y * ppp).ceil().min(h as f32) as usize);
        for tri in mesh.indices.chunks_exact(3) {
            let mut v: Vec<&egui::epaint::Vertex> = tri.iter().map(|&i| &mesh.vertices[i as usize]).collect();
            // Like a GPU: snap vertices to a 1/256 px grid and evaluate the edge
            // functions in exact integer arithmetic. With floats, a pixel centre
            // lying right on a shared edge ties differently per pixel, which
            // shows up as dashes along every 1 px rim.
            const SUB: i64 = 256;
            let snap = |f: f32| (f as f64 * ppp as f64 * SUB as f64).round() as i64;
            let mut p: Vec<(i64, i64)> = v.iter().map(|v| (snap(v.pos.x), snap(v.pos.y))).collect();
            let edge = |a: (i64, i64), b: (i64, i64), c: (i64, i64)| (b.0 - a.0) * (c.1 - a.1) - (b.1 - a.1) * (c.0 - a.0);
            let mut area = edge(p[0], p[1], p[2]);
            if area == 0 {
                continue;
            }
            if area < 0 {
                v.swap(1, 2);
                p.swap(1, 2);
                area = -area;
            }
            // Top-left fill rule, so shared edges are drawn exactly once.
            let top_left = |a: (i64, i64), b: (i64, i64)| (a.1 == b.1 && b.0 < a.0) || b.1 < a.1;
            let tl = [top_left(p[1], p[2]), top_left(p[2], p[0]), top_left(p[0], p[1])];
            let px_of = |sub: i64| sub.div_euclid(SUB);
            let xmin = px_of(p.iter().map(|q| q.0).min().unwrap()).max(cx0 as i64) as usize;
            let xmax = (px_of(p.iter().map(|q| q.0).max().unwrap()) + 1).min(cx1 as i64).max(0) as usize;
            let ymin = px_of(p.iter().map(|q| q.1).min().unwrap()).max(cy0 as i64) as usize;
            let ymax = (px_of(p.iter().map(|q| q.1).max().unwrap()) + 1).min(cy1 as i64).max(0) as usize;
            for y in ymin..ymax {
                for x in xmin..xmax {
                    let c = (x as i64 * SUB + SUB / 2, y as i64 * SUB + SUB / 2);
                    let (e0, e1, e2) = (edge(p[1], p[2], c), edge(p[2], p[0], c), edge(p[0], p[1], c));
                    let inside = |e: i64, tl: bool| e > 0 || (e == 0 && tl);
                    if !inside(e0, tl[0]) || !inside(e1, tl[1]) || !inside(e2, tl[2]) {
                        continue;
                    }
                    let (w0, w1) = (e0 as f32 / area as f32, e1 as f32 / area as f32);
                    let w2 = 1.0 - w0 - w1;
                    let lerp = |f: &dyn Fn(&egui::epaint::Vertex) -> f32| f(v[0]) * w0 + f(v[1]) * w1 + f(v[2]) * w2;
                    let (u, vv) = (lerp(&|v| v.uv.x), lerp(&|v| v.uv.y));
                    let t = sample(tex, u, vv);
                    let col = [
                        lerp(&|v| v.color.r() as f32 / 255.0) * t[0],
                        lerp(&|v| v.color.g() as f32 / 255.0) * t[1],
                        lerp(&|v| v.color.b() as f32 / 255.0) * t[2],
                        lerp(&|v| v.color.a() as f32 / 255.0) * t[3],
                    ];
                    let dst = &mut buf[y * w + x];
                    for i in 0..4 {
                        dst[i] = col[i] + dst[i] * (1.0 - col[3]);
                    }
                }
            }
        }
    }
    Layer { w, h, px: buf }
}
