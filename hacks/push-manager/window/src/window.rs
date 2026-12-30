//! Start, limits and the loop.

use crate::compare::Base;
use crate::compose::Compositor;
use crate::link::{Link, Message, keep};
use crate::plugin::{Plugin, Room};
use crate::screen::Screen;
use rustix::event::{PollFd, PollFlags, poll};
use rustix::io::Errno;
use rustix::process::{Pid, Resource, Rlimit, Signal};
use rustix::thread::CpuSet;
use std::collections::BTreeSet;
use std::error::Error;
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::time::{Duration, Instant};

const NICE: i32 = 15;
const ALIVE: Duration = Duration::from_secs(2);
const AGAIN: &str = "PLUGIN_WINDOW_AGAIN";
/// Of a preset.
const PRESET: u64 = 64 << 20;
/// With a link: how often we look for a held knob.
const LOOK: Duration = Duration::from_millis(20);
/// A hand that nobody has taken away: the page is gone.
const HOLD: Duration = Duration::from_secs(60);
/// After the last touch: did more than parameters change?
const REST: Duration = Duration::from_millis(400);
/// A plugin is not quiet right after the start.
const SETTLE: Duration = Duration::from_millis(700);

type Done<T = ()> = Result<T, Box<dyn Error>>;

pub fn main(args: &[OsString]) -> Done {
    if args.first().is_some_and(|a| a == "--page") {
        return page(args.last().filter(|_| args.len() > 1));
    }
    be_small();
    if args.first().is_some_and(|a| a == "--run") {
        let (program, args) = args[1..].split_first().ok_or("which program?")?;
        return Err(Command::new(program).args(args).exec().into());
    }
    if args.first().is_some_and(|a| a == "--watch") {
        return watch();
    }
    let (mut link, mut class, mut room, mut windows) = (None, None, None, false);
    let mut push = None;
    let (bundle, rest) = args.split_first().ok_or("which plugin?")?;
    for pair in rest.chunks(2) {
        match (pair[0].to_str(), pair.get(1)) {
            (Some("--link"), Some(path)) => link = Some(PathBuf::from(path)),
            (Some("--room"), Some(text)) => room = text.to_str().and_then(read_room),
            (Some("--kind"), Some(kind)) => windows = kind == "windows",
            (Some("--push"), Some(file)) => push = Some(PathBuf::from(file)),
            (Some("--class"), Some(hex)) => {
                class = Some(read_class(hex.to_str()).ok_or("bad class")?)
            }
            _ => return Err("not known, see main.rs".into()),
        }
    }
    // ours alone: a plugin may print what it likes
    let mut out = File::from(rustix::io::dup(io::stdout())?);
    rustix::stdio::dup2_stdout(io::stderr())?;

    let link = link.map(|path| Link::open(&path)).transpose()?;
    if let Some(file) = push {
        let ended = on_push(Path::new(bundle), link, &file, windows, &mut out);
        if let Err(e) = &ended {
            eprintln!("{e}");
        }
        std::process::exit(i32::from(ended.is_err()))
    }
    let screen = Rc::new(Screen::open().map_err(|e| format!("no screen: {e}"))?);
    // a plugin that plays in Live shows its own window: no second copy. not one of Windows whose window is
    // a web page: in Live nothing stands where it looks for the browser, its window stays white there
    let scale = room.as_ref().map_or(1.0, |room| room.scale as f32);
    let mut link = link;
    let own = match &mut link {
        Some((link, ..)) if !(windows && is_web(Path::new(bundle))) => {
            crate::mirror::ask(link, scale)?
        }
        _ => None,
    };
    if let Some(view) = own {
        let (link, ..) = link.take().ok_or("no link")?;
        let name = Path::new(bundle).file_stem().unwrap_or_default();
        let name = name.to_string_lossy().replace(char::is_control, " ");
        let mut input = File::from(rustix::io::dup(io::stdin())?);
        let ended = crate::mirror::run(link, view, &screen, &name, &mut input, &mut out);
        if let Err(e) = &ended {
            eprintln!("{e}");
        }
        std::process::exit(i32::from(ended.is_err()))
    }
    // before the plugin: a toolkit asks for the compositor when it makes its window
    screen.black_ground();
    let _compositor = Compositor::start();
    let mut plugin = Plugin::load(&program(Path::new(bundle))?, class, screen.clone())?;
    plugin.windows = windows;
    let link = link.map(|(link, state, controller)| {
        plugin.link(&state, &controller);
        link
    });
    let (width, height) = plugin.show(room)?;
    // JUCE reads the size of the screen once, when it loads, and keeps its menus inside, but it forgets
    // our scale there. So such a plugin starts a second time, on a screen of its size without scale
    if plugin.scaled.get() && std::env::var_os(AGAIN).is_none() {
        screen.resize(plugin.natural.0, plugin.natural.1);
        rustix::stdio::dup2_stdout(&out)?;
        let program = std::env::current_exe()?;
        return Err(Command::new(program)
            .args(args)
            .env(AGAIN, "1")
            .exec()
            .into());
    }
    screen.focus();
    let name = plugin.name.replace(char::is_control, " ");
    writeln!(out, "class {}", plugin.class_id())?;
    writeln!(out, "open {width} {height} {name}")?;

    // not Stdin: it keeps what it has read, and then nothing wakes us
    let mut input = File::from(rustix::io::dup(io::stdin())?);
    let ended = turn(&mut plugin, &*screen, &mut input, link, &mut out);
    plugin.close();
    // no destructors: threads of the plugin may still run
    if let Err(e) = &ended {
        eprintln!("{e}");
    }
    std::process::exit(i32::from(ended.is_err()))
}

