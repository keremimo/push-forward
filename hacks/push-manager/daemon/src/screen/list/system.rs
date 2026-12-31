//! Tab SYSTEM: the same facts as the System page, "Prepare for update" on button 1, "Restart Live"
//! on button 3, and two QR codes for a phone: of our page on button 5, of a new support report on 7.

use super::super::{Push, lock, log};
use super::update::{BAR, DARK as BAR_INK, bar};
use super::*;
use crate::qr::{Code, link};
use crate::report::ip;
use crate::safestart::offer::RUNS;

const ROW: i32 = 16;
/// Facts are read again after.
const FRESH: Duration = Duration::from_secs(3);
const READ: Duration = Duration::from_secs(20);
/// Hacks are told to stop.
const WORK: Duration = Duration::from_secs(120);
/// A line about how it went.
const NOTE: Duration = Duration::from_secs(30);
/// After a run: a quick press is not for the new button.
const REST: Duration = Duration::from_millis(500);
/// Letters in a line.
const LETTERS: usize = (W as usize - 16) / 7;
const LINES: usize = 4;

/// By State.Prepared. The first three also in ui/app.js.
const TEXTS: [(&str, &str); 4] = [
    (
        "restart",
        "Not ready yet: turn your Push off and on with its power button. Then start the update in Push's settings.",
    ),
    (
        "starting",
        "Not ready yet: the Push app does not run. Wait until your Push has started.",
    ),
    (
        "unchecked",
        concat!(
            "Not ready: ",
            env!("PRODUCT"),
            " cannot check if its screen is off. Do not start the update. Run uninstall.sh from a computer first."
        ),
    ),
    (
        "ready",
        "Ready for an AbletonOS update. Start the update in Push's settings.",
    ),
];

const OFFER: &str = "An AbletonOS update is offered. Press PREPARE UPDATE before you start it.";
const UPDATE_RUNS: &str = "An AbletonOS update runs. Let it finish.";

const ASK: [&str; 4] = [
    "Prepare for update?",
    concat!(
        "Add-ons stop now, and ",
        env!("PRODUCT"),
        "'s screen is off after the next start. Continue?"
    ),
    "",
    "Press button 1 again to confirm. Any other key cancels.",
];

const RESTART: [&str; 4] = [
    "Restart Live?",
    "Installed and removed plugins change now. If your Set has changes, Live asks if it should save them.",
    "",
    "Press button 3 again to confirm. Any other key cancels.",
];

#[derive(Default)]
pub struct Facts {
    pub stats: Value,
    pub script: Value,
    pub loaded: bool,
    pub busy: bool,
    pub read: Option<Instant>,
}

/// "Prepare for update".
#[derive(Default)]
pub struct Prepare {
    /// "": not prepared. Else how far it is: TEXTS.
    pub prepared: String,
    /// A system update: "", or a word of safestart/offer.rs.
    pub offer: String,
    pub loaded: bool,
    pub busy: bool,
    /// End of the last run.
    pub ended: Option<Instant>,
    /// Counts the runs: facts from before its end are old.
    pub runs: u64,
    pub question: Question,
    /// "Restart Live".
    pub restart: Question,
    pub note: Option<(String, Instant)>,
}

/// A QR code over the facts.
#[derive(Default)]
pub struct Phone {
    /// Below our address. "": our page. Else a report. None: no code now.
    pub path: Option<String>,
    /// Which address of the Push.
    pub at: usize,
    /// The report is being made.
    pub busy: bool,
}

const PAGE: [&str; 3] = [
    "Push Manager on your phone",
    "Scan the code, or type this address in a browser:",
    "The phone must be in the same network as your Push.",
];
const REPORT: [&str; 3] = [
    "Support report",
    "Scan the code: your phone saves the ZIP. Then send it to us.",
    "No names of Sets or files and no passwords are in it. It is gone in an hour.",
];
const NO_NETWORK: &str = "Your Push is in no network. Connect it to Wi-Fi or a cable first.";

#[derive(Default)]
pub struct System {
    pub facts: Arc<Mutex<Facts>>,
    pub prepare: Arc<Mutex<Prepare>>,
    pub phone: Arc<Mutex<Phone>>,
}

