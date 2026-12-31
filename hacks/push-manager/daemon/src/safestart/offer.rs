//! Is an AbletonOS update offered, and does one run? Only read from what the Push app writes in its logs:
//! nothing of ours asks Ableton's updater or its server. If Ableton changes its words, we hear nothing: so
//! no text of ours may say that no update comes.
//!
//! Never by the time in a line: the clock of a Push can be years behind.

use super::{Guard, Hook, hook_in};
use crate::live::look::Proc;
use crate::log;
use crate::web::App;
use rustix::fs::{Mode, OFlags, open};
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::net::{SocketAddr, TcpStream};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

pub const OFFERED: &str = "offered";
/// The page that takes an update from a file was opened in a browser.
pub const PAGE: &str = "page";
pub const RUNS: &str = "runs";

const LOGS: &str = "/data/logs";
/// Between two looks at the size of the logs.
const LOOK: Duration = Duration::from_secs(2);
/// So much is read at our start.
const LAST: u64 = 256 << 10;
/// And at each look after it. Also the longest line.
const MOST: u64 = 64 << 10;
/// So long the update page counts after it was opened.
const OPEN: Duration = Duration::from_secs(30 * 60);

const TELL_OFFER: [&str; 3] = [
    "ABLETONOS UPDATE OFFERED",
    "Before you start it:",
    "Home, SYSTEM, PREPARE UPDATE",
];
const TELL_RUN: [&str; 3] = [
    "THE UPDATE RUNS, OUR SCREEN IS STILL ON",
    "Let it finish. Black for 5 minutes after it?",
    "Turn the Push off and on.",
];
const TIME_OFFER: Duration = Duration::from_secs(6);
const TIME_RUN: Duration = Duration::from_secs(8);
/// Later than this, no message over an update that runs.
const FIRST: Duration = Duration::from_secs(60);
/// So long an offer waits for Live. Our script can be missing there.
const WAIT: Duration = Duration::from_secs(60);
/// Our start is at 5 s. Later than this it is no power on.
const POWER_ON: Duration = Duration::from_secs(60);

/// What the reader knows, for all who ask.
#[derive(Default)]
pub struct Offer(Mutex<&'static str>);

impl Offer {
    /// "": we know of none.
    pub fn word(&self) -> &'static str {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn set(&self, word: &'static str) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = word;
    }
}

/// Reads until our end, and keeps risky work away while an update runs.
pub fn begin(guard: Arc<Guard>, app: Arc<App>) {
    let young = Proc::default().uptime().is_some_and(|up| up < POWER_ON);
    let mut warn = Warn::new(young && !app.hello.again);
    let mut reader = Reader::new(Path::new(LOGS));
    let run = move || {
        let push = OnPush { guard, app };
        while push.app.link.open() {
            // cannot be read: it can be there
            let push3 = || hook_in(&push.guard.proc) != Hook::Gone;
            let word = reader.look(Instant::now(), push3);
            if word != push.guard.offer.word() {
                log::line(&format!("safestart: AbletonOS update: {}", said(word)));
                push.guard.offer.set(word);
                push.app.link.system_update(word == RUNS);
            }
            warn.step(word, reader.seen.old, Instant::now(), &push);
            thread::sleep(LOOK);
        }
    };
    if let Err(e) = thread::Builder::new().name("os-update".into()).spawn(run) {
        log::line(&format!("safestart: reader of the logs: {e}"));
    }
}

fn said(word: &str) -> &str {
    if word.is_empty() { "none known" } else { word }
}

// ---- the logs

/// What Push3.log says since the last start of the Push app.
#[derive(Default)]
struct Seen {
    /// Questions for a new version without an answer.
    asks: u32,
    offered: bool,
    /// From its start to a failure. Not to its end: then the Push starts again.
    runs: bool,
    /// It ran before we came.
    old: bool,
}

impl Seen {
    /// true: the Push app has started, and what was before is gone.
    fn hear(&mut self, line: &str) -> bool {
        let said = message(line);
        let starts = said.starts_with("Push ") && said.contains(" - started\"");
        if starts || line.starts_with("pid=") {
            *self = Seen::default();
            return true;
        }
        if said.starts_with("Getting next version URL ") {
            self.asks += 1;
        } else if said.starts_with("Client request for next version failed") {
            self.asks = self.asks.saturating_sub(1);
        } else if let Some(code) = said.strip_prefix("Response was ")
            && self.asks > 0
        {
            self.asks -= 1;
            self.offered |= code.starts_with("200\"");
        } else if let Some(state) =
            said.strip_prefix("Software update state changed 'SWUpdateStatus::")
        {
            match state.split('\'').next() {
                Some("start" | "run") => self.runs = true,
                Some("failure") => (self.runs, self.old) = (false, false),
                _ => {}
            }
        }
        false
    }
}

/// `time=info { "message": "..." }`. Words of others, as names of files, are never at its start.
fn message(line: &str) -> &str {
    line.split_once("{ \"message\": \"")
        .map_or("", |(_, said)| said)
}

fn opens_page(line: &str) -> bool {
    let said = message(line);
    said.starts_with("transfer-completed:download;")
        && said.contains("/WebService/html/update.html\"")
}

/// The two logs.
struct Reader {
    push: Tail,
    web: Tail,
    seen: Seen,
    page: Option<Instant>,
    begun: bool,
}

impl Reader {
    fn new(logs: &Path) -> Reader {
        Reader {
            push: Tail::new(logs.join("Push3.log"), LAST),
            web: Tail::new(logs.join("PushWebServiceCli.log"), 0),
            seen: Seen::default(),
            page: None,
            begun: false,
        }
    }

