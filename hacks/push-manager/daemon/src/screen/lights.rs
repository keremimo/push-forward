//! Lights of buttons and pads: what a press does while the intercept is on, and how Live gets its own
//! lights back. As Go's midi.go and led_restore.go.

use super::{Push, lock};
use push_midi::Addr;
use push_midi::buttons::*;
use push_screen::Lit;
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::sleep;
use std::time::{Duration, Instant};

/// Push3 only sends a light when it changes. The hook notes each one, so after the intercept we send
/// them all again. A hook that notes nothing (older): we press Shift, which paints the buttons, and then
/// the other pad mode and the current one, which paints the pads. An old hack still takes its lights
/// down, and a plugin can load: wait a moment first.
const RESTORE_DELAY: Duration = Duration::from_millis(600);
const BETWEEN_TAPS: Duration = Duration::from_millis(150);
const TAP: Duration = Duration::from_millis(40);

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Mode {
    /// on, off, on
    Trigger,
    /// on while held
    Momentary,
    /// on, and all others of the group off
    Exclusive,
}

pub const MODES: [(&str, Mode); 3] = [
    ("trigger", Mode::Trigger),
    ("momentary", Mode::Momentary),
    ("exclusive", Mode::Exclusive),
];
/// Kinds of movement, with the first channel of each, and speeds, with their place after it.
pub const KINDS: [(&str, u8); 3] = [("oneshot", 0), ("pulse", 5), ("blink", 10)];
pub const SPEEDS: [(&str, u8); 5] = [
    ("24th", 1),
    ("16th", 2),
    ("8th", 3),
    ("quarter", 4),
    ("half", 5),
];

/// A hack hears a moment later that Live has the lights, and can send one more until then.
const LAST_ONES: Duration = Duration::from_millis(100);
/// So long Live can take for its other layout. It is 40 to 60 ms.
const NEW_LAYOUT: Duration = Duration::from_millis(150);
/// Push3 can change a light while we send: so often we look again.
const ROUNDS: usize = 8;

#[derive(PartialEq, Debug)]
pub enum Painted {
    Yes,
    /// Somebody has the buttons, and the lights with them.
    Taken,
    /// The hook has noted nothing.
    NotKnown,
}

/// How the light of one button answers.
#[derive(Clone, PartialEq, Debug)]
pub struct Light {
    /// As it stands in midi.json. One that we do not know works as "trigger".
    pub mode: String,
    pub color: u8,
    pub group: String,
    /// "": it does not move
    pub kind: String,
    pub speed: String,
    /// the second colour of a movement
    pub second: u8,
}

impl Light {
    pub fn new(mode: &str, color: u8, group: &str) -> Light {
        Light {
            mode: mode.into(),
            color,
            group: group.into(),
            kind: String::new(),
            speed: String::new(),
            second: 0,
        }
    }

    fn how(&self) -> Mode {
        let found = MODES.iter().find(|(name, _)| *name == self.mode);
        found.map_or(Mode::Trigger, |(_, m)| *m)
    }

    /// MIDI channel that makes the light move. 0: it does not.
    fn channel(&self) -> u8 {
        let find = |all: &[(&str, u8)], name: &str| all.iter().find(|a| a.0 == name).map(|a| a.1);
        match (find(&KINDS, &self.kind), find(&SPEEDS, &self.speed)) {
            (Some(kind), Some(speed)) => kind + speed,
            _ => 0,
        }
    }

    pub fn json(&self) -> Value {
        let mut out = Map::new();
        out.insert("mode".into(), json!(self.mode));
        out.insert("color".into(), json!(self.color));
        for (key, text) in [
            ("group", &self.group),
            ("anim_type", &self.kind),
            ("anim_speed", &self.speed),
        ] {
            if !text.is_empty() {
                out.insert(key.into(), json!(text));
            }
        }
        if self.second != 0 {
            out.insert("anim_color".into(), json!(self.second));
        }
        Value::Object(out)
    }

