//! A made-up Push: no real process, no waiting. Each look is a fifth of a second. A look is one at all
//! of them, or at an old one two times with none at all between.

use crate::live::look::{Part, Process};
use crate::live::stack::{Action, Push, Stack, Times};
use crate::live::windows::Window;
use crate::tests::go::Folder;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

pub type Do = Box<dyn FnOnce(&mut World) + Send>;
pub type Script = Box<dyn FnMut(&mut World, Action) -> Result<(), String> + Send>;

#[derive(Default)]
pub struct World {
    pub list: Vec<Process>,
    last: u32,
    pub looks: u32,
    asked: Option<Process>, // since the last look at all
    at: HashMap<u32, Do>,
    pub parent: HashMap<u32, u32>,
    pub killed: Vec<Process>,
    pub calls: Vec<String>,
    /// What Live does when it is asked to quit. None: it looks ended to who asked, once. No look counts.
    pub quits: Option<fn(&mut World)>,
    asked_to_quit: Option<Process>,
    pub saves: Option<fn(&mut World)>,
    /// The windows of Live. None: no look possible.
    pub windows: Option<Vec<Window>>,
    /// all came just now
    pub young: bool,
    /// no kill ends them
    pub hard: bool,
    /// no kill ends a child
    pub hard_children: bool,
    /// they end, and have no command line any more
    pub ending: bool,
    /// no look possible
    pub blind: bool,
    pub down: bool,
    pub boot: Option<String>,
    pub script: Option<Script>,
    /// A "push3 stop" hangs. This comes with its end.
    pub hangs: Option<Do>,
    pub planned: Option<fn() -> Result<(), String>>,
    /// Nobody of the stack is there since then.
    pub gone: Option<Instant>,
    pub started: Option<Instant>,
}

pub struct Made(Mutex<World>);

pub const ALL: [Part; 3] = [Part::Launcher, Part::Push3, Part::Live];

pub fn index() -> Part {
    Part::Child("/opt/push3/Ableton Index".into())
}

pub fn web() -> Part {
    Part::Child("/opt/push3/PushWebServiceCli".into())
}

pub fn wine() -> Part {
    Part::Child("/usr/bin/wineserver".into())
}

/// A push3 that works.
pub fn good(w: &mut World, action: Action) -> Result<(), String> {
    w.gone(&ALL);
    if action == Action::Start {
        w.up(&ALL);
    }
    Ok(())
}

impl World {
    /// They come. After a launcher: it starts them.
    pub fn up(&mut self, parts: &[Part]) {
        let mut launcher = None;
        for part in parts {
            self.last += 1;
            let number = self.last;
            self.list.push(Process {
                number,
                start: u64::from(number) * 10,
                part: part.clone(),
            });
            if let Some(launcher) = launcher {
                self.parent.insert(number, launcher);
            }
            if *part == Part::Launcher {
                launcher = Some(number);
            }
        }
        self.note();
    }

    /// The last one that came is below this one.
    pub fn below(&mut self, parent: u32) {
        self.parent.insert(self.last, parent);
    }

    pub fn gone(&mut self, parts: &[Part]) {
        self.list.retain(|p| !parts.contains(&p.part));
        self.note();
    }

    /// So many looks from now.
    pub fn after(&mut self, looks: u32, f: impl FnOnce(&mut World) + Send + 'static) {
        match looks {
            0 => f(self),
            _ => _ = self.at.insert(self.looks + looks, Box::new(f)),
        }
    }

    pub fn count(&self, call: &str) -> usize {
        self.calls.iter().filter(|c| *c == call).count()
    }

    fn note(&mut self) {
        match self.list.iter().any(|p| !p.part.is_child()) {
            true => self.gone = None,
            false => _ = self.gone.get_or_insert_with(Instant::now),
        }
    }

    fn tick(&mut self) {
        self.looks += 1;
        if let Some(f) = self.at.remove(&self.looks) {
            f(self);
        }
    }
}

impl Made {
    /// Over a stack that runs.
    pub fn new(
        script: impl FnMut(&mut World, Action) -> Result<(), String> + Send + 'static,
    ) -> Arc<Made> {
        let mut world = World {
            last: 100,
            boot: Some("this-boot".into()),
            script: Some(Box::new(script)),
            ..World::default()
        };
        world.up(&ALL);
        Arc::new(Made(Mutex::new(world)))
    }

    /// Nobody can look: what the script says counts.
    pub fn blind(
        script: impl FnMut(&mut World, Action) -> Result<(), String> + Send + 'static,
    ) -> Arc<Made> {
        let made = Made::new(script);
        made.world().blind = true;
        made
    }

