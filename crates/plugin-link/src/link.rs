//! the link of one device to its window. a thread that sleeps until a window comes.

use crate::com::{Com, ComponentV, ControllerV};
use crate::lock;
use crate::presets::{ID, Presets};
use crate::real::{Device, Host, has, thread};
use crate::wire::{Ask, Edits, Inbox, change, message};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::Errno;
use rustix::net::{RecvFlags, SendFlags, recv, send};
use std::collections::HashSet;
use std::fmt::Write as _;
use std::fs::{self, DirBuilder, Permissions};
use std::io::{self, Read};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::thread::{JoinHandle, sleep};
use std::time::{Duration, Instant};

/// with a window: so often we look for values that Live has changed
const LOOK: Duration = Duration::from_millis(8);
/// the window does not read: close it
const SEND: Duration = Duration::from_millis(300);
/// Live deletes the device, and our call into Live hangs: do not wait longer
const END: Duration = Duration::from_secs(3);
/// after a whole state. some plugins take it in only in the next audio block, or later
const AGAIN: [Duration; 4] = [
    Duration::from_millis(60),
    Duration::from_millis(250),
    Duration::from_millis(1000),
    Duration::from_millis(3000),
];
/// the Preset knob stands still: now its sound goes in. a turn passes many sounds
const REST: Duration = Duration::from_millis(120);
/// a knob is held: ask later
const LATER: Duration = Duration::from_millis(100);

static NEXT: AtomicUsize = AtomicUsize::new(0);
static ALL: Mutex<Vec<Weak<Link>>> = Mutex::new(Vec::new());

pub struct Link {
    /// link-PID-NO.sock
    no: usize,
    folder: PathBuf,
    /// both real objects, None after the end
    component: Mutex<Option<Com<ComponentV>>>,
    controller: Mutex<Option<Com<ControllerV>>>,
    host: Mutex<Option<Host>>,
    /// and what wakes it up
    thread: Mutex<Option<(JoinHandle<()>, UnixStream)>>,
    edits: Mutex<Edits>,
    open: AtomicBool,
    /// Live has loaded another state, the window does not know it
    loaded: AtomicBool,
    stop: AtomicBool,
    /// the list for the Preset knob
    presets: Option<Presets>,
    /// the plugin has no parameter with the number of ours
    free: OnceLock<bool>,
    /// by the Preset knob, and since when
    wanted: Mutex<Option<(usize, Instant)>>,
}

impl Link {
    pub fn new(folder: PathBuf, component: Com<ComponentV>, presets: Option<Presets>) -> Arc<Link> {
        let link = Arc::new(Link {
            no: NEXT.fetch_add(1, Ordering::Relaxed),
            folder,
            component: Mutex::new(Some(component)),
            controller: Mutex::default(),
            host: Mutex::default(),
            thread: Mutex::default(),
            edits: Mutex::default(),
            open: AtomicBool::new(false),
            loaded: AtomicBool::new(false),
            stop: AtomicBool::new(false),
            presets,
            free: OnceLock::new(),
            wanted: Mutex::default(),
        });
        let mut all = lock(&ALL);
        all.retain(|l| l.strong_count() > 0);
        all.push(Arc::downgrade(&link));
        link
    }

    /// the newest device without a controller that `fits`. Live makes the controller right after
    /// the component
    pub fn without_controller(fits: impl Fn(&Com<ComponentV>) -> bool) -> Option<Arc<Link>> {
        let all: Vec<_> = lock(&ALL).iter().filter_map(Weak::upgrade).collect();
        all.into_iter().rev().find(|l| {
            let component = lock(&l.component).clone();
            lock(&l.controller).is_none() && component.is_some_and(|c| fits(&c))
        })
    }

    pub fn set_controller(&self, controller: Com<ControllerV>) {
        lock(&self.controller).get_or_insert(controller);
    }

    /// Live gives its handler, or takes it away
    pub fn set_host(self: &Arc<Self>, host: Option<Host>) {
        let starts = host.is_some();
        let old = std::mem::replace(&mut *lock(&self.host), host);
        drop(old);
        if starts {
            self.start();
        }
    }

    /// None: no Preset knob for this device. asks the plugin once, so only after its `initialize`
    pub fn knob(&self, controller: &Com<ControllerV>) -> Option<&Presets> {
        let presets = self.presets.as_ref()?;
        self.free
            .get_or_init(|| !has(controller, ID))
            .then_some(presets)
    }

