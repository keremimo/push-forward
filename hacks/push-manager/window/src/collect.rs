//! Makes the list of a plugin's presets, for the Preset knob: `plugin-window BUNDLE --presets FOLDER`.
//! The plugin is a copy that nobody hears or sees, in a box where it can change no file (Push Manager
//! starts it so). The same steps for every plugin, and nothing here knows one:
//!
//! 1. Its own list: a parameter that changes the program. It counts only if the sound really changes.
//! 2. Clicks: each small thing in its window gets a click, the ones that look like arrows first. One
//!    counts only if each click on it gives a new sound, and a click on a thing beside it brings the
//!    sound before back. So a button that makes a random sound, or one that moves a knob, never counts.
//!
//! In FOLDER: `N.state` for each sound, from 0, and at the very end `names`, one line each. No `names`:
//! nothing was found. Standard output: `alive` every 2 s, `found N` as it goes on.

use crate::find::{self, Picture, Spot};
use crate::plugin::Plugin;
use crate::screen::Screen;
use std::error::Error;
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::time::{Duration, Instant};

type Done<T = ()> = Result<T, Box<dyn Error>>;

/// A plugin is not quiet right after the start.
const START: Duration = Duration::from_millis(1500);
/// Between mouse down and up, and after a click until the plugin has drawn and loaded.
const PRESS: Duration = Duration::from_millis(60);
const AFTER: Duration = Duration::from_millis(350);
/// A click that loads a sound has done it after this time at the latest.
const LOADS: Duration = Duration::from_secs(4);
/// Many plugins take a new sound in only while audio runs. Blocks of silence, twice.
const BLOCKS: usize = 24;
/// So many values at once: no knob does that, a new sound does.
const MANY: usize = 4;
/// After a quick click.
const QUICK: Duration = Duration::from_millis(120);
const PATIENT: Duration = Duration::from_millis(1500);
/// A change can come from one of the last clicks.
const LATE: usize = 3;
/// Things in the window that are tried, and candidates for "one back" beside a "one on".
const SPOTS: usize = 600;
/// Looks at the window anew so often, when a click turned it to another page.
const PAGES: usize = 12;
const BESIDE: usize = 6;
/// So far up or down is still the same row.
const ROW: i32 = 6;
/// Looks at the window until it stands still, so often at most.
const DRAWN: usize = 60;
const ALIVE: Duration = Duration::from_secs(2);
const ESCAPE: u8 = 9;

pub struct Wish {
    pub folder: PathBuf,
    /// Sounds at most.
    pub most: usize,
    pub limit: Duration,
}

struct Sound {
    name: Option<String>,
    state: Vec<u8>,
    /// Of all parameters.
    values: Vec<u64>,
}

struct Search<'a, W: Write> {
    plugin: &'a mut Plugin,
    screen: &'a Screen,
    out: &'a mut W,
    alive: Instant,
    end: Instant,
    notes: bool,
}

/// A new sound, not a knob that moved: another name, or many values at once.
fn is_new(before: &Sound, after: &Sound) -> bool {
    if before.state == after.state {
        return false;
    }
    match (&before.name, &after.name) {
        (Some(a), Some(b)) => a != b,
        _ => {
            let moved = before.values.iter().zip(&after.values);
            moved.filter(|(a, b)| a != b).count() >= MANY
                || before.values.len() != after.values.len()
        }
    }
}

/// `back` is `first` again, and not `second`.
fn is_same(back: &Sound, first: &Sound, second: &Sound) -> bool {
    match (&back.name, &first.name) {
        (Some(a), Some(b)) => a == b,
        _ => {
            let step = find::apart(&first.state, &second.state);
            find::apart(&back.state, &first.state) * 10 <= step
        }
    }
}

