//! The same window for the screen of the Push. No window and no screen of ours: a part of the picture
//! goes into a file (strip.rs), and Push Manager says in lines what the mouse does.
//!
//! Standard input, more than for the page, one line each:
//!     at X Y           the mouse, in pixels of the window
//!     down N, up N     mouse button N (1 to 3)
//!     wheel N          so many steps of the wheel. Above 0: up
//!     strip X Y ZOOM   the part of the window that the file shows
//!     rest             nobody looks: buttons up, menus of the plugin closed, no pictures
//!     wake             somebody looks again. Also takes a `close` back that has not happened yet
//!     close            `rest`, and then the end of the window, when nothing lies over it
//! Its end is `close`, and no `wake` comes after it. So is the end of Push Manager: a line that we
//! cannot write.
//! Standard output, more than for the page: `over` (at rest, something lies over the window, and Escape
//! did not close it) and `free`. `open W H NAME` also when a menu hangs out of the window: so large is
//! what the mouse reaches. `look X Y`: a window of the plugin came up where the screen does not show
//! it, its middle is there. Once for each window.
//!
//! A menu can hang out of the plugin's window, and a question can stand in the middle of the screen. They
//! are windows of their own. The mouse reaches them and the picture shows them (`Reach`). What is beside
//! them is Live's own window: never shown, and no click goes there.
//!
//! Where such a window is in the stack of the screen: above ours, if it takes no window manager (a menu
//! of Windows). Below ours, if the window manager has it (a question, a menu of JUCE): the Push has
//! xfwm4, which keeps all its windows under ours, and lets nobody raise one. Then the part of it behind
//! our window would not show and would get no click. So our window gets a hole there (`uncover`): it is
//! our own window, of the link. Whose window one below ours is: `is_plugins`. One that a window of Live
//! covers is there, but not for the player: nothing of it shows, and no click goes there (`covered`).
//!
//! Where the mouse can go at all: X keeps it inside of the output that is on (pace.rs). So the pace is
//! as large as all that the mouse reaches, not as the plugin's window alone (`pace_for`), and before
//! each click we ask X where the mouse really is (`points`).
//!
//! A plugin's window is never closed under a menu of its own. A Windows plugin runs the menu in a loop
//! of its own, and the call that closes the window waits for that loop. So nothing ends us but the
//! end of Live's screen or of the link: Push Manager asks, and waits (push.rs in the daemon).

use super::*;
use crate::strip::{self, Head};
use rustix::net::sockopt::socket_peercred;
use x11rb::protocol::shape::{self, ConnectionExt as _};
use x11rb::protocol::xproto::{
    AtomEnum, ChangeWindowAttributesAux, ClipOrdering, EventMask, MapState, Rectangle, WindowClass,
};

/// Escape, as X names the sign.
const ESCAPE: u32 = 0xff1b;
/// For a menu to go, after the mouse was parked and after each Escape.
const GOES: Duration = Duration::from_millis(250);
/// So often Escape. Then we only look.
const ESCAPES: u32 = 4;
/// So many looks in a row find nothing over the window, and it closes: a question that was on its way
/// at the first look is there at the next.
const SURE: u32 = 2;
/// Something still lies over the window: we look again so often.
const LOOKS: Duration = Duration::from_secs(2);
/// While somebody looks: so often we look what lies over the window.
const OVERS: Duration = Duration::from_millis(150);
/// Between two pictures while the player moves the part: the screen has an old picture until the next
/// one comes, so sooner than `FRAME`. That ends when the part stands.
const MOVED: Duration = Duration::from_millis(20);
/// So near to each other, and two windows hang together: a shadow stands beside its menu.
const JOIN: i32 = 4;
/// So far around what the screen shows, and the player still knows of a window: a hint at the mouse.
const SEEN: i32 = 48;
/// A window that is smaller than this on one side is no menu and no question. Wine keeps one of a single
/// pixel over the plugin's (Serum 2, seen on a Push on 2026-12-30).
const LEAST: i32 = 4;
/// Our window opens only for a window below it that is so large on each side. The shadow of a menu is
/// a window too, some pixels thin: behind our window it is where a shadow belongs.
const THICK: i32 = 16;
/// So deep in our window is the plugin's own at most: ours, the bridge's, the plugin's.
const DEEP: usize = 4;
/// The wheel, as X's buttons.
const WHEEL_UP: u8 = 4;
const WHEEL_DOWN: u8 = 5;
/// Steps of the wheel from one line, at most.
const STEPS: i32 = 20;
/// The largest part that a strip shows: the smallest zoom.
const ROOM: usize = strip::PIXELS * 4;

/// What a line says.
#[derive(Debug, PartialEq)]
enum Said<'a> {
    At(i32, i32),
    Down(u8),
    Up(u8),
    Wheel(i32),
    Strip(i32, i32, u32),
    Rest,
    Wake,
    Close,
    Load(&'a str),
    Keep(&'a str),
}

/// None: not for us, or broken.
fn hear(line: &str) -> Option<Said<'_>> {
    let mut words = line.split(' ');
    let what = words.next()?;
    let mut n = || words.next()?.parse::<i32>().ok();
    let button = |n: i32| u8::try_from(n).ok().filter(|n| (1..=3).contains(n));
    Some(match what {
        "at" => Said::At(n()?, n()?),
        "down" => Said::Down(button(n()?)?),
        "up" => Said::Up(button(n()?)?),
        "wheel" => Said::Wheel(n()?.clamp(-STEPS, STEPS)),
        "strip" => {
            let (x, y, zoom) = (n()?, n()?, u32::try_from(n()?).ok()?);
            Said::Strip(x, y, strip::ZOOMS.contains(&zoom).then_some(zoom)?)
        }
        "rest" => Said::Rest,
        "wake" => Said::Wake,
        "close" => Said::Close,
        "load" => Said::Load(line.strip_prefix("load ")?),
        "keep" => Said::Keep(line.strip_prefix("keep ")?),
        _ => return None,
    })
}

/// Lines for Push Manager. One that cannot be written: it is gone, and no more are tried.
struct Lines<'a> {
    out: &'a mut File,
    gone: bool,
}

impl Lines<'_> {
    fn say(&mut self, line: std::fmt::Arguments) {
        if !self.gone && writeln!(self.out, "{line}").is_err() {
            self.gone = true;
        }
    }
}

/// Nobody looks at the window.
struct Leave {
    /// The window closes when nothing lies over it.
    close: bool,
    escapes: u32,
    next: Instant,
    /// What Push Manager knows.
    over: bool,
    /// So many looks in a row found nothing over the window.
    free: u32,
    /// Nothing lies over it, and nothing more is to do.
    done: bool,
}