    /// Live has turned the Preset knob. the sound goes in on our thread, when the knob rests
    pub fn want(&self, index: usize) {
        let Some(presets) = &self.presets else { return };
        presets.turn(index);
        *lock(&self.wanted) = Some((index, Instant::now()));
        if let Some((_, wake)) = &*lock(&self.thread) {
            let _ = send(wake, &[1], SendFlags::DONTWAIT | SendFlags::NOSIGNAL);
        }
    }

    /// Live has changed a value
    pub fn live_set(&self, id: u32, value: f64) {
        if self.open.load(Ordering::Relaxed) {
            lock(&self.edits).live_set(id, value);
        }
    }

    /// Live has loaded a state: preset, undo, Set
    pub fn live_loaded(&self) {
        if self.open.load(Ordering::Relaxed) {
            self.loaded.store(true, Ordering::Release);
        }
    }

    fn host(&self) -> Option<Host> {
        match self.stop.load(Ordering::Acquire) {
            true => None,
            false => lock(&self.host).clone(),
        }
    }

    fn start(self: &Arc<Self>) {
        let mut place = lock(&self.thread);
        if place.is_some() || self.stop.load(Ordering::Acquire) {
            return;
        }
        let (Some(component), Some(controller)) = (
            lock(&self.component).clone(),
            lock(&self.controller).clone(),
        ) else {
            return;
        };
        let device = Device {
            component,
            controller,
        };
        let made = UnixStream::pair().and_then(|(wake, woken)| {
            let link = self.clone();
            let run = move || {
                let mut serve = Serve {
                    link: &link,
                    device: &device,
                    due: Vec::new(),
                    fresh: false,
                    seen: Vec::new(),
                };
                if let Err(e) = serve.run(&woken) {
                    eprintln!("push-link: no link to a window: {e}");
                }
                // the last reference must go on Live's thread, if it still waits
                *lock(&link.component) = Some(device.component);
                *lock(&link.controller) = Some(device.controller);
            };
            Ok((thread("push-link", run)?, wake))
        });
        match made {
            Ok(made) => *place = Some(made),
            Err(e) => eprintln!("push-link: no link to a window: {e}"),
        }
    }

    /// after this, nothing of ours calls the plugin or Live for this device. false: a call hangs. then
    /// the next `end` looks again, and waits no more
    pub fn end(&self) -> bool {
        let again = self.stop.swap(true, Ordering::AcqRel);
        let mut ended = true;
        let mut place = lock(&self.thread);
        if let Some((thread, wake)) = place.take() {
            let _ = wake.shutdown(std::net::Shutdown::Both);
            let from = Instant::now();
            while !thread.is_finished() && !again && from.elapsed() < END {
                sleep(Duration::from_millis(1));
            }
            ended = thread.is_finished();
            if ended {
                let _ = thread.join();
            } else {
                *place = Some((thread, wake));
            }
        }
        drop(place);
        let host = lock(&self.host).take();
        let both = (lock(&self.controller).take(), lock(&self.component).take());
        match ended {
            true => drop((host, both)),
            // the thread still uses them: never free them
            false => std::mem::forget((host, both)),
        }
        ended
    }
}

/// before the plugin's code goes away. false: a link still hangs in it
pub fn end_all() -> bool {
    let all: Vec<_> = lock(&ALL).iter().filter_map(Weak::upgrade).collect();
    all.iter().fold(true, |ok, link| link.end() && ok)
}

/// what the thread has
struct Serve<'a> {
    link: &'a Link,
    device: &'a Device,
    /// then the controller gets the state again
    due: Vec<Instant>,
    /// the controller has shown other values since the last whole state
    fresh: bool,
    /// values that Live was told last
    seen: Vec<(u32, u64)>,
}

/// one window
struct Window {
    stream: UnixStream,
    inbox: Inbox,
    /// a number the plugin does not have never goes to Live
    known: HashSet<u32>,
    /// then it gets the state that Live has loaded, if that is not the one it was `told`
    due: Vec<Instant>,
    told: Vec<u8>,
}

/// takes the socket's file away, however the thread ends
struct File(PathBuf);

impl Drop for File {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn listen(folder: &Path, no: usize) -> io::Result<(UnixListener, File)> {
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(folder)?;
    remove_old(folder);
    let file = File(folder.join(format!("link-{}-{no}.sock", std::process::id())));
    let _ = fs::remove_file(&file.0);
    let listener = UnixListener::bind(&file.0)?;
    fs::set_permissions(&file.0, Permissions::from_mode(0o600))?;
    listener.set_nonblocking(true)?;
    Ok((listener, file))
}

/// sockets of a Live that was killed
fn remove_old(folder: &Path) {
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let pid = name.to_str().and_then(|n| {
            n.strip_prefix("link-")?
                .split('-')
                .next()?
                .parse::<u32>()
                .ok()
        });
        if pid.is_some_and(|pid| !Path::new("/proc").join(pid.to_string()).exists()) {
            let _ = fs::remove_file(entry.path());
        }
    }
}

