// egui screens for the overlay.
//  - `widgets`   — the shared toolkit (tiles, switches, buttons, ring, …)
//  - `dashboard` — the summoned dashboard: main pages, nav rail, status bar
//  - `cards`     — cards that pop up on their own: sleep countdown, wake alarm
pub mod cards;
pub mod dashboard;
pub mod widgets;

pub use cards::{build_alarm, build_countdown};
pub use dashboard::{build_bottom, build_main, build_rail, MenuAction, Page, Snapshot, UiState};
