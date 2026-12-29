//! The pill on macOS: drawn by the shared `Pill` and `render` as an island hanging from the top
//! of the screen, out of the notch if there is one, shown in a `platform::Panel`. It lets clicks
//! through except while the cursor is over it, where a right-click opens the menu bar item's
//! menu. No hover hint yet.

use super::{nearness, render_scaled, Mount, OverlayState, Pill};
use crate::platform::{self, Panel, Rect};
use anyhow::Result;
use std::sync::atomic::{AtomicBool, Ordering};

static LIVE: AtomicBool = AtomicBool::new(false);

/// Whether the pill shows the live state now: listening, hands-free or processing.
pub fn live() -> bool {
    LIVE.load(Ordering::Relaxed)
}

/// Points below the island to a message's anchor, so a tag or caption shown "above" it (as on
/// Windows, where the pill is at the bottom) lands just under the island instead.
const BELOW: f32 = 50.0;

type Edge = ((f32, f32), f32, (f32, f32));

pub struct Overlay {
    panel: Panel,
    pill: Pill,
    /// where the pill was last drawn: (x, y, w, h) points from the main display's top-left
    at: (f32, f32, f32, f32),
    /// screen geometry last painted, so idle refresh skips identical redraws
    last_edge: Option<Edge>,
}

impl Overlay {
    pub fn create() -> Result<Overlay> {
        Ok(Overlay { panel: Panel::new()?, pill: Pill::new(crate::editor_kit::reduced_motion()), at: (0.0, 0.0, 0.0, 0.0), last_edge: None })
    }

    /// Top-centre of the screen you're working on; the top edge stays put as the island grows.
    fn paint(&mut self) {
        let edge = platform::top_edge();
        let ((mid, top), scale, (notch_w, notch_h)) = edge;
        let (w, h, pixels) = render_scaled(self.pill.state, self.pill.look, Mount::Island { notch_w, notch_h }, scale);
        let (w, h) = (w as f32, h as f32);
        self.at = ((mid - w / 2.0).round(), top.round(), w, h);
        self.last_edge = Some(edge);
        let size = (crate::canvas::pixels(w as i32, scale) as usize, crate::canvas::pixels(h as i32, scale) as usize);
        self.panel.show(self.at, &pixels, size, scale);
    }

    /// The pill's centre, where the mote takes off.
    pub fn centre_physical(&self) -> (f32, f32) {
        let (x, y, w, h) = self.at;
        (x + w / 2.0, y + h / 2.0)
    }

    /// Where a message goes when there's no caret: shown above this point, it sits just under
    /// the island.
    pub fn above_physical(&self) -> (f32, f32) {
        let (x, y, w, h) = self.at;
        (x + w / 2.0, y + h + BELOW)
    }

    /// Where the live caption goes when there's no caret: under the island at its live size,
    /// which it grows to as you talk, so the caption never sits on it.
    pub fn caption_place(&self) -> crate::caption::Place {
        let (x, top, w, _) = self.at;
        let (_, _, (notch_w, notch_h)) = platform::top_edge();
        crate::caption::Place::UnderPill((x + w / 2.0, top + super::layout(1.0, Mount::Island { notch_w, notch_h }).h as f32))
    }

    /// The view the menu is shown in.
    pub fn hwnd(&self) -> platform::Window {
        self.panel.view()
    }

    pub fn set(&mut self, state: OverlayState) {
        LIVE.store(!state.is_resting(), Ordering::Relaxed);
        if !state.is_resting() {
            self.panel.set_clickable(false);
        }
        if self.pill.set(state) {
            self.paint();
        }
    }

    /// Re-paint the resting pill only when the active screen or visibility changed.
    pub fn refresh_resting(&mut self) {
        if self.pill.state.is_resting() {
            let edge = platform::top_edge();
            if self.last_edge != Some(edge) || !self.panel.is_visible() {
                self.paint();
            }
        }
    }

    pub fn is_animating(&self) -> bool {
        self.pill.is_animating()
    }

    pub fn animate(&mut self) {
        let (x, y, w, h) = self.at;
        let (cx, cy) = platform::cursor();
        let clickable = self.pill.state.is_resting() && cx >= x && cx < x + w && cy >= y && cy < y + h;
        self.panel.set_clickable(clickable);
        let near = || {
            let pill = Rect { left: x as i32, top: y as i32, right: (x + w) as i32, bottom: (y + h) as i32 };
            nearness((cx as i32, cy as i32), pill)
        };
        if self.pill.step(false, near) {
            self.paint();
        }
    }

    pub fn set_quiet(&mut self, quiet: bool) {
        if self.pill.set_quiet(quiet) {
            self.paint();
        }
    }

    /// One soft pulse of the resting dot: your words landed.
    pub fn pulse(&mut self) {
        self.pill.pulse();
    }

    /// True once per right-click on the pill.
    pub fn take_right_click(&self) -> bool {
        platform::take_pill_right_click()
    }

    /// Hands AppKit its waiting events. Quitting goes through the menu, so this never ends the loop.
    pub fn pump_once(&mut self) -> bool {
        platform::pump();
        true
    }
}
