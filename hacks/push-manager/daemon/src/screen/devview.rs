//! The view of an app in place of Push's own device view: when Push shows its device view, and the device
//! that is selected in Live is one of the app's. As Go's devview.go.
//!
//! Push's view we read from the lights that Push3 sends: the button of the view is bright (127), the others
//! are dim (14). 0 says nothing: Push3 takes all lights away before it paints them again.

use super::{Push, live, lock, log};
use push_midi::buttons::*;
use push_midi::{Event, Got, Names, Source, Stop, kind, listen, wait_settled};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::sync::{Arc, Mutex};
use std::thread::sleep;
use std::time::{Duration, Instant, SystemTime};

/// Push3's own output: its lights.
const LIGHTS_PORT: &str = "Ableton Internal Output";
/// Push3 reads a press that we got too.
const READS: Duration = Duration::from_millis(300);
/// The list of hacks, read again after.
const APPS: Duration = Duration::from_secs(2);
const AGAIN: Duration = Duration::from_secs(3);

#[derive(Default)]
pub struct DevView(Mutex<State>);

#[derive(Default)]
struct State {
    /// Push shows its device view. None: it has not said yet.
    push: Option<bool>,
    /// Our script answers.
    live: bool,
    selected: Option<Selected>,
    /// The app that has this device. "": none.
    target: String,
    /// Plugins in the selected rack, for the selection with this key.
    inner: (String, Vec<String>),
    /// App, and its plugin.
    apps: (Option<Instant>, Vec<(String, String)>),
    /// By plugin: the names of its devices, and how old the file is.
    names: HashMap<String, (SystemTime, HashSet<String>)>,
}

#[derive(Clone, PartialEq, Debug)]
struct Selected {
    name: String,
    /// As the script has it: only for asking it again.
    track: Value,
    /// Place on the track. -1: none.
    device: i64,
    key: String,
}

impl State {
    /// First app that has a device with one of these names.
    fn find(&mut self, p: &Push, names: &[String]) -> String {
        let apps = self.apps.1.clone();
        for (app, plugin) in apps {
            let Some(known) = self.devices(p, &plugin) else {
                continue;
            };
            if names.iter().any(|n| !n.is_empty() && known.contains(n)) {
                return app;
            }
        }
        String::new()
    }

    /// From the file in the plugin. Read again when it changes.
    fn devices(&mut self, p: &Push, plugin: &str) -> Option<&HashSet<String>> {
        let path =
            p.at.vst3
                .join(format!("{plugin}.vst3/Contents/Resources/classes.json"));
        let time = fs::metadata(&path).ok()?.modified().ok()?;
        if self.names.get(plugin).is_none_or(|(t, _)| *t != time) {
            let all: Value = serde_json::from_slice(&fs::read(&path).ok()?).ok()?;
            let all = all["classes"].as_array();
            let names = all.into_iter().flatten().filter_map(|c| {
                let name = c["name"].as_str().or(c["Name"].as_str());
                name.map(String::from)
            });
            let names = names.collect();
            self.names.insert(plugin.into(), (time, names));
        }
        self.names.get(plugin).map(|(_, names)| names)
    }
}

/// Two threads that wait. Only once the Push has settled: both need MIDI or Live.
pub fn start(p: &Arc<Push>) {
    p.spawn("push lights", |p| p.read_lights());
    p.spawn("live device", |p| p.read_selection());
}

impl Push {
    fn read_lights(self: &Arc<Self>) {
        let settled = wait_settled();
        let me = Names {
            client: Some("Push Manager Device View"),
            port: "Device View",
        };
        let stop = match Stop::new() {
            Ok(stop) => stop,
            Err(e) => return log!("devview: {e}"),
        };
        let source = Source::Named {
            name: LIGHTS_PORT,
            or: None,
        };
        listen(&settled, me, source, &stop, |got| match got {
            // a new Push3 has not said yet
            Got::Connected { .. } | Got::Lost => lock(&self.devview.0).push = None,
            Got::Event(Event::Fixed { kind, data, .. }) if kind == kind::CONTROLLER => {
                let cc = u32::from_le_bytes([data[4], data[5], data[6], data[7]]);
                let value = i32::from_le_bytes([data[8], data[9], data[10], data[11]]);
                self.push_lights(cc, value);
            }
            Got::Event(_) => {}
        });
    }

    /// A button on Push3's own output.
    pub(super) fn push_lights(self: &Arc<Self>, cc: u32, value: i32) {
        match u8::try_from(cc) {
            _ if value == 0 => {}
            Ok(CC_DEVICE_VIEW) => self.push_shows(value >= 64),
            // surer than the press: held, a layout is there for that time only
            Ok(cc @ (CC_NOTE | CC_SESSION)) if value >= 64 => self.set_pad_mode(cc),
            _ => {}
        }
    }

    fn push_shows(self: &Arc<Self>, device: bool) {
        let old = lock(&self.devview.0).push.replace(device);
        if old != Some(device) {
            // asks Live perhaps: not on the thread that reads MIDI
            self.later(|p| p.look_at_device());
        }
    }

