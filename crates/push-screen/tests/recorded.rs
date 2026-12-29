//! Replays what the Go code did with the shared files (crates/compare/rec, format in its README): same
//! system calls, same stores in the same order, same files after each step. Time is made up.
//! Part of src/lib.rs, see Cargo.toml.

use crate::files::{Folder, frame};
use crate::link::clock;
use crate::map::{Id, fake};
use crate::{Filter, Mirror, Pass, Screen};
use push_draw::{Frame, new_frame};
use rustix::io::Errno;
use serde_json::{Value, json};
use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::PathBuf;
use std::time::Duration;

/// clearStale writes into the file without a mapping, before anything here runs: safestart, step 4.
const NOT_HERE: [&str; 1] = ["quiet start, bytes in files that are there"];

fn recording(name: &str) -> Vec<Vec<Value>> {
    let path = format!("{}/../compare/rec/{name}", env!("CARGO_MANIFEST_DIR"));
    let all = fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    all.lines()
        .map(|l| serde_json::from_str(l).expect(l))
        .collect()
}

fn hash(bytes: &[u8]) -> Value {
    let add = |h: u64, b: &u8| (h ^ u64::from(*b)).wrapping_mul(0x100_0000_01b3);
    let h = bytes.iter().fold(0xcbf2_9ce4_8422_2325, add);
    format!("{h:016x}").into()
}
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
fn unhex(v: &Value) -> Vec<u8> {
    let s = str(v);
    let byte = |i| u8::from_str_radix(&s[i..i + 2], 16).unwrap();
    (0..s.len()).step_by(2).map(byte).collect()
}
fn str(v: &Value) -> &str {
    v.as_str().unwrap_or_else(|| panic!("no text: {v}"))
}
fn int(v: &Value) -> usize {
    let n = v.as_u64().unwrap_or_else(|| panic!("no number: {v}"));
    n.try_into().unwrap()
}
fn error(v: &Value) -> Option<Errno> {
    Some(int(v) as i32).filter(|n| *n != 0).map(|n| match n {
        // the numbers are Linux's, this test also runs on a Mac
        4 => Errno::INTR,
        12 => Errno::NOMEM,
        28 => Errno::NOSPC,
        38 => Errno::NOSYS,
        95 => Errno::OPNOTSUPP,
        _ => panic!("error {n}"),
    })
}

/// One recorded case, done again.
struct Case {
    name: String,
    dir: Folder,
    screen: Screen,
    mirror: Mirror,
    filter: Filter,
    quiet: bool,
    /// Mode under the message that is shown now.
    under: Option<u32>,
    root: bool,
    /// What Go did since the last "do" or "step", and what we answered since the last step.
    want: Vec<Value>,
    extra: Vec<Value>,
    results: Vec<Value>,
    /// Numbers of the files that were at a path, for the names in our list.
    seen: Vec<(Id, &'static str)>,
    steps: usize,
    /// Leave our stores in midipass out, this time.
    same_pass: bool,
    /// Switched off: we do that before the lists, Go's intercept after them. Order does not count.
    off: bool,
    /// We switch an old midiflt off before we give it up, Go does not.
    old_off: bool,
}

const NAMES: [&str; 4] = ["framebuf", "mirror", "midiflt", "midipass"];

impl Case {
    fn new(name: &str) -> Self {
        let dir = Folder::new();
        clock::stop();
        fake::watch();
        fake::refuse(None);
        fake::allocate([]);
        Case {
            name: name.into(),
            screen: Screen::at(&dir.0.join("framebuf")),
            mirror: Mirror::at(&dir.0.join("mirror")),
            filter: Filter::at(&dir.0),
            root: dir.0.metadata().unwrap().uid() == 0,
            dir,
            quiet: false,
            under: None,
            want: vec![],
            extra: vec![],
            results: vec![],
            seen: vec![],
            steps: 0,
            same_pass: false,
            off: false,
            old_off: false,
        }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.0.join(name)
    }

    fn look(&mut self) {
        for name in NAMES {
            if let Ok(st) = fs::metadata(self.path(name)) {
                let id = Id::of(&st);
                // ext4 gives the number of a file that is gone to the next new one: the name of now counts
                self.seen.retain(|(i, _)| *i != id);
                self.seen.push((id, name));
            }
        }
    }

