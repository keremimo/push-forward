//! Go's surface_test.go: the same steps, the same rules.

use super::*;
use push_screen::Region;
use std::cell::RefCell;

/// The Push, as Home sees it.
#[derive(Default)]
struct State {
    intercept: bool,
    display: bool,
    home: bool,
    pass: Pass,
    tool: String,
    started: Vec<String>,
    view: View,
    help_taps: u32,
    held_taps: u32,
    covers: u32,
    live_taps: Vec<u8>,
    /// It holds the screen through the old routes.
    old_hack: bool,
    entries: Vec<Entry>,
    device_views: Vec<(String, bool)>,
    /// The layout of Live's pads: CC_NOTE or CC_SESSION.
    pads: u8,
    /// The hook in the Push app can leave an app a part of the pads.
    regions: bool,
    /// So often an app with a plugin's window gave the surface away.
    windows_left: u32,
    /// Push3 heard that these buttons went up, when somebody took the surface after a press of them.
    let_go: Vec<u8>,
}

struct Fake {
    now: RefCell<Instant>,
    state: RefCell<State>,
}

impl State {
    fn release(&mut self) {
        (self.intercept, self.display, self.home) = (false, false, false);
        self.tool.clear();
        self.pass = Pass::default();
    }
}

impl Io for Fake {
    fn entries(&self) -> Vec<Entry> {
        let mut all = self.state.borrow().entries.clone();
        all.sort_by_key(|e| match (e.first, e.star) {
            (true, _) => 0,
            (_, true) => 1,
            _ => 2,
        });
        all
    }
    fn set_star(&self, id: &str, star: bool, first: bool) {
        for e in &mut self.state.borrow_mut().entries {
            e.first &= !first;
            if e.id == id {
                (e.star, e.first) = (star || first, first);
            }
        }
    }
    fn set_device_view(&self, id: &str, on: bool) {
        let mut s = self.state.borrow_mut();
        s.device_views.push((id.into(), on));
        let found = s.entries.iter_mut().find(|e| e.id == id);
        found.unwrap().device_view = on;
    }
    fn take(&self, pass: Pass) {
        let mut s = self.state.borrow_mut();
        (s.intercept, s.display, s.pass) = (true, true, pass);
    }
    fn take_after(&self, pass: Pass, opened: u8) {
        self.take(pass);
        self.state.borrow_mut().let_go.push(opened);
    }
    fn set_pass(&self, pass: Pass) {
        let mut s = self.state.borrow_mut();
        (s.intercept, s.pass) = (true, pass);
    }
    fn screen_only(&self) {
        let mut s = self.state.borrow_mut();
        (s.intercept, s.pass) = (false, Pass::default());
    }
    fn release(&self) {
        self.state.borrow_mut().release();
    }
    fn release_to(&self, cc: u8) {
        self.release();
        self.tap_live(cc);
    }
    fn close_live_help(&self, held: bool) {
        let mut s = self.state.borrow_mut();
        *(if held {
            &mut s.held_taps
        } else {
            &mut s.help_taps
        }) += 1;
    }
    fn cover(&self, _: &View) {
        let mut s = self.state.borrow_mut();
        s.display = true;
        s.covers += 1;
    }
    fn show(&self, v: &View) {
        let mut s = self.state.borrow_mut();
        (s.home, s.display) = (true, true);
        s.view = View {
            entries: v.entries.clone(),
            cursor: v.cursor,
            last: v.last.clone(),
            notice: v.notice.clone(),
            load: None,
        };
    }
    fn hide(&self) {
        self.state.borrow_mut().home = false;
    }
    fn open_tool(&self, id: &str) {
        let mut s = self.state.borrow_mut();
        (s.intercept, s.display, s.tool) = (true, true, id.into());
    }
    fn close_tool(&self) {
        let mut s = self.state.borrow_mut();
        if !s.tool.is_empty() {
            s.tool.clear();
            s.display = false; // the list gives the screen back when it stops
        }
    }
    fn release_held(&self) {
        self.close_tool();
        let mut s = self.state.borrow_mut();
        if s.intercept || s.display {
            s.release();
        }
    }
    fn start_app(&self, id: &str) {
        self.state.borrow_mut().started.push(id.into());
    }
    fn live_owns(&self) -> bool {
        let s = self.state.borrow();
        !s.intercept && !s.display && s.tool.is_empty() && !s.old_hack
    }
    fn tap_live(&self, cc: u8) {
        self.state.borrow_mut().live_taps.push(cc);
    }
    fn pads(&self) -> u8 {
        self.state.borrow().pads
    }
    fn set_pads(&self, cc: u8) {
        self.state.borrow_mut().pads = cc;
    }
    fn regions(&self) -> bool {
        self.state.borrow().regions
    }
    fn window_left(&self) {
        self.state.borrow_mut().windows_left += 1;
    }
    fn now(&self) -> Instant {
        *self.now.borrow()
    }
}

/// Two apps and two tools.
struct Bench {
    s: Surface,
    io: Fake,
    events: BTreeMap<String, Receiver<Event>>,
}

const BOT: fn(u8) -> u8 = |i| CC_SCREEN_BOT_1 + i;

fn ccs_of(ccs: &[u8]) -> Pass {
    Pass {
        ccs: ccs.iter().map(|cc| 1 << cc).sum(),
        pads: false,
        region: None,
    }
}

