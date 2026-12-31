//! Push Hack Home: who has the screen, the buttons and the pads of the Push. One owner at a time:
//!
//! - outside: Live, our own list (a "tool"), or an old hack that takes the screen by itself
//! - Home: the switcher that we draw (home.rs)
//! - an app: a hack with an open session, opened from Home
//!
//! An app can also stand in for Push's device view: for a device of its own in Live (`follow`), or for the
//! window of the plugin that is selected (`plugin_view`). Then Push's view buttons leave it.
//!
//! Shift + Help: Home, and back to Live. Shift + Help, Help: the superstar, and back. Help alone, in Home
//! or an app: Live. Help held: Home. All that it does to the Push goes through `Io`. As Go's surface.go.

use super::home::{Entry, Load, PAD_ROW, PER, View, upper};
use push_midi::buttons::*;
use push_screen::{Pass, Region};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};
use tokio::sync::mpsc::{Receiver, Sender, channel, error::TrySendError};

/// Home waits so long for an app that it started.
const START: Duration = Duration::from_secs(15);
/// A view button so soon after we opened the app is the press that opened it.
const GRACE: Duration = Duration::from_millis(300);

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Owner {
    Outside,
    Home,
    App,
}

impl Owner {
    pub fn name(self) -> &'static str {
        match self {
            Owner::Outside => "outside",
            Owner::Home => "home",
            Owner::App => "app",
        }
    }
}

/// All that Home does to the Push, and what it lists.
pub trait Io {
    fn entries(&self) -> Vec<Entry>;
    /// For the bar in Home.
    fn load(&self) -> Option<Load> {
        None
    }
    fn set_star(&self, id: &str, star: bool, first: bool);
    fn set_device_view(&self, id: &str, on: bool);
    /// Buttons, screen and lights, but for what `pass` leaves to Live.
    fn take(&self, pass: Pass);
    /// The same, after a press of `opened` that Push3 saw too: Push3 hears that this button went up. Else
    /// it thinks that the button is held, and that changes what the next press of it does.
    fn take_after(&self, pass: Pass, opened: u8);
    /// Another owner: another list.
    fn set_pass(&self, pass: Pass);
    /// Buttons to Live, the screen stays.
    fn screen_only(&self);
    /// All to Live.
    fn release(&self);
    /// The same, and Live shows the notes or its clips (CC_NOTE, CC_SESSION): not what it has now.
    fn release_to(&self, cc: u8);
    /// Live saw our Help and opened its own.
    fn close_live_help(&self, held: bool);
    /// Home's picture, before the buttons are taken.
    fn cover(&self, v: &View);
    fn show(&self, v: &View);
    fn hide(&self);
    fn open_tool(&self, id: &str);
    fn close_tool(&self);
    /// The list or an old hack has screen or buttons: to Live. Else nothing.
    fn release_held(&self);
    fn start_app(&self, id: &str);
    /// Live has screen and buttons.
    fn live_owns(&self) -> bool;
    /// Press a button in Live, when it has the buttons again.
    fn tap_live(&self, cc: u8);
    /// Layout of Live's pads: `CC_NOTE` or `CC_SESSION`. 0: not seen yet.
    fn pads(&self) -> u8;
    /// Live has this one when it gets its pads back. Before `release`.
    fn set_pads(&self, cc: u8);
    /// The hook in the Push app can leave an app a part of the pads, while Live plays the others. Only
    /// what is known already: this never waits.
    fn regions(&self) -> bool;
    /// An app that showed a plugin's window gave the surface away: nobody looks at that window any more.
    fn window_left(&self);
    fn now(&self) -> Instant {
        Instant::now()
    }
}

/// An app that runs and is connected.
struct Session {
    number: u64,
    pass: Pass,
    /// These pads it wants for itself, while Live plays the others.
    region: Option<Region>,
    status: [String; 2],
    /// Dropped: the session ends.
    events: Sender<Event>,
}