    /// Our calls and stores against Go's.
    fn compare(&mut self) {
        self.look();
        let name = |id: Id| self.seen.iter().find(|(i, _)| *i == id).unwrap().1;
        let mut got: Vec<Value> = fake::did()
            .into_iter()
            .map(|d| match d {
                fake::Did::Map(len, prot, e) => json!(["map", len, prot, 1, e]),
                fake::Did::Allocate(len, e) => json!(["fallocate", 0, 0, len, e]),
                fake::Did::Store(id, at, len) => json!(["store", name(id), at, len]),
            })
            .collect();
        got.append(&mut self.extra);
        if std::mem::take(&mut self.same_pass) {
            got.retain(|l| l[1] != "midipass");
        }
        if self.name.starts_with("fallocate") {
            got.retain(|l| l[0] != "fallocate"); // answers are made up: only counted
        }
        if std::mem::take(&mut self.old_off) {
            assert_eq!(got.pop(), Some(json!(["store", "midiflt", 4, 1])));
        }
        if std::mem::take(&mut self.off) {
            for l in [&mut self.want, &mut got] {
                l.sort_by_key(|l| (l[1].to_string(), l[2].as_u64()));
            }
        }
        let (want, got) = (whole(&self.want), whole(&got));
        assert_eq!(got, want, "{}, step {}", self.name, self.steps);
        self.want.clear();
    }

    /// Go's intercept in surface_io.go, on top of the same calls.
    fn intercept(&mut self, on: bool, list: &Value) {
        let list = list.as_array().map(Vec::as_slice).unwrap_or_default();
        let mut p = Pass::default();
        for cc in list.iter().map(|v| v.as_i64().unwrap()) {
            match cc {
                0..128 if on || cc < 88 => p.ccs |= 1 << cc,
                1000 => p.pads = on,
                _ => {}
            }
        }
        self.filter.set(on, p);
        self.off = !on;
    }

    /// releaseSurface in release.go: only midiflt, midipass keeps its bytes.
    fn release(&mut self) -> bool {
        let mut changed = false;
        if self.filter.on() {
            let was = self.filter.pass();
            let ccs = was.ccs >> 88 << 88;
            self.filter.set(false, Pass { ccs, ..was });
            changed = true;
            // our interface writes both lists. Here the same bytes: the step compares the file
            self.same_pass = true;
        }
        changed | self.screen.swap_mode(2, 0)
    }

