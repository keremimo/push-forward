//! Devices that Live has open. The plugin asks for one over a socket, a line of JSON each. Then each block of sound goes
//! through shared memory: the plugin writes its half, counts up and wakes us, and waits half a block at most.

use crate::block::{Block, MAGIC, Tally, VERSION, at};
use crate::class::Class;
use crate::sys::{self, Shared};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::fs::{self, Permissions};
use std::hash::{BuildHasher, RandomState};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::*};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

/// The plugin looks for a sign of us, and gives up after 2 seconds without one.
const SIGN: Duration = Duration::from_millis(200);
/// A state can have sounds in it.
const LINE: u64 = 64 << 20;
/// Blocks of 128 frames in about a second.
const SECOND: u64 = 344;

/// Makes the devices of your add-on.
pub trait Provider: Send + Sync + 'static {
    /// Live loaded one of `class`, or opened a Set with one. Not in the thread of the sound: this may take a while.
    fn open(&self, class: &Class) -> io::Result<(Box<dyn Sound>, Box<dyn State>)>;
}

/// The half that makes the sound, in a thread of its own that goes before all normal ones.
pub trait Sound: Send {
    /// Never wait in here, take no memory, print nothing, open nothing: Live waits for half a block, then it plays
    /// silence.
    fn process(&mut self, block: &mut Block);
}

/// The half that Live saves in the Set. It is called in other threads than the sound: share numbers as atomics, and give
/// bigger things over with a channel, or a lock that the sound only tries (`try_lock`).
///
/// The plugin does not wait for ever: 2 s for `save`, then Live keeps the state from before. 3 s for `load`, 20 s for
/// [`Provider::open`]: after that it takes the device for dead and asks for a new one. So load big files in a thread.
pub trait State: Send {
    fn save(&mut self) -> String;
    /// What `save` gave once, maybe another version of you. The error goes into the add-on's log: Live has no place for it.
    fn load(&mut self, state: &str) -> Result<(), String>;
}

fn lock<T: ?Sized>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Default)]
struct Counts {
    blocks: AtomicU64,
    notes_in: AtomicU64,
    notes_out: AtomicU64,
    /// Bits of an f32.
    loud_in: AtomicU32,
    loud_out: AtomicU32,
}

impl Counts {
    fn add(&self, t: &Tally) {
        let first = self.blocks.fetch_add(1, Relaxed).is_multiple_of(SECOND);
        self.notes_in.fetch_add(t.notes_in, Relaxed);
        self.notes_out.fetch_add(t.notes_out, Relaxed);
        for (most, now) in [(&self.loud_in, t.loud_in), (&self.loud_out, t.loud_out)] {
            let was = if first {
                0.
            } else {
                f32::from_bits(most.load(Relaxed))
            };
            most.store(was.max(now).to_bits(), Relaxed);
        }
    }
}

struct Device {
    class: Arc<Class>,
    mem: Shared,
    path: PathBuf,
    state: Mutex<Box<dyn State>>,
    quit: AtomicBool,
    counts: Counts,
}

impl Device {
    fn word(&self, at: usize) -> &AtomicU32 {
        &self.mem.words()[at]
    }

    /// Answers each block until `quit`. `last`: the count that is answered.
    fn play(&self, mut last: u32, sound: &mut dyn Sound) {
        let mut block = Block::new(&self.class, 0);
        while !self.quit.load(Relaxed) {
            let now = self.word(at::REQ).load(Acquire);
            if now == last {
                sys::wait(self.word(at::REQ), now, SIGN);
                self.word(at::ALIVE).fetch_add(1, Relaxed);
                continue;
            }
            last = now;
            block.read(self.mem.words());
            sound.process(&mut block);
            self.counts.add(&block.write(self.mem.words()));
            self.word(at::DONE).store(now, Release);
            sys::wake(self.word(at::DONE));
        }
    }
}

struct Open {
    device: Arc<Device>,
    thread: JoinHandle<()>,
}

struct Inside {
    provider: Box<dyn Provider>,
    classes: HashMap<String, Arc<Class>>,
    /// Shared memory: this, then a number.
    prefix: PathBuf,
    socket: PathBuf,
    priority: i32,
    open: Mutex<BTreeMap<u32, Open>>,
    next: AtomicU32,
    quit: AtomicBool,
}