/// What Session does, if it is only tapped.
enum Tap {
    Open,
    Leave,
}

/// How an app comes to the surface.
#[derive(Clone, Copy, PartialEq, Eq)]
enum How {
    /// The player chose it: in Home, or with a button.
    Chosen,
    /// In place of Push's device view: a device of its own is selected in Live.
    Device,
    /// In place of that view too: it shows the window of the plugin that is selected.
    Plugin,
}

/// Name and data, for the app.
pub type Event = (&'static str, Value);

pub struct Surface {
    own: Owner,
    app: String,
    /// The app has the buttons too.
    input: bool,
    /// The app that the player came from.
    last: String,
    sessions: BTreeMap<String, Session>,
    count: u64,
    notice: String,
    /// Home started it and waits.
    starting: Option<(String, Instant)>,
    cursor: usize,
    shift: bool,
    /// The app stands in for Push's own device view, since then.
    auto: Option<Instant>,
    /// The selection that it shows.
    auto_key: String,
    /// It stands in with the window of a plugin: that device is no one's, and the app stays only while
    /// it is selected.
    plugin: bool,
    /// The player left the app on this selection: not again before that changes.
    hold: String,
    /// The Session button showed its app last, not Live's clips.
    app_last: bool,
    /// Session is down.
    tap: Option<Tap>,
}

impl Default for Surface {
    fn default() -> Self {
        Surface {
            own: Owner::Outside,
            app: String::new(),
            input: false,
            last: String::new(),
            sessions: BTreeMap::new(),
            count: 0,
            notice: String::new(),
            starting: None,
            cursor: 0,
            shift: false,
            auto: None,
            auto_key: String::new(),
            plugin: false,
            hold: String::new(),
            app_last: false,
            tap: None,
        }
    }
}

/// These leave Push's device view in Push itself.
pub fn is_view(cc: u8) -> bool {
    matches!(
        cc,
        CC_DEVICE_VIEW
            | CC_MIXER_VIEW
            | CC_CLIP_VIEW
            | CC_SESSION_VIEW
            | CC_ADD
            | CC_SWAP
            | CC_SETTINGS
            | CC_SET
            | CC_USER_MODE
            | CC_NEW
    )
}

const NOT_OWNER: &str = "does not own the surface";

impl Surface {
    pub fn owner(&self) -> (Owner, &str) {
        (self.own, &self.app)
    }

    /// May this app take or give back the screen itself, by the old routes? Err: who has it.
    pub fn may_take(&self, app: &str) -> Result<(), String> {
        match self.own {
            Owner::Outside => Ok(()),
            Owner::App if app == self.app => Ok(()),
            // a plugin's window is a layout of Push's device view, and that is Live's: see `plugin_gives_way`
            Owner::App if self.plugin_shown(&self.app).is_some() => Ok(()),
            Owner::App => Err(format!("the surface belongs to {}", self.app)),
            Owner::Home => Err("the surface belongs to Home".into()),
        }
    }

    /// One writer: an app while it is the owner, an old hack (no name) outside.
    pub fn may_draw(&self, app: &str) -> bool {
        match app {
            "" => self.own == Owner::Outside,
            _ => self.owns(app),
        }
    }

    fn owns(&self, app: &str) -> bool {
        self.own == Owner::App && self.app == app
    }

    // ---- what happens

    /// Shift was let go: Help was tapped so often.
    pub fn gesture(&mut self, io: &dyn Io, taps: u32) {
        if taps == 0 {
            return;
        }
        if taps == 1 {
            return match self.own {
                Owner::Home => self.go_live(io),
                _ => self.go_home(io, String::new()),
            };
        }
        let first = io.entries().into_iter().find(|e| e.first);
        match first {
            None => self.go_home(io, "NO SUPERSTAR -- SHIFT + STAR SETS ONE".into()),
            Some(e) if self.owns(&e.id) => self.go_live(io),
            Some(e) => self.open_entry(io, &e.id),
        }
    }

    /// Pressed and let go, without Shift.
    pub fn help_alone(&mut self, io: &dyn Io) {
        if self.own == Owner::Outside {
            return;
        }
        if self.own == Owner::App && !self.input {
            io.close_live_help(false);
        }
        self.go_live(io);
    }

    /// `live_saw`: Live had the buttons, and opened its help.
    pub fn long_help(&mut self, io: &dyn Io, live_saw: bool) {
        if self.own == Owner::Home {
            return;
        }
        if live_saw && self.own == Owner::Outside {
            // else Live's screen shows between its help and Home
            self.home_cursor(io);
            self.notice.clear();
            io.cover(&self.view(io));
        }
        if live_saw {
            io.close_live_help(true);
        }
        self.go_home(io, String::new());
    }

    /// A newer session of the same app ends the older. The number is for `close`.
    /// `region`: pads that the app wants for itself while Live plays the others (`pass.pads`).
    pub fn connect(
        &mut self,
        io: &dyn Io,
        app: &str,
        pass: Pass,
        region: Option<Region>,
    ) -> (u64, Receiver<Event>) {
        let (events, receiver) = channel(16);
        self.count += 1;
        let number = self.count;
        let session = Session {
            number,
            pass,
            // an app that has all pads needs no part of them
            region: region.filter(|_| pass.pads),
            status: Default::default(),
            events,
        };
        self.sessions.insert(app.into(), session);
        super::log!("surface: {app} connected");
        if self.starting.take_if(|(s, _)| s == app).is_some() && self.own == Owner::Home {
            self.focus(io, app, How::Chosen);
        } else {
            self.redraw(io);
        }
        (number, receiver)
    }

    /// The app stopped, crashed, or starts again.
    pub fn close(&mut self, io: &dyn Io, app: &str, number: u64) {
        if self.sessions.get(app).is_none_or(|s| s.number != number) {
            return;
        }
        self.sessions.remove(app);
        super::log!("surface: {app} disconnected");
        if !self.owns(app) {
            self.redraw(io);
        } else if self.auto.take().is_some() {
            self.go_live(io);
        } else {
            let name = upper(&self.label(io, app));
            self.go_home(io, format!("{name} STOPPED -- PRESS IT TO START AGAIN"));
        }
    }

    /// The two lines of its card.
    pub fn status(&mut self, io: &dyn Io, app: &str, lines: [String; 2]) -> Result<(), String> {
        let session = self.sessions.get_mut(app);
        session
            .ok_or_else(|| format!("{app} has no session"))?
            .status = lines;
        self.redraw(io);
        Ok(())
    }

    /// The whole surface, or only the screen.
    pub fn set_input(&mut self, io: &dyn Io, app: &str, on: bool) -> Result<(), String> {
        if !self.owns(app) {
            return Err(format!("{app} {NOT_OWNER}"));
        }
        self.input = on;
        if on {
            io.set_pass(self.pass(io, app));
        } else {
            io.screen_only();
        }
        Ok(())
    }

    pub fn leave(&mut self, io: &dyn Io, app: &str, home: bool) -> Result<(), String> {
        if !self.owns(app) {
            return Err(format!("{app} {NOT_OWNER}"));
        }
        if home {
            self.go_home(io, String::new());
        } else {
            self.go_live(io);
        }
        Ok(())
    }

    /// Push3 asks "shut down?" now, and wants screen and buttons.
    pub fn power_press(&mut self, io: &dyn Io) {
        self.back(io, "power button");
    }

    /// Push3 has new files, so it has screen and buttons, whatever we think.
    pub fn new_hook(&mut self, io: &dyn Io) {
        self.back(io, "new push-display files");
    }

    fn back(&mut self, io: &dyn Io, why: &str) {
        super::log!("surface: {why}, owner {}", self.own.name());
        match self.own {
            Owner::Outside => io.release_held(),
            _ => self.go_live(io),
        }
    }

    /// From the web page. No app takes the surface from another one.
    pub fn open(&mut self, io: &dyn Io, id: &str) -> Result<(), String> {
        if self.own == Owner::App && self.app != id {
            return Err(format!("the surface belongs to {}", self.app));
        }
        if find(&io.entries(), id).is_none() {
            return Err(format!("no entry {id:?}"));
        }
        if self.own == Owner::Outside {
            self.go_home(io, String::new());
        }
        self.open_entry(io, id);
        Ok(())
    }

    /// The catalog did not start it. Home says why, at once.
    pub fn refused(&mut self, io: &dyn Io, app: &str, why: &str) {
        if self.starting.take_if(|(s, _)| s == app).is_some() {
            self.notice = upper(&format!("{}: {why}", self.label(io, app)));
            self.redraw(io);
        }
    }

    pub fn waits(&self) -> bool {
        self.starting.is_some()
    }

    /// Now and then while it `waits`.
    pub fn tick(&mut self, io: &dyn Io) {
        let late = |(_, at): &mut (String, Instant)| io.now().duration_since(*at) > START;
        if let Some((app, _)) = self.starting.take_if(late) {
            let name = upper(&self.label(io, &app));
            self.notice = format!("{name} DID NOT START -- SEE ITS LOG");
            self.redraw(io);
        }
    }

    // ---- in place of Push's device view (devview.rs)

    /// `target`: app of the device that is selected in Live. "": none. `key` names the selection.
    /// `device_view`: Push shows its own. The app opens only if Live has the surface.
    pub fn follow(&mut self, io: &dyn Io, target: &str, key: &str, device_view: bool) {
        if !device_view || key != self.hold {
            self.hold.clear();
        }
        let there = self.sessions.contains_key(target);
        if self.plugin_shown(&self.app).is_some() {
            if key == self.auto_key {
                return; // the plugin is no app's device, and its window stays
            }
            self.auto = None; // Live closed it: no hold
            self.go_live(io); // and on: an app can have the device that is selected now
        }
        if self.own == Owner::App && self.auto.is_some() {
            if !there {
                self.auto = None; // Live closed it: no hold
                return self.go_live(io);
            }
            if target != self.app {
                self.focus(io, target, How::Device);
            }
            self.auto_key = key.into();
            return;
        }
        let free = self.own == Owner::Outside && self.hold.is_empty();
        if !device_view || !there || !free || !io.live_owns() {
            return;
        }
        io.take(self.pass(io, target));
        self.focus(io, target, How::Device);
        self.auto_key = key.into();
        super::log!("surface: {target} stands in for Push's device view");
    }

    /// Device View was pressed on a plugin that no app has, while Push showed its device view: `app` shows
    /// the plugin's own window in place of that view. `key` names the selection. false: the app does not
    /// run, or Live has not all of the surface.
    pub fn plugin_view(&mut self, io: &dyn Io, app: &str, key: &str) -> bool {
        let free = self.own == Owner::Outside && io.live_owns();
        if !free || !self.sessions.contains_key(app) {
            return false;
        }
        io.take_after(self.pass(io, app), CC_DEVICE_VIEW);
        self.focus(io, app, How::Plugin);
        self.auto_key = key.into();
        super::log!("surface: {app} shows the plugin's window");
        true
    }

    /// The selection whose window this app shows now. None: it does not.
    pub fn plugin_shown(&self, app: &str) -> Option<&str> {
        let shown = self.plugin && self.auto.is_some() && self.owns(app);
        shown.then_some(&*self.auto_key)
    }

    /// An old hack takes screen or buttons by itself: a plugin's window ends first, as our own list does.
    pub fn plugin_gives_way(&mut self, io: &dyn Io) {
        if self.plugin_shown(&self.app).is_some() {
            self.auto = None; // not the player's wish: no hold
            self.go_live(io);
        }
    }

    /// The player wants the app's view again.
    pub fn clear_hold(&mut self) {
        self.hold.clear();
    }

    /// Then Push's view buttons are for `view_button`.
    pub fn stands_in(&self) -> bool {
        self.own == Owner::App && self.auto.is_some()
    }

    pub fn view_button(&mut self, io: &dyn Io, cc: u8) {
        let Some(since) = self.auto.filter(|_| self.own == Owner::App) else {
            return;
        };
        if io.now().duration_since(since) < GRACE {
            return;
        }
        if cc == CC_DEVICE_VIEW {
            return self.go_live(io); // Push's own view, for this selection
        }
        self.auto = None;
        self.go_live(io);
        io.tap_live(cc);
    }

    // ---- Push's Session button: Live's clips, an app's, and round again

    fn sharer(&self, io: &dyn Io) -> Option<String> {
        let all = io.entries().into_iter();
        all.filter(|e| e.app && e.session_button)
            .map(|e| e.id)
            .next()
    }

    /// Only looks: held, Session is Live's, or the app's in the app. `was`: Live's pads before the press.
    pub fn session_down(&mut self, io: &dyn Io, was: u8) {
        self.tap = None;
        let Some(app) = self.sharer(io) else { return };
        if self.owns(&app) {
            self.tap = Some(Tap::Leave);
        } else if self.own == Owner::Outside && (was == CC_SESSION || self.app_last) {
            // from the notes: whichever of the two was there last
            self.tap = Some(Tap::Open);
        }
    }

    /// `tapped`: short, and nothing else was pressed meanwhile.
    pub fn session_up(&mut self, io: &dyn Io, tapped: bool) {
        let tap = self.tap.take().filter(|_| tapped);
        let (Some(tap), Some(app)) = (tap, self.sharer(io)) else {
            return;
        };
        let there = self.sessions.contains_key(&app);
        match tap {
            Tap::Leave if self.owns(&app) => self.layout(io, CC_SESSION),
            Tap::Open if there && self.own == Owner::Outside && io.live_owns() => {
                io.take(self.pass(io, &app));
                self.focus(io, &app, How::Chosen);
            }
            _ => {}
        }
    }

    /// At the press, as in Live: held it is nothing else.
    pub fn note_down(&mut self, io: &dyn Io) {
        if self.sharer(io).is_some_and(|app| self.owns(&app)) {
            self.layout(io, CC_NOTE);
        }
    }

    /// From the app to Live's notes or clips.
    fn layout(&mut self, io: &dyn Io, cc: u8) {
        let has = io.pads();
        io.set_pads(cc);
        match has == cc {
            true => self.go_live(io),
            false => self.give_live(io, |io| io.release_to(cc)),
        }
    }

    pub fn device_view(&self) -> [(&'static str, Value); 4] {
        [
            ("auto", json!(self.stands_in())),
            ("plugin", json!(self.plugin_shown(&self.app).is_some())),
            ("key", json!(self.auto_key)),
            ("hold", json!(self.hold)),
        ]
    }

    // ---- from one owner to the next

    /// The player leaves it: not again for this selection.
    fn leave_auto(&mut self) {
        if self.auto.take().is_some() && self.own == Owner::App {
            self.hold = self.auto_key.clone();
        }
    }

    fn go_home(&mut self, io: &dyn Io, notice: String) {
        self.leave_auto();
        self.home_cursor(io);
        self.notice = notice;
        match self.own {
            Owner::App => {
                self.blur(io);
                io.set_pass(Pass::default());
            }
            Owner::Outside => {
                io.close_tool();
                // first the picture: `take` waits for Live, and its screen would show
                io.cover(&self.view(io));
                io.take(Pass::default());
            }
            Owner::Home => {}
        }
        self.own = Owner::Home;
        self.plugin = false;
        self.app.clear();
        self.redraw(io);
    }

    /// On the app that you came from, unless Home is open already.
    fn home_cursor(&mut self, io: &dyn Io) {
        if self.own != Owner::Home {
            self.cursor = find(&io.entries(), &self.last).unwrap_or(0);
        }
    }

    fn go_live(&mut self, io: &dyn Io) {
        self.give_live(io, |io| io.release());
    }

    fn give_live(&mut self, io: &dyn Io, release: impl FnOnce(&dyn Io)) {
        self.leave_auto();
        self.let_go(io);
        self.app_last &= io.pads() != CC_SESSION; // else the player sees Live's clips now
        release(io);
        self.outside();
    }

    fn let_go(&self, io: &dyn Io) {
        match self.own {
            Owner::App => self.blur(io),
            Owner::Home => io.hide(),
            Owner::Outside => {}
        }
    }

    /// The app that has the surface is told that it goes. After `leave_auto`: `plugin` still says what
    /// the app showed.
    fn blur(&self, io: &dyn Io) {
        self.send(&self.app, ("blur", json!({})));
        if self.plugin {
            io.window_left();
        }
    }

    fn outside(&mut self) {
        self.own = Owner::Outside;
        self.plugin = false;
        self.app.clear();
        self.notice.clear();
    }

    /// A tool: the list. An app that runs: the surface. One that does not: start it.
    fn open_entry(&mut self, io: &dyn Io, id: &str) {
        let entries = io.entries();
        let Some(i) = find(&entries, id) else { return };
        let e = &entries[i];
        if !e.app {
            self.leave_auto();
            self.let_go(io);
            self.outside();
            return io.open_tool(id);
        }
        if !self.sessions.contains_key(id) {
            if self.own != Owner::Home {
                self.go_home(io, String::new());
            }
            self.starting = Some((id.into(), io.now()));
            self.notice = format!("STARTING {} -- IT OPENS WHEN READY", upper(&e.label));
            self.cursor = i;
            io.start_app(id);
            return self.redraw(io);
        }
        if self.own == Owner::Outside {
            io.close_tool();
            io.take(self.pass(io, id));
        }
        self.focus(io, id, How::Chosen);
    }

    /// The app is told how it came, and what it has of the pads.
    fn focus(&mut self, io: &dyn Io, id: &str, how: How) {
        let stands_in = how != How::Chosen;
        self.auto = stands_in.then(|| io.now());
        self.tap = None;
        if !self.owns(id) {
            self.let_go(io);
        } else if self.plugin && how != How::Plugin {
            io.window_left(); // the app stays, the plugin's window does not
        }
        self.plugin = how == How::Plugin;
        let pass = self.pass(io, id);
        io.set_pass(pass);
        (self.own, self.input) = (Owner::App, true);
        self.app = id.into();
        if how != How::Plugin {
            self.last = id.into(); // an app for a plugin's window has no card: Home does not go back to it
        }
        self.notice.clear();
        self.app_last |= io.entries().iter().any(|e| e.id == id && e.session_button);
        let data = json!({
            "device_view": stands_in,
            "plugin_view": how == How::Plugin,
            "input": true,
            "region": pass.region.is_some(),
        });
        self.send(id, ("focus", data));
        super::log!("surface: {id} has the surface");
    }

    /// What Live keeps while this app has the surface.
    fn pass(&self, io: &dyn Io, app: &str) -> Pass {
        let Some(session) = self.sessions.get(app) else {
            return Pass::default();
        };
        match session.region {
            // an older hook would hold all pads back, and the player would hear nothing: then Live keeps
            // all of them, and the app is told
            Some(region) if io.regions() => Pass {
                pads: false,
                region: Some(region),
                ..session.pass
            },
            _ => session.pass,
        }
    }

    fn send(&self, app: &str, event: Event) {
        let Some(session) = self.sessions.get(app) else {
            return;
        };
        if let Err(TrySendError::Full((name, _))) = session.events.try_send(event) {
            super::log!("surface: {app} is not reading its session; {name} dropped");
        }
    }

    pub fn redraw(&mut self, io: &dyn Io) {
        if self.own == Owner::Home {
            io.show(&self.view(io));
        }
    }

    fn label(&self, io: &dyn Io, id: &str) -> String {
        let entry = io.entries().into_iter().find(|e| e.id == id);
        entry.map_or(id.into(), |e| e.label)
    }

    /// The entries, and what their apps say.
    pub fn view(&mut self, io: &dyn Io) -> View {
        let mut entries = io.entries();
        for e in entries.iter_mut().filter(|e| e.app) {
            if let Some(session) = self.sessions.get(&e.id) {
                e.running = true;
                e.status = session.status.clone();
            }
            e.starting = self.starting.as_ref().is_some_and(|(s, _)| *s == e.id);
        }
        self.cursor = self.cursor.min(entries.len().saturating_sub(1));
        View {
            entries,
            cursor: self.cursor,
            last: self.last.clone(),
            notice: self.notice.clone(),
            load: io.load(),
        }
    }

    // ---- buttons and pads of Home

    /// From each press, also those that Home does not get: letting go ends the gesture.
    pub fn set_shift(&mut self, down: bool) {
        self.shift = down;
    }

    pub fn home_cc(&mut self, io: &dyn Io, cc: u8, value: u8) {
        if self.own != Owner::Home || cc == CC_SHIFT {
            return;
        }
        if cc == CC_JOG_WHEEL {
            let turn = decode_rel(value);
            if turn != 0 {
                self.step(io, turn.signum() as isize);
            }
            return;
        }
        if value == 0 {
            return;
        }
        let v = self.view(io);
        let (page, from) = v.page_entries();
        let chosen = v.entries.get(self.cursor);
        match cc {
            CC_SCREEN_TOP_1..=CC_SCREEN_TOP_8 => {
                let i = usize::from(cc - CC_SCREEN_TOP_1);
                if let Some(e) = page.get(i) {
                    self.cursor = from + i;
                    self.open_entry(io, &e.id);
                }
            }
            CC_JOG_PRESS => {
                if let Some(e) = chosen {
                    self.open_entry(io, &e.id);
                }
            }
            CC_PAGE_LEFT => self.step(io, -(PER as isize)),
            CC_PAGE_RIGHT => self.step(io, PER as isize),
            CC_SCREEN_BOT_1 => {
                let last = self.last.clone();
                self.open_entry(io, &last);
            }
            CC_SCREEN_BOT_2 => {
                let Some(e) = chosen else { return };
                match self.shift {
                    true => io.set_star(&e.id, true, !e.first),
                    false => io.set_star(&e.id, !e.star, e.first && !e.star),
                }
                // it moves with its star
                self.cursor = find(&io.entries(), &e.id).unwrap_or(0);
                self.redraw(io);
            }
            CC_SCREEN_BOT_3 => {
                if let Some(e) = chosen.filter(|e| e.has_device_view) {
                    io.set_device_view(&e.id, !e.device_view);
                    self.redraw(io);
                }
            }
            CC_SCREEN_BOT_8 => self.go_live(io),
            _ => {}
        }
    }

    /// A pad of the top row opens its column.
    pub fn home_pad(&mut self, io: &dyn Io, note: u8, velocity: u8) {
        if self.own != Owner::Home || velocity == 0 || !is_pad(note) {
            return;
        }
        let (col, row) = pad_coord(note);
        if row != PAD_ROW {
            return;
        }
        let v = self.view(io);
        let (page, from) = v.page_entries();
        if let Some(e) = page.get(col as usize) {
            self.cursor = from + col as usize;
            self.open_entry(io, &e.id);
        }
    }

    fn step(&mut self, io: &dyn Io, by: isize) {
        let n = io.entries().len();
        if n > 0 {
            self.cursor = self.cursor.saturating_add_signed(by).min(n - 1);
            self.redraw(io);
        }
    }
}

fn find(entries: &[Entry], id: &str) -> Option<usize> {
    entries.iter().position(|e| !id.is_empty() && e.id == id)
}

#[cfg(test)]
mod tests;