    /// Of midi.json. None: a value has another type.
    pub fn read(from: &Value) -> Option<Light> {
        let from = from.as_object()?;
        let text = |key: &str| match from.get(key) {
            None | Some(Value::Null) => Some(String::new()),
            Some(v) => v.as_str().map(String::from),
        };
        let byte = |key: &str| match from.get(key) {
            None | Some(Value::Null) => Some(0),
            Some(v) => u8::try_from(v.as_u64()?).ok(),
        };
        Some(Light {
            mode: text("mode")?,
            color: byte("color")?,
            group: text("group")?,
            kind: text("anim_type")?,
            speed: text("anim_speed")?,
            second: byte("anim_color")?,
        })
    }
}

/// A colour from JSON: a number 0 to 127, its name, or the number as text.
pub fn color(v: &Value) -> Option<u8> {
    let small = |n: u64| (n <= 127).then_some(n as u8);
    match v {
        Value::Number(n) => {
            let n = n.as_f64()?;
            (0.0..=127.0).contains(&n).then_some(n as u8)
        }
        Value::String(s) => push_draw::palette::index(s).or_else(|| small(s.parse().ok()?)),
        _ => None,
    }
}

#[derive(Default)]
pub struct Lights {
    pub config: Mutex<BTreeMap<u8, Light>>,
    /// What we lit last. 0: off.
    pub state: Mutex<BTreeMap<u8, u8>>,
    /// We took Live's lights away.
    cleared: AtomicBool,
    /// Pad mode that the player chose last, Note or Session. 0: not seen yet.
    pad_mode: AtomicU8,
    /// Live's lights go on, or all go off: never both at once.
    paint: Mutex<()>,
    /// One at a time taps into Live: Shift of one and Help of another would be Shift + Help.
    taps: Mutex<()>,
}

/// Buttons, not knobs that turn: those have no light, and 127 is no press there.
pub fn has_light(cc: u8) -> bool {
    !(70..=79).contains(&cc) && cc != CC_TEMPO
}

/// One of the 8 below the screen.
pub fn is_bottom(cc: u8) -> bool {
    (CC_SCREEN_BOT_1..=CC_SCREEN_BOT_8).contains(&cc)
}

impl Push {
    /// The intercept is on and nobody else paints this button: its light answers the press.
    pub(super) fn light_button(self: &Arc<Self>, cc: u8, down: bool) {
        if !has_light(cc) || (self.list.active() && is_bottom(cc)) || !self.surface_outside() {
            return;
        }
        if !self.intercept() {
            return;
        }
        let light = lock(&self.lights.config).get(&cc).cloned();
        let light = light.unwrap_or_else(|| Light::new("trigger", 127, ""));
        if down || light.how() == Mode::Momentary {
            self.queue_light(cc, light, down);
        }
    }

    fn queue_light(self: &Arc<Self>, cc: u8, light: Light, down: bool) {
        // few bytes to the kernel, which never waits for the Push
        match light.how() {
            Mode::Trigger => self.trigger(cc, &light),
            Mode::Momentary => self.momentary(cc, &light, down),
            Mode::Exclusive => self.exclusive(cc, &light),
        }
    }

    fn trigger(&self, cc: u8, light: &Light) {
        let next = {
            let mut state = lock(&self.lights.state);
            let now = state.entry(cc).or_default();
            *now = if *now != 0 { 0 } else { light.color };
            *now
        };
        self.send_light(cc, light, next);
        self.say_light(cc, next, format!("led_trigger cc={cc} val={next}"));
    }

    fn momentary(&self, cc: u8, light: &Light, down: bool) {
        let value = if down { light.color } else { 0 };
        lock(&self.lights.state).insert(cc, value);
        self.send_light(cc, light, value);
        self.say_light(
            cc,
            value,
            format!("led_momentary cc={cc} val={value} pressed={down}"),
        );
    }

    pub(super) fn exclusive(&self, cc: u8, light: &Light) {
        let others: Vec<u8> = {
            let config = lock(&self.lights.config);
            let same = |l: &Light| l.how() == Mode::Exclusive && l.group == light.group;
            let others = config.iter().filter(|(c, l)| **c != cc && same(l));
            match light.group.is_empty() {
                true => Vec::new(),
                false => others.map(|(c, _)| *c).collect(),
            }
        };
        {
            let mut state = lock(&self.lights.state);
            state.extend(others.iter().map(|c| (*c, 0)));
            state.insert(cc, light.color);
        }
        for other in others {
            self.send(cc_text(other), self.midi.cc(0, other, 0));
        }
        self.send_light(cc, light, light.color);
        let (value, group) = (light.color, &light.group);
        self.say_light(
            cc,
            value,
            format!("led_exclusive cc={cc} val={value} group={group:?}"),
        );
    }