impl Bench {
    fn new() -> Bench {
        let entry = |id: &str, app, color: &str| Entry {
            id: id.into(),
            label: id.to_uppercase(),
            app,
            color: color.into(),
            ..Default::default()
        };
        let state = State {
            entries: vec![
                entry("riffs", true, "sky"),
                entry("stacks", true, "amber"),
                entry("browser", false, "lime"),
                entry("files", false, "steel"),
            ],
            ..Default::default()
        };
        Bench {
            s: Surface::default(),
            io: Fake {
                now: RefCell::new(Instant::now()),
                state: RefCell::new(state),
            },
            events: BTreeMap::new(),
        }
    }

    fn connect(&mut self, app: &str, ccs: &[u8]) -> u64 {
        self.connect_with(app, ccs_of(ccs), None)
    }

    fn connect_with(&mut self, app: &str, pass: Pass, region: Option<Region>) -> u64 {
        let (number, events) = self.s.connect(&self.io, app, pass, region);
        self.events.insert(app.into(), events);
        number
    }

    fn heard(&mut self, app: &str) -> Vec<&'static str> {
        let all = self.events_of(app).into_iter();
        all.map(|(name, _)| name).collect()
    }

    /// With what they say.
    fn events_of(&mut self, app: &str) -> Vec<Event> {
        let events = self.events.get_mut(app).unwrap();
        std::iter::from_fn(|| events.try_recv().ok()).collect()
    }

    fn windows_left(&self) -> u32 {
        self.io.state.borrow().windows_left
    }

    fn cc(&mut self, cc: u8) {
        self.s.home_cc(&self.io, cc, 127);
    }

    fn gesture(&mut self, taps: u32) {
        self.s.gesture(&self.io, taps);
    }

    fn open(&mut self, id: &str) -> Result<(), String> {
        self.s.open(&self.io, id)
    }

    /// Session or Note, tapped. Live has read it already, if it has the buttons.
    fn layout(&mut self, cc: u8) {
        self.layout_down(cc);
        if cc == CC_SESSION {
            self.s.session_up(&self.io, true);
        }
    }

    fn layout_down(&mut self, cc: u8) {
        let was = self.io.pads();
        if self.io.live_owns() {
            self.io.set_pads(cc);
        }
        match cc {
            CC_SESSION => self.s.session_down(&self.io, was),
            _ => self.s.note_down(&self.io),
        }
    }

    fn follow(&mut self, target: &str, key: &str, device_view: bool) {
        self.s.follow(&self.io, target, key, device_view);
    }

    fn wait(&self, time: Duration) {
        *self.io.now.borrow_mut() += time;
    }

    fn find(&self, id: &str) -> usize {
        find(&self.io.entries(), id).unwrap()
    }

    fn first(&self) -> Option<String> {
        self.io
            .entries()
            .into_iter()
            .find(|e| e.first)
            .map(|e| e.id)
    }

    #[track_caller]
    fn is(&self, own: Owner, app: &str) {
        assert_eq!(self.s.owner(), (own, app));
        self.rules("");
    }

    /// What must hold in every state.
    #[track_caller]
    fn rules(&self, step: &str) {
        let (s, f) = (&self.s, self.io.state.borrow());
        match s.own {
            Owner::Home => {
                assert!(
                    f.home && f.intercept && f.display && f.tool.is_empty(),
                    "{step}"
                );
                assert!(s.app.is_empty(), "{step}");
            }
            Owner::App => {
                assert!(!f.home && f.display && f.intercept == s.input, "{step}");
                assert!(
                    f.tool.is_empty() && s.sessions.contains_key(&s.app),
                    "{step}"
                );
            }
            Owner::Outside => assert!(!f.home, "{step}"),
        }
        for app in ["", "riffs", "stacks"] {
            let want = match app {
                "" => s.own == Owner::Outside,
                _ => s.own == Owner::App && s.app == app,
            };
            assert_eq!(s.may_draw(app), want, "{step}: {app:?}");
        }
    }
}

#[test]
fn from_one_to_the_next() {
    let mut b = Bench::new();
    let riffs = b.connect("riffs", &[85, 86]);
    let stacks = b.connect("stacks", &[]);
    b.gesture(1);
    b.is(Owner::Home, "");
    b.cc(CC_SCREEN_TOP_1);
    b.is(Owner::App, "riffs");
    assert!(b.io.state.borrow().pass == ccs_of(&[85, 86]));
    assert_eq!(b.heard("riffs"), ["focus"]);
    b.gesture(1);
    b.is(Owner::Home, "");
    assert_eq!(b.s.last, "riffs");
    assert_eq!(b.heard("riffs"), ["blur"]);
    {
        let v = &b.io.state.borrow().view;
        assert_eq!(v.entries[v.cursor].id, "riffs"); // the app that you came from
    }
    b.s.home_pad(&b.io, 36 + 8, 100); // a dark pad
    b.is(Owner::Home, "");
    b.s.home_pad(&b.io, 36 + 7 * 8 + 1, 100);
    b.is(Owner::App, "stacks");

    b.s.close(&b.io, "riffs", riffs);
    b.is(Owner::App, "stacks");
    b.s.close(&b.io, "stacks", stacks);
    b.is(Owner::Home, "");
    assert_eq!(b.s.notice, "STACKS STOPPED -- PRESS IT TO START AGAIN");

    // it stopped: a press starts it, and it opens when it connects
    b.cc(CC_SCREEN_TOP_1 + 1);
    b.is(Owner::Home, "");
    assert_eq!(b.io.state.borrow().started, ["stacks"]);
    assert!(b.s.waits());
    b.connect("stacks", &[]);
    b.is(Owner::App, "stacks");

    b.gesture(1);
    b.cc(BOT(7)); // LIVE
    b.is(Owner::Outside, "");
    assert!(b.io.live_owns());
}

