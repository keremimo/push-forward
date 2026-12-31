//! A plugin's own window on the screen of the Push: whose it is, and who may show it.
//!
//! We do not show it. An app does (an add-on with `surface.plugin_view` in its hack.json): Push shows
//! its device view and a plugin is selected, then Device View again gives that app the surface
//! (`Surface::plugin_view`), and Device View once more gives Push's own view back. It is a layout on
//! that button, not a tab and not an entry of Home. Without such an app the press is Push's alone.
//!
//! What only we can do stays here:
//!
//! - which plugin and which device in Live it is (`device_of`): never a guess, and the app never names
//!   one,
//! - the window itself, for the app that has the surface for it (host.rs). The plugins' part opens and
//!   ends it (plugins/window/push.rs),
//! - a part of the pads for that app, if the hook that the Push app has loaded can share them (hook.rs).
//!
//! Locks: the surface first, then the host's. Nobody waits for a route, for Live or for the disk with
//! one of them.

mod hook;
pub(super) mod host;
#[cfg(test)]
mod tests;

use super::list::presets::{Plugin, found, matched, numbers, plugins, why};
use super::surface::{Io, Owner, Surface};
use super::{Push, log};
use crate::safestart::hook::{Hook, hook_in};
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

/// For one answer of our own routes.
const LIMIT: Duration = Duration::from_secs(10);
/// To open a window: the one before can need time to go.
const OPEN: Duration = Duration::from_secs(40);

const CANNOT: &str = "This plugin's window cannot be shown here.";
const RACK: &str = "This rack has more than one plugin. Select one of them in Live.";
const SAME: &str = "Live has this plugin more than once, and they sound the same.\nGo back with Device View, turn a knob of the one you mean, and open this again.";

/// Why there is no window, as lines for the screen.
fn reason(e: &str) -> String {
    let e = why(e);
    if e.starts_with("This plugin's window") {
        return e;
    }
    format!("{CANNOT}\n{e}")
}

fn text(v: &Value, key: &str) -> String {
    v[key].as_str().unwrap_or_default().into()
}

impl Push {
    /// Device View was pressed while Push showed its device view already. Not in the thread that reads the
    /// buttons: the disk and Live are asked.
    pub(super) fn window_wanted(self: &Arc<Self>) {
        let Some(key) = self.free_selection() else {
            return;
        };
        // also later, when Live has answered: the player can have gone to another view meanwhile
        let free = |s: &mut Surface, io: &dyn Io| {
            s.owner().0 == Owner::Outside && io.live_owns() && self.push_shows_device()
        };
        if !self.with_surface(free) {
            return;
        }
        // nobody here shows it: the press is Push's alone, and Live is not asked
        let Some(viewer) = self.plugin_view_app() else {
            return;
        };
        // without the hook nothing of the app shows and no button is held back: the buttons would move a
        // mouse that nobody sees, in the plugin's real window. A start can leave the hook out
        if hook_in(&self.at.proc) != Hook::Yes {
            return log!("window: the Push app runs without the hook");
        }
        // not a plugin: nothing happens, Push stays as it is
        match plugins(self) {
            Ok((_, found)) if !found.is_empty() => {}
            Ok(_) => return,
            Err(e) => return log!("window: {e}"),
        }
        self.look_for_regions();
        if self.free_selection().as_ref() != Some(&key) {
            return; // another one meanwhile
        }
        self.with_surface(|s, io| {
            if free(s, io) {
                s.plugin_view(io, &viewer, &key);
            }
        });
    }

    /// Somebody uses the old routes for screen or buttons, an old hack or a page of ours: an app that
    /// shows a plugin's window gives the surface back first, and Live has all until that one has what it
    /// asked for. Also when it gives them back: the app would go on with a screen that shows Live, and a
    /// mouse that nobody sees.
    pub(super) fn window_gives_way(&self) {
        self.with_surface(|s, io| s.plugin_gives_way(io));
    }

    /// Can the hook that the Push app has loaded leave an owner a part of the pads? Looks, and keeps the
    /// answer for the surface. Reads files: never with a lock.
    pub(super) fn look_for_regions(&self) -> bool {
        let can = hook::knows_regions(&self.at.proc);
        self.desk.regions.store(can, Ordering::Relaxed);
        can
    }

    /// The window's program can let go of the mouse and of a menu. It goes by itself later.
    fn window_rest(&self, window: &str) {
        let body = json!({ "window": window }).to_string();
        if let Err(e) = self.get("POST", "/inside/window/rest", &body, LIMIT) {
            log!("window: rest: {e}");
        }
    }

    /// Bundle and device in Live of the plugin that is selected. Never a guess: one device, or the one
    /// that a window keeps. Err: why not, as lines for the screen.
    fn device_of(&self, plugins: &[Plugin]) -> Result<(String, u64), String> {
        let [plugin] = plugins else {
            return Err(RACK.into());
        };
        let found = found(self, plugin).map_err(|e| reason(&e))?;
        let device = match numbers(&found["devices"])[..] {
            [one] => one,
            _ => {
                let fits = matched(self, plugin).map_err(|e| reason(&e))?;
                match (&numbers(&fits["fits"])[..], &numbers(&fits["busy"])[..]) {
                    ([one], _) => *one,
                    // a window keeps one of them, so nobody could ask it. That is no guess: until
                    // that window is gone no one can tell them apart, and to open it says what to do
                    (_, [one]) => *one,
                    _ => return Err(SAME.into()),
                }
            }
        };
        Ok((text(&found, "bundle"), device))
    }
}