/// Drop it, and all devices are gone.
pub struct Server(Arc<Inside>);

/// `memory`: the folder for shared memory.
pub(crate) fn serve(
    id: &str,
    socket: &Path,
    memory: &Path,
    priority: i32,
    classes: Vec<Class>,
    provider: impl Provider,
) -> io::Result<Server> {
    let prefix = format!("{id}-dev-");
    // of an earlier life that was killed
    for f in fs::read_dir(memory)?.flatten() {
        let name = f.file_name();
        let number = name.to_str().and_then(|n| n.strip_prefix(&prefix));
        if number.is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())) {
            let _ = fs::remove_file(f.path());
        }
    }
    fs::create_dir_all(socket.parent().unwrap_or(Path::new("/")))?;
    let _ = fs::remove_file(socket);
    let listener = UnixListener::bind(socket)?;
    fs::set_permissions(socket, Permissions::from_mode(0o666))?; // Live is another user
    // Not from 1 on: a plugin that did not see yet that we started again still asks with its old number. With numbers
    // from 1 that was another device now, and one got the state of the other (2026-11-15). The plugin has it as an int
    let first = RandomState::new().hash_one(0) as u32 % (1 << 30) + 1;
    let inside = Arc::new(Inside {
        provider: Box::new(provider),
        classes: classes
            .into_iter()
            .map(|c| (c.uid.clone(), Arc::new(c)))
            .collect(),
        prefix: memory.join(prefix),
        socket: socket.into(),
        priority,
        open: Mutex::default(),
        next: AtomicU32::new(first),
        quit: AtomicBool::new(false),
    });
    let to = inside.clone();
    thread::spawn(move || {
        for s in listener.incoming() {
            if to.quit.load(Relaxed) {
                return;
            }
            let to = to.clone();
            match s {
                Ok(s) => _ = thread::spawn(move || to.talk(&s)),
                Err(e) => {
                    eprintln!("devices: {e}");
                    thread::sleep(Duration::from_millis(200));
                }
            }
        }
    });
    Ok(Server(inside))
}

impl Inside {
    fn create(&self, uid: &str) -> Result<(u32, PathBuf), String> {
        let class = self
            .classes
            .get(uid)
            .ok_or_else(|| format!("unknown class {uid}"))?;
        let (mut sound, state) = self.provider.open(class).map_err(|e| e.to_string())?;
        let id = self.next.fetch_add(1, Relaxed);
        let mut path = self.prefix.clone().into_os_string();
        path.push(id.to_string());
        let path = PathBuf::from(path);
        let mem =
            Shared::create(&path, at::SIZE * 4).map_err(|e| format!("{}: {e}", path.display()))?;
        let device = Arc::new(Device {
            class: class.clone(),
            mem,
            path: path.clone(),
            state: Mutex::new(state),
            quit: AtomicBool::new(false),
            counts: Counts::default(),
        });
        device.word(at::MAGIC).store(MAGIC, Relaxed);
        device.word(at::VERSION).store(VERSION, Relaxed);
        // Before the plugin hears of the memory: its first block can come before the thread runs, and was taken for one
        // that is answered
        let last = device.word(at::REQ).load(Relaxed);
        let (d, priority) = (device.clone(), self.priority);
        let thread = thread::Builder::new()
            .name(format!("device {id}"))
            .spawn(move || {
                if let Err(e) = sys::realtime(priority) {
                    eprintln!("devices: {id} runs as a normal thread: {e}");
                }
                d.play(last, &mut *sound);
            });
        let thread = thread.map_err(|e| {
            let _ = fs::remove_file(&path);
            e.to_string()
        })?;
        lock(&self.open).insert(id, Open { device, thread });
        eprintln!("devices: {id} {}", class.name);
        if self.quit.load(Relaxed) {
            self.destroy(id);
        }
        Ok((id, path))
    }