#[test]
fn superstar() {
    let mut b = Bench::new();
    b.connect("riffs", &[]);
    b.gesture(2);
    b.is(Owner::Home, "");
    assert!(b.s.notice.contains("NO SUPERSTAR"));
    b.s.cursor = b.find("riffs");
    b.s.set_shift(true);
    b.cc(BOT(1)); // STAR
    b.s.set_shift(false);
    assert_eq!(b.first().as_deref(), Some("riffs"));
    assert_eq!(b.find("riffs"), 0);
    b.cc(BOT(7));
    b.gesture(2);
    b.is(Owner::App, "riffs");
    b.gesture(2);
    b.is(Owner::Outside, "");
    b.io.set_star("files", true, true); // a tool
    b.gesture(2);
    b.is(Owner::Outside, "");
    assert_eq!(b.io.state.borrow().tool, "files");
    assert!(b.io.state.borrow().intercept);
    b.gesture(1);
    b.is(Owner::Home, "");
}

#[test]
fn stars() {
    let mut b = Bench::new();
    b.gesture(1);
    b.s.cursor = b.find("files");
    b.cc(BOT(1));
    assert_eq!(b.find("files"), 0);
    {
        let v = &b.io.state.borrow().view;
        assert_eq!(v.entries[v.cursor].id, "files");
        assert!(v.entries[0].star);
    }
    b.cc(BOT(1));
    assert!(!b.io.state.borrow().entries[3].star);
}

#[test]
fn an_app_that_does_not_start() {
    let mut b = Bench::new();
    b.gesture(1);
    b.cc(CC_SCREEN_TOP_1);
    b.wait(Duration::from_secs(16));
    b.s.tick(&b.io);
    assert!(!b.s.waits());
    assert_eq!(b.s.notice, "RIFFS DID NOT START -- SEE ITS LOG");
}

#[test]
fn an_app_that_the_catalog_refuses() {
    let mut b = Bench::new();
    b.gesture(1);
    b.cc(CC_SCREEN_TOP_1);
    b.s.refused(&b.io, "stacks", "no");
    assert!(b.s.waits(), "another app");
    b.s.refused(&b.io, "riffs", "it has no service");
    assert!(!b.s.waits());
    assert_eq!(b.io.state.borrow().view.notice, "RIFFS: IT HAS NO SERVICE");
    b.cc(CC_SCREEN_BOT_8);
    b.s.refused(&b.io, "riffs", "late");
    assert_eq!((b.s.owner().0, &*b.s.notice), (Owner::Outside, ""));
}

#[test]
fn old_routes_and_open() {
    let mut b = Bench::new();
    b.connect("riffs", &[]);
    b.connect("stacks", &[]);
    assert_eq!(b.s.may_take(""), Ok(()));
    b.gesture(1);
    assert!(b.s.may_take("").unwrap_err().contains("Home"));
    b.open("riffs").unwrap();
    b.is(Owner::App, "riffs");
    assert_eq!(b.s.may_take("riffs"), Ok(()));
    b.s.may_take("stacks").unwrap_err();
    b.open("stacks").unwrap_err();
    b.s.set_input(&b.io, "riffs", false).unwrap();
    assert!(!b.io.state.borrow().intercept);
    b.is(Owner::App, "riffs");
    b.s.leave(&b.io, "riffs", false).unwrap();
    b.is(Owner::Outside, "");
    b.s.leave(&b.io, "riffs", true).unwrap_err();
}

#[test]
fn power_button_and_new_hook() {
    let mut b = Bench::new();
    b.connect("riffs", &[]);
    b.gesture(1);
    b.cc(CC_SCREEN_TOP_1);
    b.s.power_press(&b.io);
    b.is(Owner::Outside, "");
    assert!(b.io.live_owns());
    b.s.power_press(&b.io);
    b.gesture(1); // Home opens again
    b.is(Owner::Home, "");
    b.s.power_press(&b.io);
    b.is(Owner::Outside, "");
    b.gesture(1);
    b.s.new_hook(&b.io);
    b.is(Owner::Outside, "");
    assert!(b.io.live_owns());

    // an old hack has it, or the list
    let held = |s: &mut State| (s.intercept, s.display) = (true, true);
    held(&mut b.io.state.borrow_mut());
    b.s.power_press(&b.io);
    assert!(b.io.live_owns());
    b.io.open_tool("browser");
    b.s.power_press(&b.io);
    assert!(b.io.live_owns());
}