/// Breaks at spaces. The end of a very long text is cut.
pub fn lines(s: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut line = String::new();
    for word in s.split_whitespace() {
        let word = ascii(word, LETTERS);
        if line.is_empty() {
            line = word;
        } else if line.len() + 1 + word.len() <= LETTERS {
            line = format!("{line} {word}");
        } else if out.len() == LINES - 1 {
            // longer than it fits, so that it ends in dots
            out.push(truncate(&format!("{line}{:LETTERS$}", ""), LETTERS).into_owned());
            return out;
        } else {
            out.push(std::mem::replace(&mut line, word));
        }
    }
    if !line.is_empty() {
        out.push(line);
    }
    out
}

impl Prepare {
    fn asks(&self) -> bool {
        !self.busy && self.prepared.is_empty() && self.question.open()
    }

    fn note(&self) -> &str {
        let fresh = self
            .note
            .as_ref()
            .filter(|(_, until)| Instant::now() < *until);
        fresh.map_or("", |(text, _)| text)
    }

    pub fn lines(&self) -> Vec<String> {
        if self.busy {
            return vec!["Working...".into()];
        }
        let mut out = lines(self.note());
        if self.offer == RUNS {
            out.extend(lines(UPDATE_RUNS)); // "start the update" would be wrong now
        } else if self.prepared.is_empty() && !self.offer.is_empty() {
            out.extend(lines(OFFER));
        } else if !self.prepared.is_empty() {
            let known = TEXTS.iter().find(|(name, _)| *name == self.prepared);
            out.extend(lines(known.unwrap_or(&TEXTS[2]).1));
        }
        out
    }

    fn button(&self) -> (Soft, u8) {
        if !self.loaded {
            (Soft::default(), 0)
        } else if self.busy {
            (Soft::plain("..."), 0)
        } else if !self.prepared.is_empty() {
            (Soft::plain("CANCEL"), LIT)
        } else if self.question.open() {
            (Soft::new("CONFIRM?", Look::Confirm), GREEN_LIT)
        } else {
            (Soft::plain("PREPARE UPDATE"), LIT)
        }
    }

    /// Over the facts: the question, or a band below them.
    fn draw(&self, c: &mut Canvas) {
        let ask = match self.asks() {
            true => Some(ASK),
            false => self.restart.open().then_some(RESTART),
        };
        if let Some(ask) = ask {
            c.fill(0, TOP, W, HIGH, BLACK);
            c.fill(0, TOP, W, 2, RED);
            for (i, line) in ask.iter().enumerate() {
                let ink = if i == 0 { RED } else { WHITE };
                draw(c, 16, TOP + 20 + i as i32 * 17, line, ink);
            }
            return;
        }
        let lines = self.lines();
        if lines.is_empty() {
            return;
        }
        // above the bar about an update
        let y = BOTTOM - BAR - lines.len() as i32 * ROW;
        let top = TOP + 4;
        if y > top {
            // no half line of facts above it
            let cut = y - (y - top) % ROW;
            c.fill(0, cut, W, y - cut, BLACK);
        }
        c.fill(0, y, W, lines.len() as i32 * ROW, bar());
        for (i, line) in lines.iter().enumerate() {
            draw(c, 8, y + (i as i32 + 1) * ROW - 4, line, BAR_INK);
        }
    }
}

fn script(v: &Value) -> String {
    let version = text(v, "running_version");
    match (yes(v, "running"), yes(v, "needs_restart")) {
        (true, true) => format!("v{version} running, restart Live to update"),
        (true, false) => format!("v{version} running"),
        _ if yes(v, "installed") => "installed, not running in Live".into(),
        _ => "not installed".into(),
    }
}