/// For the screen of the Push: the window of the plugin that plays in Live, or none. Never a second copy,
/// and no screen of ours. Why not, for Push Manager, in a line: `cannot web`, `cannot old`.
fn on_push(
    bundle: &Path,
    link: Option<(Link, Vec<u8>, Vec<u8>)>,
    file: &Path,
    windows: bool,
    out: &mut File,
) -> Done {
    let (mut link, ..) = link.ok_or("no link")?;
    // not with our parent, as be_small has it: an end under a menu of the plugin can hold Live's copy of
    // it. Push Manager's end is the end of our input, and then we go when nothing lies over the window
    let _ = rustix::process::set_parent_process_death_signal(None);
    // made by Push Manager, for us to write
    let file = File::options()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(file)?;
    // in Live nothing stands where such a window looks for its browser: it stays white there
    if windows && is_web(bundle) {
        writeln!(out, "cannot web")?;
        return Err("its window is a web page".into());
    }
    let Some(view) = crate::mirror::ask(&mut link, 1.0)? else {
        writeln!(out, "cannot old")?;
        return Err("the link in Live has no windows".into());
    };
    let name = bundle.file_stem().unwrap_or_default();
    let name = name.to_string_lossy().replace(char::is_control, " ");
    let mut input = File::from(rustix::io::dup(io::stdin())?);
    crate::mirror::push::run(link, view, (&name, windows), &file, &mut input, out)
}

/// Push Manager shows it to the user. `gio open ADDRESS`: the last one is it. Nothing here says the
/// address: it can hold a secret.
fn page(address: Option<&OsString>) -> Done {
    let address = address.and_then(|a| a.to_str()).ok_or("which page?")?;
    let web = |start: &str| {
        let head = address.get(..start.len());
        head.is_some_and(|head| head.eq_ignore_ascii_case(start))
    };
    if !web("https://") && !web("http://") {
        return Err("only web pages".into());
    }
    let to = std::env::var_os("PUSH_HACK_PAGES").ok_or("no Push Manager")?;
    UnixStream::connect(to)?.write_all(address.as_bytes())?;
    Ok(())
}

/// In a Windows plugin's files: it asks for Microsoft's WebView2. As text of 1 byte or 2 a letter.
const WEB: &[u8] = b"WebView2";
/// Of a bundle's files that we read.
const WINDOWS: &str = "Contents/x86_64-win";

/// Cannot be read: yes, the second copy shows every kind of window.
fn is_web(bundle: &Path) -> bool {
    let Ok(files) = std::fs::read_dir(bundle.join(WINDOWS)) else {
        return true;
    };
    files.into_iter().any(|file| match file {
        Ok(file) if file.path().is_file() => {
            File::open(file.path()).map_or(true, |file| has_mark(file, WEB).unwrap_or(true))
        }
        Ok(_) => false,
        Err(_) => true,
    })
}