/// Is the list over with `next`? The click did nothing more, or the list is round and `next` is its
/// first sound again. Two sounds can have one name: a name alone never ends it.
fn ends(all: &[Sound], next: &Sound) -> bool {
    let (Some(first), Some(last)) = (all.first(), all.last()) else {
        return false;
    };
    if next.state == last.state {
        return true;
    }
    let Some(second) = all.get(1) else {
        return false;
    };
    // some states have bytes that change by themselves: near is enough
    let step = find::apart(&first.state, &second.state);
    let near = |s: &Sound| s.name == next.name && find::apart(&s.state, &next.state) * 10 <= step;
    near(last) || near(first)
}

impl<W: Write> Search<'_, W> {
    /// For us, when we look why a search found nothing.
    fn note(&self, text: &str) {
        if self.notes {
            eprintln!("presets: {text}");
        }
    }

    fn late(&self) -> bool {
        Instant::now() >= self.end
    }

    /// The plugin works, draws and reads the mouse.
    fn rest(&mut self, time: Duration) -> Done {
        let until = Instant::now() + time;
        while Instant::now() < until {
            self.plugin
                .wait(&[self.screen.fd()], Duration::from_millis(20));
            self.screen.events()?;
            self.plugin.edits();
            if self.alive.elapsed() >= ALIVE {
                self.alive = Instant::now();
                writeln!(self.out, "alive")?; // nobody reads: we end
            }
        }
        Ok(())
    }

    fn sound(&mut self) -> Done<Sound> {
        for _ in 0..2 {
            for _ in 0..BLOCKS {
                self.plugin.run();
            }
            self.rest(PRESS * 2)?;
        }
        self.now()
    }

    fn click(&mut self, at: (i32, i32)) -> Done<Sound> {
        let before = self.plugin.states().0;
        self.screen.point(at.0, at.1)?;
        self.rest(PRESS)?;
        self.screen.button(true)?;
        self.rest(PRESS)?;
        self.screen.button(false)?;
        self.rest(AFTER)?;
        // a plugin can need a while to load a sound: wait for a change, then until it stands still
        let end = Instant::now() + LOADS;
        let mut now = self.sound()?;
        while now.state == before && Instant::now() < end {
            self.rest(AFTER)?;
            now = self.sound()?;
        }
        if now.state == before {
            return Ok(now);
        }
        while Instant::now() < end {
            self.rest(AFTER)?;
            let later = self.sound()?;
            let still = later.state == now.state;
            now = later;
            if still {
                break;
            }
        }
        Ok(now)
    }

    /// Closes a menu that a wrong click has opened.
    fn escape(&mut self) -> Done {
        self.screen.key(ESCAPE, true)?;
        self.rest(PRESS)?;
        self.screen.key(ESCAPE, false)?;
        self.rest(PRESS)
    }

    /// The plugin's own list of programs, if turning it changes the sound.
    fn own(&mut self, most: usize) -> Done<Vec<Sound>> {
        let Some((id, steps)) = self.plugin.program() else {
            self.note("no list of its own");
            return Ok(Vec::new());
        };
        self.note(&format!("own list with {} steps", steps + 1));
        let mut all: Vec<Sound> = Vec::new();
        for n in 0..(steps as usize + 1).min(most) {
            if self.late() {
                break;
            }
            let value = n as f64 / f64::from(steps);
            self.plugin.turn(id, value);
            let mut sound = self.sound()?;
            let text = self.plugin.text(id, value);
            sound.name = Some(text.trim().to_string()).filter(|t| !t.is_empty());
            all.push(sound);
            // the first four say if it is real: at most one of them twice
            if all.len() == 4 || n == steps as usize {
                let first = &all[..all.len().min(4)];
                let twice = (1..first.len())
                    .filter(|n| first[..*n].iter().any(|s| s.state == first[*n].state));
                if twice.count() > 1 || first.len() < 2 {
                    return Ok(Vec::new());
                }
            }
            self.said(all.len())?;
        }
        Ok(if all.len() < 2 { Vec::new() } else { all })
    }

    fn said(&mut self, found: usize) -> Done {
        if found.is_multiple_of(10) {
            writeln!(self.out, "found {found}")?;
        }
        Ok(())
    }

    /// A quick click, and what the plugin is after it.
    fn probe(&mut self, at: (i32, i32), patient: bool) -> Done<Sound> {
        let before = self.plugin.states().0;
        self.screen.point(at.0, at.1)?;
        self.rest(PRESS)?;
        self.screen.button(true)?;
        self.rest(PRESS)?;
        self.screen.button(false)?;
        self.rest(QUICK)?;
        for _ in 0..BLOCKS {
            self.plugin.run();
        }
        self.rest(PRESS)?;
        // one that looks like an arrow gets the time that a slow plugin needs to load a sound
        let end = Instant::now() + PATIENT;
        while patient && Instant::now() < end && self.plugin.states().0 == before {
            self.rest(QUICK)?;
            for _ in 0..BLOCKS {
                self.plugin.run();
            }
        }
        self.now()
    }

    fn now(&self) -> Done<Sound> {
        let state = self.plugin.states().0;
        Ok(Sound {
            name: find::name(&state),
            values: self.plugin.values(),
            state,
        })
    }

    /// Does a click here give a new sound each time? Then the first two.
    fn steps(&mut self, on: (i32, i32)) -> Done<Option<(Sound, Sound)>> {
        let start = self.sound()?;
        let first = self.click(on)?;
        let second = self.click(on)?;
        let good = is_new(&start, &first) && is_new(&first, &second) && is_new(&start, &second);
        if !good {
            let name = |s: &Sound| s.name.clone().unwrap_or_default();
            let (a, b, c) = (name(&start), name(&first), name(&second));
            self.note(&format!("{on:?} no: {a:?} {b:?} {c:?}"));
        }
        Ok(good.then_some((first, second)))
    }

    /// Does a click there go one back? Tried from where we are, so a wrong one before does no harm.
    fn goes_back(&mut self, back: (i32, i32), on: (i32, i32)) -> Done<bool> {
        let first = self.click(on)?;
        let second = self.click(on)?;
        if !is_new(&first, &second) {
            return Ok(false);
        }
        let again = self.click(back)?;
        let name = |s: &Sound| s.name.clone().unwrap_or_default();
        let (a, b, c) = (name(&first), name(&second), name(&again));
        self.note(&format!("back at {back:?}? {a:?} {b:?} then {c:?}"));
        Ok(is_same(&again, &first, &second))
    }

    /// All sounds from here on, until the list ends or is round.
    fn all(&mut self, on: (i32, i32), most: usize) -> Done<Vec<Sound>> {
        let mut all = vec![self.sound()?];
        while all.len() < most && !self.late() {
            let next = self.click(on)?;
            if ends(&all, &next) {
                break;
            }
            all.push(next);
            self.said(all.len())?;
        }
        Ok(all)
    }

    /// Waits until the plugin has drawn its window.
    fn picture(&mut self) -> Done<Picture> {
        let mut last = self.screen.picture()?;
        for _ in 0..DRAWN {
            self.rest(AFTER)?;
            let now = self.screen.picture()?;
            let same = now.grey == last.grey;
            last = now;
            if same && last.grey.iter().any(|g| *g != last.grey[0]) {
                break;
            }
        }
        Ok(last)
    }

    fn by_clicks(&mut self, most: usize) -> Done<Vec<Sound>> {
        // a click can turn the window to another page. Then we look at it anew, and go on with
        // what was not clicked yet
        let mut tried = Vec::new();
        for _ in 0..PAGES {
            match self.page(&mut tried, most)? {
                Some(found) => return Ok(found),
                None if self.late() || tried.len() >= SPOTS => break,
                None => {}
            }
        }
        Ok(Vec::new())
    }

    /// One look at the window. None: it changed, or nothing in it steps through sounds.
    fn page(&mut self, tried: &mut Vec<(i32, i32)>, most: usize) -> Done<Option<Vec<Sound>>> {
        let picture = self.picture()?;
        let spots = find::spots(&picture);
        if self.notes {
            // for us: what the search saw, and where it clicks first
            let head = format!("P5 {} {} 255\n", picture.width, picture.height);
            let _ = fs::write(
                "/tmp/presets.pgm",
                [head.as_bytes(), &picture.grey].concat(),
            );
            for spot in spots.iter().take(40) {
                self.note(&format!("{} at {:?}", spot.rank, (spot.x, spot.y)));
            }
        }
        let likely = spots.iter().filter(|s| s.rank == 3).count();
        self.note(&format!(
            "{} things to click, {likely} like arrows",
            spots.len()
        ));
        let windows = self.screen.windows()?;
        let mut base = self.now()?;
        // a change can come late, from the click before
        let mut before: Vec<(i32, i32)> = Vec::new();
        for spot in &spots {
            let at = (spot.x, spot.y);
            if self.late() || tried.len() >= SPOTS {
                break;
            }
            if tried.contains(&at) {
                continue;
            }
            tried.push(at);
            let now = self.probe(at, spot.rank > 1)?;
            if self.screen.windows()? != windows {
                self.escape()?; // a menu
                if self.screen.windows()? != windows {
                    self.note(&format!("{at:?} opened what does not close"));
                    break;
                }
            }
            // a knob that moved is no new sound
            let changed = is_new(&base, &now);
            if !changed && self.screen.picture()?.far_from(&picture) {
                // it opened something over the window, or another page of it: back, or all that
                // we know of the window is wrong. A key first, then the same place again
                self.escape()?;
                if self.screen.picture()?.far_from(&picture) {
                    self.probe(at, false)?;
                    self.rest(AFTER)?;
                }
                if self.screen.picture()?.far_from(&picture) {
                    self.note(&format!("{at:?} changed the window, and it stays so"));
                    return Ok(None);
                }
                base = self.now()?;
                continue;
            }
            base = now;
            before.push(at);
            if !changed {
                continue;
            }
            for on in before.iter().rev().take(LATE).copied().collect::<Vec<_>>() {
                if self.steps(on)?.is_none() {
                    continue;
                }
                // the one that goes the other way is in the same row, and looks like its mirror
                // picture. A name can stand between the two
                let Some(own) = spots.iter().find(|s| (s.x, s.y) == on) else {
                    continue;
                };
                let in_row = |s: &&Spot| s.x != on.0 && (s.y - on.1).abs() <= ROW;
                let mut left: Vec<&Spot> = spots.iter().filter(in_row).collect();
                left.sort_by(|a, b| {
                    let alike = own.mirrors(b).total_cmp(&own.mirrors(a));
                    alike.then((on.0 - a.x).abs().cmp(&(on.0 - b.x).abs()))
                });
                let all: Vec<_> = left.iter().take(BESIDE).map(|s| (s.x, s.y)).collect();
                for back in all {
                    if self.late() {
                        break;
                    }
                    if self.goes_back(back, on)? {
                        // the right one of the two goes on
                        let (back, on) = if back.0 > on.0 {
                            (on, back)
                        } else {
                            (back, on)
                        };
                        self.note(&format!("{on:?} goes on, {back:?} goes back"));
                        return self.all(on, most).map(Some);
                    }
                    if self.screen.windows()? != windows {
                        self.escape()?;
                    }
                }
                self.note(&format!(
                    "{on:?} gives new sounds, but nothing beside it goes back"
                ));
            }
            base = self.now()?;
        }
        tried.resize(SPOTS, (-1, -1)); // all of this page: the search is over
        Ok(None)
    }
}