#[test]
fn help_held() {
    let mut b = Bench::new();
    b.connect("stacks", &[]);
    b.s.long_help(&b.io, true);
    b.is(Owner::Home, "");
    assert_eq!(b.io.state.borrow().held_taps, 1);
    assert!(b.io.state.borrow().covers > 0);
    b.s.long_help(&b.io, false);
    b.is(Owner::Home, "");
    b.open("stacks").unwrap();
    b.heard("stacks");
    b.s.long_help(&b.io, false);
    b.is(Owner::Home, "");
    assert_eq!(b.io.state.borrow().held_taps, 1);
    assert_eq!(b.heard("stacks"), ["blur"]);
    b.open("stacks").unwrap();
    b.s.set_input(&b.io, "stacks", false).unwrap();
    b.s.long_help(&b.io, true);
    b.is(Owner::Home, "");
    assert_eq!(b.io.state.borrow().held_taps, 2);
}

#[test]
fn help_alone() {
    let mut b = Bench::new();
    b.connect("stacks", &[]);
    b.s.help_alone(&b.io); // Live's own
    b.is(Owner::Outside, "");
    b.gesture(1);
    b.s.help_alone(&b.io);
    b.is(Owner::Outside, "");
    b.open("stacks").unwrap();
    b.heard("stacks");
    b.s.help_alone(&b.io);
    b.is(Owner::Outside, "");
    assert_eq!(b.io.state.borrow().help_taps, 0);
    assert_eq!(b.heard("stacks"), ["blur"]);
    // Live has the buttons, and saw it
    b.open("stacks").unwrap();
    b.s.set_input(&b.io, "stacks", false).unwrap();
    b.s.help_alone(&b.io);
    b.is(Owner::Outside, "");
    assert_eq!(b.io.state.borrow().help_taps, 1);
}

#[test]
fn device_view() {
    let mut b = Bench::new();
    b.connect("riffs", &[85]);
    b.follow("riffs", "a", false); // Push shows another view
    b.is(Owner::Outside, "");
    b.follow("riffs", "a", true);
    b.is(Owner::App, "riffs");
    assert!(b.s.stands_in());
    assert_eq!(b.heard("riffs"), ["focus"]);
    b.follow("", "b", true); // another device
    b.is(Owner::Outside, "");
    assert_eq!(b.s.hold, "");
    b.follow("riffs", "a", true);
    b.s.help_alone(&b.io); // the player wants Push's view of it
    assert_eq!(b.s.hold, "a");
    b.follow("riffs", "a", true);
    b.is(Owner::Outside, "");
    b.follow("riffs", "a", false); // Push left its view, and came back
    b.follow("riffs", "a", true);
    b.is(Owner::App, "riffs");
    b.s.help_alone(&b.io);
    b.follow("riffs", "c", true);
    b.is(Owner::App, "riffs");
}

#[test]
fn device_view_never_takes() {
    let mut b = Bench::new();
    b.connect("riffs", &[]);
    b.connect("stacks", &[]);
    b.gesture(1);
    b.follow("riffs", "a", true);
    b.is(Owner::Home, "");
    b.cc(CC_SCREEN_TOP_1 + 1);
    b.follow("riffs", "a", true);
    b.is(Owner::App, "stacks");
    assert!(!b.s.stands_in());
    b.follow("", "b", true);
    b.is(Owner::App, "stacks");
    b.s.help_alone(&b.io);
    b.io.state.borrow_mut().old_hack = true;
    b.follow("riffs", "a", true);
    b.is(Owner::Outside, "");
    b.io.state.borrow_mut().old_hack = false;
    b.follow("nope", "x", true); // never started for this
    b.is(Owner::Outside, "");
    assert!(b.io.state.borrow().started.is_empty());
}

#[test]
fn view_buttons() {
    let mut b = Bench::new();
    let second = Duration::from_secs(1);
    b.connect("riffs", &[]);
    b.connect("stacks", &[]);
    b.follow("riffs", "a", true);
    b.follow("stacks", "b", true);
    b.is(Owner::App, "stacks");
    b.s.view_button(&b.io, CC_DEVICE_VIEW); // the press that opened it, read late
    b.is(Owner::App, "stacks");
    b.wait(second);
    b.s.view_button(&b.io, CC_MIXER_VIEW);
    b.is(Owner::Outside, "");
    assert_eq!(b.io.state.borrow().live_taps, [CC_MIXER_VIEW]);
    assert_eq!(b.s.hold, "");
    b.follow("stacks", "b", true);
    b.wait(second);
    b.s.view_button(&b.io, CC_DEVICE_VIEW);
    b.is(Owner::Outside, "");
    assert_eq!(b.s.hold, "b");
    b.s.clear_hold(); // Device View in Push's own view
    b.follow("stacks", "b", true);
    assert!(b.s.stands_in());
    b.s.help_alone(&b.io);
    b.wait(second);
    b.s.view_button(&b.io, CC_CLIP_VIEW);
    assert_eq!(b.io.state.borrow().live_taps.len(), 1);
    b.s.clear_hold();
    let riffs = b.connect("riffs", &[]);
    b.follow("riffs", "c", true);
    b.s.close(&b.io, "riffs", riffs);
    b.is(Owner::Outside, "");
}

#[test]
fn device_button_of_home() {
    let mut b = Bench::new();
    {
        let e = &mut b.io.state.borrow_mut().entries[0];
        (e.has_device_view, e.device_view) = (true, true);
    }
    b.connect("riffs", &[]);
    b.gesture(1);
    b.cc(BOT(2));
    b.cc(BOT(2));
    let want = [("riffs".into(), false), ("riffs".into(), true)];
    assert_eq!(b.io.state.borrow().device_views, want);
    b.s.home_cc(&b.io, CC_JOG_WHEEL, 1); // the next one has none
    b.cc(BOT(2));
    assert_eq!(b.io.state.borrow().device_views.len(), 2);
}

