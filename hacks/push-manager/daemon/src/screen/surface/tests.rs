//! Go's surface_test.go: the same steps, the same rules.

use super::*;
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
        let (number, events) = self.s.connect(&self.io, app, ccs_of(ccs));
        self.events.insert(app.into(), events);
        number
    }

    fn heard(&mut self, app: &str) -> Vec<&'static str> {
        let events = self.events.get_mut(app).unwrap();
        std::iter::from_fn(|| events.try_recv().ok())
            .map(|(name, _)| name)
            .collect()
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
            self.s.session_up(&self.io, Held::Tapped);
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

#[test]
fn session_button_opens_at_the_press() {
    let mut b = sharing();
    b.connect("riffs", &[]);
    b.layout_down(CC_SESSION);
    b.is(Owner::Outside, ""); // from the notes: Live's clips
    b.s.session_up(&b.io, Held::Tapped);
    b.is(Owner::Outside, "");
    b.layout_down(CC_SESSION);
    b.is(Owner::App, "riffs");
    b.s.session_up(&b.io, Held::Tapped);
    b.is(Owner::App, "riffs");
    // in the app only when let go: held with a pad it is the app's
    b.layout_down(CC_SESSION);
    b.is(Owner::App, "riffs");
    for held in [Held::Used, Held::Long] {
        b.s.session_up(&b.io, held);
        b.is(Owner::App, "riffs");
        b.layout_down(CC_SESSION);
    }
    b.s.session_up(&b.io, Held::Tapped);
    b.is(Owner::Outside, "");
}

/// As Push's own views: held, it shows for that time only.
#[test]
fn session_button_held_goes_back() {
    let mut b = sharing();
    b.connect("riffs", &[]);
    b.layout(CC_SESSION); // Live's clips
    b.layout_down(CC_SESSION);
    b.is(Owner::App, "riffs");
    b.s.session_up(&b.io, Held::Long);
    b.is(Owner::Outside, "");
    assert_eq!(b.io.pads(), CC_SESSION);
    assert!(b.io.state.borrow().live_taps.is_empty());
    b.layout(CC_NOTE);
    b.layout_down(CC_SESSION); // saw Live's clips last, not the app
    b.is(Owner::Outside, "");
    b.s.session_up(&b.io, Held::Long);
    // from the notes, and the app was last
    b.io.set_pads(CC_SESSION);
    b.layout(CC_SESSION);
    b.layout(CC_NOTE);
    b.io.state.borrow_mut().live_taps.clear();
    for _ in 0..2 {
        b.layout_down(CC_SESSION);
        b.is(Owner::App, "riffs");
        b.s.session_up(&b.io, Held::Long);
        b.is(Owner::Outside, "");
        assert_eq!(b.io.pads(), CC_NOTE);
    }
    assert_eq!(b.io.state.borrow().live_taps, [CC_NOTE, CC_NOTE]);
    // short, and a pad in between: the player is in the app
    b.layout_down(CC_SESSION);
    b.s.session_up(&b.io, Held::Used);
    b.is(Owner::App, "riffs");
}

/// The player goes on before Session is let go.
#[test]
fn session_button_held_and_something_else() {
    let mut b = sharing();
    b.connect("riffs", &[]);
    b.layout(CC_SESSION);
    b.layout_down(CC_SESSION);
    b.layout(CC_NOTE);
    b.is(Owner::Outside, "");
    b.s.session_up(&b.io, Held::Long);
    b.is(Owner::Outside, "");
    assert_eq!(b.io.pads(), CC_NOTE);
    b.layout_down(CC_SESSION);
    b.is(Owner::App, "riffs");
    b.gesture(1);
    b.s.session_up(&b.io, Held::Long);
    b.is(Owner::Home, "");
    b.open("riffs").unwrap();
    b.layout_down(CC_SESSION);
    b.s.session_up(&b.io, Held::Long); // opened from Home: the hold is the app's
    b.is(Owner::App, "riffs");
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
                let held = [Held::Tapped, Held::Used, Held::Long][roll(3) as usize];
                b.s.session_up(&b.io, held);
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