    fn act(&mut self, what: &str, a: &[Value]) {
        let mirror = self.name.starts_with("mirror/");
        let r = match what {
            "Ensure" if mirror => return self.mirror.ensure(),
            "Ensure" => {
                if let Some(seq) = self.screen.ensure() {
                    self.extra.push(json!(["connected", seq]));
                }
                return;
            }
            "Recheck" if mirror => json!(self.mirror.recheck()),
            "Recheck" => json!(self.screen.recheck()),
            "KeepMode" => return self.screen.keep_mode(),
            "SetMode" => json!(self.screen.set_mode(int(&a[0]) as u32).is_ok()),
            "CompareAndSetMode" => {
                json!(self.screen.swap_mode(int(&a[0]) as u32, int(&a[1]) as u32))
            }
            // a wrong length cannot be written here. Both halves of WritePixels are the same
            "WriteFrame" if int(&a[0]) != size_of::<Frame>() => json!(false),
            "WritePixels" if int(&a[0]) != 2 * size_of::<Frame>() => json!(false),
            "WriteFrame" | "WritePixels" => json!(self.screen.write(&frame(0)).is_ok()),
            "ReadFrame" => {
                let mut f = new_frame();
                let mode = self.screen.read(&mut f);
                if mode.is_some() {
                    self.results.push(hash(&f[..]));
                }
                self.results.push(mode.unwrap_or(0).into());
                json!(mode.is_some())
            }
            "wait" => return clock::wait(Duration::from_millis(int(&a[0]) as u64)),
            "remove" => return fs::remove_file(self.path(str(&a[0]))).unwrap(),
            "mmap fails" => return fake::refuse(error(&a[0])),
            "mmap works" => return fake::refuse(None),
            "ensure" => {
                // the caller of Rust does not call it in a quiet start
                let ok = !self.quiet && self.filter.ensure();
                self.results.push(ok.into());
                json!(self.filter.pass_connected())
            }
            "intercept" => return self.intercept(a[0] == true, &a[1]),
            "releaseSurface" => json!(self.release()),
            "intercept byte is 1" => {
                assert_eq!(a[0], "clearStaleSurface");
                let path = self.path("midiflt");
                let f = fs::OpenOptions::new().write(true).open(path).unwrap();
                std::os::unix::fs::FileExt::write_all_at(&f, &[1], 4).unwrap();
                json!(self.release())
            }
            "quiet start" => {
                self.quiet = true;
                return;
            }
            "the folder is not there" => {
                fs::remove_dir(&self.dir.0).unwrap();
                return;
            }
            "the folder is there" => return fs::create_dir(&self.dir.0).unwrap(),
            // files.rs has a disk that is really full
            "the disk is full" => return fake::allocate([Some(Errno::NOSPC)]),
            "the disk has space" => return fake::allocate([]),
            "recheckSharedFiles" => {
                self.results.clear();
                self.screen.ensure();
                let was_on = self.filter.on();
                let live = self.screen.recheck() | self.filter.recheck();
                self.old_off = was_on && !self.filter.on();
                self.mirror.recheck();
                self.results.push(u32::from(live).into());
                json!(self.screen.connected())
            }
            // display.go, osdWorker: the picture is drawn in push-draw's tests
            "message" => {
                self.screen.ensure();
                self.under.get_or_insert(self.screen.mode());
                self.screen.write(&new_frame()).unwrap();
                return self.screen.set_mode(2).unwrap();
            }
            "takeDisplay" => {
                if self.screen.mode() != 2 {
                    self.screen.write(&new_frame()).unwrap();
                    self.screen.set_mode(2).unwrap();
                }
                return;
            }
            _ => panic!("{}: unknown: {what}", self.name),
        };
        self.results.push(r);
    }

    fn step(&mut self, a: &[Value]) {
        self.compare();
        self.steps += 1;
        let mut got = std::mem::take(&mut self.results);
        if self.name.starts_with("messages") {
            got = vec![self.screen.mode().into(), self.screen.frame_seq().into()];
        } else if self.name.starts_with("fallocate") {
            got.push(fake::allocated().into());
        } else if self.name == "make" && a.len() == 3 && a[1].is_array() {
            let p = self.filter.pass();
            let low: Vec<u32> = (0..88).filter(|n| p.ccs >> n & 1 == 1).collect();
            got = vec![json!(low), p.pads.into()];
        } else if a.len() == 2 && self.name.starts_with("midiflt") {
            got.truncate(1);
        } else if a.len() == 2 && self.name.starts_with("midipass") {
            got.remove(0);
        } else if a.len() == 1 && self.name == "make" {
            got.clear(); // was compared before the step
        }
        assert_eq!(got, a[1..], "{}: {}", self.name, a[0]);
    }

    fn now(&self) -> Vec<Value> {
        if self.name.starts_with("mirror/") {
            let mut f = new_frame();
            let seq = self.mirror.read(&mut f);
            return vec![
                self.mirror.connected().into(),
                self.mirror.seq().into(),
                seq.unwrap_or(0).into(),
                seq.is_some().into(),
                hash(&f[..]),
            ];
        }
        vec![
            self.screen.connected().into(),
            self.screen.mode().into(),
            self.screen.frame_seq().into(),
        ]
    }

    /// The file as the lines describe it.
    fn file(&self, want: &[Value]) {
        let manager = want[0].is_string();
        let name = match () {
            () if manager => str(&want[0]),
            () => self.name.split('/').next().unwrap(),
        };
        let path = self.path(name);
        let got = match (fs::metadata(&path), manager) {
            (Err(_), true) => vec![json!(name), Value::Null],
            (Err(_), false) => vec![Value::Null],
            (Ok(st), _) => {
                let (b, mode) = (fs::read(&path).unwrap(), st.mode() & 0o777);
                if manager {
                    // the owner can only be set by root
                    let (u, g) = match self.root {
                        true => (st.uid().into(), st.gid().into()),
                        false => (want[3].clone(), want[4].clone()),
                    };
                    let b = hex(&b[..b.len().min(64)]);
                    vec![name.into(), st.len().into(), mode.into(), u, g, b.into()]
                } else {
                    let start = hex(&b[..b.len().min(16)]);
                    vec![b.len().into(), mode.into(), start.into(), hash(&b)]
                }
            }
        };
        assert_eq!(got, want, "{}, step {}", self.name, self.steps);
    }