    fn say_light(&self, cc: u8, value: u8, text: String) {
        self.midi.say("LED", 2, vec![cc, value], text);
    }

    /// The first colour, and then the second one on the channel of the movement.
    pub(super) fn send_light(&self, cc: u8, light: &Light, value: u8) {
        self.send(cc_text(cc), self.midi.cc(0, cc, value));
        let ch = light.channel();
        if ch != 0 && value != 0 {
            self.send(cc_text(cc), self.midi.cc(ch, cc, light.second));
        }
    }

    fn send(&self, what: String, done: std::io::Result<()>) {
        if let Err(e) = done {
            super::log!("light {what}: {e}");
        }
    }

    /// All dark but `anchor`, which is lit. 0: all.
    pub(super) fn clear_lights(&self, anchor: u8) {
        self.clear_lights_but(anchor, &BTreeSet::new(), false);
    }

    /// The buttons in `keep`, and the pads if `pads`, stay Live's: it goes on lighting them.
    pub(super) fn clear_lights_but(&self, anchor: u8, keep: &BTreeSet<u8>, pads: bool) {
        let _one = lock(&self.lights.paint);
        self.lights.cleared.store(true, Ordering::Relaxed);
        for cc in LIGHTS {
            if cc != anchor && !keep.contains(&cc) && self.midi.cc(0, cc, 0).is_err() {
                break; // no port: the others would say the same
            }
        }
        if !pads {
            for note in PAD_NOTE_MIN..=PAD_NOTE_MAX {
                if self.midi.note(0, note, 0).is_err() {
                    break;
                }
            }
        }
        let mut state = BTreeMap::new();
        if anchor != 0 {
            let _ = self.midi.cc(0, anchor, 127);
            state.insert(anchor, 127);
        }
        *lock(&self.lights.state) = state;
    }

    /// Somebody else painted: Live gets its lights back when the intercept goes off.
    pub(super) fn lights_taken(&self) {
        self.lights.cleared.store(true, Ordering::Relaxed);
    }

    // ---- Live's own lights

    /// Remembers the pad mode, if Push3 sees the press too.
    pub(super) fn track_mode(&self, cc: u8) {
        if !matches!(cc, CC_NOTE | CC_SESSION) {
            return;
        }
        if self
            .filter()
            .is_some_and(|f| !f.on() || f.pass().ccs >> cc & 1 == 1)
        {
            self.set_pad_mode(cc);
        }
    }

    /// 0: not seen yet.
    pub(super) fn pad_mode(&self) -> u8 {
        self.lights.pad_mode.load(Ordering::Relaxed)
    }

    pub(super) fn set_pad_mode(&self, cc: u8) {
        self.lights.pad_mode.store(cc, Ordering::Relaxed);
    }

    /// Current pad mode, and the other one.
    fn pad_modes(&self) -> [u8; 2] {
        match self.pad_mode() {
            CC_SESSION => [CC_SESSION, CC_NOTE],
            _ => [CC_NOTE, CC_SESSION],
        }
    }

    pub(super) fn tap(&self, to: Addr, cc: u8) {
        let _ = self.midi.cc_to(to, 0, cc, 127);
        sleep(TAP);
        let _ = self.midi.cc_to(to, 0, cc, 0);
    }

    /// Taps into Live. Nobody else does it meanwhile. None: Push3 does not run.
    pub(super) fn taps(&self, f: impl FnOnce(Addr)) -> Option<()> {
        let _one = lock(&self.lights.taps);
        f(self.app_input()?);
        Some(())
    }

    /// None: quiet, or the hook has noted nothing.
    fn wanted(&self) -> Option<Lit> {
        if self.app.quiet() {
            return None;
        }
        self.wants.ensure();
        self.wants.read()
    }