    pub fn world(&self) -> MutexGuard<'_, World> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn call(&self, what: &str) {
        self.world().calls.push(what.into());
    }

    pub fn calls(&self) -> Vec<String> {
        self.world().calls.clone()
    }

    pub fn clear(&self) {
        self.world().calls.clear();
    }
}

impl Push for Made {
    fn stack(&self) -> Result<Vec<Process>, String> {
        let mut w = self.world();
        w.tick();
        w.asked = None;
        if w.blind {
            return Err("no /proc".into());
        }
        let list = w.list.iter().filter(|p| !p.part.is_child() && !w.ending);
        Ok(list.cloned().collect())
    }

    fn lives(&self, p: &Process) -> bool {
        let mut w = self.world();
        if w.asked_to_quit.take_if(|asked| asked == p).is_some() {
            return false;
        }
        if w.asked.as_ref() == Some(p) {
            w.tick();
        } else if w.asked.is_none() {
            w.asked = Some(p.clone());
        }
        w.list.contains(p)
    }

    fn below(&self, list: &[Process]) -> Vec<Process> {
        let w = self.world();
        let is_below = |p: &&Process| {
            let parent = w.parent.get(&p.number);
            parent.is_some_and(|up| {
                w.list.iter().any(|p| p.number == *up) && list.iter().any(|p| p.number == *up)
            }) && p.part.is_ours()
        };
        w.list.iter().filter(is_below).cloned().collect()
    }

    fn kill(&self, p: &Process) {
        let mut w = self.world();
        w.killed.push(p.clone());
        if !(w.hard || w.hard_children && p.part.is_child()) {
            w.list.retain(|o| o != p);
            w.note();
        }
    }

    fn quit(&self, p: &Process) {
        let mut w = self.world();
        match w.quits {
            Some(quits) => {
                w.calls.push("quit".into());
                quits(&mut w);
            }
            None => _ = w.asked_to_quit.replace(p.clone()),
        }
    }

    fn windows(&self, _: &Process) -> Option<Vec<Window>> {
        self.world().windows.clone()
    }

    fn close(&self, w: &Window) {
        let mut world = self.world();
        world.calls.push(format!("close {}", w.title));
        world
            .windows
            .iter_mut()
            .for_each(|all| all.retain(|o| o != w));
    }

    fn save(&self) -> bool {
        let mut w = self.world();
        w.calls.push("save".into());
        w.saves.is_some_and(|saves| {
            saves(&mut w);
            true
        })
    }

    fn age(&self, _: &Process) -> Duration {
        Duration::from_millis(if self.world().young { 2900 } else { 3000 })
    }

    fn boot(&self) -> Option<String> {
        self.world().boot.clone()
    }

    fn goes_down(&self) -> bool {
        self.world().down
    }

    fn planned(&self) -> Result<(), String> {
        let Some(planned) = self.world().planned else {
            return Ok(());
        };
        self.call("planned");
        planned()
    }

    fn run(
        &self,
        action: Action,
        _: Duration,
        begin: &mut dyn FnMut(u32) -> bool,
    ) -> Result<(), String> {
        if !begin(4_000_000) {
            return Ok(());
        }
        let mut w = self.world();
        w.calls.push(action.name().into());
        if action == Action::Start {
            w.started = Some(Instant::now());
        }
        let mut script = w.script.take().unwrap();
        let said = script(&mut w, action);
        w.script.get_or_insert(script);
        said
    }

    fn script_runs(&self, _: u32) -> bool {
        false
    }

    /// The only one: a stop that hangs.
    fn kill_script(&self, _: Action, _: u32) {
        let mut w = self.world();
        w.calls.push("end the stop".into());
        let after = w.hangs.take().unwrap();
        after(&mut w);
    }

    fn scripts(&self, action: Action) -> Vec<u32> {
        let w = self.world();
        let hangs = w.hangs.iter().filter(|_| action == Action::Stop);
        hangs.map(|_| 4_000_000).collect()
    }
}

pub fn times() -> Times {
    Times {
        changes: Duration::from_secs(60),
        ..Times::default()
    }
}

/// A `Stack` over a made-up Push, without a guard.
pub struct Bench {
    pub made: Arc<Made>,
    pub stack: Stack,
    _folder: Folder,
}

impl Bench {
    pub fn new(made: Arc<Made>) -> Bench {
        let folder = Folder::new();
        let marker: PathBuf = folder.0.join("d/live-stopped");
        Bench {
            stack: Stack::new(made.clone(), times(), marker),
            made,
            _folder: folder,
        }
    }

    /// One restart whose changes only say "work".
    pub fn restart(&mut self) {
        let made = self.made.clone();
        self.stack.restart(|_, _| made.call("work"));
    }

    pub fn page(&self) -> String {
        format!("{} {}", self.stack.step, self.stack.trouble)
            .trim()
            .into()
    }
}