impl Serve<'_> {
    fn stops(&self) -> bool {
        self.link.stop.load(Ordering::Acquire)
    }

    fn run(&mut self, wake: &UnixStream) -> io::Result<()> {
        let (listener, _file) = listen(&self.link.folder, self.link.no)?;
        let mut window: Option<Window> = None;
        while !self.stops() {
            let wait = self
                .due
                .iter()
                .min()
                .map(|t| t.saturating_duration_since(Instant::now()));
            let knob = lock(&self.link.wanted).map(|(_, at)| REST.saturating_sub(at.elapsed()));
            let wait = match (wait, knob) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            };
            let wait = match (wait, &window) {
                (Some(t), Some(_)) => Some(t.min(LOOK)),
                (None, Some(_)) => Some(LOOK),
                (t, None) => t,
            };
            let ready = match &window {
                Some(w) => ready(wake, &w.stream, wait),
                None => ready(wake, &listener, wait),
            }?;
            if self.stops() {
                break;
            }
            self.settle();
            self.turn(wake);
            window = match window {
                None if ready => self.welcome(&listener),
                None => None,
                Some(w) => self.serve(w, ready),
            };
        }
        if window.is_some() {
            self.closed();
        }
        Ok(())
    }

    fn welcome(&mut self, listener: &UnixListener) -> Option<Window> {
        let (stream, _) = listener.accept().ok()?;
        stream.set_nonblocking(false).ok()?;
        stream.set_write_timeout(Some(SEND)).ok()?;
        lock(&self.link.edits).close();
        self.link.open.store(true, Ordering::Relaxed);
        let mut window = Window {
            stream,
            inbox: Inbox::default(),
            known: HashSet::new(),
            due: Vec::new(),
            told: Vec::new(),
        };
        self.link.loaded.store(false, Ordering::Relaxed); // it gets the state now
        window.learn(self.device);
        if self.give_state(&window).is_err() {
            self.closed();
            return None;
        }
        Some(window)
    }

    /// None: the window is gone
    fn serve(&mut self, mut window: Window, ready: bool) -> Option<Window> {
        match self.exchange(&mut window, ready) {
            Ok(()) => Some(window),
            Err(_) => {
                drop(window);
                self.closed();
                None
            }
        }
    }

    fn exchange(&mut self, window: &mut Window, ready: bool) -> io::Result<()> {
        let back = lock(&self.link.edits).take_back();
        for (id, value) in back {
            window.send(&change(id, value))?;
        }
        self.pass_state(window)?;
        if !ready {
            return Ok(());
        }
        let mut bytes = [0; 16 << 10];
        let n = match window.stream.read(&mut bytes) {
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => return Ok(()),
            Err(e) => return Err(e),
        };
        window
            .inbox
            .put(&bytes[..n])
            .map_err(|()| io::ErrorKind::InvalidData)?;
        while let Some(ask) = window.inbox.next() {
            if self.stops() {
                break;
            }
            self.answer(window, ask)?;
        }
        Ok(())
    }

    /// a state that Live has loaded goes to the window. asked more than once, as in `take_state`
    fn pass_state(&self, window: &mut Window) -> io::Result<()> {
        let now = Instant::now();
        if self.link.loaded.swap(false, Ordering::AcqRel) {
            window.told.clear();
            window.due = AGAIN.iter().map(|t| now + *t).collect();
        }
        if window.due.iter().all(|t| *t > now) {
            return Ok(());
        }
        window.due.retain(|t| *t > now);
        let state = self.device.state();
        if state.is_empty() || state == window.told {
            return Ok(());
        }
        window.send(&message(b'S', &state))?;
        window.told = state;
        Ok(())
    }

    fn answer(&mut self, window: &mut Window, ask: Ask) -> io::Result<()> {
        // an edit in the window: a late state must not take it back
        if !window.told.is_empty() && matches!(ask, Ask::Begin(_) | Ask::Change(..)) {
            window.due.clear();
        }
        if matches!(ask, Ask::State(_)) {
            window.due.clear();
        }
        match ask {
            Ask::Begin(id) if window.knows(id, self.device) => {
                if lock(&self.link.edits).begin(id)
                    && let Some(host) = self.link.host()
                {
                    host.begin(id);
                }
            }
            Ask::Change(id, value) if window.knows(id, self.device) => {
                self.device.set(id, value);
                if let Some(host) = self.link.host() {
                    host.change(id, value);
                }
            }
            Ask::End(id) => {
                // still held while we call: Live's echo is not for the window
                if let Some(host) = self.link.host()
                    && lock(&self.link.edits).is_held(id)
                {
                    host.end(id);
                }
                lock(&self.link.edits).end(id);
            }
            Ask::State(state) => self.take_state(&state),
            Ask::GiveState => self.give_state(window)?,
            Ask::GiveNames => {
                let mut text = String::new();
                for p in self.device.parameters() {
                    let _ = writeln!(text, "{}\t{:.6}\t{}", p.id, p.value, p.name);
                }
                window.send(&message(b'N', text.as_bytes()))?;
            }
            Ask::Begin(_) | Ask::Change(..) => {}
        }
        Ok(())
    }

    fn give_state(&self, window: &Window) -> io::Result<()> {
        window.send(&message(b'S', &self.device.state()))?;
        window.send(&message(b'K', &self.device.controller_state()))
    }

    /// a whole state goes in. some plugins only put it aside now, and have the old values until
    /// the next audio block. so the controller is asked again a few times
    fn take_state(&mut self, state: &[u8]) {
        self.seen = self.device.values();
        self.device.set_state(state);
        self.device.show_state(state);
        self.fresh = self.tell_values();
        let now = Instant::now();
        self.due = AGAIN.iter().map(|t| now + *t).collect();
    }

    /// the sound of the Preset knob goes in, as one from a window. the window gets it as one of Live
    fn turn(&mut self, wake: &UnixStream) {
        let mut woken = [0; 64];
        let _ = recv(wake, &mut woken, RecvFlags::DONTWAIT);
        let mut wanted = lock(&self.link.wanted);
        let Some((index, _)) = wanted.filter(|(_, at)| at.elapsed() >= REST) else {
            return;
        };
        *wanted = None;
        drop(wanted);
        let state = self.link.presets.as_ref().and_then(|p| p.state(index));
        if let Some(state) = state {
            self.take_state(&state);
            self.link.live_loaded();
        }
    }

    fn settle(&mut self) {
        let now = Instant::now();
        if self.due.iter().all(|t| *t > now) {
            return;
        }
        self.due.retain(|t| *t > now);
        if lock(&self.link.edits).holds() {
            self.due.push(now + LATER);
            return;
        }
        // its state now, not the one we sent: a knob can have moved since
        let state = self.device.state();
        if !state.is_empty() {
            self.device.show_state(&state);
        }
        let new = self.tell_values();
        if self.fresh && !new {
            self.due.clear(); // it has the new state, and stays so
        }
        self.fresh |= new;
    }

    /// Live reads the values again, only when there are new ones
    fn tell_values(&mut self) -> bool {
        let values = self.device.values();
        let new = values != self.seen;
        if new {
            self.seen = values;
            if let Some(host) = self.link.host() {
                host.values_changed();
            }
        }
        new
    }

    /// no edit stays open in Live
    fn closed(&mut self) {
        self.link.open.store(false, Ordering::Relaxed);
        let held = lock(&self.link.edits).close();
        for id in held {
            if let Some(host) = self.link.host() {
                host.end(id);
            }
        }
    }
}