    /// All that Live wants lit, and dark what it does not. false: not known, or no port.
    fn send_wanted(&self, buttons: bool) -> bool {
        let mut sent: Option<Lit> = None;
        for _ in 0..ROUNDS {
            let Some(now) = self.wanted() else {
                return sent.is_some();
            };
            if sent.as_ref() == Some(&now) {
                return true;
            }
            let old = sent.as_ref();
            for note in PAD_NOTE_MIN..=PAD_NOTE_MAX {
                let sends = now.pad(note);
                if old.is_some_and(|old| old.pad(note) == sends) {
                    continue;
                }
                for (channel, value) in sends.into_iter().flatten() {
                    if self.midi.note(channel, note, value).is_err() {
                        return false;
                    }
                }
            }
            for cc in LIGHTS.into_iter().filter(|_| buttons) {
                let sends = now.button(cc);
                if old.is_some_and(|old| old.button(cc) == sends) {
                    continue;
                }
                for (channel, value) in sends.into_iter().flatten() {
                    if self.midi.cc(channel, cc, value).is_err() {
                        return false;
                    }
                }
            }
            sent = Some(now);
        }
        true
    }

    /// Live's lights as they are now, at once. Only after the intercept went off: from then on Push3's
    /// own reach the Push.
    pub(super) fn paint_live(&self) -> Painted {
        let _one = lock(&self.lights.paint);
        if self.intercept() {
            return Painted::Taken;
        }
        if !self.send_wanted(true) {
            return Painted::NotKnown;
        }
        self.lights.cleared.store(false, Ordering::Relaxed);
        lock(&self.lights.state).clear();
        Painted::Yes
    }

    /// `off` gives Live the buttons, then it gets its lights. Not known: all dark first, as Live paints
    /// only those that it has on.
    pub(super) fn lights_back(&self, off: impl FnOnce()) {
        match self.wanted() {
            Some(_) => self.lights_taken(),
            None => self.clear_lights(0),
        }
        off();
        if self.paint_live() == Painted::Yes {
            super::log!("lights: Live's own again");
            self.later(|p| {
                sleep(LAST_ONES);
                p.paint_live();
            });
        } else {
            self.me().restore_soon();
        }
    }

    /// The same, and Live goes to its other layout, with a press of `cc`. The lights go out when it is there,
    /// so the layout before does not show.
    pub(super) fn lights_back_as(&self, to: Addr, cc: u8, off: impl FnOnce()) {
        let Some(before) = self.wanted().map(|l| l.button(cc)) else {
            self.lights_back(off);
            return self.later(move |p| {
                p.taps(|_| p.tap(to, cc));
            });
        };
        // else watch_intercept paints what is there now
        self.lights.cleared.store(false, Ordering::Relaxed);
        off();
        let _ = self.midi.cc_to(to, 0, cc, 127);
        let start = Instant::now();
        self.later(move |p| {
            let same = || p.wanted().is_some_and(|l| l.button(cc) == before);
            while same() && start.elapsed() < NEW_LAYOUT {
                sleep(Duration::from_millis(1));
            }
            p.paint_live();
            super::log!("lights: Live's own again, layout {cc}");
            sleep(TAP.saturating_sub(start.elapsed()));
            let _ = p.midi.cc_to(to, 0, cc, 0);
            sleep(LAST_ONES);
            p.paint_live();
        });
    }

    /// Live paints its pads again: Home drew on them, and the app that comes leaves them to Live.
    pub(super) fn repaint_pads(&self) {
        {
            let _one = lock(&self.lights.paint);
            if self.filter().is_some_and(|f| f.on() && !f.pass().pads) {
                return; // another one has them already
            }
            if self.send_wanted(false) {
                return;
            }
        }
        self.taps(|to| {
            let [now, other] = self.pad_modes();
            self.tap(to, other);
            sleep(BETWEEN_TAPS);
            self.tap(to, now);
            super::log!("lights: pads to Live, pad mode {now}, {other}, {now}");
        });
    }

    /// Pads that nobody plays now have no light.
    pub(super) fn pads_dark(self: &Arc<Self>) {
        let _one = lock(&self.lights.paint);
        if self.filter().is_some_and(|f| f.on() && !f.pass().pads) && self.list.active() {
            for note in PAD_NOTE_MIN..=PAD_NOTE_MAX {
                if self.midi.note(0, note, 0).is_err() {
                    break;
                }
            }
        }
    }

