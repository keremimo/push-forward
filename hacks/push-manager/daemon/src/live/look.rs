//! Which processes are Live, or belong to it? By command line, not by the name of the process: that is
//! "MainThread". Rules 8 and 11 to 14 of guard.rs.

use crate::log;
use rustix::process::{Pid, PidfdFlags, Signal, pidfd_open, pidfd_send_signal};
use std::collections::HashMap;
use std::fmt::{self, Display, Formatter};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// What /etc/init.d/push3 starts.
#[derive(Clone, Debug, PartialEq)]
pub enum Part {
    Live,
    Push3,
    /// Starts the two others, and starts them again.
    Launcher,
    /// Another one below the launcher: the first word of its command line.
    Child(String),
}

impl Display for Part {
    fn fmt(&self, f: &mut Formatter) -> fmt::Result {
        match self {
            Part::Live => f.write_str("Live"),
            Part::Push3 => f.write_str("Push3"),
            Part::Launcher => f.write_str("launcher"),
            Part::Child(name) => write!(f, "child {name}"),
        }
    }
}

impl Part {
    /// Exact: a look at one of these files with tail, vi or ls is not Live.
    fn of(args: &[String]) -> Option<Part> {
        let base = |path: &str| path.rsplit('/').next().unwrap_or_default().to_owned();
        match args.first()?.as_str() {
            "/opt/push3/Live" => return Some(Part::Live),
            "/opt/push3/Push3" => return Some(Part::Push3),
            _ => {}
        }
        let python = base(&args[0]).to_lowercase().contains("python");
        let script = base(args.get(1)?);
        (python && ["push3-launcher.pyc", "push3-launcher.py"].contains(&script.as_str()))
            .then_some(Part::Launcher)
    }

    /// Also of a child. None: it has no command line.
    fn or_child(args: &[String]) -> Option<Part> {
        Part::of(args).or_else(|| args.first().map(|name| Part::Child(name.clone())))
    }

    pub fn is_child(&self) -> bool {
        matches!(self, Part::Child(_))
    }

    /// May we end it? Of the children only programs of Ableton: they come again with the new Live.
    /// Never a server of Wine or a helper of a plugin: a good stop can leave them too, and
    /// wineserver can lose its registry.
    pub fn is_ours(&self) -> bool {
        match self {
            // a new line in it would break the marker
            Part::Child(name) => name.starts_with("/opt/push3/") && !name.contains('\n'),
            _ => true,
        }
    }
}

/// One process. The number alone is not enough, it is used again.
#[derive(Clone, Debug, PartialEq)]
pub struct Process {
    pub number: u32,
    /// Field 22 of its stat: hundredths of a second since the boot.
    pub start: u64,
    pub part: Part,
}

pub fn has(list: &[Process], part: &Part) -> bool {
    list.iter().any(|p| p.part == *part)
}

/// A line of the marker.
impl Display for Process {
    fn fmt(&self, f: &mut Formatter) -> fmt::Result {
        write!(f, "{} {} {}", self.number, self.start, self.part)
    }
}

impl Process {
    /// None: not understood, or none that we would write.
    pub fn read(line: &str) -> Option<Process> {
        let mut words = line.splitn(3, ' ');
        let number = words.next()?.parse().ok().filter(|n| *n > 1)?;
        let start = words.next()?.parse().ok()?;
        let part = match words.next()? {
            "Live" => Part::Live,
            "Push3" => Part::Push3,
            "launcher" => Part::Launcher,
            other => Part::Child(other.strip_prefix("child ")?.into()),
        };
        part.is_ours().then_some(Process {
            number,
            start,
            part,
        })
    }
}

/// /proc. Tests have their own.
pub struct Proc(pub PathBuf);

struct Stat {
    parent: u32,
    start: u64,
}

impl Proc {
    fn numbers(&self) -> io::Result<Vec<u32>> {
        let names = fs::read_dir(&self.0)?.flatten().map(|e| e.file_name());
        Ok(names.filter_map(|n| n.to_str()?.parse().ok()).collect())
    }

    /// Empty: it is gone, or dead and nobody has waited for it.
    pub fn arguments(&self, number: u32) -> Vec<String> {
        let raw = fs::read(self.0.join(number.to_string()).join("cmdline")).unwrap_or_default();
        if raw.is_empty() {
            return Vec::new();
        }
        let raw = raw.strip_suffix(b"\0").unwrap_or(&raw);
        raw.split(|b| *b == 0)
            .map(|word| String::from_utf8_lossy(word).into())
            .collect()
    }

    /// None: it is gone. Dead and nobody has waited for it is gone too, but not while a thread of it
    /// still lives.
    fn stat(&self, number: u32) -> Option<Stat> {
        let raw = fs::read(self.0.join(number.to_string()).join("stat")).ok()?;
        let text = String::from_utf8_lossy(&raw);
        // the name can have spaces and brackets in it: count from the last ")"
        let fields: Vec<_> = text[text.rfind(')')? + 1..]
            .split_ascii_whitespace()
            .collect();
        let threads: u32 = fields.get(17)?.parse().ok()?; // field 20
        if fields[0] == "X" || fields[0] == "Z" && threads <= 1 {
            return None;
        }
        Some(Stat {
            parent: fields[1].parse().ok()?,
            start: fields.get(19)?.parse().ok()?,
        })
    }

