//! Colours, sizes and motion: Knead's when it is there, else the wallpaper's,
//! else the defaults in bread-ui.

use serde_json::Value;
use slint::ComponentHandle;
use slint::Timer;

use crate::{Editor, Theme};

pub fn from_knead(window: &Editor, all: &Value) {
    let theme = window.global::<Theme>();
    bread_ui::apply_knead!(theme, all);
    window.invoke_match_tone();
}

fn from_wallpaper(window: &Editor, all: &Value) {
    let theme = window.global::<Theme>();
    bread_ui::apply_wallpaper!(theme, all);
    window.invoke_match_tone();
}

pub fn follow(window: &Editor) -> Option<Timer> {
    let knead = window.as_weak();
    let wallpaper = window.as_weak();
    bread_ui::follow!(
        move |all| {
            let window = knead.clone();
            let _ = window.upgrade_in_event_loop(move |window| from_knead(&window, &all));
        },
        move |all| {
            if let Some(window) = wallpaper.upgrade() {
                from_wallpaper(&window, &all);
            }
        }
    )
}