    /// `push3`: does the Push app run? Only asked the first time: after power on, the log still ends with
    /// what was before it.
    fn look(&mut self, now: Instant, push3: impl FnOnce() -> bool) -> &'static str {
        let (seen, page) = (&mut self.seen, &mut self.page);
        self.push.read(|line| {
            if seen.hear(line) {
                *page = None;
            }
        });
        if !std::mem::replace(&mut self.begun, true) {
            if !push3() {
                *seen = Seen::default();
            }
            seen.old = seen.runs;
        }
        self.web.read(|line| {
            if opens_page(line) {
                *page = Some(now);
            }
        });
        page.take_if(|opened| now.duration_since(*opened) >= OPEN);
        match () {
            () if seen.runs => RUNS,
            () if page.is_some() => PAGE,
            () if seen.offered => OFFERED,
            () => "",
        }
    }
}

/// New lines of a log. User ableton can write it: no links, only plain files.
struct Tail {
    path: PathBuf,
    /// So much of what is there at the first look.
    last: u64,
    begun: bool,
    /// Device and number of the file.
    file: Option<(u64, u64)>,
    at: u64,
    /// A line without its end.
    rest: Vec<u8>,
    /// Up to the next line.
    skip: bool,
}

impl Tail {
    fn new(path: PathBuf, last: u64) -> Tail {
        Tail {
            path,
            last,
            begun: false,
            file: None,
            at: 0,
            rest: Vec::new(),
            skip: false,
        }
    }

    fn read(&mut self, mut each: impl FnMut(&str)) {
        let first = !std::mem::replace(&mut self.begun, true);
        let found = fs::symlink_metadata(&self.path);
        let Some(found) = found.ok().filter(|f| f.is_file()) else {
            self.file = None;
            return;
        };
        let (file, size) = ((found.dev(), found.ino()), found.len());
        if self.file != Some(file) || size < self.at {
            self.file = Some(file);
            self.rest.clear();
            self.at = if first {
                size.saturating_sub(self.last)
            } else {
                0
            };
            // one byte before: it says if a line begins here
            self.skip = self.at > 0;
            self.at = self.at.saturating_sub(1);
        }
        if size == self.at {
            return;
        }
        let most = if first { self.last + 1 } else { MOST };
        let Some(new) = self.bytes(file, most) else {
            return;
        };
        self.at += new.len() as u64;
        for piece in new.split_inclusive(|b| *b == b'\n') {
            let whole = piece.ends_with(b"\n");
            if !self.skip {
                self.rest.extend_from_slice(piece);
            }
            if whole {
                if !self.skip {
                    each(&String::from_utf8_lossy(&self.rest));
                }
                self.skip = false;
                self.rest.clear();
            } else if self.rest.len() as u64 > MOST {
                self.skip = true;
                self.rest = Vec::new();
            }
        }
    }

    fn bytes(&self, file: (u64, u64), most: u64) -> Option<Vec<u8>> {
        let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
        let mut from = File::from(open(&self.path, flags, Mode::empty()).ok()?);
        let is = from.metadata().ok()?;
        if !is.is_file() || (is.dev(), is.ino()) != file {
            return None; // another one since we looked
        }
        from.seek(SeekFrom::Start(self.at)).ok()?;
        let mut new = Vec::new();
        from.take(most).read_to_end(&mut new).ok()?;
        Some(new)
    }
}

// ---- messages on the Push

/// Where the messages go.
trait Place {
    /// `State::prepared`
    fn prepared(&self) -> &'static str;
    /// Does Live answer?
    fn live(&self) -> bool;
    /// false: not shown, try again.
    fn say(&self, lines: &[&str], time: Duration) -> bool;
}

struct OnPush {
    guard: Arc<Guard>,
    app: Arc<App>,
}

impl Place for OnPush {
    fn prepared(&self) -> &'static str {
        self.guard.state().prepared
    }

    /// Our script listens as soon as Live has loaded.
    fn live(&self) -> bool {
        let script = SocketAddr::from(([127, 0, 0, 1], 7704));
        TcpStream::connect_timeout(&script, Duration::from_millis(200)).is_ok()
    }

    fn say(&self, lines: &[&str], time: Duration) -> bool {
        self.app.say(lines, time)
    }
}

/// What was told already.
struct Warn {
    /// Once at each power on.
    offer: bool,
    page: bool,
    run: bool,
    /// First seen.
    waits: Option<Instant>,
    runs: Option<Instant>,
}

impl Warn {
    /// `power_on`: we start with the Push, not in the middle of a song.
    fn new(power_on: bool) -> Warn {
        Warn {
            offer: !power_on,
            page: false,
            run: false,
            waits: None,
            runs: None,
        }
    }

    /// After each look. `old`: it ran before we came.
    fn step(&mut self, word: &'static str, old: bool, now: Instant, place: &impl Place) {
        self.page &= word == PAGE;
        if word != RUNS {
            (self.run, self.runs) = (false, None);
        }
        match word {
            RUNS => {
                let since = *self.runs.get_or_insert(now);
                if !old && !self.run && now.duration_since(since) < FIRST {
                    // else the hook is still in the Push app
                    self.run = place.prepared() != "ready" && place.say(&TELL_RUN, TIME_RUN);
                }
            }
            PAGE if !self.page => {
                self.page = place.prepared().is_empty() && place.say(&TELL_OFFER, TIME_OFFER);
                self.offer |= self.page;
            }
            OFFERED if !self.offer => {
                let since = *self.waits.get_or_insert(now);
                self.offer = (now.duration_since(since) >= WAIT || place.live())
                    && place.prepared().is_empty()
                    && place.say(&TELL_OFFER, TIME_OFFER);
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests;