/// `mark` is in what `from` gives, with or without a zero byte after each letter.
fn has_mark(mut from: impl Read, mark: &[u8]) -> io::Result<bool> {
    let wide: Vec<u8> = mark.iter().flat_map(|b| [*b, 0]).collect();
    let found = |data: &[u8], mark: &[u8]| data.windows(mark.len()).any(|part| part == mark);
    // the end of the last piece comes again: a mark can lie over the border
    let (mut data, keep) = (vec![0; 1 << 20], wide.len() - 1);
    let mut filled = 0;
    loop {
        let got = from.read(&mut data[filled..])?;
        if got == 0 {
            return Ok(false);
        }
        filled += got;
        if found(&data[..filled], mark) || found(&data[..filled], &wide) {
            return Ok(true);
        }
        let from = filled.saturating_sub(keep);
        data.copy_within(from..filled, 0);
        filled -= from;
    }
}

/// The windows are of another program, that Push Manager runs. Until the end of the input or the screen.
fn watch() -> Done {
    let screen = Screen::open().map_err(|e| format!("no screen: {e}"))?;
    let (width, height) = screen.see_windows()?;
    screen.black_ground();
    let _compositor = Compositor::start();
    let (mut out, input) = (io::stdout(), io::stdin());
    writeln!(out, "open {width} {height} ")?;
    let mut alive = Instant::now();
    loop {
        let mut fds = [
            PollFd::new(&input, PollFlags::IN),
            PollFd::from_borrowed_fd(screen.fd(), PollFlags::IN),
        ];
        let most = ALIVE.try_into()?;
        match poll(&mut fds, Some(&most)) {
            Err(Errno::INTR) => continue,
            done => done?,
        };
        if !fds[0].revents().is_empty() && io::stdin().read(&mut [0; 256])? == 0 {
            return Ok(());
        }
        screen.events()?;
        if alive.elapsed() >= ALIVE {
            alive = Instant::now();
            writeln!(out, "alive")?;
        }
    }
}

/// Live comes first, in all. A child that we become keeps it.
fn be_small() {
    let _ = rustix::process::setpriority_process(None, NICE);
    // Many plugins start their threads in the normal class, and the kernel refuses that to an idle one
    // without this limit (run.rs in the daemon sets it). Then the plugin never draws.
    let back = rustix::process::getrlimit(Resource::Nice).current;
    if back.is_none_or(|most| most >= 20 - NICE as u64) {
        crate::plugin::be_idle();
    }
    let _ = rustix::process::set_parent_process_death_signal(Some(Signal::KILL));
    let _ = fs::write("/proc/self/oom_score_adj", "1000");
    let none = Rlimit {
        current: Some(0),
        maximum: Some(0),
    };
    let _ = rustix::process::setrlimit(Resource::Core, none);
    // the last processor: with the screen's program on the same one, one thread is all we take
    let us: Option<Pid> = None;
    if let Ok(may) = rustix::thread::sched_getaffinity(us)
        && let Some(last) = (0..CpuSet::MAX_CPU).rev().find(|n| may.is_set(*n))
    {
        let mut one = CpuSet::new();
        one.set(last);
        let _ = rustix::thread::sched_setaffinity(us, &one);
    }
}

/// None: it is gone, or too large.
fn read_preset(path: &Path) -> Option<Vec<u8>> {
    let mut state = Vec::new();
    let file = File::open(path).ok()?;
    file.take(PRESET + 1).read_to_end(&mut state).ok()?;
    (!state.is_empty() && state.len() as u64 <= PRESET).then_some(state)
}

/// "2560 1464 2.000"
fn read_room(text: &str) -> Option<Room> {
    let all: Vec<f64> = text.split(' ').filter_map(|n| n.parse().ok()).collect();
    let [width, height, scale] = all[..] else {
        return None;
    };
    Some(Room {
        width,
        height,
        scale,
    })
}

fn read_class(hex: Option<&str>) -> Option<[u8; 16]> {
    let hex = hex.filter(|h| h.len() == 32 && h.is_ascii())?;
    let mut class = [0; 16];
    for (i, byte) in class.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(class)
}

/// The library in a bundle: with the bundle's name, else the only one.
fn program(bundle: &Path) -> Done<PathBuf> {
    if bundle.is_file() {
        return Ok(bundle.into());
    }
    let folder = bundle.join("Contents/x86_64-linux");
    let mut name = bundle.file_stem().unwrap_or_default().to_os_string();
    name.push(".so");
    let named = folder.join(name);
    if named.is_file() {
        return Ok(named);
    }
    let all = fs::read_dir(&folder).map_err(|_| "this is no plugin for Linux")?;
    let mut all = all
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "so"));
    match (all.next(), all.next()) {
        (Some(only), None) => Ok(only),
        _ => Err("this plugin has no program with its name".into()),
    }
}

