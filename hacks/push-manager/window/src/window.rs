//! Start, limits and the loop.

use crate::compare::Base;
use crate::link::{Link, Message};
use crate::plugin::{Plugin, Room};
use crate::screen::Screen;
use rustix::process::{Pid, Resource, Rlimit, Signal};
use rustix::thread::CpuSet;
use std::error::Error;
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::time::{Duration, Instant};

const NICE: i32 = 15;
const ALIVE: Duration = Duration::from_secs(2);
const AGAIN: &str = "PLUGIN_WINDOW_AGAIN";
/// With a link: how often we look for a held knob.
const LOOK: Duration = Duration::from_millis(20);
/// After the last touch: did more than parameters change?
const REST: Duration = Duration::from_millis(400);
/// A plugin is not quiet right after the start.
const SETTLE: Duration = Duration::from_millis(700);

type Done<T = ()> = Result<T, Box<dyn Error>>;

pub fn main(args: &[OsString]) -> Done {
    be_small();
    if args.first().is_some_and(|a| a == "--run") {
        let (program, args) = args[1..].split_first().ok_or("which program?")?;
        return Err(Command::new(program).args(args).exec().into());
    }
    let (mut link, mut class, mut room) = (None, None, None);
    let (bundle, rest) = args.split_first().ok_or("which plugin?")?;
    for pair in rest.chunks(2) {
        match (pair[0].to_str(), pair.get(1)) {
            (Some("--link"), Some(path)) => link = Some(PathBuf::from(path)),
            (Some("--room"), Some(text)) => room = text.to_str().and_then(read_room),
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
    let screen = Rc::new(Screen::open().map_err(|e| format!("no screen: {e}"))?);
    let mut plugin = Plugin::load(&program(Path::new(bundle))?, class, screen.clone())?;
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
    writeln!(out, "open {width} {height} {name}")?;

    let ended = turn(&mut plugin, &screen, link, &mut out);
    plugin.close();
    // no destructors: threads of the plugin may still run
    if let Err(e) = &ended {
        eprintln!("{e}");
    }
    std::process::exit(i32::from(ended.is_err()))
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

/// Until the end of standard input, of the screen or of the link.
fn turn(plugin: &mut Plugin, screen: &Screen, mut link: Option<Link>, out: &mut File) -> Done {
    let mut settles = Instant::now(); // the plugin takes a sound in, and that can need a while
    let mut alive = Instant::now();
    let mut said = String::new();
    // touched: something may have changed since `base`
    let (mut base, mut touched) = (None::<Base>, None::<Instant>);
    let mut manual = false;
    writeln!(out, "alive")?;
    loop {
        let most = if link.is_some() { LOOK } else { ALIVE / 2 };
        let input = io::stdin();
        let mut fds = vec![screen.fd(), rustix::fd::AsFd::as_fd(&input)];
        if let Some(link) = &link {
            fds.push(rustix::fd::AsFd::as_fd(link.stream()));
        }
        let news = plugin.wait(&fds, most);
        drop(fds);
        if alive.elapsed() >= ALIVE {
            alive = Instant::now();
            writeln!(out, "alive")?; // nobody reads: we end
        }
        screen.events()?;
        let mut send = false;
        if news[1] {
            let mut piece = [0; 256];
            let n = input.lock().read(&mut piece)?;
            if n == 0 {
                return Ok(());
            }
            said.push_str(&String::from_utf8_lossy(&piece[..n]));
            while let Some(end) = said.find('\n') {
                send |= said[..end] == *"send";
                if let Some(room) = said[..end].strip_prefix("size ").and_then(read_room) {
                    plugin.fit(room);
                }
                said.drain(..=end);
            }
        }
        let edits = plugin.edits();
        let Some(link) = &mut link else { continue };
        let mut changed = false;
        for edit in edits {
            if let Message::Change(id, value) = edit {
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
                    Message::State(state) => {
                        plugin.take(&state);
                        changed = true;
                        base = None;
                        touched = None;
                        settles = Instant::now();
                    }
                    _ => {}
                }
            }
        }
        if changed {
            plugin.run();
        }
        if screen.touched()? {
            touched = Some(Instant::now());
        }
        if base.is_none() && settles.elapsed() > SETTLE {
            plugin.run();
            plugin.show_values();
            let (window, hidden) = plugin.states();
            let new = Base::new(&window, &hidden);
            if new.useless() && !manual {
                manual = true;
                writeln!(out, "manual")?;
            }
            base = Some(new);
        }
        let rests = touched.is_some_and(|t| t.elapsed() > REST);
        let Some(before) = &base else { continue };
        if send || rests && !manual {
            touched = None;
            plugin.run();
            let (window, mut hidden) = plugin.states();
            if send || !before.same(&window, &hidden) {
                link.send(&Message::State(window.clone()))?;
                plugin.take_hidden(&window);
                hidden = plugin.states().1;
            }
            base = Some(Base::new(&window, &hidden));
        }
    }
}