    fn put(&mut self, a: &[Value]) {
        let (first, last) = (unhex(&a[2]), unhex(&a[4]));
        let mut b = first;
        for i in b.len()..int(&a[1]) - last.len() {
            b.push(a[3].as_u64().map_or(0, |fill| (i as u64 * 3 + fill) as u8));
        }
        b.extend(last);
        let new = self.path("new");
        fs::write(&new, b).unwrap();
        fs::set_permissions(&new, fs::Permissions::from_mode(0o644)).unwrap();
        fs::rename(new, self.path(str(&a[0]))).unwrap();
        self.look();
    }

    fn line(&mut self, l: &[Value]) {
        let a = &l[1..];
        match str(&l[0]) {
            "do" => {
                self.compare();
                self.act(str(&a[0]), &a[1..]);
            }
            "put" => self.put(a),
            "folder" => {
                let mode = fs::Permissions::from_mode(int(&a[0]) as u32);
                fs::set_permissions(&self.dir.0, mode).unwrap();
                if self.root {
                    let (u, g) = (int(&a[1]) as u32, int(&a[2]) as u32);
                    std::os::unix::fs::chown(&self.dir.0, Some(u), Some(g)).unwrap();
                }
            }
            "plan" => {
                assert_eq!(a[0], "fallocate");
                fake::allocate(a[1].as_array().unwrap().iter().map(error));
            }
            "store" | "map" | "fallocate" | "connected" => self.want.push(json!(l)),
            "releaseSurface" => assert_eq!(self.results.pop().unwrap(), a[0]),
            "complete" => self.screen.set_mode(self.under.take().unwrap()).unwrap(),
            "canvas" | "pixels" | "end" => assert!(self.name.starts_with("messages")),
            "step" => self.step(a),
            "now" => assert_eq!(self.now(), a, "{}, step {}", self.name, self.steps),
            "file" => self.file(a),
            other => panic!("{}: unknown line {other}", self.name),
        }
    }
}

/// Stores of one moment without what does not count: parts of one store joined, and a byte that is
/// written a second time (Go empties a pass list, then sets its bits; the hook can see the hole).
fn whole(all: &[Value]) -> Vec<Value> {
    let mut out: Vec<Value> = vec![];
    for l in all {
        if l[0] == "store" {
            let (at, end) = (int(&l[2]), int(&l[2]) + int(&l[3]));
            if out.iter().any(|o| {
                o[0] == "store"
                    && o[1] == l[1]
                    && int(&o[2]) <= at
                    && int(&o[2]) + int(&o[3]) >= end
            }) {
                continue;
            }
            if let Some(o) = out.last_mut()
                && o[0] == "store"
                && o[1] == l[1]
                && int(&o[2]) + int(&o[3]) == at
            {
                o[3] = (end - int(&o[2])).into();
                continue;
            }
        }
        out.push(l.clone());
    }
    out
}

fn replay(name: &str) -> (usize, usize) {
    let (mut cases, mut steps) = (0, 0);
    let all = recording(name);
    for case in all.chunk_by(|_, l| l[0] != "case") {
        let name = str(&case[0][1]);
        if NOT_HERE.contains(&name) {
            println!("not replayed: {name}");
            continue;
        }
        let mut c = Case::new(name);
        for l in &case[1..] {
            c.line(l);
        }
        c.compare();
        assert!(c.steps > 0, "{name}: no step");
        cases += 1;
        steps += c.steps;
    }
    println!("{name}: {cases} cases, {steps} steps");
    (cases, steps)
}

#[test]
fn hook_files() {
    assert_eq!(replay("files.txt"), (24, 66));
}

#[test]
fn filter_files() {
    assert_eq!(replay("manager_files.txt"), (20, 46));
}