/// Riffs shares the Session button with Live.
fn sharing() -> Bench {
    let b = Bench::new();
    b.io.state.borrow_mut().entries[0].session_button = true;
    b.io.set_pads(CC_NOTE);
    b
}

#[test]
fn session_button_goes_round() {
    let mut b = sharing();
    b.connect("riffs", &[85]);
    b.layout(CC_SESSION);
    b.is(Owner::Outside, ""); // from the notes: Live's clips first
    b.layout(CC_SESSION);
    b.is(Owner::App, "riffs");
    assert!(b.io.state.borrow().pass == ccs_of(&[85]));
    assert_eq!(b.heard("riffs"), ["focus"]);
    b.layout(CC_SESSION);
    b.is(Owner::Outside, "");
    assert_eq!(b.io.pads(), CC_SESSION);
    b.layout(CC_SESSION);
    b.is(Owner::App, "riffs");
}

#[test]
fn session_button_remembers() {
    let mut b = sharing();
    b.connect("riffs", &[]);
    b.layout(CC_SESSION);
    b.layout(CC_SESSION);
    b.layout(CC_NOTE); // out of the app, to the notes
    b.is(Owner::Outside, "");
    assert_eq!(b.io.pads(), CC_NOTE);
    b.layout(CC_SESSION); // it was the app
    b.is(Owner::App, "riffs");
    b.layout(CC_SESSION);
    b.layout(CC_NOTE);
    b.layout(CC_SESSION); // it was Live's
    b.is(Owner::Outside, "");
    assert_eq!(b.io.pads(), CC_SESSION);
}

#[test]
fn session_button_after_home_and_help() {
    let mut b = sharing();
    b.connect("riffs", &[]);
    b.open("riffs").unwrap(); // from Home, over the notes
    b.s.help_alone(&b.io);
    assert_eq!(b.io.pads(), CC_NOTE);
    b.layout(CC_SESSION);
    b.is(Owner::App, "riffs");
    b.s.help_alone(&b.io); // Live's clips are below it: those are what you see last
    b.layout(CC_NOTE);
    b.layout(CC_SESSION);
    b.is(Owner::Outside, "");
    // opened over the notes, and Session: Live's clips
    b.layout(CC_NOTE);
    b.open("riffs").unwrap();
    b.layout(CC_SESSION);
    b.is(Owner::Outside, "");
    assert_eq!(b.io.pads(), CC_SESSION);
}

#[test]
fn session_button_is_lives_without_the_app() {
    let mut b = sharing();
    b.layout(CC_SESSION);
    b.layout(CC_SESSION); // not connected: never started for this
    b.is(Owner::Outside, "");
    assert!(b.io.state.borrow().started.is_empty());
    let riffs = b.connect("riffs", &[]);
    b.connect("stacks", &[]);
    b.io.state.borrow_mut().old_hack = true;
    b.s.session_down(&b.io, CC_SESSION);
    b.is(Owner::Outside, "");
    b.io.state.borrow_mut().old_hack = false;
    for cc in [CC_SESSION, CC_NOTE] {
        b.gesture(1);
        b.layout(cc);
        b.is(Owner::Home, "");
        b.cc(CC_SCREEN_TOP_1 + 1);
        b.layout(cc); // the button of another app
        b.is(Owner::App, "stacks");
        b.s.help_alone(&b.io);
    }
    b.s.close(&b.io, "riffs", riffs);
    b.layout(CC_SESSION);
    b.is(Owner::Outside, "");
    // an app that did not ask for it
    b.io.state.borrow_mut().entries[0].session_button = false;
    b.connect("riffs", &[]);
    b.layout(CC_SESSION);
    b.is(Owner::Outside, "");
}

/// At the press nobody can know if it is a hold.
#[test]
fn session_button_acts_when_let_go() {
    let mut b = sharing();
    b.connect("riffs", &[]);
    b.layout(CC_SESSION);
    b.layout_down(CC_SESSION);
    b.is(Owner::Outside, "");
    b.s.session_up(&b.io, true);
    b.is(Owner::App, "riffs");
    // in the app too. Held, or with a pad, it is the app's
    for _ in 0..2 {
        b.layout_down(CC_SESSION);
        b.s.session_up(&b.io, false);
        b.is(Owner::App, "riffs");
    }
    b.layout_down(CC_SESSION);
    b.is(Owner::App, "riffs");
    b.s.session_up(&b.io, true);
    b.is(Owner::Outside, "");
}

/// Outside the app a hold is Live's alone, whatever was there last.
#[test]
fn session_button_held_is_lives() {
    let mut b = sharing();
    b.connect("riffs", &[]);
    b.layout(CC_SESSION);
    for _ in 0..2 {
        b.layout_down(CC_SESSION);
        b.is(Owner::Outside, "");
        b.s.session_up(&b.io, false);
        b.is(Owner::Outside, "");
    }
    b.layout(CC_SESSION);
    b.is(Owner::App, "riffs");
    b.layout(CC_NOTE); // the app was last
    b.io.state.borrow_mut().live_taps.clear();
    for _ in 0..2 {
        b.layout_down(CC_SESSION);
        b.is(Owner::Outside, "");
        b.s.session_up(&b.io, false);
        b.is(Owner::Outside, "");
        b.io.set_pads(CC_NOTE); // Live does that by itself
    }
    assert!(b.io.state.borrow().live_taps.is_empty());
    assert_eq!(b.heard("riffs"), ["focus", "blur"]);
    b.layout(CC_SESSION); // and it still is
    b.is(Owner::App, "riffs");
}

