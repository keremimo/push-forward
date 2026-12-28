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
    /// Push3 changes a pad when we have sent that many.
    change: Arc<Mutex<Option<(usize, u8, u8)>>>,
}

impl super::super::midi::Wire for Tape {
    fn event(&self, to: Addr, kind: u8, data: &[u8; 12]) -> io::Result<()> {
        let (place, value) = match kind {
            kind::CONTROLLER => (128 + usize::from(data[4]), data[8]),
            _ => (usize::from(data[1]), data[2]),
        };
        let held = fs::read(self.dir.join("midiflt")).unwrap()[4] != 0;
        let mut all = lock(&self.all);
        all.push(Sent {
            to,
            place,
            channel: data[0],
            value,
            held,
        });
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
    p.set_pass(Pass { ccs: 0, pads: true });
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