/// How many sounds are in the folder now.
pub fn run(plugin: &mut Plugin, screen: &Screen, wish: &Wish, out: &mut impl Write) -> Done<usize> {
    let mut search = Search {
        plugin,
        screen,
        out,
        alive: Instant::now(),
        end: Instant::now() + wish.limit,
        notes: std::env::var_os("PUSH_HACK_PRESET_NOTES").is_some(),
    };
    search.rest(START)?;
    let mut found = search.own(wish.most)?;
    if found.is_empty() {
        found = search.by_clicks(wish.most)?;
    }
    if found.len() < 2 {
        return Ok(0);
    }
    fs::create_dir_all(&wish.folder)?;
    let mut names = String::new();
    for (n, sound) in found.iter().enumerate() {
        fs::write(wish.folder.join(format!("{n}.state")), &sound.state)?;
        let name = sound.name.clone().unwrap_or_default();
        let line: String = name.chars().filter(|c| !c.is_control()).collect();
        names.push_str(line.trim());
        names.push('\n');
    }
    fs::write(wish.folder.join("names"), names)?;
    Ok(found.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sound(name: Option<&str>, state: &[u8], values: &[u64]) -> Sound {
        Sound {
            name: name.map(String::from),
            state: state.into(),
            values: values.into(),
        }
    }

    #[test]
    fn a_new_sound_is_not_a_knob_that_moved() {
        let a = sound(None, b"aaaa", &[1, 2, 3, 4, 5]);
        // one value: a knob, or a button that steps one value
        assert!(!is_new(&a, &sound(None, b"aaab", &[1, 2, 3, 4, 6])));
        assert!(is_new(&a, &sound(None, b"bbbb", &[9, 9, 9, 9, 5])));
        assert!(!is_new(&a, &sound(None, b"aaaa", &[9, 9, 9, 9, 9])));
        // with names, the name says it
        let named = sound(Some("One"), b"aaaa", &[1, 2, 3, 4, 5]);
        assert!(is_new(
            &named,
            &sound(Some("Two"), b"aaab", &[1, 2, 3, 4, 5])
        ));
        assert!(!is_new(
            &named,
            &sound(Some("One"), b"bbbb", &[9, 9, 9, 9, 9])
        ));
    }

    #[test]
    fn a_list_ends_when_it_is_round_or_stands_still() {
        let named = |name, state: &[u8]| sound(Some(name), state, &[]);
        let all = [
            named("A", &[1; 40]),
            named("B", &[2; 40]),
            named("C", &[3; 40]),
        ];
        // new, also with a name that was there before
        assert!(!ends(&all, &named("D", &[4; 40])));
        assert!(!ends(&all, &named("A", &[5; 40])));
        assert!(!ends(&all, &named("B", &[6; 40])));
        // the click did nothing, and the first one again: also with one byte of its own
        assert!(ends(&all, &named("C", &[3; 40])));
        assert!(ends(&all, &named("A", &[1; 40])));
        let mut near = vec![1; 40];
        near[7] = 9;
        assert!(ends(&all, &named("A", &near)));
        // without names
        let plain = [sound(None, &[1; 40], &[]), sound(None, &[2; 40], &[])];
        assert!(ends(&plain, &sound(None, &near, &[])));
        assert!(!ends(&plain, &sound(None, &[3; 40], &[])));
        assert!(!ends(&[], &sound(None, &[3; 40], &[])));
    }

    #[test]
    fn back_is_the_sound_before() {
        let (first, second) = (sound(None, &[1; 100], &[]), sound(None, &[2; 100], &[]));
        let mut near = vec![1; 100];
        near[3] = 7;
        assert!(is_same(&sound(None, &near, &[]), &first, &second));
        assert!(!is_same(&sound(None, &[2; 100], &[]), &first, &second));
        assert!(!is_same(&sound(None, &[3; 100], &[]), &first, &second));
        let named = |n| sound(Some(n), &[9; 4], &[]);
        assert!(is_same(&named("A"), &named("A"), &named("B")));
        assert!(!is_same(&named("B"), &named("A"), &named("B")));
    }
}