    /// While Live had the buttons. The light opens the app, not the press: Push3 has to read it first. The
    /// press says only what the light cannot: that the player wants the app again, and the view of a Push3
    /// that has sent no light yet.
    pub(super) fn view_pressed(self: &Arc<Self>, cc: u8) {
        let shown = lock(&self.devview.0).push;
        let known = shown.is_some();
        if cc != CC_DEVICE_VIEW {
            if !known {
                self.push_shows(false);
            }
            return;
        }
        self.surface_soon(|s, _| s.clear_hold());
        self.later(move |p| {
            sleep(READS);
            if !known {
                lock(&p.devview.0).push = Some(true);
            }
            p.look_at_device();
            // Push had its device view already: the press asks for the plugin's own window
            if shown == Some(true) && p.push_shows_device() {
                p.window_wanted();
            }
        });
    }

    /// The selection that no app has, as `selection` names it. None: an app has it, or nobody answers.
    pub(super) fn free_selection(&self) -> Option<String> {
        let s = lock(&self.devview.0);
        let selected = s
            .selected
            .as_ref()
            .filter(|_| s.live && s.target.is_empty());
        selected.map(|s| s.key.clone())
    }

    /// Push shows its device view, as far as its lights say.
    pub(super) fn push_shows_device(&self) -> bool {
        lock(&self.devview.0).push == Some(true)
    }

    /// Events of our script. Each question runs on Live's engine thread, so we never ask in a loop.
    fn read_selection(self: &Arc<Self>) {
        loop {
            let _ = live::follow(self.at.bridge, "device", |data| self.selected(&data));
            let was = {
                let mut s = lock(&self.devview.0);
                s.selected = None;
                s.inner = Default::default();
                std::mem::take(&mut s.live)
            };
            if was {
                self.look_at_device();
            }
            sleep(AGAIN);
        }
    }

    /// Comes also for each change of a parameter.
    pub(super) fn selected(self: &Arc<Self>, data: &Value) {
        let name = data["name"].as_str().unwrap_or("");
        let (track, device) = (&data["track"], data["device"].as_i64().unwrap_or(0));
        let new = Selected {
            name: name.into(),
            track: track.clone(),
            device,
            // in a rack only the path tells two of the same name apart
            key: format!("{track}/{device}{}/{name}", data["path"]),
        };
        let mut s = lock(&self.devview.0);
        let same = s.live && s.selected.as_ref().is_some_and(|s| s.key == new.key);
        (s.live, s.selected) = (true, Some(new));
        drop(s);
        if !same {
            self.look_at_device();
        }
    }

    /// Another text for each device that is selected in Live. None: our script does not answer.
    pub(super) fn selection(&self) -> Option<String> {
        let s = lock(&self.devview.0);
        s.selected
            .as_ref()
            .filter(|_| s.live)
            .map(|s| s.key.clone())
    }

    /// Tells the surface which app has the selected device.
    pub(super) fn look_at_device(self: &Arc<Self>) {
        let mut s = lock(&self.devview.0);
        if s.apps.0.is_none_or(|t| t.elapsed() > APPS) {
            s.apps = (Some(Instant::now()), self.device_view_apps());
        }
        let mut target = String::new();
        let now = s.selected.clone();
        if let Some(now) = now.as_ref().filter(|n| !n.name.is_empty()) {
            target = s.find(self, std::slice::from_ref(&now.name));
            // Live selects the rack around a plugin, with a name of the player's: what is in it?
            if target.is_empty() && now.device >= 0 && !s.apps.1.is_empty() {
                if s.inner.0 != now.key {
                    drop(s);
                    let inner = self.in_rack(now);
                    s = lock(&self.devview.0);
                    if s.selected.as_ref().is_none_or(|s| s.key != now.key) {
                        return; // the next one is here already, and looks itself
                    }
                    s.inner = (now.key.clone(), inner);
                }
                let inner = s.inner.1.clone();
                target = s.find(self, &inner);
            }
        }
        s.target = target.clone();
        let device = s.push == Some(true);
        drop(s);
        let key = now.map(|n| n.key).unwrap_or_default();
        self.surface_soon(move |s, io| s.follow(io, &target, &key, device));
    }

    /// Plugins in the first chain. None: it is no rack.
    fn in_rack(&self, now: &Selected) -> Vec<String> {
        let args = json!({"track": now.track, "path": [now.device], "chain": 0});
        let all = live::call(
            self.at.bridge,
            "device",
            "list",
            args,
            Duration::from_secs(3),
        );
        let all = all.unwrap_or_default();
        let all = all["devices"].as_array().into_iter().flatten();
        let plugins = all.filter(|d| d["class"] == "PluginDevice");
        plugins
            .filter_map(|d| d["name"].as_str().map(String::from))
            .collect()
    }

    /// For /api/surface.
    pub(super) fn device_state(&self) -> Value {
        let s = lock(&self.devview.0);
        json!({
            "push_view": match s.push {
                None => "unknown",
                Some(true) => "device",
                Some(false) => "other",
            },
            "live": s.live,
            "selected": s.selected.as_ref().map_or("", |s| &s.name),
            "app": s.target,
        })
    }
}