impl Leave {
    /// Lets go of the mouse first: a button that stays down would drag for ever. `before`: the rest
    /// that this one comes after. What Push Manager knows stays true.
    fn begin(far: &mut Far, held: &mut Vec<u8>, close: bool, before: Option<Leave>) -> Done<Leave> {
        for button in held.drain(..) {
            far.fake(BUTTON_UP, button, 0, 0)?;
        }
        // away from what it was over: a hint of the plugin goes, and it opens no new one in the corner
        far.point(0, 0)?;
        far.x.flush()?;
        Ok(Leave {
            close,
            escapes: 0,
            next: Instant::now() + GOES,
            over: before.is_some_and(|before| before.over),
            free: 0,
            done: false,
        })
    }

    fn due(&self) -> Duration {
        match self.done {
            true => ALIVE,
            false => self.next.saturating_duration_since(Instant::now()),
        }
    }

    /// True: nothing lies over the window now.
    fn look(&mut self, far: &mut Far, out: &mut Lines) -> Done<bool> {
        if self.done {
            return Ok(true);
        }
        if Instant::now() < self.next {
            return Ok(false);
        }
        if !far.over()? {
            if self.over {
                self.over = false;
                out.say(format_args!("free"));
            }
            self.free += 1;
            if self.close && self.free < SURE {
                self.next = Instant::now() + GOES;
                return Ok(false);
            }
            self.done = true;
            far.uncover(Vec::new())?;
            // no pictures any more: the plugin draws once in a second again
            far.close();
            return Ok(true);
        }
        self.free = 0;
        if self.escapes < ESCAPES {
            self.escapes += 1;
            far.key(ESCAPE, true)?;
            far.key(ESCAPE, false)?;
            far.x.flush()?;
            self.next = Instant::now() + GOES;
        } else {
            // only now it is one that stays: Escape closes most of them, and nobody needs to know
            if !self.over {
                self.over = true;
                out.say(format_args!("over"));
            }
            far.close();
            self.next = Instant::now() + LOOKS;
        }
        Ok(false)
    }
}

/// What of Live's screen is the plugin's: its window, and what lies over it.
#[derive(Clone, PartialEq, Debug)]
struct Reach {
    /// The window first.
    parts: Vec<Area>,
    /// Around all of them, from the corner of the screen.
    size: (u32, u32),
}

impl Reach {
    /// `over`: what lies over the window, on the screen.
    fn new(window: (u32, u32), over: &[Area]) -> Reach {
        let side = |n: u32| i32::try_from(n).unwrap_or(i32::MAX);
        let mut parts = vec![Area(0, 0, side(window.0), side(window.1))];
        parts.extend(over);
        let most = |of: fn(&Area) -> i32| parts.iter().map(of).max().unwrap_or(0).max(0) as u32;
        Reach {
            size: (most(|part| part.2), most(|part| part.3)),
            parts,
        }
    }

    fn has(&self, x: i32, y: i32) -> bool {
        self.parts.iter().any(|part| part.has(x, y))
    }

    /// Black, where a picture of `got` (left, top, width, height) shows none of the parts.
    fn only(&self, picture: &mut [u8], got: (i32, i32, i32, i32)) {
        let (left, top, width, height) = got;
        let mut parts = self.parts.clone();
        parts.sort_by_key(|part| part.0);
        let row = width.max(0) as usize * 4;
        if row == 0 {
            return;
        }
        for (y, line) in (top..top + height).zip(picture.chunks_exact_mut(row)) {
            // from the left: what no part has shown so far
            let mut at = 0;
            for part in parts.iter().filter(|part| part.1 <= y && y < part.3) {
                let (from, to) = (part.0 - left, (part.2 - left).min(width));
                if from > at {
                    line[at as usize * 4..from.min(width) as usize * 4].fill(0);
                }
                at = at.max(to);
                if at >= width {
                    break;
                }
            }
            if at < width {
                line[at.max(0) as usize * 4..].fill(0);
            }
        }
    }
}

/// Of the windows `over` the plugin's, from the lowest to the one on top: one that came up where the
/// player does not see it. A question that Windows puts in the middle of the screen, or one in the
/// middle of the window while the screen shows its top. `shown`: what the screen shows. Not one that
/// hangs together with that: a menu at the mouse, its shadow, a menu of that menu. Of those that hang
/// together, the largest: the others are its shadow.
fn unseen(over: &[Area], shown: Area) -> Option<usize> {
    let touch = |a: &Area, b: &Area| {
        Area(
            a.0.saturating_sub(JOIN),
            a.1.saturating_sub(JOIN),
            a.2.saturating_add(JOIN),
            a.3.saturating_add(JOIN),
        )
        .and(*b)
        .is_some()
    };
    // all of `rest` that hang together with one of `group`, into it
    let grow = |group: &mut Vec<Area>, rest: &mut Vec<usize>| {
        let mut took = Vec::new();
        while let Some(at) = rest
            .iter()
            .position(|n| group.iter().any(|part| touch(part, &over[*n])))
        {
            let n = rest.remove(at);
            group.push(over[n]);
            took.push(n);
        }
        took
    };
    let mut rest: Vec<usize> = (0..over.len()).collect();
    let mut seen = vec![Area(
        shown.0.saturating_sub(SEEN),
        shown.1.saturating_sub(SEEN),
        shown.2.saturating_add(SEEN),
        shown.3.saturating_add(SEEN),
    )];
    grow(&mut seen, &mut rest);
    let top = rest.pop()?;
    let mut all = vec![top];
    all.extend(grow(&mut vec![over[top]], &mut rest));
    let size = |n: &usize| {
        let Area(left, top, right, bottom) = over[*n];
        (i64::from(right) - i64::from(left)) * (i64::from(bottom) - i64::from(top))
    };
    // of two of one size the upper one: `all` has it first
    all.into_iter().rev().max_by_key(size)
}

/// What we know of the windows on Live's screen, to tell the plugin's from Live's own.
#[derive(Default)]
pub(super) struct Others {
    /// What showed on the screen when we came, each with the windows in it: a window manager puts every
    /// window into one of its own, and can make a new one for it later. Sorted.
    before: Vec<Window>,
    /// The plugin is for Windows: its process is not Live's.
    windows: bool,
    /// That process. None: not found yet, or the plugin lives in Live.
    plugin: Option<u32>,
    /// Live's process: the other end of the link. Never the plugin's.
    live: Option<u32>,
    /// The name of what a window says about its process. 0: X has none.
    says: u32,
    /// Of each window on the screen, asked once.
    known: HashMap<Window, Known>,
    /// Where our window is open now for those below it. None: not set yet.
    holes: Option<Vec<Area>>,
    /// X there can give a window holes.
    shapes: bool,
    /// A window of the screen came, went or moved since we looked.
    stirred: bool,
}