/// Between the press and the letting go, somebody else took or gave the surface.
#[test]
fn session_button_and_something_else() {
    let mut b = sharing();
    b.connect("riffs", &[]);
    b.layout(CC_SESSION);
    b.layout_down(CC_SESSION);
    b.gesture(1);
    b.s.session_up(&b.io, true);
    b.is(Owner::Home, "");
    b.s.help_alone(&b.io);
    b.layout_down(CC_SESSION);
    b.open("riffs").unwrap();
    b.s.session_up(&b.io, true); // that press was not for the app
    b.is(Owner::App, "riffs");
    b.layout_down(CC_SESSION);
    b.s.help_alone(&b.io);
    b.s.session_up(&b.io, true);
    b.is(Owner::Outside, "");
    b.s.session_up(&b.io, true); // its press got lost
    b.is(Owner::Outside, "");
}

/// Live's lights can come back without a press: then nobody else changes its layout.
#[test]
fn session_button_changes_lives_layout() {
    let mut b = sharing();
    b.connect("riffs", &[]);
    b.layout(CC_SESSION);
    b.layout(CC_SESSION);
    b.layout(CC_SESSION); // Live has its clips there already
    assert!(b.io.state.borrow().live_taps.is_empty());
    b.layout(CC_SESSION);
    b.layout(CC_NOTE);
    assert_eq!(b.io.state.borrow().live_taps, [CC_NOTE]);
    b.open("riffs").unwrap(); // over the notes
    b.layout(CC_NOTE);
    assert_eq!(b.io.state.borrow().live_taps, [CC_NOTE]);
    b.open("riffs").unwrap();
    b.layout(CC_SESSION);
    assert_eq!(b.io.state.borrow().live_taps, [CC_NOTE, CC_SESSION]);
}

/// All that can happen, in any order. The rules hold after each step.
#[test]
fn in_any_order() {
    const RUNS: u64 = 1000;
    let (mut seen, mut screen_only, mut stopped) = ([0; 3], 0, 0);
    for run in 1..=RUNS {
        let mut dice = run.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        let mut roll = |n: u64| {
            dice ^= dice << 13;
            dice ^= dice >> 7;
            dice ^= dice << 17;
            (dice >> 20) % n
        };
        let mut b = sharing();
        let mut old: Vec<(&str, u64)> = Vec::new();
        let ids = ["riffs", "stacks", "browser", "files"];
        for step in 0..60 {
            let app = ids[roll(2) as usize];
            let what = roll(100);
            let was = b.s.own;
            match what {
                0..14 => b.gesture(1),
                14..17 => b.gesture(2),
                17..19 => {
                    b.s.help_alone(&b.io);
                    assert_eq!(b.s.own, Owner::Outside);
                }
                19 => {
                    b.s.long_help(&b.io, roll(2) == 0);
                    assert_eq!(b.s.own, Owner::Home);
                }
                20..32 => {
                    let number = b.connect(app, &[roll(88) as u8]);
                    old.push((app, number));
                }
                32..40 if !old.is_empty() => {
                    let (app, number) = old[roll(old.len() as u64) as usize];
                    let newest = b.s.sessions.get(app).is_some_and(|s| s.number == number);
                    let owned = b.s.owns(app) && newest;
                    let auto = owned && b.s.stands_in();
                    b.s.close(&b.io, app, number);
                    if owned {
                        let want = if auto { Owner::Outside } else { Owner::Home };
                        assert_eq!(b.s.own, want);
                    }
                }
                32..40 => {}
                40..55 => b.cc(CC_SCREEN_TOP_1 + roll(8) as u8),
                55..62 => b.s.home_pad(&b.io, 36 + roll(64) as u8, 100),
                62..68 => b.cc(BOT(roll(8) as u8)),
                68..72 => b.s.set_shift(roll(2) == 0),
                72..76 => b.s.home_cc(&b.io, CC_JOG_WHEEL, [1, 127][roll(2) as usize]),
                76..80 => _ = b.s.set_input(&b.io, app, roll(2) == 0),
                80..84 => _ = b.s.leave(&b.io, app, roll(2) == 0),
                84..90 => _ = b.open(ids[roll(4) as usize]),
                90..92 => _ = b.s.status(&b.io, app, ["A".into(), "B".into()]),
                92..97 => {
                    b.wait(Duration::from_secs(roll(20)));
                    b.s.tick(&b.io);
                }
                97 => b.s.power_press(&b.io),
                _ => {
                    b.io.set_star(ids[roll(4) as usize], roll(2) == 0, roll(3) == 0)
                }
            }
            let name = format!("run {run} step {step} ({what}, from {was:?})");
            b.rules(&name);
            if roll(6) == 0 {
                b.layout_down([CC_SESSION, CC_NOTE][roll(2) as usize]);
                b.rules(&name);
            }
            if roll(6) == 0 {
                let tapped = roll(2) == 0;
                b.s.session_up(&b.io, tapped);
                b.rules(&name);
            }
            if roll(6) == 0 {
                let was = b.s.own;
                let target = ["", "riffs", "stacks", "nope"][roll(4) as usize];
                b.io.state.borrow_mut().old_hack = roll(8) == 0;
                if roll(5) == 0 {
                    let cc = [CC_DEVICE_VIEW, CC_MIXER_VIEW, CC_CLIP_VIEW][roll(3) as usize];
                    b.s.view_button(&b.io, cc);
                } else {
                    let key = ["t0/0/a", "t1/0/b"][roll(2) as usize];
                    b.follow(target, key, roll(3) > 0);
                    let kept = was == Owner::Outside || was == b.s.own;
                    assert!(
                        kept || (was, b.s.own) == (Owner::App, Owner::Outside),
                        "{name}"
                    );
                    assert!(b.s.auto.is_none() || b.s.owns(target), "{name}");
                }
                assert!(b.s.auto.is_none() || b.s.own == Owner::App, "{name}");
                b.rules(&name);
            }
            seen[b.s.own as usize] += 1;
            screen_only += u32::from(b.s.own == Owner::App && !b.s.input);
            stopped += u32::from(b.s.notice.contains("STOPPED"));
        }
    }
    // else it proves nothing
    assert!(seen.iter().all(|n| *n >= 2000), "{seen:?}");
    assert!(
        screen_only >= 100 && stopped >= 100,
        "{screen_only} {stopped}"
    );
}