    /// All of Live, Push3 and launcher. Err: a look is not possible. Then nobody knows, and the
    /// caller takes the safe side.
    pub fn stack(&self) -> Result<Vec<Process>, String> {
        let numbers = self.numbers().map_err(|e| format!("processes: {e}"))?;
        let (mut list, mut seen) = (Vec::new(), false);
        for number in numbers {
            let arguments = self.arguments(number);
            seen |= !arguments.is_empty();
            if let Some(part) = Part::of(&arguments)
                && let Some(stat) = self.stat(number)
            {
                list.push(Process {
                    number,
                    start: stat.start,
                    part,
                });
            }
        }
        // we run, so there is one at least
        seen.then_some(list)
            .ok_or("no process can be seen".to_owned())
    }

    /// Number, start time and, as long as it has one, the command line are the noted ones. Only for
    /// one that was noted in this boot.
    pub fn lives(&self, p: &Process) -> bool {
        self.stat(p.number).is_some_and(|s| s.start == p.start)
            && Part::or_child(&self.arguments(p.number)).is_none_or(|part| part == p.part)
    }

    /// The parts, and the programs of Ableton, below those of the list that still live. Also children
    /// of children. The parent must live: else nobody knows whose child it was.
    pub fn below(&self, list: &[Process]) -> Vec<Process> {
        let mut children: HashMap<u32, Vec<(u32, u64)>> = HashMap::new();
        for number in self.numbers().unwrap_or_default() {
            if let Some(stat) = self.stat(number) {
                let of = children.entry(stat.parent).or_default();
                of.push((number, stat.start));
            }
        }
        let alive = list.iter().filter(|p| self.lives(p));
        let mut todo: Vec<_> = alive.map(|p| p.number).collect();
        let mut below = Vec::new();
        while let Some(parent) = todo.pop() {
            for (number, start) in children.remove(&parent).unwrap_or_default() {
                todo.push(number);
                let part = Part::or_child(&self.arguments(number));
                if let Some(part) = part.filter(Part::is_ours) {
                    below.push(Process {
                        number,
                        start,
                        part,
                    });
                }
            }
        }
        below
    }

    /// Shells that run exactly "<script> <what>". Not our gate (`run.rs`), that one ends by itself.
    pub fn scripts(&self, script: &str, what: &str) -> Vec<u32> {
        let runs_it = |number: &u32| {
            let all = self.arguments(*number);
            let Some((shell, rest)) = all.split_first() else {
                return false;
            };
            let shell = shell.rsplit('/').next().unwrap_or_default();
            let options = rest.iter().take_while(|a| a.starts_with('-'));
            let options: Vec<_> = options.map(String::as_str).collect();
            ["sh", "bash", "dash", "ash"].contains(&shell)
                && !options.contains(&"-c")
                && rest[options.len()..] == [script, what]
        };
        let mut numbers = self.numbers().unwrap_or_default();
        numbers.retain(runs_it);
        numbers
    }

    /// SIGKILL, if it is still the one we noted.
    pub fn kill(&self, p: &Process) {
        self.signal(p, Signal::KILL, "does not end: kill");
    }

    /// SIGTERM, as the power button does.
    pub fn quit(&self, p: &Process) {
        self.signal(p, Signal::TERM, "is asked to quit");
    }

    fn signal(&self, p: &Process, signal: Signal, what: &str) {
        // first the handle, then the look: the number cannot go to somebody else in between
        let handle = i32::try_from(p.number).ok().and_then(Pid::from_raw);
        let handle = handle.and_then(|n| pidfd_open(n, PidfdFlags::empty()).ok());
        let Some(handle) = handle.filter(|_| self.lives(p)) else {
            return;
        };
        log::line(&format!("{} ({}) {what}", p.part, p.number));
        if let Err(e) = pidfd_send_signal(handle, signal) {
            log::line(&format!("signal: {e}"));
        }
    }

    /// How long the system runs. None: not known.
    pub fn uptime(&self) -> Option<Duration> {
        let text = fs::read_to_string(self.0.join("uptime")).ok()?;
        let seconds = text.split_ascii_whitespace().next()?.parse().ok()?;
        Duration::try_from_secs_f64(seconds).ok()
    }

    /// How long it runs. Zero: not known.
    pub fn age(&self, p: &Process) -> Duration {
        let start = Duration::from_millis(p.start.saturating_mul(10));
        self.uptime().unwrap_or_default().saturating_sub(start)
    }

    /// The kernel makes a new one at each boot.
    pub fn boot(&self) -> Option<String> {
        let id = fs::read_to_string(self.0.join("sys/kernel/random/boot_id")).ok()?;
        Some(id.trim().to_owned()).filter(|id| !id.is_empty())
    }

    /// The system shuts down. sysvinit writes its runlevel into its own command line, before it runs
    /// the first stop script: 0 power off, 6 reboot.
    pub fn goes_down(&self) -> bool {
        let line = fs::read(self.0.join("1/cmdline")).unwrap_or_default();
        let line = String::from_utf8_lossy(&line).replace('\0', " ");
        ["init [0]", "init [6]"].contains(&line.trim())
    }
}

impl Default for Proc {
    fn default() -> Proc {
        Proc(Path::new("/proc").into())
    }
}

#[cfg(test)]
#[path = "tests/look.rs"]
mod tests;