impl Others {
    /// X told of a window of the screen that came, went or moved.
    pub(super) fn stir(&mut self) {
        self.stirred = true;
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Known {
    /// It, or the window in it, was there when we came.
    old: bool,
    /// The process that it says it is of.
    process: Option<u32>,
}

/// A window of the plugin beside its own.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Other {
    window: Window,
    /// What the screen has of it.
    there: Area,
    /// The window manager keeps it below ours.
    below: bool,
    /// A window that is not the plugin's lies over it. It is there, but not for the player.
    covered: bool,
}

/// Is a window on Live's screen the plugin's? Above ours is only what came after it and takes no
/// window manager: a menu, a list. Below ours is all that the window manager has, Live's own window
/// too. There a window is the plugin's when it came after us, or when it is of the plugin's own
/// process: Wine writes that on each window. `plugin`: None for a plugin that lives in Live.
fn is_plugins(above: bool, known: Known, plugin: Option<u32>) -> bool {
    above || !known.old || (plugin.is_some() && known.process == plugin)
}

/// Too small to be a menu or a question, wherever it is in the stack.
fn is_speck(there: Area) -> bool {
    there.2 - there.0 < LEAST || there.3 - there.1 < LEAST
}

/// Does a window that is not the plugin's lie over one of the plugin's that is below ours? `at`: its
/// place in the stack, the lowest first. `walls`: those that are not the plugin's, each with its place.
/// Live can put its own window over a question of the plugin. Then what the screen has there is
/// Live's, and so is a click. Not for a thin edge: that is a border or a shadow.
fn covered(at: usize, there: Area, walls: &[(usize, Area)]) -> bool {
    let thick = |a: Area| a.2 - a.0 >= THICK && a.3 - a.1 >= THICK;
    let over = |(wall, area): &(usize, Area)| *wall > at && area.and(there).is_some_and(thick);
    walls.iter().any(over)
}

/// Where our window (so large) must be open: there a window of the plugin is below it.
fn holes(size: (u32, u32), others: &[Other]) -> Vec<Area> {
    let side = |n: u32| i32::try_from(n).unwrap_or(i32::MAX);
    let window = Area(0, 0, side(size.0), side(size.1));
    let thick = |a: &Area| a.2 - a.0 >= THICK && a.3 - a.1 >= THICK;
    let below = others.iter().filter(|other| other.below && !other.covered);
    let below = below.filter(|other| thick(&other.there));
    below.filter_map(|other| other.there.and(window)).collect()
}

impl Area {
    fn has(self, x: i32, y: i32) -> bool {
        self.0 <= x && x < self.2 && self.1 <= y && y < self.3
    }

    /// What both have. None: nothing.
    fn and(self, other: Area) -> Option<Area> {
        let both = Area(
            self.0.max(other.0),
            self.1.max(other.1),
            self.2.min(other.2),
            self.3.min(other.3),
        );
        (both.0 < both.2 && both.1 < both.3).then_some(both)
    }
}

impl Far {
    /// Once, when we come: what shows on the screen now is not the plugin's, but for what says that it
    /// is of the plugin's process. `windows`: the plugin is for Windows. `live`: Live's process. Not a
    /// window that is there but does not show: a plugin can have made its question before, and to miss
    /// one costs more than to count one of Live.
    fn came(&mut self, windows: bool, live: Option<u32>) -> Done {
        let mut before = Vec::new();
        for window in self.x.query_tree(self.root)?.reply()?.children {
            // not what is in ours: that is the plugin's
            if window == self.window {
                continue;
            }
            let is = self.x.get_window_attributes(window)?.reply();
            if is.is_ok_and(|is| is.map_state == MapState::VIEWABLE) {
                before.push(window);
                if let Ok(inner) = self.x.query_tree(window)?.reply() {
                    before.extend(inner.children);
                }
            }
        }
        before.sort_unstable();
        let says = self.x.intern_atom(false, b"_NET_WM_PID")?.reply();
        // an X without shapes: no holes, and all else works
        let shapes = self.x.shape_query_version().ok();
        let shapes = shapes.and_then(|sent| sent.reply().ok());
        self.others = Others {
            before,
            // whose process is Live's must be known: else a window of Live could count as the plugin's
            windows: windows && live.is_some(),
            live,
            says: says.map_or(0, |says| says.atom),
            shapes: shapes.is_some(),
            ..Others::default()
        };
        // a window that comes, goes or moves there: we look at once, not at the next turn. Without
        // this we still look, a moment later
        let tells = ChangeWindowAttributesAux::new().event_mask(EventMask::SUBSTRUCTURE_NOTIFY);
        let _ = self.x.change_window_attributes(self.root, &tells)?.check();
        // a window that another one of us left with holes
        self.uncover(Vec::new())
    }

    /// The process that a window says it is of.
    fn process(&self, window: Window) -> Done<Option<u32>> {
        if self.others.says == 0 {
            return Ok(None);
        }
        let (says, kind) = (self.others.says, AtomEnum::CARDINAL);
        let got = self.x.get_property(false, window, says, kind, 0, 1)?;
        let got = got.reply().ok();
        Ok(got.and_then(|got| got.value32().and_then(|mut all| all.next())))
    }

    /// The process of a Windows plugin: its own window in ours says it. Asked until it is found.
    fn plugin(&mut self) -> Done<Option<u32>> {
        if !self.others.windows || self.others.plugin.is_some() {
            return Ok(self.others.plugin);
        }
        let mut level = vec![self.window];
        for _ in 0..DEEP {
            let mut next = Vec::new();
            for window in level {
                if window != self.window
                    && let Some(process) = self.process(window)?
                {
                    // Live's own process: then all of Live's windows would be the plugin's. Never
                    if Some(process) == self.others.live {
                        self.others.windows = false;
                        return Ok(None);
                    }
                    self.others.plugin = Some(process);
                    return Ok(Some(process));
                }
                if let Ok(inner) = self.x.query_tree(window)?.reply() {
                    next.extend(inner.children);
                }
            }
            level = next;
        }
        Ok(None)
    }

    /// What we know of a window of the screen. Asked once: a window keeps its process, and a window
    /// manager has put a window into its own before that one shows.
    fn known(&mut self, window: Window) -> Done<Known> {
        if let Some(known) = self.others.known.get(&window) {
            return Ok(*known);
        }
        let inner = self.x.query_tree(window)?.reply();
        let inner = inner.map(|tree| tree.children).unwrap_or_default();
        let old = |window: &Window| self.others.before.binary_search(window).is_ok();
        let mut known = Known {
            old: old(&window) || inner.iter().any(old),
            process: self.process(window)?,
        };
        for window in inner {
            if known.process.is_some() {
                break;
            }
            known.process = self.process(window)?;
        }
        self.others.known.insert(window, known);
        Ok(known)
    }