// ---- an app for a plugin's own window: no card in Home, it opens on Device View

/// What an app hears when the surface is its own.
fn focus(device_view: bool, plugin_view: bool, region: bool) -> Value {
    json!({"device_view": device_view, "plugin_view": plugin_view, "input": true, "region": region})
}

#[test]
fn plugin_view() {
    let mut b = Bench::new();
    assert!(!b.s.plugin_view(&b.io, "window", "a")); // it does not run
    b.is(Owner::Outside, "");
    b.connect("window", &[85]);
    assert!(b.s.plugin_view(&b.io, "window", "a"));
    b.is(Owner::App, "window");
    assert!(b.s.stands_in());
    assert_eq!(b.s.plugin_shown("window"), Some("a"));
    assert_eq!(b.s.plugin_shown("riffs"), None);
    assert!(b.io.state.borrow().pass == ccs_of(&[85]));
    // the press that opened it reached Push3 too: it hears that the button is up again
    assert_eq!(b.io.state.borrow().let_go, [CC_DEVICE_VIEW]);
    assert_eq!(b.events_of("window"), [("focus", focus(true, true, false))]);
    b.follow("", "a", true); // the plugin is still selected: no app has it, and the window stays
    b.is(Owner::App, "window");
    assert_eq!(b.windows_left(), 0);
    b.follow("", "b", true); // another device
    b.is(Owner::Outside, "");
    assert_eq!(b.s.plugin_shown("window"), None);
    assert_eq!(b.s.hold, ""); // Live closed it, not the player
    assert_eq!(b.heard("window"), ["blur"]);
    assert_eq!(b.windows_left(), 1);
    assert_eq!(b.s.last, ""); // it has no card: Home does not go back to it
}

#[test]
fn plugin_view_never_takes() {
    let mut b = Bench::new();
    b.connect("window", &[]);
    b.connect("riffs", &[]);
    b.gesture(1);
    assert!(!b.s.plugin_view(&b.io, "window", "a"));
    b.is(Owner::Home, "");
    b.cc(CC_SCREEN_TOP_1);
    b.is(Owner::App, "riffs");
    assert!(!b.s.plugin_view(&b.io, "window", "a"));
    b.is(Owner::App, "riffs");
    b.s.help_alone(&b.io);
    b.io.state.borrow_mut().old_hack = true;
    assert!(!b.s.plugin_view(&b.io, "window", "a"));
    b.is(Owner::Outside, "");
    assert_eq!(b.heard("window"), [""; 0]);
}

#[test]
fn plugin_view_and_an_app_with_the_next_device() {
    let mut b = Bench::new();
    b.connect("window", &[]);
    b.connect("riffs", &[]);
    assert!(b.s.plugin_view(&b.io, "window", "a"));
    b.follow("riffs", "b", true); // a device of Riffs is selected now: its view comes
    b.is(Owner::App, "riffs");
    assert!(b.s.stands_in());
    assert_eq!(b.s.plugin_shown("riffs"), None);
    assert_eq!(b.heard("window"), ["focus", "blur"]);
    assert_eq!(b.events_of("riffs"), [("focus", focus(true, false, false))]);
    assert_eq!(b.windows_left(), 1);
    assert_eq!(b.s.last, "riffs");
}