    fn destroy(&self, id: u32) {
        let Some(Open { device, thread }) = lock(&self.open).remove(&id) else {
            return;
        };
        device.quit.store(true, Relaxed);
        sys::wake(device.word(at::REQ));
        let end = thread.join();
        let _ = fs::remove_file(&device.path);
        let how = if end.is_err() {
            "had crashed"
        } else {
            "closed"
        };
        eprintln!("devices: {id} {} {how}", device.class.name);
    }

    /// With one plugin. Live has a connection for each device, and when it ends (Live quits or crashes), the device goes.
    fn talk(&self, s: &UnixStream) {
        let mut ours = vec![];
        let mut r = BufReader::new(s);
        let mut line = vec![];
        loop {
            line.clear();
            match r.by_ref().take(LINE).read_until(b'\n', &mut line) {
                Ok(1..) if line.ends_with(b"\n") => {}
                _ => break,
            }
            let answer = match serde_json::from_slice(&line) {
                // A bug in the add-on. Without this the thread ends and leaves its devices, and the plugin comes back
                // for a new one, each time
                Ok(v) => catch_unwind(AssertUnwindSafe(|| self.answer(&v, &mut ours)))
                    .unwrap_or_else(|_| Err("the add-on has a bug".into())),
                Err(_) => Err("bad request".into()),
            };
            let answer = match answer {
                Ok(mut v) => {
                    v["ok"] = json!(true);
                    v
                }
                Err(e) => json!({"ok": false, "error": e}),
            };
            let mut w = s;
            if w.write_all(format!("{answer}\n").as_bytes()).is_err() {
                break;
            }
        }
        for id in ours {
            self.destroy(id);
        }
    }

    fn answer(&self, v: &Value, ours: &mut Vec<u32>) -> Result<Value, String> {
        let text = |key: &str| v[key].as_str().unwrap_or_default();
        let id = v["id"]
            .as_u64()
            .and_then(|id| u32::try_from(id).ok())
            .unwrap_or(0);
        // everyone may look, for tests and tools. Only the plugin that has it may change it
        let device = |any: bool| {
            let device = lock(&self.open).get(&id).map(|o| o.device.clone());
            device
                .filter(|_| any || ours.contains(&id))
                .ok_or("no such device")
        };
        match text("op") {
            "create" => {
                let (id, path) = self.create(text("uid"))?;
                ours.push(id);
                Ok(json!({"id": id, "shm": path}))
            }
            "destroy" => {
                if let Some(i) = ours.iter().position(|&o| o == id) {
                    ours.swap_remove(i);
                    self.destroy(id);
                }
                Ok(json!({}))
            }
            "get_state" => {
                let state = lock(&device(true)?.state).save();
                Ok(json!({"state": state}))
            }
            "set_state" => {
                let device = device(false)?;
                lock(&device.state)
                    .load(text("state"))
                    .inspect_err(|e| eprintln!("devices: {id} {}: {e}", device.class.name))?;
                Ok(json!({}))
            }
            op => Err(format!("unknown op {op}")),
        }
    }
}

impl Server {
    /// The devices that Live has open, as a list: `id`, `name`, `kind`, `ref` (your name for it), `blocks`, `notes_in`,
    /// `notes_out`, `in_peak` and `out_peak` of about the last second, and `late`: blocks that Live did not wait for.
    pub fn devices(&self) -> Value {
        let open = lock(&self.0.open);
        let all = open.iter().map(|(id, Open { device: d, .. })| {
            let (n, loud) = (&d.counts, |v: &AtomicU32| f32::from_bits(v.load(Relaxed)));
            json!({
                "id": id, "name": d.class.name, "kind": d.class.kind.name(), "ref": d.class.id,
                "blocks": n.blocks.load(Relaxed), "late": d.word(at::LATE).load(Relaxed),
                "notes_in": n.notes_in.load(Relaxed), "notes_out": n.notes_out.load(Relaxed),
                "in_peak": loud(&n.loud_in), "out_peak": loud(&n.loud_out),
            })
        });
        all.collect()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.0.quit.store(true, Relaxed);
        let _ = UnixStream::connect(&self.0.socket); // the thread that waits for plugins sees it
        let _ = fs::remove_file(&self.0.socket);
        let all: Vec<_> = lock(&self.0.open).keys().copied().collect();
        for id in all {
            self.0.destroy(id);
        }
    }
}