    /// The windows of the plugin beside its own, from the lowest to the one on top, and what the screen
    /// has of each: a menu, a list, a question. Each is a window of its own on the screen. Not only
    /// those that touch the plugin's: Windows puts a question that belongs to no window in the middle
    /// of the screen.
    fn others(&mut self) -> Done<Vec<Other>> {
        let all = self.x.query_tree(self.root)?.reply()?.children;
        let Some(ours) = all.iter().position(|window| *window == self.window) else {
            return Ok(Vec::new()); // the window is gone: nothing to wait for
        };
        self.others.known.retain(|window, _| all.contains(window));
        let plugin = self.plugin()?;
        let screen = self.x.get_geometry(self.root)?.reply()?;
        let screen = Area(0, 0, screen.width.into(), screen.height.into());
        let mut found = Vec::new();
        let mut walls = Vec::new();
        for (at, other) in all.iter().enumerate().filter(|(at, _)| *at != ours) {
            let (is, place) = (
                self.x.get_window_attributes(*other)?.reply(),
                self.x.get_geometry(*other)?.reply(),
            );
            let (Ok(is), Ok(place)) = (is, place) else {
                continue; // it went meanwhile
            };
            let (left, top) = (i32::from(place.x), i32::from(place.y));
            let there = Area(
                left,
                top,
                left + i32::from(place.width),
                top + i32::from(place.height),
            );
            let seen = is.map_state == MapState::VIEWABLE && is.class == WindowClass::INPUT_OUTPUT;
            let Some(there) = there.and(screen).filter(|_| seen) else {
                continue;
            };
            if is_speck(there) {
                continue;
            }
            let below = at < ours;
            if below && !is_plugins(false, self.known(*other)?, plugin) {
                walls.push((at, there));
                continue;
            }
            let other = Other {
                window: *other,
                there,
                below,
                covered: false,
            };
            found.push((at, other));
        }
        let all = found.into_iter().map(|(at, other)| Other {
            covered: other.below && covered(at, other.there, &walls),
            ..other
        });
        Ok(all.collect())
    }

    /// Is one of them there? Also one that the player cannot reach: the window must not close under it.
    fn over(&mut self) -> Done<bool> {
        Ok(!self.others()?.is_empty())
    }

    /// What is the plugin's now, and its windows beside its own. Those below ours show after this.
    fn reach(&mut self) -> Done<(Reach, Vec<Other>)> {
        let mut others = self.others()?;
        // all of a window or nothing: what Live covers of one is not cut out
        others.retain(|other| !other.covered);
        self.uncover(holes(self.size, &others))?;
        let over: Vec<Area> = others.iter().map(|other| other.there).collect();
        Ok((Reach::new(self.size, &over), others))
    }

    /// All that the mouse reaches has this size now. A pace that is smaller would hold the mouse in a
    /// part of it (pace.rs): a question in the middle of the screen would get no click, and Live's own
    /// window beside the plugin's would get it. So that pace goes at once. Then the mouse is free, and
    /// pictures come slowly until the new one is there (`paced`). Only when the size changed.
    fn pace_for(&mut self, size: (u32, u32)) {
        let held = self
            .pace
            .as_ref()
            .is_none_or(|pace| pace.holds(size.0, size.1));
        if self.settle.changed(held, Instant::now()) {
            self.close();
        }
    }

    /// The pace for this size, when the size has been still.
    fn paced(&mut self, size: (u32, u32)) {
        if self.settle.done(Instant::now()) {
            self.close();
            self.pace = Pace::open(&self.x, self.root, size);
        }
    }

    /// The mouse goes there, and X says where it is now. False: not there, so a click would go where
    /// nobody sees it. The last check, if a pace holds the mouse after all.
    fn points(&self, x: i16, y: i16) -> Done<bool> {
        self.fake(MOTION, 0, x, y)?;
        let now = self.x.query_pointer(self.root)?.reply()?;
        Ok((now.root_x, now.root_y) == (x, y))
    }

    /// X told of a window that came, went or moved since the last call.
    fn stirred(&mut self) -> bool {
        std::mem::take(&mut self.others.stirred)
    }

    /// Our window has a hole now.
    fn holed(&self) -> bool {
        self.others
            .holes
            .as_ref()
            .is_some_and(|holes| !holes.is_empty())
    }

    /// Our window is open in these parts of it, and whole elsewhere: X shows there what is below it, and
    /// the mouse goes to that. For a window of the plugin that the window manager keeps below ours.
    fn uncover(&mut self, holes: Vec<Area>) -> Done {
        if !self.others.shapes || self.others.holes.as_ref() == Some(&holes) {
            return Ok(());
        }
        let (kind, window) = (shape::SK::BOUNDING, self.window);
        if holes.is_empty() {
            // no shape at all: it follows the size of the window again
            self.x
                .shape_mask(shape::SO::SET, kind, window, 0, 0, x11rb::NONE)?;
        } else {
            let whole = Rectangle {
                x: 0,
                y: 0,
                width: self.size.0.min(u16::MAX.into()) as u16,
                height: self.size.1.min(u16::MAX.into()) as u16,
            };
            let open: Vec<Rectangle> = holes
                .iter()
                .map(|hole| Rectangle {
                    x: short(hole.0),
                    y: short(hole.1),
                    width: short(hole.2 - hole.0) as u16,
                    height: short(hole.3 - hole.1) as u16,
                })
                .collect();
            let any = ClipOrdering::UNSORTED;
            #[rustfmt::skip]
            self.x.shape_rectangles(shape::SO::SET, kind, any, window, 0, 0, &[whole])?;
            #[rustfmt::skip]
            self.x.shape_rectangles(shape::SO::SUBTRACT, kind, any, window, 0, 0, &open)?;
        }
        self.x.flush()?;
        self.others.holes = Some(holes);
        Ok(())
    }