#[test]
fn plugin_view_and_the_view_buttons() {
    let mut b = Bench::new();
    let second = Duration::from_secs(1);
    b.connect("window", &[]);
    assert!(b.s.plugin_view(&b.io, "window", "a"));
    b.s.view_button(&b.io, CC_DEVICE_VIEW); // the press that opened it, read late
    b.is(Owner::App, "window");
    b.wait(second);
    b.s.view_button(&b.io, CC_DEVICE_VIEW); // Push's own view of the plugin
    b.is(Owner::Outside, "");
    assert!(b.io.state.borrow().live_taps.is_empty());
    assert_eq!(b.windows_left(), 1);
    b.follow("", "a", true); // never by itself
    b.is(Owner::Outside, "");
    assert!(b.s.plugin_view(&b.io, "window", "a")); // the next press
    b.wait(second);
    b.s.view_button(&b.io, CC_MIXER_VIEW);
    b.is(Owner::Outside, "");
    assert_eq!(b.io.state.borrow().live_taps, [CC_MIXER_VIEW]);
    assert_eq!(b.windows_left(), 2);
    assert!(b.s.plugin_view(&b.io, "window", "a"));
    b.s.help_alone(&b.io);
    b.is(Owner::Outside, "");
    assert!(b.s.plugin_view(&b.io, "window", "a"));
    b.s.long_help(&b.io, false);
    b.is(Owner::Home, "");
    assert_eq!(b.windows_left(), 4);
    assert_eq!(b.s.plugin_shown("window"), None);
}

#[test]
fn plugin_view_ends_with_its_app() {
    let mut b = Bench::new();
    let window = b.connect("window", &[]);
    assert!(b.s.plugin_view(&b.io, "window", "a"));
    b.s.close(&b.io, "window", window);
    b.is(Owner::Outside, ""); // not Home: it has no card to start it from
    assert_eq!(b.windows_left(), 1);
    assert!(!b.s.plugin_view(&b.io, "window", "a"));
    b.connect("window", &[]);
    assert!(b.s.plugin_view(&b.io, "window", "a"));
    assert!(b.s.leave(&b.io, "window", false).is_ok()); // its own LIVE button
    b.is(Owner::Outside, "");
    assert_eq!(b.windows_left(), 2);
}

/// As our own list does: Push's device view is Live's, and an old hack may take that.
#[test]
fn plugin_view_gives_way_to_an_old_hack() {
    let mut b = Bench::new();
    b.connect("window", &[]);
    b.connect("riffs", &[]);
    assert!(b.s.plugin_view(&b.io, "window", "a"));
    assert!(b.s.may_take("").is_ok() && b.s.may_take("riffs").is_ok());
    b.s.plugin_gives_way(&b.io);
    b.is(Owner::Outside, "");
    assert_eq!(b.s.hold, "");
    assert_eq!(b.windows_left(), 1);
    b.follow("riffs", "b", true); // an app with a device of its own does not
    assert!(b.s.may_take("").is_err());
    b.s.plugin_gives_way(&b.io);
    b.is(Owner::App, "riffs");
}

// ---- a part of the pads for an app, while Live has the others

const CORNER: Region = Region {
    column: 6,
    row: 0,
    width: 2,
    height: 2,
};

/// What the app asked for: Live plays the pads.
fn pads_to_live(ccs: &[u8]) -> Pass {
    Pass {
        pads: true,
        ..ccs_of(ccs)
    }
}

#[test]
fn region_of_pads() {
    let mut b = Bench::new();
    let with_region = Pass {
        region: Some(CORNER),
        ..ccs_of(&[85])
    };
    b.connect_with("riffs", pads_to_live(&[85]), Some(CORNER));
    b.open("riffs").unwrap();
    // an older hook would hold all pads back: Live has all of them, and the app is told
    assert!(b.io.state.borrow().pass == pads_to_live(&[85]));
    assert_eq!(
        b.events_of("riffs"),
        [("focus", focus(false, false, false))]
    );
    b.s.help_alone(&b.io);
    b.io.state.borrow_mut().regions = true;
    b.open("riffs").unwrap();
    assert!(b.io.state.borrow().pass == with_region);
    assert_eq!(
        b.events_of("riffs"),
        [("blur", json!({})), ("focus", focus(false, false, true))]
    );
    b.s.set_input(&b.io, "riffs", false).unwrap();
    b.s.set_input(&b.io, "riffs", true).unwrap();
    assert!(b.io.state.borrow().pass == with_region);
    b.s.help_alone(&b.io);
    b.follow("riffs", "a", true); // in place of Push's device view
    assert!(b.io.state.borrow().pass == with_region);
    assert_eq!(
        b.events_of("riffs"),
        [("blur", json!({})), ("focus", focus(true, false, true))]
    );
}

#[test]
fn region_of_pads_for_a_plugin_view() {
    let mut b = Bench::new();
    b.io.state.borrow_mut().regions = true;
    b.connect_with("window", pads_to_live(&[]), Some(CORNER));
    assert!(b.s.plugin_view(&b.io, "window", "a"));
    let want = Pass {
        region: Some(CORNER),
        ..ccs_of(&[])
    };
    assert!(b.io.state.borrow().pass == want);
    assert_eq!(b.events_of("window"), [("focus", focus(true, true, true))]);
}

/// An app that has all pads needs no part of them.
#[test]
fn region_of_pads_only_while_live_plays_them() {
    let mut b = Bench::new();
    b.io.state.borrow_mut().regions = true;
    b.connect_with("riffs", ccs_of(&[]), Some(CORNER));
    b.open("riffs").unwrap();
    assert!(b.io.state.borrow().pass == ccs_of(&[]));
    assert_eq!(
        b.events_of("riffs"),
        [("focus", focus(false, false, false))]
    );
}