/// The plugin, as the loop needs it.
pub trait Sound {
    /// Waits for `fds` or for `most`, and lets the plugin work.
    fn wait(&self, fds: &[BorrowedFd], most: Duration) -> Vec<bool>;
    /// What its knobs have reported since the last call.
    fn edits(&self) -> Vec<Message>;
    fn change(&self, id: u32, value: f64);
    fn turn(&self, id: u32, value: f64);
    fn take(&mut self, state: &[u8]);
    fn take_hidden(&mut self, state: &[u8]);
    fn show_values(&self);
    fn run(&mut self);
    fn states(&self) -> (Vec<u8>, Vec<u8>);
    fn fit(&self, room: Room);
}

impl Sound for Plugin {
    fn wait(&self, fds: &[BorrowedFd], most: Duration) -> Vec<bool> {
        self.wait(fds, most)
    }
    fn edits(&self) -> Vec<Message> {
        self.edits()
    }
    fn change(&self, id: u32, value: f64) {
        self.change(id, value)
    }
    fn turn(&self, id: u32, value: f64) {
        self.turn(id, value)
    }
    fn take(&mut self, state: &[u8]) {
        self.take(state)
    }
    fn take_hidden(&mut self, state: &[u8]) {
        self.take_hidden(state)
    }
    fn show_values(&self) {
        self.show_values()
    }
    fn run(&mut self) {
        self.run()
    }
    fn states(&self) -> (Vec<u8>, Vec<u8>) {
        self.states()
    }
    fn fit(&self, room: Room) {
        self.fit(room)
    }
}

/// Mouse and keyboard.
pub trait Hands {
    fn fd(&self) -> BorrowedFd<'_>;
    fn events(&self) -> Done;
    fn pressed(&self) -> bool;
    fn down(&self) -> Done<bool>;
}

impl Hands for Screen {
    fn fd(&self) -> BorrowedFd<'_> {
        self.fd()
    }
    fn events(&self) -> Done {
        self.events()
    }
    fn pressed(&self) -> bool {
        self.pressed()
    }
    fn down(&self) -> Done<bool> {
        self.down()
    }
}

/// What may go to Live. A plugin also reports its knobs when it takes a state in, at once or later: that
/// would turn knobs back in Live, or end their automation. So nothing goes before the user has pressed
/// something since the last state.
#[derive(Default)]
struct Gate {
    open: bool,
    /// Begun in Live, and not ended.
    held: BTreeSet<u32>,
}

impl Gate {
    fn pass(&mut self, edits: Vec<Message>) -> Vec<Message> {
        if !self.open {
            return Vec::new();
        }
        for edit in &edits {
            match edit {
                Message::Begin(id) => _ = self.held.insert(*id),
                Message::End(id) => _ = self.held.remove(id),
                _ => {}
            }
        }
        edits
    }

    /// Gives the ends of the knobs that are held: theirs would not pass.
    fn close(&mut self) -> Vec<Message> {
        self.open = false;
        std::mem::take(&mut self.held)
            .into_iter()
            .map(Message::End)
            .collect()
    }
}

