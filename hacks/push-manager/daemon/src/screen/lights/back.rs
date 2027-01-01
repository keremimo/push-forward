//! Live gets its lights back: from what the hook noted, or by presses in Live if it noted nothing.

use super::super::At;
use super::super::surface::Io;
use super::super::tests::{Nobody, push_at};
use super::*;
use crate::tests::part::Part;
use push_midi::{Caps, Port, kind};
use push_screen::Pass;
use push_shm::{LIGHTS_MAGIC, LIGHTS_VERSION, light_after};
use std::fs;
use std::io;
use std::path::PathBuf;
use std::time::Instant;

const PUSH: Addr = Addr {
    client: 16,
    port: 0,
};
const LIVE_IN: Addr = Addr {
    client: 128,
    port: 0,
};

#[derive(Clone, Copy, PartialEq, Debug)]
struct Sent {
    to: Addr,
    /// note, or 128 + controller: as in the file
    place: usize,
    channel: u8,
    value: u8,
    /// The hook held lights back in this moment.
    held: bool,
}

#[derive(Clone)]
struct Tape {
    all: Arc<Mutex<Vec<Sent>>>,
    dir: PathBuf,
    /// Live shows the notes so long after it got the press.
    notes: Arc<Mutex<Option<Duration>>>,
    /// Push3 changes a pad when we have sent that many.
    change: Arc<Mutex<Option<(usize, u8, u8)>>>,
}

impl super::super::midi::Wire for Tape {
    fn event(&self, to: Addr, kind: u8, data: &[u8; 12]) -> io::Result<()> {
        let (place, value) = match kind {
            kind::CONTROLLER => (128 + usize::from(data[4]), data[8]),
            _ => (usize::from(data[1]), data[2]),
        };
        // a thread can outlive its test, and the folder
        let held = fs::read(self.dir.join("midiflt"))?[4] != 0;
        let mut all = lock(&self.all);
        all.push(Sent {
            to,
            place,
            channel: data[0],
            value,
            held,
        });
        if to == LIVE_IN
            && (place, value) == (128 + usize::from(CC_NOTE), 127)
            && let Some(after) = lock(&self.notes).take()
        {
            let live = self.clone();
            std::thread::spawn(move || {
                sleep(after);
                live.layout(CC_NOTE, 44);
            });
        }
        let mut change = lock(&self.change);
        if change.is_some_and(|(n, ..)| n == all.len()) {
            let (_, note, value) = change.take().unwrap();
            self.push3_lights(usize::from(note), light_after(0, 0, value));
        }
        Ok(())
    }
    fn sysex(&self, _: Addr, _: &[u8]) -> io::Result<()> {
        Ok(())
    }
}

impl Tape {
    /// As the hook: into the file that is mapped.
    fn push3_lights(&self, place: usize, light: u32) {
        use std::os::unix::fs::FileExt;
        let file = fs::File::options()
            .write(true)
            .open(self.dir.join("lights"))
            .unwrap();
        file.write_all_at(&light.to_le_bytes(), 16 + 4 * place as u64)
            .unwrap();
    }
    /// Live's layout, and the colour of pad 60 in it.
    fn layout(&self, cc: u8, pad: u8) {
        for c in [CC_NOTE, CC_SESSION] {
            let value = if c == cc { 127 } else { 14 };
            self.push3_lights(128 + usize::from(c), light_after(0, 0, value));
        }
        self.push3_lights(60, light_after(0, 0, pad));
    }
    fn all_now(&self) -> Vec<Sent> {
        lock(&self.all).clone()
    }
    fn take(&self) -> Vec<Sent> {
        std::mem::take(&mut lock(&self.all))
    }
}

/// `noted`: the hook has a file for lights.
fn bench(noted: bool) -> (Arc<Push>, Tape, Part) {
    let mut dir = PathBuf::new();
    let (p, part) = push_at(
        Box::new(Nobody),
        |_| {},
        |at: &mut At| {
            at.ports = || {
                Ok(vec![Port {
                    addr: LIVE_IN,
                    client_name: "RtMidi Input Client".into(),
                    name: "Ableton Internal Input".into(),
                    caps: Caps {
                        read: false,
                        write: true,
                    },
                }])
            };
            for (path, text) in [
                ("sys/kernel/random/boot_id", "00000005-0000\n"),
                ("7/comm", "Push3\n"),
            ] {
                let path = at.proc.join(path);
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(path, text).unwrap();
            }
            if noted {
                let mut file = Vec::new();
                for n in [LIGHTS_MAGIC, LIGHTS_VERSION, 7, 5] {
                    file.extend(n.to_le_bytes());
                }
                file.resize(1040, 0);
                fs::write(at.display.join("lights"), file).unwrap();
            }
            dir = at.display.clone();
        },
    );
    let tape = Tape {
        all: Default::default(),
        dir,
        notes: Default::default(),
        change: Default::default(),
    };
    if noted {
        tape.push3_lights(60, light_after(0, 0, 21));
        tape.push3_lights(
            128 + usize::from(CC_PLAY),
            light_after(light_after(0, 0, 5), 8, 9),
        );
    }
    p.midi.set_wire(Box::new(tape.clone()));
    (p, tape, part)
}