type Fact = (&'static str, String);

impl System {
    fn other_key(&self) {
        let mut u = lock(&self.prepare);
        u.note = None;
        u.question.close();
        u.restart.close();
    }

    fn no_code(&self) {
        lock(&self.phone).path = None;
    }

    /// Of the Push, without the names of their networks.
    fn addresses(&self) -> Vec<String> {
        let f = lock(&self.facts);
        let all = f.stats["ip_addresses"].as_array().into_iter().flatten();
        let all = all.filter_map(|a| ip(a.as_str()?));
        all.map(str::to_owned).collect()
    }

    /// Button 5 (our page) or 7 (a report). Again: the next address of the Push, and after the last one
    /// the code goes.
    fn code(&self, p: &Push, report: bool) {
        let addresses = self.addresses().len();
        let mut phone = lock(&self.phone);
        if phone.busy {
            return;
        }
        if phone
            .path
            .as_ref()
            .is_some_and(|path| path.is_empty() != report)
        {
            phone.at += 1;
            if phone.at >= addresses {
                phone.path = None;
            }
            return;
        }
        (phone.path, phone.at) = (None, 0);
        if !report {
            phone.path = Some(String::new());
            return;
        }
        phone.busy = true;
        let (phone, prepare) = (self.phone.clone(), self.prepare.clone());
        p.later(move |p| {
            let made = p.get("POST", "/api/report", "", READ);
            let path = made.as_ref().map(|v| text(v, "short")).unwrap_or_default();
            if path.is_empty() {
                let why = made.err();
                let why = why.unwrap_or_else(|| "No report was made. Try again.".into());
                log!("report: {why}");
                lock(&prepare).note = Some((why, Instant::now() + NOTE));
            }
            let mut phone = lock(&phone);
            phone.busy = false;
            phone.path = (!path.is_empty()).then_some(path);
        });
    }

    /// Over the facts. No: nothing to show.
    fn draw_code(&self, p: &Push, c: &mut Canvas) -> bool {
        let addresses = self.addresses();
        let phone = lock(&self.phone);
        let mut lines: Vec<String> = Vec::new();
        let mut code = None;
        if phone.busy {
            lines.extend([REPORT[0].into(), "Reading the logs...".into()]);
        } else if let Some(path) = &phone.path {
            let words = if path.is_empty() { PAGE } else { REPORT };
            lines.push(words[0].into());
            // a network went away while the code was shown: the last one that is left
            let at = phone.at.min(addresses.len().saturating_sub(1));
            match addresses.get(at) {
                None => lines.push(NO_NETWORK.into()),
                Some(ip) => {
                    let address = format!("http://{ip}:{}{path}", p.app.port());
                    code = Code::of(&link(&address));
                    lines.extend([words[1].into(), address, words[2].into()]);
                }
            }
            if addresses.len() > 1 {
                let (n, of) = (at + 1, addresses.len());
                lines.push(format!(
                    "Address {n} of {of}. Press the button again for the next one."
                ));
            }
        } else {
            return false;
        }
        c.fill(0, TOP, W, HIGH, BLACK);
        let mut x = 16;
        if let Some(code) = code {
            let side = code.side() as i32;
            let square = ((HIGH - 4) / side).max(1);
            let (left, top) = (8, TOP + (HIGH - side * square) / 2);
            c.fill(left, top, side * square, side * square, WHITE);
            for (x, y, long) in code.runs() {
                let (x, y, long) = (x as i32, y as i32, long as i32);
                c.fill(
                    left + x * square,
                    top + y * square,
                    long * square,
                    square,
                    BLACK,
                );
            }
            x = left + side * square + 16;
        }
        for (i, line) in lines.iter().enumerate() {
            // the title, and what a user types
            let ink = if i == 0 || line.starts_with("http://") {
                WHITE
            } else {
                GRAY
            };
            let line = truncate(line, (W - x - 8) as usize / 7);
            draw(c, x, TOP + 24 + i as i32 * 20, &line, ink);
        }
        true
    }

    /// The first press asks. After the second one, Live has the screen.
    fn restart(&self, p: &Push) {
        let mut u = lock(&self.prepare);
        u.note = None;
        if u.busy || !u.restart.press() {
            return;
        }
        let prepare = self.prepare.clone();
        p.later(move |p| {
            // a refusal is text
            let done = p.ask.ask("POST", "/api/plugins/restart", b"", READ);
            let why = match done {
                Ok((200, _)) => return,
                Ok((_, body)) => String::from_utf8_lossy(&body).into_owned(),
                Err(e) => e.to_string(),
            };
            lock(&prepare).note = Some((why, Instant::now() + NOTE));
        });
    }

    fn refresh(&self, p: &Push) {
        let mut facts = lock(&self.facts);
        if facts.busy || facts.read.is_some_and(|t| t.elapsed() < FRESH) {
            return;
        }
        facts.busy = true;
        let (facts, prepare) = (self.facts.clone(), self.prepare.clone());
        p.later(move |p| {
            let runs = lock(&prepare).runs;
            let read = |path| p.get("GET", path, "", READ);
            if let Ok(state) = read("/api/safestart") {
                let mut u = lock(&prepare);
                u.offer = text(&state, "offer");
                let prepared = text(&state, "prepared");
                if !u.busy && u.runs == runs {
                    if u.prepared.is_empty() != prepared.is_empty() {
                        u.question.close(); // it asked about the old state
                    }
                    (u.prepared, u.loaded) = (prepared, true);
                }
            }
            let (stats, script) = (read("/api/stats"), read("/api/live/script"));
            let mut f = lock(&facts);
            if let Ok(stats) = stats {
                (f.stats, f.loaded) = (stats, true);
            }
            f.script = script.unwrap_or_default();
            (f.busy, f.read) = (false, Some(Instant::now()));
        });
    }

    fn press(&self, p: &Push) {
        let mut u = lock(&self.prepare);
        if u.busy || !u.loaded || u.ended.is_some_and(|t| t.elapsed() < REST) {
            return;
        }
        u.note = None;
        let cancel = !u.prepared.is_empty();
        if !cancel && !u.question.press() {
            return;
        }
        u.busy = true;
        let prepare = self.prepare.clone();
        p.later(move |p| {
            let what = if cancel { "on" } else { "prepare" };
            let done = p.ask.ask("POST", &format!("/api/safestart/{what}"), b"", WORK);
            let done = done.map_err(|e| e.to_string()).map(|(_, body)| {
                serde_json::from_slice::<Value>(&body).unwrap_or_default()
            });
            // refused: it says why, and the state is in another answer
            let now = p.get("GET", "/api/safestart", "", READ).unwrap_or_default();
            let error = match &done {
                Ok(answer) if yes(answer, "ok") => String::new(),
                Ok(answer) => or(text(answer, "error"), "It did not work. See the log."),
                Err(e) => e.clone(),
            };
            let note = if !error.is_empty() {
                log!("safestart: {error}");
                error
            } else if !cancel {
                String::new()
            } else if now["next"] == "on" {
                "Cancelled. Nothing else to do.".into()
            } else {
                let why = text(&now, "reason");
                format!(
                    "{NAME}'s screen is off after the next start ({why}). Open Push Manager in a browser."
                )
            };
            let mut u = lock(&prepare);
            u.prepared = text(&now, "prepared");
            u.note = (!note.is_empty()).then(|| (note, Instant::now() + NOTE));
            (u.busy, u.ended) = (false, Some(Instant::now()));
            u.runs += 1;
        });
    }

    pub(super) fn lines(&self, p: &Push) -> [Vec<Fact>; 2] {
        let f = lock(&self.facts);
        if !f.loaded {
            return [vec![("System", "reading...".into())], Vec::new()];
        }
        let number = |v: &Value, key: &str| v[key].as_f64().unwrap_or(0.0);
        let s = &f.stats;
        // one line for both: the yellow bar can be over a seventh one
        let heat = s["temperature"].as_i64();
        let heat = heat.map_or(String::new(), |n| format!(", {n} C"));
        let mut left = vec![("CPU", format!("{:.1}%{heat}", number(s, "cpu_percent")))];
        let live = &s["live"];
        if live.is_object() {
            let (average, peak) = (number(live, "average"), number(live, "peak"));
            let most = live["heaviest"][0].as_str();
            let most = most.map_or(String::new(), |name| format!(". Most: {name}"));
            left.insert(0, ("Live", format!("{average:.0}%, peak {peak:.0}%{most}")));
        }
        let used = |v: &Value, size: f64| (number(v, "used") / size, number(v, "total") / size);
        const MB: f64 = 1048576.0;
        if s["memory"].is_object() {
            let (used, total) = used(&s["memory"], MB);
            left.push(("Memory", format!("{used:.0} / {total:.0} MB")));
        }
        if s["disk"].is_object() {
            let (used, total) = used(&s["disk"], MB * 1024.0);
            left.push(("Storage", format!("{used:.1} / {total:.1} GB")));
        }
        let b = &s["battery"];
        if b.is_object() {
            let left_over = b["minutes_left"].as_u64();
            let left_over = left_over.map_or(String::new(), |n| format!(", {n} min left"));
            let level = format!("{}% {}{left_over}", b["percent"], text(b, "status"));
            left.push(("Battery", level));
        }
        let minutes = number(s, "uptime_seconds") as u64 / 60;
        left.push(("Uptime", format!("{}h {:02}m", minutes / 60, minutes % 60)));

        let mut right = vec![(NAME, format!("v{}", p.app.hello.version))];
        if let Some(why) = p.list.update.refused() {
            right.push(("Updates", why));
        }
        right.push(("Script", script(&f.script)));
        for ip in s["ip_addresses"].as_array().into_iter().flatten() {
            right.push(("Network", ip.as_str().unwrap_or("").into()));
        }
        let password = text(s, "hotspot_password");
        if !password.is_empty() {
            right.push(("Hotspot PW", password));
        }
        [left, right]
    }
}

fn or(text: String, other: &str) -> String {
    if text.is_empty() { other.into() } else { text }
}

impl Tab for System {
    fn label(&self) -> &str {
        "SYSTEM"
    }

    fn key(&self, p: &Arc<Push>, cc: u8, value: u8) {
        match (cc, value) {
            (CC_SCREEN_BOT_1, 127) => {
                self.no_code();
                self.press(p)
            }
            (CC_SCREEN_BOT_3, 127) => {
                self.no_code();
                self.restart(p)
            }
            (CC_SCREEN_BOT_5 | CC_SCREEN_BOT_7, 127) => {
                self.other_key();
                self.code(p, cc == CC_SCREEN_BOT_7)
            }
            (_, 127) => {
                self.other_key();
                self.no_code()
            }
            _ => {}
        }
    }

    fn turn(&self, _: &Arc<Push>, _: u8) {
        self.other_key();
        self.no_code();
    }

    fn question(&self) -> u8 {
        match lock(&self.prepare).restart.open() {
            true => CC_SCREEN_BOT_3,
            false => CC_SCREEN_BOT_1,
        }
    }

    fn no_question(&self) {
        let mut u = lock(&self.prepare);
        u.question.close();
        u.restart.close();
    }

    fn strip(&self, _: &Push) -> Strip {
        let mut b: [Soft; 8] = Default::default();
        let u = lock(&self.prepare);
        b[0] = u.button().0;
        b[2] = match u.restart.open() {
            true => Soft::new("CONFIRM?", Look::Confirm),
            false => Soft::plain("RESTART LIVE"),
        };
        drop(u);
        let phone = lock(&self.phone);
        b[4] = Soft::plain("WEB PAGE QR");
        b[6] = Soft::plain(if phone.busy { "..." } else { "REPORT" });
        (b, String::new())
    }

    fn lights(&self, _: &Push) -> [u8; 8] {
        let u = lock(&self.prepare);
        let restart = if u.restart.open() { GREEN_LIT } else { LIT };
        let first = u.button().1;
        drop(u);
        let phone = lock(&self.phone);
        // green: its code is on the screen
        let shown = |report: bool| match &phone.path {
            Some(path) if path.is_empty() != report => GREEN_LIT,
            _ => LIT,
        };
        let report = if phone.busy { 0 } else { shown(true) };
        [first, 0, restart, 0, shown(false), 0, report, 0]
    }

    fn draw(&self, p: &Arc<Push>, c: &mut Canvas) {
        const LABEL: i32 = 84;
        const HALF: i32 = W / 2;
        self.refresh(p);
        let t = &Theme::DEFAULT;
        for (i, col) in self.lines(p).iter().enumerate() {
            let x = i as i32 * HALF;
            for (n, (label, value)) in col.iter().enumerate() {
                let y = TOP + 4 + n as i32 * ROW;
                if y + ROW > BOTTOM {
                    break;
                }
                draw(c, x + 8, y + ROW - 4, label, t.gray);
                let value = truncate(value, (HALF - LABEL - 16) as usize / 7);
                draw(c, x + 8 + LABEL, y + ROW - 4, &value, t.white);
                c.fill(x + 4, y + ROW - 1, HALF - 12, 1, t.dark_gray);
            }
        }
        // a question is more urgent than a code
        let asks = {
            let u = lock(&self.prepare);
            u.asks() || u.restart.open()
        };
        if asks || !self.draw_code(p, c) {
            lock(&self.prepare).draw(c);
        }
    }
}