/// Until the end of `input`, of the screen or of the link.
fn turn(
    plugin: &mut impl Sound,
    screen: &impl Hands,
    input: &mut (impl Read + AsFd),
    mut link: Option<Link>,
    out: &mut File,
) -> Done {
    let mut settles = Instant::now(); // the plugin takes a sound in, and that can need a while
    let mut alive = Instant::now();
    let mut said = String::new();
    // the file for the next state that comes
    let mut keeps: Option<String> = None;
    // touched: something may have changed since `base`
    let (mut base, mut touched) = (None::<Base>, None::<Instant>);
    let mut gate = Gate::default();
    let mut manual = false;
    // the user's hand in a window that is a web page: the screen does not see it
    let mut hand = None::<Instant>;
    // parameters since `touched`
    let mut turned = BTreeSet::new();
    writeln!(out, "alive")?;
    loop {
        let most = if link.is_some() { LOOK } else { ALIVE / 2 };
        let mut fds = vec![screen.fd(), input.as_fd()];
        if let Some(link) = &link {
            fds.push(link.stream().as_fd());
        }
        let news = plugin.wait(&fds, most);
        drop(fds);
        if alive.elapsed() >= ALIVE {
            alive = Instant::now();
            writeln!(out, "alive")?; // nobody reads: we end
        }
        // first a question to the screen: with its answer, all presses that the plugin has seen are here
        let mut down = screen.down()?;
        screen.events()?;
        let (mut send, mut loads, mut pressed) = (false, None::<String>, false);
        if news[1] {
            let mut piece = [0; 256];
            let n = input.read(&mut piece)?;
            if n == 0 {
                return Ok(());
            }
            said.push_str(&String::from_utf8_lossy(&piece[..n]));
            while let Some(end) = said.find('\n') {
                match &said[..end] {
                    "send" => send = true,
                    "hand 1" => (hand, pressed) = (Some(Instant::now()), true),
                    "hand 0" => hand = None,
                    _ => {}
                }
                if let Some(room) = said[..end].strip_prefix("size ").and_then(read_room) {
                    plugin.fit(room);
                }
                if let Some(file) = said[..end].strip_prefix("keep ") {
                    match &mut link {
                        Some(link) => {
                            link.send(&Message::Give)?;
                            keeps = Some(file.into());
                        }
                        None => writeln!(out, "kept no")?,
                    }
                }
                loads = said[..end]
                    .strip_prefix("load ")
                    .map(String::from)
                    .or(loads);
                said.drain(..=end);
            }
        }
        hand = hand.filter(|since| since.elapsed() < HOLD);
        down |= hand.is_some();
        if let Some(state) = loads.and_then(|path| read_preset(Path::new(&path))) {
            // as a state from Live, and Live gets it too
            if let Some(link) = &mut link {
                for end in gate.close() {
                    link.send(&end)?;
                }
                link.send(&Message::State(state.clone()))?;
            }
            plugin.take(&state);
            plugin.run();
            plugin.show_values();
            plugin.edits();
            (base, touched, settles) = (None, None, Instant::now());
        }
        let edits = plugin.edits();
        let Some(link) = &mut link else { continue };
        pressed |= screen.pressed();
        gate.open |= pressed;
        if gate.open && (down || pressed) {
            touched = Some(Instant::now());
        }
        let mut changed = false;
        for edit in gate.pass(edits) {
            if let Message::Change(id, value) = edit {
                turned.insert(id);
                plugin.change(id, value);
                changed = true;
                touched = Some(Instant::now());
            }
            link.send(&edit)?;
        }
        if news[2] {
            for message in link.receive()? {
                match message {
                    Message::Change(id, value) => {
                        plugin.turn(id, value);
                        changed = true;
                    }
                    // the sound in Live now. not for the window: it can have more than Live
                    Message::State(state) if keeps.is_some() => {
                        let file = keeps.take().unwrap_or_default();
                        writeln!(out, "{}", keep(&file, &state))?;
                    }
                    Message::State(state) => {
                        for end in gate.close() {
                            link.send(&end)?;
                        }
                        plugin.take(&state);
                        changed = true;
                        base = None;
                        touched = None;
                        turned.clear();
                        settles = Instant::now();
                    }
                    _ => {}
                }
            }
            plugin.edits(); // an echo of Live's own values
        }
        if changed {
            plugin.run();
        }
        // not under the user's hand: a held knob would jump
        if base.is_none() && settles.elapsed() > SETTLE && !down {
            for end in gate.close() {
                link.send(&end)?;
            }
            plugin.run();
            plugin.show_values();
            let (window, hidden) = plugin.states();
            let new = Base::new(&window, &hidden, &plugin.states().0);
            if new.useless() && !manual {
                manual = true;
                writeln!(out, "manual")?;
            }
            base = Some(new);
        }
        let rests = touched.is_some_and(|t| t.elapsed() > REST);
        let Some(before) = &base else { continue };
        if send || rests && !down {
            touched = None;
            let turned = std::mem::take(&mut turned).len();
            plugin.run();
            let (window, mut hidden) = plugin.states();
            let is_more = match manual {
                true => before.is_more(&window, turned),
                false => !before.same(&window, &hidden),
            };
            if send || is_more {
                link.send(&Message::State(window.clone()))?;
                plugin.take_hidden(&window);
                hidden = plugin.states().1;
            }
            let again = plugin.states().0;
            base = Some(Base::new(&window, &hidden, &again));
        }
    }
}

#[cfg(test)]
mod tests;