/// What stands on the Push after all this. None: nobody said.
fn last(all: &[Sent], place: usize) -> Option<(u8, u8)> {
    let mut of = all.iter().filter(|s| s.to == PUSH && s.place == place);
    of.next_back().map(|s| (s.channel, s.value))
}
fn to_live(all: &[Sent]) -> Vec<(usize, u8)> {
    let of = all.iter().filter(|s| s.to == LIVE_IN);
    of.map(|s| (s.place - 128, s.value)).collect()
}
const LONG: Duration = Duration::from_millis(1300);

#[test]
fn live_has_its_lights_when_it_has_its_buttons() {
    let (p, tape, _part) = bench(true);
    p.take(Pass::default());
    tape.take();
    let start = Instant::now();
    p.release();
    let took = start.elapsed();
    let all = tape.take();
    assert_eq!(last(&all, 60), Some((0, 21)));
    let play = 128 + usize::from(CC_PLAY);
    let play: Vec<_> = all.iter().filter(|s| s.place == play).collect();
    assert_eq!(play.len(), 2, "colour, then movement");
    assert_eq!((play[0].channel, play[0].value), (0, 5));
    assert_eq!((play[1].channel, play[1].value), (8, 9));
    // what the hack lit and Live did not
    assert_eq!(last(&all, 61), Some((0, 0)));
    assert_eq!(last(&all, 128 + usize::from(CC_HELP)), Some((0, 0)));
    // else Push3 can change a light that nobody sends
    assert!(
        all.iter().all(|s| !s.held),
        "sent before the filter was off"
    );
    assert!(took < Duration::from_millis(100), "{took:?}");
    sleep(LONG);
    assert_eq!(to_live(&tape.take()), [], "no presses in Live");
}

#[test]
fn a_light_that_changes_meanwhile_is_the_new_one() {
    let (p, tape, _part) = bench(true);
    p.take(Pass::default());
    tape.take();
    *lock(&tape.change) = Some((139, 60, 99)); // all are sent, Push3 changes one
    p.release();
    let all = tape.take();
    assert_eq!(last(&all, 60), Some((0, 99)), "{} sent", all.len());
}

#[test]
fn without_notes_live_is_pressed() {
    let (p, tape, _part) = bench(false);
    p.take(Pass::default());
    tape.take();
    p.release();
    sleep(LONG);
    let taps = [CC_SHIFT, CC_SESSION, CC_NOTE];
    let want: Vec<_> = taps
        .iter()
        .flat_map(|cc| [(usize::from(*cc), 127), (usize::from(*cc), 0)])
        .collect();
    assert_eq!(to_live(&tape.take()), want);
}

/// The hook takes them away, and the last one is the player's pad mode.
#[test]
fn no_presses_while_a_hack_has_the_buttons() {
    let (p, tape, _part) = bench(false);
    p.take(Pass::default());
    p.release();
    p.take(Pass::default()); // back at once
    tape.take();
    sleep(LONG);
    assert_eq!(tape.take(), []);
    p.release();
    sleep(LONG);
    assert_eq!(to_live(&tape.take()).len(), 6, "but later");
}

#[test]
fn nothing_is_painted_over_a_hack() {
    let (p, tape, _part) = bench(true);
    p.take(Pass::default());
    tape.take();
    p.lights_taken();
    p.restore_soon();
    sleep(LONG);
    assert_eq!(tape.take(), []);
}

/// An old hack writes "off" itself, and takes its lights down after that.
#[test]
fn an_old_hack_can_clear_late() {
    let (p, tape, _part) = bench(true);
    p.set_filter(true, Pass::default());
    p.lights_taken();
    p.set_filter(false, Pass::default());
    p.restore_soon();
    sleep(Duration::from_millis(200));
    assert_eq!(last(&tape.take(), 60), Some((0, 21)), "at once");
    let _ = p.midi.note(0, 60, 0);
    sleep(LONG);
    assert_eq!(last(&tape.take(), 60), Some((0, 21)), "and again");
}