    /// The picture of `part` (left, top, width, height) of what is the plugin's into `self.picture`, when
    /// it is time and something in the part is new. Gives what of the part the picture has. `all`: the
    /// part is another one. None: nothing new.
    fn grab(
        &mut self,
        part: (i32, i32, i32, i32),
        all: bool,
        reach: &Reach,
    ) -> Done<Option<(i32, i32, i32, i32)>> {
        if let Some(pace) = &self.pace {
            pace.rest(&self.x);
        }
        let now = Instant::now();
        // also when the screen told of no change
        if all || now.duration_since(self.whole) >= WHOLE {
            self.whole = now;
            self.dirty = Some(Area(0, 0, i32::MAX, i32::MAX));
        }
        let wait = if all { MOVED } else { FRAME };
        if now.duration_since(self.drawn) < wait {
            return Ok(None);
        }
        let Some(dirty) = self.dirty.take() else {
            return Ok(None);
        };
        self.drawn = now;
        let screen = self.x.get_geometry(self.root)?.reply()?;
        let part = Area(
            part.0,
            part.1,
            part.0.saturating_add(part.2),
            part.1.saturating_add(part.3),
        );
        let want = part
            .inside(reach.size.0, reach.size.1)
            .and_then(|a| a.inside(screen.width.into(), screen.height.into()));
        let Some(Area(left, top, right, bottom)) = want else {
            self.picture.clear();
            return Ok(Some((0, 0, 0, 0)));
        };
        if dirty.and(Area(left, top, right, bottom)).is_none() {
            return Ok(None);
        }
        let (width, height) = ((right - left) as u16, (bottom - top) as u16);
        if self.shared.is_none() {
            self.shared = Shared::open(&self.x, ROOM).ok();
        }
        let mut picture = std::mem::take(&mut self.picture);
        let place = (left as i16, top as i16, width, height);
        let shared = match &self.shared {
            Some(shared) => shared.fetch(&self.x, self.root, place, &mut picture)?,
            None => false,
        };
        if !shared {
            #[rustfmt::skip]
            let got = self.x.get_image(ImageFormat::Z_PIXMAP, self.root, place.0, place.1, width, height, !0)?.reply();
            let whole = usize::from(width) * usize::from(height) * 4;
            match got {
                Ok(got) if got.depth == 24 && got.data.len() == whole => picture = got.data,
                // the screen changed its size in between
                _ => {
                    self.picture = picture;
                    return Ok(None);
                }
            }
        }
        let got = (left, top, width.into(), height.into());
        // beside the plugin's windows is Live's own: never shown
        if reach.parts.len() > 1 {
            reach.only(&mut picture, got);
        }
        self.picture = picture;
        Ok(Some(got))
    }
}

/// What the file shows.
struct Shown {
    head: Head,
    pixels: Vec<u8>,
    new: Vec<u8>,
}

impl Shown {
    /// Writes the picture, if it is another one. Err: the file did not take it.
    fn show(
        &mut self,
        file: &File,
        head: Head,
        from: &[u8],
        got: (i32, i32, i32, i32),
    ) -> std::io::Result<()> {
        strip::scale((head.x, head.y, head.zoom), from, got, &mut self.new);
        let same = Head {
            count: self.head.count,
            ..head
        } == self.head;
        if same && self.new == self.pixels {
            return Ok(());
        }
        std::mem::swap(&mut self.pixels, &mut self.new);
        self.head = Head {
            count: self.head.count.wrapping_add(2),
            ..head
        };
        strip::show(file, self.head, &self.pixels)
    }
}

fn short(n: i32) -> i16 {
    n.clamp(0, i16::MAX.into()) as i16
}

/// Until the end of the screen or of the link, or after `close` or the end of `input`, when the window
/// can close.
pub fn run(
    mut link: Link,
    view: View,
    (name, windows): (&str, bool),
    file: &File,
    input: &mut (impl Read + AsFd),
    out: &mut File,
) -> Done {
    let mut far = Far::open(&view).map_err(|e| format!("Live's screen: {e}"))?;
    // Live's process: the other end of the link
    let live = socket_peercred(link.stream()).ok();
    let live = live.and_then(|live| u32::try_from(live.pid.as_raw_pid()).ok());
    far.came(windows, live)
        .map_err(|e| format!("Live's screen: {e}"))?;
    // a button that one of us left down at a hard end would drag for ever. One that is up: X takes
    // its release as nothing
    for button in 1..=3 {
        far.fake(BUTTON_UP, button, 0, 0)?;
    }
    let mut out = Lines { out, gone: false };
    // before "open": Push Manager must not look for a second copy
    out.say(format_args!("own"));
    out.say(format_args!("class {}", hex(&view.class)));
    out.say(format_args!("open {} {} {name}", view.width, view.height));
    out.say(format_args!("alive"));
    let (mut alive, mut said) = (Instant::now(), String::new());
    let mut keeps: Option<String> = None;
    let mut shown = Shown {
        head: Head::default(),
        pixels: Vec::new(),
        new: Vec::new(),
    };
    // the part to show, and: it is another one than the file has
    let (mut want, mut moved) = ((0, 0, strip::ZOOMS[0]), true);
    let mut held: Vec<u8> = Vec::new();
    // what is the plugin's, when we looked last, and where the mouse is
    let mut reach = Reach::new(far.size, &[]);
    let mut looked: Option<Instant> = None;
    let mut at = (0i16, 0i16);
    // what Push Manager knows: how large all of it is
    let mut told = Some(far.size);
    // the windows over the plugin's that the player knows of, and one that came up where the screen
    // does not show it, with the look that found it. It is said at a later look: a menu is there before
    // its shadow
    let mut known: Vec<Window> = Vec::new();
    let mut lost: Option<(Window, Instant)> = None;
    let mut leave: Option<Leave> = None;
    // no line comes any more, or the link takes none: we close when nothing lies over the window
    let mut ended = false;
    // the file takes no picture
    let mut blind = false;
    loop {
        let most = match &leave {
            Some(leave) => leave.due(),
            None => far.due().unwrap_or(ALIVE / 2).min(OVERS),
        };
        let mut fds = vec![
            PollFd::new(link.stream(), PollFlags::IN),
            PollFd::from_borrowed_fd(far.x.stream().as_fd(), PollFlags::IN),
        ];
        if !ended {
            // after its end it would be ready for ever
            fds.push(PollFd::from_borrowed_fd(input.as_fd(), PollFlags::IN));
        }
        let most = most.min(ALIVE / 2).max(Duration::from_millis(1));
        let most = rustix::event::Timespec::try_from(most)?;
        match poll(&mut fds, Some(&most)) {
            Err(Errno::INTR) => continue,
            done => done?,
        };
        let news: Vec<bool> = fds.iter().map(|fd| !fd.revents().is_empty()).collect();
        if alive.elapsed() >= ALIVE {
            alive = Instant::now();
            out.say(format_args!("alive"));
        }
        let mut n = 0;
        let mut piece = [0; 256];
        if news.get(2) == Some(&true) {
            match input.read(&mut piece) {
                Ok(read) => (n, ended) = (read, ended || read == 0),
                // a signal: the lines come at the next turn
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                // as its end. Not ours at once: a menu can be open
                Err(_) => ended = true,
            }
        }
        // nobody reads our lines, or nobody writes any more: Push Manager is gone
        ended |= out.gone;
        if ended && !leave.as_ref().is_some_and(|leave| leave.close) {
            leave = Some(Leave::begin(&mut far, &mut held, true, leave.take())?);
        }
        if n > 0 {
            said.push_str(&String::from_utf8_lossy(&piece[..n]));
            while let Some(end) = said.find('\n') {
                let line: String = said.drain(..=end).collect();
                match hear(line.trim_end_matches('\n')) {
                    Some(Said::Strip(x, y, zoom)) => (want, moved) = ((x, y, zoom), true),
                    Some(Said::Rest) if leave.is_none() => {
                        leave = Some(Leave::begin(&mut far, &mut held, false, None)?);
                    }
                    Some(Said::Close) if !leave.as_ref().is_some_and(|leave| leave.close) => {
                        leave = Some(Leave::begin(&mut far, &mut held, true, leave.take())?);
                    }
                    // not after the end of the input: nobody could say `close` again
                    Some(Said::Wake) if leave.is_some() && !ended => {
                        leave = None;
                        // at rest nobody looked: all can be another way now
                        reach = far.reach()?.0;
                        (looked, told, lost) = (None, None, None);
                        known.clear();
                        far.close(); // a rest that was not done yet still has it
                        // for all that the mouse reaches now, not for the window alone
                        far.settle = Settle::default();
                        far.pace = Pace::open(&far.x, far.root, reach.size);
                        moved = true;
                    }
                    // a link that takes no message is broken for good. Not our end at once, a menu can
                    // be open: as when no line comes any more
                    Some(Said::Load(path)) if !ended => {
                        if let Some(state) = read_preset(Path::new(path)) {
                            // the plugin in Live takes it, and its window shows it
                            far.used();
                            ended = link.send(&Message::State(state)).is_err();
                        }
                    }
                    Some(Said::Keep(to)) if !ended => {
                        ended = link.send(&Message::Give).is_err();
                        keeps = Some(to.into());
                    }
                    Some(Said::Load(_) | Said::Keep(_)) => {}
                    // a button goes up also when nobody looks: it would stay down
                    Some(Said::Up(button)) if held.contains(&button) => {
                        held.retain(|b| *b != button);
                        far.fake(BUTTON_UP, button, 0, 0)?;
                    }
                    Some(_) if leave.is_some() => {}
                    Some(Said::At(x, y)) => {
                        let most = |side: u32| side.clamp(1, 32767) as i16 - 1;
                        at = (
                            short(x).min(most(reach.size.0)),
                            short(y).min(most(reach.size.1)),
                        );
                        // beside the plugin's windows is Live's own: the mouse never goes there. With a
                        // button down all of it is the plugin's: X gives a drag to nobody else
                        if reach.has(at.0.into(), at.1.into()) || !held.is_empty() {
                            far.fake(MOTION, 0, at.0, at.1)?;
                        }
                    }
                    Some(said @ (Said::Down(_) | Said::Wheel(_))) => {
                        let (x, y) = (at.0.into(), at.1.into());
                        let mut there = reach.has(x, y);
                        if there && (reach.parts.len() > 1 || far.holed()) {
                            // other windows of the plugin, as we saw them a moment ago. Is the one at
                            // the mouse still there? Under it, and in a hole of our window, is Live's own
                            let now = far.reach()?.0;
                            there = now.has(x, y);
                            if now != reach {
                                looked = None;
                            }
                        }
                        // and the mouse must be where the player sees it
                        there = there && far.points(at.0, at.1)?;
                        match said {
                            // the mouse is not where the player sees it: no click and no wheel
                            _ if !there => {}
                            Said::Down(button) if !held.contains(&button) => {
                                held.push(button);
                                far.fake(BUTTON_DOWN, button, 0, 0)?;
                            }
                            Said::Wheel(steps) => {
                                let button = if steps > 0 { WHEEL_UP } else { WHEEL_DOWN };
                                for _ in 0..steps.abs() {
                                    far.fake(BUTTON_DOWN, button, 0, 0)?;
                                    far.fake(BUTTON_UP, button, 0, 0)?;
                                }
                            }
                            _ => {}
                        }
                    }
                    _ => {}
                }
            }
        }
        if news[0] {
            for message in link.receive()? {
                if let Message::State(state) = &message
                    && let Some(to) = keeps.take()
                {
                    out.say(format_args!("{}", keep(&to, state)));
                }
                if let Message::View(view) = message {
                    far.window = view.window;
                    far.size = (view.width, view.height);
                    // holes are for the old size: the next look sets them again
                    far.others.holes = None;
                    far.fit();
                    moved = true;
                    reach = Reach::new(far.size, &[]);
                    (looked, told) = (None, Some(far.size));
                    out.say(format_args!("open {} {} {name}", view.width, view.height));
                }
            }
        }
        far.events()?;
        if far.stirred() {
            looked = None; // a window came, went or moved: what we know is old
        }
        if leave.is_some() {
            at = (0, 0); // where it was parked
        }
        let Some(leave) = &mut leave else {
            far.paced(reach.size);
            if looked.is_none_or(|at| at.elapsed() >= OVERS) {
                let begun = Instant::now();
                looked = Some(begun);
                let (now, others) = far.reach()?;
                if told != Some(now.size) {
                    // as when the plugin makes its window larger: the mouse can go there
                    told = Some(now.size);
                    out.say(format_args!("open {} {} {name}", now.size.0, now.size.1));
                }
                let (left, top, wide, high) = strip::part(want.0, want.1, want.2);
                let sees = Area(
                    left,
                    top,
                    left.saturating_add(wide),
                    top.saturating_add(high),
                );
                let new = unseen(&now.parts[1..], sees)
                    .and_then(|n| others.get(n))
                    .filter(|other| !known.contains(&other.window));
                lost = match (new, lost) {
                    (Some(other), Some((window, since))) if other.window == window => {
                        // not at a look that a new window started: its shadow may be on its way
                        if since.elapsed() >= OVERS {
                            let there = other.there;
                            let (x, y) = ((there.0 + there.2) / 2, (there.1 + there.3) / 2);
                            out.say(format_args!("look {x} {y}"));
                            None
                        } else {
                            Some((window, since))
                        }
                    }
                    (new, _) => new.map(|other| (other.window, begun)),
                };
                // the others came up where the player looked, or were said
                known = others.iter().map(|other| other.window).collect();
                known.retain(|window| lost.map(|lost| lost.0) != Some(*window));
                if now != reach {
                    if now.size != reach.size {
                        far.pace_for(now.size);
                    }
                    (reach, moved) = (now, true);
                    // a menu went, and the mouse was in it: back into the plugin's window
                    if held.is_empty() && !reach.has(at.0.into(), at.1.into()) {
                        let side = |n: u32| n.clamp(1, 32767) as i16 - 1;
                        at = (at.0.min(side(far.size.0)), at.1.min(side(far.size.1)));
                        far.point(at.0, at.1)?;
                    }
                }
            }
            let (x, y, zoom) = want;
            // more than the screen shows: Push Manager moves the picture before the next one comes
            if let Some(got) = far.grab(strip::around(x, y, zoom), moved, &reach)? {
                moved = false;
                let head = Head {
                    count: 0,
                    x,
                    y,
                    zoom,
                    width: reach.size.0,
                    height: reach.size.1,
                    over: false,
                };
                let picture = std::mem::take(&mut far.picture);
                let done = shown.show(file, head, &picture, got);
                far.picture = picture;
                // no reason to end: a menu can be open. Push Manager sees that no picture comes
                if let Err(e) = &done
                    && !blind
                {
                    eprintln!("the picture for the Push: {e}");
                }
                blind = done.is_err();
            }
            continue;
        };
        if leave.look(&mut far, &mut out)? && leave.close {
            far.close();
            let _ = link.send(&Message::Hide);
            return Ok(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_of_push_manager() {
        assert_eq!(hear("at 12 -3"), Some(Said::At(12, -3)));
        assert_eq!(hear("down 1"), Some(Said::Down(1)));
        assert_eq!(hear("up 3"), Some(Said::Up(3)));
        assert_eq!(hear("wheel -2"), Some(Said::Wheel(-2)));
        assert_eq!(hear("wheel 900"), Some(Said::Wheel(20)), "not for ever");
        assert_eq!(hear("strip 10 600 50"), Some(Said::Strip(10, 600, 50)));
        assert_eq!(hear("rest"), Some(Said::Rest));
        assert_eq!(hear("wake"), Some(Said::Wake));
        assert_eq!(hear("close"), Some(Said::Close));
        assert_eq!(hear("load /a b/c"), Some(Said::Load("/a b/c")));
        assert_eq!(hear("keep /x"), Some(Said::Keep("/x")));
    }

    #[test]
    fn broken_lines_do_nothing() {
        // the wheel's buttons, and such that no mouse has, are not for a line
        for line in [
            "",
            "at",
            "at 1",
            "at x 2",
            "down 0",
            "down 4",
            "down 5",
            "up -1",
            "up 300",
            "wheel",
            "strip 1 2",
            "strip 1 2 33",
            "strip 1 2 -100",
            "load",
            "keep",
            "send",
            "size 1 2 3",
            "at 99999999999 1",
        ] {
            assert_eq!(hear(line), None, "{line:?}");
        }
    }

    #[test]
    fn a_menu_that_hangs_out_of_the_window_is_the_plugins_too() {
        let alone = Reach::new((820, 435), &[]);
        assert_eq!(alone.size, (820, 435));
        assert!(alone.has(0, 0) && alone.has(819, 434));
        assert!(
            !alone.has(820, 0) && !alone.has(0, 435),
            "Live's own window"
        );
        // a menu below the window, and a question in the middle of the screen
        let menu = Area(90, 365, 340, 921);
        let question = Area(1100, 700, 1500, 900);
        let reach = Reach::new((820, 435), &[menu, question]);
        assert_eq!(reach.size, (1500, 921));
        assert!(reach.has(100, 900), "in the menu");
        assert!(reach.has(1200, 750), "in the question");
        assert!(!reach.has(600, 700), "beside the menu");
        assert!(!reach.has(90, 921) && !reach.has(340, 500));
        // a window as large as a number can say, and more
        assert_eq!(Reach::new((u32::MAX, 5), &[]).size.1, 5);
    }

    #[test]
    fn a_window_that_comes_up_where_nobody_looks() {
        // the screen shows the lower left of a window of 820 x 435
        let shown = Area(0, 275, 960, 435);
        assert_eq!(unseen(&[], shown), None);
        // a menu at the mouse, with its four shadows, and a menu of that menu: the player sees it open
        let menu = [
            Area(90, 365, 340, 921),
            Area(90, 921, 340, 933),
            Area(90, 353, 340, 365),
            Area(340, 353, 352, 933),
            Area(78, 353, 90, 933),
            Area(352, 700, 600, 900),
        ];
        assert_eq!(unseen(&menu, shown), None);
        // in any order: the shadow below is known before its menu
        let mut turned = menu;
        turned.reverse();
        assert_eq!(unseen(&turned, shown), None);
        // a hint right above what the screen shows
        assert_eq!(unseen(&[Area(100, 200, 300, 230)], shown), None);
        // a question in the middle of Live's screen
        let question = Area(1196, 781, 1363, 844);
        assert_eq!(unseen(&[question], shown), Some(0));
        let mut both = menu.to_vec();
        both.push(question);
        assert_eq!(unseen(&both, shown), Some(6));
        // one in the middle of the window, while the screen shows its top
        let inside = Area(300, 150, 520, 280);
        assert_eq!(unseen(&[inside], Area(0, 0, 960, 80)), Some(0));
        assert_eq!(unseen(&[inside], Area(0, 0, 960, 160)), None);
        // with shadows of its own: the question, not a shadow, also when a shadow is on top
        let shadows = [
            question,
            Area(1196, 844, 1363, 856),
            Area(1363, 781, 1375, 856),
        ];
        assert_eq!(unseen(&shadows, shown), Some(0));
        // two of them, apart: the one on top
        let two = [question, Area(2000, 1000, 2100, 1100)];
        assert_eq!(unseen(&two, shown), Some(1));
        // numbers at the end of what a number can say
        let all = Area(i32::MIN, i32::MIN, i32::MAX, i32::MAX);
        assert_eq!(unseen(&[question], all), None);
    }

    #[test]
    fn what_is_not_the_plugins_is_black() {
        // a window of 4 x 2, and a menu of 2 x 2 below its right half
        let reach = Reach::new((4, 2), &[Area(2, 2, 4, 4)]);
        let all = |width: i32, height: i32| vec![7u8; (width * height * 4) as usize];
        let shown = |picture: &[u8], width: i32| -> Vec<String> {
            let row = |line: &[u8]| {
                line.chunks(4)
                    .map(|p| if p[0] == 7 { '#' } else { '.' })
                    .collect()
            };
            picture.chunks(width as usize * 4).map(row).collect()
        };
        let mut picture = all(6, 5);
        reach.only(&mut picture, (0, 0, 6, 5));
        assert_eq!(
            shown(&picture, 6),
            ["####..", "####..", "..##..", "..##..", "......"]
        );
        // a part of it, not from the corner
        let mut picture = all(3, 3);
        reach.only(&mut picture, (1, 1, 3, 3));
        assert_eq!(shown(&picture, 3), ["###", ".##", ".##"]);
        // nothing of the plugin in it
        let mut picture = all(2, 2);
        reach.only(&mut picture, (10, 10, 2, 2));
        assert_eq!(shown(&picture, 2), ["..", ".."]);
        // two parts side by side with a gap, and one over the other
        let reach = Reach::new((2, 1), &[Area(4, 0, 6, 1), Area(0, 0, 1, 1)]);
        let mut picture = all(7, 1);
        reach.only(&mut picture, (0, 0, 7, 1));
        assert_eq!(shown(&picture, 7), ["##..##."]);
        // an empty picture breaks nothing
        reach.only(&mut [], (0, 0, 0, 0));
    }

    #[test]
    fn what_two_parts_share() {
        let part = Area(10, 20, 30, 40);
        assert_eq!(part.and(Area(0, 0, 15, 25)), Some(Area(10, 20, 15, 25)));
        assert_eq!(part.and(Area(0, 0, i32::MAX, i32::MAX)), Some(part));
        assert_eq!(part.and(Area(30, 20, 50, 40)), None, "side by side");
        assert_eq!(part.and(Area(0, 40, 50, 60)), None);
    }

    #[test]
    fn the_same_picture_is_not_written_twice() {
        let path = std::env::temp_dir().join(format!("strip-shown-{}", std::process::id()));
        let file = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .open(&path)
            .unwrap();
        std::fs::remove_file(path).unwrap();
        let mut shown = Shown {
            head: Head::default(),
            pixels: Vec::new(),
            new: Vec::new(),
        };
        let head = Head {
            zoom: 100,
            width: 4,
            height: 2,
            ..Head::default()
        };
        let picture = vec![9; 4 * 2 * 4];
        shown.show(&file, head, &picture, (0, 0, 4, 2)).unwrap();
        assert_eq!(strip::head(&file).map(|h| h.count), Some(2));
        shown.show(&file, head, &picture, (0, 0, 4, 2)).unwrap();
        assert_eq!(strip::head(&file).map(|h| h.count), Some(2), "the same");
        // another part of the same window
        shown
            .show(&file, Head { x: 1, ..head }, &picture, (0, 0, 4, 2))
            .unwrap();
        assert_eq!(strip::head(&file).map(|h| (h.count, h.x)), Some((4, 1)));
        // other pixels
        let other = vec![8; 4 * 2 * 4];
        shown
            .show(&file, Head { x: 1, ..head }, &other, (0, 0, 4, 2))
            .unwrap();
        assert_eq!(strip::head(&file).map(|h| h.count), Some(6));
        // nothing of the window in the part: black, and that is another picture too
        shown
            .show(&file, Head { x: 1, ..head }, &[], (0, 0, 0, 0))
            .unwrap();
        let mut pixels = Vec::new();
        assert_eq!(strip::read(&file, &mut pixels).map(|h| h.count), Some(8));
        assert!(pixels.iter().all(|b| *b == 0));
    }

    #[test]
    fn whose_window_below_ours_is_it() {
        let known = |old, process| Known { old, process };
        let (live, plugin) = (Some(21393), Some(700));
        // above ours is only what takes no window manager and came after ours
        assert!(is_plugins(true, known(true, live), None));
        // Live's own window was there when we came: never, whatever the plugin is
        assert!(!is_plugins(false, known(true, live), None));
        assert!(!is_plugins(false, known(true, live), plugin));
        // a question that came while the window shows, also one that says nothing of itself
        assert!(is_plugins(false, known(false, None), None));
        assert!(is_plugins(false, known(false, live), None));
        assert!(is_plugins(false, known(false, plugin), plugin));
        // one that a Windows plugin had open before we came: its process tells
        assert!(is_plugins(false, known(true, plugin), plugin));
        // not for a plugin that lives in Live, and not a window that says nothing
        assert!(!is_plugins(false, known(true, plugin), None));
        assert!(!is_plugins(false, known(true, None), None));
        assert!(!is_plugins(false, known(true, None), plugin));
    }

    #[test]
    fn a_window_of_one_pixel_is_nothing() {
        assert!(is_speck(Area(0, 0, 1, 1)));
        assert!(is_speck(Area(10, 10, 300, 13)));
        assert!(!is_speck(Area(10, 10, 14, 14)));
        assert!(!is_speck(Area(0, 0, 1190, 740)));
    }

    #[test]
    fn our_window_opens_where_a_window_of_the_plugin_is_below_it() {
        let other = |there, below| Other {
            window: 7,
            there,
            below,
            covered: false,
        };
        // a menu that the window manager has: from a knob down, out of the window
        let menu = other(Area(90, 365, 340, 921), true);
        // a list of Windows lies over ours: nothing to open for it
        let list = other(Area(100, 100, 200, 300), false);
        // a question in the middle of the screen touches nothing of ours
        let question = other(Area(1225, 752, 1335, 849), true);
        // the shadow beside the menu is a window too: it stays behind ours
        let shadow = other(Area(78, 353, 90, 933), true);
        let open = holes((820, 435), &[shadow, menu, list, question]);
        assert_eq!(open, [Area(90, 365, 340, 435)]);
        assert!(holes((820, 435), &[shadow, list, question]).is_empty());
        // the picture and the mouse have all of each, also below ours
        let reach = Reach::new((820, 435), &[menu.there, list.there, question.there]);
        assert_eq!(reach.size, (1335, 921));
        assert!(reach.has(100, 900) && reach.has(1300, 800) && !reach.has(600, 600));
        // Live has put its own window over the menu: no hole, a click there would be Live's
        let under = Other {
            covered: true,
            ..menu
        };
        assert!(holes((820, 435), &[shadow, under, list, question]).is_empty());
    }

    #[test]
    fn a_window_of_live_over_one_of_the_plugin() {
        // the stack, from the lowest: Live's window, a question of the plugin, then ours
        let live = Area(214, 114, 1034, 802);
        let question = Area(1225, 752, 1335, 849);
        let asks = Area(500, 300, 900, 500);
        // the usual way: what came later is higher
        assert!(!covered(5, asks, &[(4, live)]));
        // Live's window was raised over it
        assert!(covered(4, asks, &[(5, live)]));
        // beside it is not over it
        assert!(!covered(4, question, &[(5, live)]));
        // a border of a few pixels over its edge is not either
        let edge = Area(890, 300, 1000, 500);
        assert!(!covered(4, asks, &[(5, edge)]));
        assert!(covered(4, asks, &[(5, edge), (6, live)]));
        assert!(!covered(4, asks, &[]));
    }
}