impl Window {
    fn learn(&mut self, device: &Device) {
        self.known = device.values().into_iter().map(|(id, _)| id).collect();
    }

    fn knows(&mut self, id: u32, device: &Device) -> bool {
        if !self.known.contains(&id) {
            self.learn(device); // a plugin can get new ones
        }
        self.known.contains(&id)
    }

    fn send(&self, mut data: &[u8]) -> io::Result<()> {
        while !data.is_empty() {
            match send(&self.stream, data, SendFlags::NOSIGNAL) {
                Ok(n) => data = &data[n..],
                Err(Errno::INTR) => {}
                Err(e) => return Err(e.into()),
            }
        }
        Ok(())
    }
}

/// waits. true: something at `b`
fn ready(
    wake: &UnixStream,
    b: &impl std::os::fd::AsFd,
    wait: Option<Duration>,
) -> io::Result<bool> {
    let mut both = [
        PollFd::new(wake, PollFlags::IN),
        PollFd::new(b, PollFlags::IN),
    ];
    let wait = wait.and_then(|t| Timespec::try_from(t).ok());
    match poll(&mut both, wait.as_ref()) {
        Ok(_) | Err(Errno::INTR) => Ok(!both[1].revents().is_empty()),
        Err(e) => Err(e.into()),
    }
}