#[test]
fn pads_that_a_hack_leaves_to_live() {
    let (p, tape, _part) = bench(true);
    p.take(Pass::default());
    tape.take();
    p.set_pass(Pass {
        ccs: 0,
        pads: true,
        region: None,
    });
    sleep(Duration::from_millis(500));
    let all = tape.take();
    assert_eq!(last(&all, 60), Some((0, 21)));
    assert!(all.iter().all(|s| s.place < 128), "buttons are the hack's");
}

#[test]
fn an_app_that_keeps_only_the_screen() {
    let (p, tape, _part) = bench(true);
    p.take(Pass::default());
    tape.take();
    p.screen_only();
    assert_eq!(last(&tape.take(), 60), Some((0, 21)));
}

#[test]
fn the_list_closes() {
    let (p, tape, _part) = bench(true);
    p.set_filter(true, Pass::default());
    p.clear_lights(CC_SETTINGS);
    p.list_start();
    p.set_filter(false, Pass::default());
    p.list_stop();
    sleep(Duration::from_millis(200));
    let all = tape.take();
    assert_eq!(last(&all, 60), Some((0, 21)));
    assert_eq!(last(&all, 128 + usize::from(CC_PLAY)), Some((8, 9)));
}

// ---- Push Manager ends and starts, as in an update

#[test]
fn push_manager_ends_while_it_has_the_buttons() {
    let (p, tape, _part) = bench(true);
    p.spawn("osd", super::super::osd::run); // else the end waits for it in vain
    p.take(Pass::default());
    let _ = p.midi.note(0, 61, 9);
    tape.take();
    let start = Instant::now();
    p.end();
    let took = start.elapsed();
    let all = tape.take();
    assert!(!p.intercept());
    assert_eq!(last(&all, 60), Some((0, 21)));
    assert_eq!(last(&all, 61), Some((0, 0)));
    assert_eq!(last(&all, 128 + usize::from(CC_PLAY)), Some((8, 9)));
    assert!(all.iter().all(|s| !s.held));
    assert!(took < Duration::from_millis(250), "{took:?}"); // the end has 300 ms at least
}

#[test]
fn push_manager_ends_while_live_has_the_buttons() {
    let (p, tape, _part) = bench(true);
    p.set_filter(false, Pass::default());
    p.end();
    assert_eq!(tape.take(), []);
}

/// Live hears that all buttons are up that can have opened something of ours, Shift last.
fn all_up() -> Vec<(usize, u8)> {
    let all = [CC_SETTINGS, CC_SET, CC_HELP, CC_SESSION, CC_SHIFT];
    all.map(|cc| (usize::from(cc), 0)).into()
}

#[test]
fn live_does_not_think_that_shift_is_held_after_the_end() {
    let (p, tape, _part) = bench(true);
    p.set_filter(true, Pass::default());
    p.end();
    let all = tape.take();
    assert_eq!(to_live(&all), all_up());
    assert!(all.iter().all(|s| !s.held), "the hook would hold it back");
}

/// Shift + Preference: Live saw both go down, and the hook holds back that they go up.
#[test]
fn the_buttons_that_open_the_list_go_up_in_live() {
    for opens in [CC_SETTINGS, CC_SET] {
        let (p, tape, _part) = bench(true);
        unread(&p, 0);
        p.set_filter(false, Pass::default());
        p.button(0, CC_SHIFT, 127);
        p.button(0, opens, 127);
        crate::tests::go::until("open", || p.list.active());
        let all = tape.take();
        let up = [opens, CC_HELP, CC_SHIFT, CC_SESSION].map(|cc| (usize::from(cc), 0));
        assert_eq!(to_live(&all), up);
        assert!(all.iter().all(|s| s.to == PUSH || !s.held));
        p.list_stop();
    }
}

/// The one before gave the buttons back, but not the lights, and Live thinks Shift is held: 1.2.0 and older.
#[test]
fn a_start_gives_live_what_the_last_end_did_not() {
    let (p, tape, _part) = bench(true);
    p.set_filter(false, Pass::default());
    p.lights_at_start(false);
    assert_eq!(last(&tape.all_now(), 60), Some((0, 21)));
    sleep(LONG);
    assert_eq!(to_live(&tape.take()), all_up(), "no presses in Live");
}

#[test]
fn a_start_without_notes_presses_nothing() {
    let (p, tape, _part) = bench(false);
    p.set_filter(false, Pass::default());
    p.lights_at_start(false);
    sleep(LONG);
    let all = tape.take();
    assert_eq!(to_live(&all), all_up());
    assert!(all.iter().all(|s| s.to == LIVE_IN));
}