    /// Once, however often it is asked. Nothing if we never took them, or if somebody has the buttons:
    /// the hook holds our presses back too, and Live could stay in the other pad mode.
    fn press_lights(&self) {
        let _one = lock(&self.lights.taps);
        if self.intercept() {
            return;
        }
        if !self.lights.cleared.swap(false, Ordering::Relaxed) {
            return;
        }
        let Some(to) = self.app_input() else {
            super::log!(
                "lights: Push3's input is not there, they stay dark until a button is pressed"
            );
            return;
        };
        let [now, other] = self.pad_modes();
        self.tap(to, CC_SHIFT);
        for cc in [other, now] {
            sleep(BETWEEN_TAPS);
            self.tap(to, cc);
        }
        super::log!("lights: shift, then pad mode {now}, {other}, {now}");
    }

    pub(super) fn restore_soon(self: &Arc<Self>) {
        if self.lights.cleared.load(Ordering::Relaxed) {
            self.later(|p| {
                let known = p.paint_live() == Painted::Yes;
                if known {
                    super::log!("lights: Live's own again");
                }
                sleep(RESTORE_DELAY);
                if known {
                    p.paint_live(); // an old hack takes its own down only now
                } else {
                    p.press_lights();
                }
            });
        }
    }

    /// Live has the buttons again, and we end: nothing of ours stays. No presses in Live: cut off in the
    /// middle, one would stay down.
    pub(super) fn lights_at_end(&self) {
        self.buttons_up();
        if self.paint_live() == Painted::Yes {
            sleep(LAST_ONES);
            self.paint_live(); // what Live changed with the buttons up, and what an app sent late
        }
    }

    /// `taken`: somebody had the buttons before this start. Else Live gets its lights too: a Push Manager
    /// up to 1.2.0 left its own on the Push when it ended, and Shift held in Live.
    pub(super) fn lights_at_start(&self, taken: bool) {
        self.buttons_up();
        if taken {
            self.me().restore_soon();
        } else {
            self.paint_live();
            self.later(|p| {
                sleep(LAST_ONES);
                p.paint_live();
            });
        }
    }

    /// The hook can have held back that a button went up, and then Live thinks that it is still down. So say
    /// it for all that open something of ours. Shift last, as a hand does: Preference alone is another button.
    fn buttons_up(&self) {
        if self.intercept() {
            return; // the hook would hold these back too
        }
        let Some(to) = self.app_input() else { return };
        for cc in [CC_SETTINGS, CC_SET, CC_HELP, CC_SESSION, CC_SHIFT] {
            let _ = self.midi.cc_to(to, 0, cc, 0);
        }
    }

    /// Whoever turns the intercept off (a hack can write the file itself): Live gets its lights back.
    pub(super) fn watch_intercept(self: &Arc<Self>) {
        let mut was = false;
        loop {
            sleep(Duration::from_millis(100));
            let on = self.intercept();
            if was && !on {
                self.restore_soon();
            }
            was = on;
        }
    }
}

fn cc_text(cc: u8) -> String {
    format!("cc={cc}")
}

#[cfg(test)]
mod back;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channels_of_movements() {
        let all = KINDS
            .iter()
            .flat_map(|k| SPEEDS.iter().map(move |s| (k.0, s.0)));
        let got: Vec<u8> = all
            .map(|(kind, speed)| {
                let mut l = Light::new("trigger", 1, "");
                (l.kind, l.speed) = (kind.into(), speed.into());
                l.channel()
            })
            .collect();
        assert_eq!(got, (1..=15).collect::<Vec<u8>>());
        assert_eq!(Light::new("trigger", 1, "").channel(), 0);
    }

    #[test]
    fn colors() {
        let some = [
            json!(0),
            json!(127),
            json!("red"),
            json!("RED"),
            json!("12"),
        ];
        assert_eq!(some.map(|v| color(&v)), [0, 127, 1, 1, 12].map(Some));
        for v in [
            json!(128),
            json!(-1),
            json!("128"),
            json!("no"),
            json!(true),
        ] {
            assert_eq!(color(&v), None, "{v}");
        }
    }

    #[test]
    fn a_light_as_json() {
        let mut l = Light::new("exclusive", 3, "tabs");
        assert_eq!(
            l.json().to_string(),
            r#"{"mode":"exclusive","color":3,"group":"tabs"}"#
        );
        (l.kind, l.speed, l.second) = ("pulse".into(), "8th".into(), 5);
        assert_eq!(Light::read(&l.json()), Some(l));
    }
}