// ---- the way in

/// The kernel's list says that Push3 has so many events to read.
fn unread(p: &Push, n: u32) {
    let text = format!(
        "Client  16 : \"Ableton Push 3\" [Kernel]\n\
         Client 128 : \"RtMidi Input Client\" [User]\n\
         \x20 Port   0 : \"Ableton Internal Input\" (-We-)\n\
         \x20 Output pool :\n    Cells in use       : 7\n\
         \x20 Input pool :\n    Pool size          : 200\n    Cells in use       : {n}\n"
    );
    let file = p.at.proc.join("asound/seq/clients");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, text).unwrap();
}
fn take(p: &Push) -> Duration {
    let start = Instant::now();
    p.take(Pass::default());
    start.elapsed()
}

#[test]
fn a_hack_has_the_buttons_as_soon_as_push3_has_read() {
    let (p, tape, _part) = bench(true);
    unread(&p, 0);
    let took = take(&p);
    assert!(took < Duration::from_millis(50), "{took:?}");
    let all = tape.take();
    // else Shift stays down in Live
    let up = [CC_HELP, CC_SHIFT, CC_SESSION].map(|cc| (usize::from(cc), 0));
    assert_eq!(to_live(&all), up);
    assert!(all.iter().all(|s| s.held == (s.to == PUSH)));
}

#[test]
fn push3_is_busy() {
    let (p, _tape, _part) = bench(true);
    unread(&p, 2);
    let start = Instant::now();
    let later = p.clone();
    let reads = std::thread::spawn(move || {
        sleep(Duration::from_millis(60));
        assert!(!later.intercept(), "Push3 has not read yet");
        unread(&later, 0);
    });
    p.take(Pass::default());
    reads.join().unwrap();
    let took = start.elapsed();
    let most = Duration::from_millis(110);
    assert!(took > Duration::from_millis(60) && took < most, "{took:?}");
}

#[test]
fn nobody_knows_what_push3_has_read() {
    let (p, _tape, _part) = bench(true);
    let took = take(&p); // no list
    assert!(took >= Duration::from_millis(120), "{took:?}");
    p.release();
    unread(&p, 1); // it hangs
    let took = take(&p);
    let limits = Duration::from_millis(120)..Duration::from_millis(250);
    assert!(limits.contains(&took), "{took:?}");
}

/// It hears a moment later that Live has the surface.
#[test]
fn a_hack_lights_a_pad_after_live_has_them() {
    let (p, tape, _part) = bench(true);
    p.take(Pass::default());
    p.release();
    let _ = p.midi.note(0, 61, 9);
    sleep(Duration::from_millis(300));
    assert_eq!(last(&tape.take(), 61), Some((0, 0)));
}

// ---- out of a hack, to Live's other layout

#[test]
fn live_shows_its_notes_and_never_the_clips_before() {
    let (p, tape, _part) = bench(true);
    unread(&p, 0);
    tape.layout(CC_SESSION, 21);
    p.take(Pass::default());
    tape.take();
    *lock(&tape.notes) = Some(Duration::from_millis(40));
    p.release_to(CC_NOTE);
    sleep(Duration::from_millis(35));
    let early = tape.take();
    assert_eq!(to_live(&early), [(usize::from(CC_NOTE), 127)], "at once");
    assert_eq!(last(&early, 60), None, "Live has the clips still");
    sleep(Duration::from_millis(45));
    let then = tape.take();
    assert_eq!(last(&then, 60), Some((0, 44)));
    assert_eq!(to_live(&then), [(usize::from(CC_NOTE), 0)]);
    assert!(
        then.iter()
            .all(|s| !s.held && (s.place, s.value) != (60, 21))
    );
    sleep(LONG);
    assert_eq!(to_live(&tape.take()), []);
}

#[test]
fn live_does_not_change_its_layout() {
    let (p, tape, _part) = bench(true);
    unread(&p, 0);
    tape.layout(CC_SESSION, 21);
    p.take(Pass::default());
    tape.take();
    p.release_to(CC_NOTE);
    sleep(Duration::from_millis(300));
    assert_eq!(last(&tape.take(), 60), Some((0, 21)), "what it has");
}

#[test]
fn to_the_notes_without_lights_noted() {
    let (p, tape, _part) = bench(false);
    p.take(Pass::default());
    tape.take();
    p.release_to(CC_NOTE);
    sleep(Duration::from_millis(400));
    assert_eq!(to_live(&tape.take())[0], (usize::from(CC_NOTE), 127));
}
