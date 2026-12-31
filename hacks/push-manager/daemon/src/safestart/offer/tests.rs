use super::*;
use crate::tests::go::Folder;
use std::cell::{Cell, RefCell};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::symlink;

// Lines of a real Push: December 22 and 29.
const START: &str = r#"pid=705
commit_id=d760693acaaa4d5dcc559870d30d6bba5a54f912
2026-12-22T14:42:52.385336=info { "message": "Push 3 11.3.43 - started" }
"#;
const ASKS: &str = r#"2026-12-22T14:42:57.640473=info { "message": "Getting next version URL https://hardware-updates.ableton.com/api/v1/update/push3-12-release/1.2.23/" }
"#;
const YES: &str = r#"2026-12-22T14:42:59.401002=info { "message": "Response was 200" }
"#;
const NO: &str = r#"2026-12-22T14:42:59.401002=info { "message": "Response was 404" }
"#;
const LOST: &str = r#"2023-01-13T19:01:36.191480=error { "message": "Client request for next version failed: Connection (2)" }
"#;
const BEGINS: &str = r#"2026-12-22T14:44:16.028927=info { "message": "Starting upgrade to 2.4.17" }
2026-12-22T14:44:16.029562=info { "message": "Start writing software update" }
2026-12-22T14:44:17.026324=info { "message": "Software update state changed 'SWUpdateStatus::start' (0%)" }
"#;
const WRITES: &str = r#"2026-12-29T15:38:44.784629=info { "message": "Last message repeated 2 time(s): Software update state changed 'SWUpdateStatus::run' (7%)" }
2026-12-29T15:38:44.784629=info { "message": "Software update state changed 'SWUpdateStatus::run' (8%)" }
"#;
const STOPPED: &str = r#"2026-12-22T14:49:59.240615=info { "message": "Cancelling the update" }
2026-12-22T14:49:59.407833=info { "message": "Finished writing software update" }
2026-12-22T14:49:59.419340=info { "message": "Software update state changed 'SWUpdateStatus::failure' (0%)" }
2026-12-22T14:49:59.419381=info { "message": "Resetting failed update state" }
2026-12-22T14:50:00.408912=info { "message": "Software update failed" }
"#;
const DONE: &str = r#"2026-12-22T14:42:17.154471=info { "message": "Finished writing software update" }
2026-12-22T14:42:17.201100=info { "message": "Software update state changed 'SWUpdateStatus::run' (100%)" }
2026-12-22T14:42:17.358387=info { "message": "Software update state changed 'SWUpdateStatus::success' (100%)" }
2026-12-22T14:42:17.710944=info { "message": "Software update state changed 'SWUpdateStatus::done' (100%)" }
2026-12-22T14:42:18.155574=info { "message": "Software update successful" }
"#;
const OPENED: &str = r#"2026-12-29T15:37:28.569165=info { "message": "transfer-completed:download;peer-ip=::1;speed-kbs=5746.1;transferred-kb=6.665;duration-seconds=0.0011599;path="/opt/push3/products/push3/src/WebService/html/update.html"" }
"#;
const OTHER_PAGE: &str = r#"2026-12-29T15:37:28.569165=info { "message": "transfer-completed:download;peer-ip=::1;speed-kbs=5746.1;transferred-kb=6.665;duration-seconds=0.0011599;path="/opt/push3/products/push3/src/WebService/html/ssh.html"" }
"#;

struct Logs {
    folder: Folder,
    reader: Reader,
    now: Instant,
}

impl Logs {
    fn new(push: &[&str]) -> Logs {
        let folder = Folder::new();
        fs::write(folder.0.join("Push3.log"), push.concat()).unwrap();
        fs::write(folder.0.join("PushWebServiceCli.log"), "").unwrap();
        let reader = Reader::new(&folder.0);
        let now = Instant::now();
        Logs {
            folder,
            reader,
            now,
        }
    }

    fn add(&self, name: &str, text: &str) {
        let file = OpenOptions::new()
            .append(true)
            .open(self.folder.0.join(name));
        file.unwrap().write_all(text.as_bytes()).unwrap();
    }

    fn look(&mut self) -> &'static str {
        self.reader.look(self.now, || true)
    }

    /// After these lines more.
    fn then(&mut self, lines: &[&str]) -> &'static str {
        self.add("Push3.log", &lines.concat());
        self.look()
    }
}

#[test]
fn an_offer_is_an_answer_of_200_to_the_question_for_a_new_version() {
    for (lines, want) in [
        (&[START][..], ""),
        (&[START, ASKS], ""),
        (&[START, ASKS, NO], ""),
        (&[START, ASKS, YES], OFFERED),
        // two questions at once, as Push 1.2.23 asks
        (&[START, ASKS, ASKS, NO, YES], OFFERED),
        (&[START, ASKS, ASKS, YES, NO], OFFERED),
        // no answer, then a 200 to something else
        (&[START, ASKS, LOST, YES], ""),
        (&[START, YES], ""),
        // of the start before
        (&[START, ASKS, YES, START], ""),
        (&[START, ASKS, YES, "pid=812\n"], ""),
        (&[START, ASKS, YES, START, ASKS, NO], ""),
    ] {
        assert_eq!(Logs::new(lines).look(), want, "{lines:?}");
        let mut later = Logs::new(&[]);
        later.look();
        assert_eq!(later.then(lines), want, "as it is written: {lines:?}");
    }
}

#[test]
fn it_runs_from_its_start_until_it_failed_or_the_push_app_starts_again() {
    let mut logs = Logs::new(&[START, ASKS, YES]);
    assert_eq!(logs.look(), OFFERED);
    assert_eq!(logs.then(&[BEGINS]), RUNS);
    assert_eq!(logs.then(&[WRITES]), RUNS);
    assert_eq!(logs.then(&[STOPPED]), OFFERED);
    assert_eq!(logs.then(&[BEGINS, WRITES]), RUNS);
    // written, the Push starts again in a moment
    assert_eq!(logs.then(&[DONE]), RUNS);
    assert_eq!(logs.then(&[START]), "");
}

#[test]
fn a_line_that_comes_in_pieces_counts_once_it_is_whole() {
    let mut logs = Logs::new(&[START]);
    logs.look();
    let all = [ASKS, YES].concat();
    let (last, bytes) = (all.len() - 1, all.as_bytes());
    for i in 0..all.len() {
        logs.add("Push3.log", std::str::from_utf8(&bytes[i..=i]).unwrap());
        assert_eq!(logs.look(), if i == last { OFFERED } else { "" }, "{i}");
    }
}

/// We start in the middle of an update: after a crash of ours.
#[test]
fn an_update_from_before_our_start_is_known_and_is_old() {
    let mut logs = Logs::new(&[START, BEGINS, WRITES]);
    assert_eq!(logs.look(), RUNS);
    assert!(logs.reader.seen.old);
    assert_eq!(logs.then(&[STOPPED, BEGINS]), RUNS);
    assert!(!logs.reader.seen.old);
}

/// At power on after an update: we start before the Push app, and its log still ends with the update.
#[test]
fn without_a_push_app_the_end_of_the_log_is_from_before() {
    let mut logs = Logs::new(&[START, ASKS, YES, BEGINS, DONE]);
    assert_eq!(logs.reader.look(logs.now, || false), "");
    assert_eq!(logs.then(&[START, ASKS, YES]), OFFERED);
}

/// It crashes in the update: the updater can still write.
#[test]
fn an_update_goes_on_without_the_push_app() {
    let mut logs = Logs::new(&[START]);
    logs.look();
    logs.add("Push3.log", BEGINS);
    assert_eq!(logs.reader.look(logs.now, || false), RUNS);
}

#[test]
fn a_new_file_is_read_from_its_start() {
    let mut logs = Logs::new(&[START, ASKS, YES]);
    let path = logs.folder.0.join("Push3.log");
    assert_eq!(logs.look(), OFFERED);
    fs::write(&path, "pid=1\n").unwrap(); // smaller
    assert_eq!(logs.look(), "");
    // another file with the name, and not smaller
    let new = logs.folder.0.join("new");
    fs::write(&new, [START, ASKS, YES].concat()).unwrap();
    fs::rename(&new, &path).unwrap();
    assert_eq!(logs.look(), OFFERED);
    fs::remove_file(&path).unwrap();
    assert_eq!(logs.look(), OFFERED); // nothing new is known
    fs::write(&path, [START, ASKS, NO].concat()).unwrap();
    assert_eq!(logs.look(), "");
}

#[test]
fn of_a_long_log_only_the_end_is_read() {
    let noise = "2026-12-22T14:42:52.385336=info { \"message\": \"Hardware type: Push 3\" }\n";
    let long = noise.repeat((LAST as usize + 1000) / noise.len());
    assert_eq!(Logs::new(&[START, ASKS, YES, &long]).look(), "");
    let mut logs = Logs::new(&[&long, START, ASKS, YES]);
    assert_eq!(logs.look(), OFFERED);
    // later: a piece at each look, and nothing is lost
    logs.add("Push3.log", &[&long, BEGINS].concat());
    let looks = (0..20).take_while(|_| logs.look() != RUNS).count();
    assert!((3..20).contains(&looks), "{looks}");
}

#[test]
fn a_line_without_an_end_takes_no_memory() {
    let mut logs = Logs::new(&[START]);
    logs.look();
    for _ in 0..5 {
        logs.add("Push3.log", &"x".repeat(MOST as usize));
        logs.look();
        assert!(logs.reader.push.rest.capacity() <= 4 * MOST as usize);
    }
    assert_eq!(logs.then(&["\n", ASKS, YES]), OFFERED);
}

/// User ableton can write there.
#[test]
fn only_plain_files_are_read() {
    let mut logs = Logs::new(&[]);
    let path = logs.folder.0.join("Push3.log");
    let other = logs.folder.0.join("other");
    fs::write(&other, [START, ASKS, YES].concat()).unwrap();
    fs::remove_file(&path).unwrap();
    symlink(&other, &path).unwrap();
    assert_eq!(logs.look(), "");
    fs::remove_file(&path).unwrap();
    let made = std::process::Command::new("mkfifo").arg(&path).status();
    assert!(made.unwrap().success());
    assert_eq!(logs.look(), ""); // and does not hang
}

/// A name of a Set can be in a line.
#[test]
fn words_count_only_at_the_start_of_a_message() {
    let trick = r#"x=info { "message": "Loading /Sets/Software update state changed 'SWUpdateStatus::run' (1%).als" }
"#;
    assert_eq!(Logs::new(&[START, trick]).look(), "");
}

#[test]
fn the_update_page_counts_for_half_an_hour() {
    let mut logs = Logs::new(&[START]);
    let web = "PushWebServiceCli.log";
    logs.add(web, OPENED); // from before our start
    assert_eq!(logs.look(), "");
    logs.add(web, OTHER_PAGE);
    assert_eq!(logs.look(), "");
    logs.add(web, OPENED);
    assert_eq!(logs.look(), PAGE);
    assert_eq!(logs.then(&[ASKS, YES]), PAGE);
    logs.now += OPEN - Duration::from_secs(1);
    assert_eq!(logs.look(), PAGE);
    logs.now += Duration::from_secs(1);
    assert_eq!(logs.look(), OFFERED);
    logs.add(web, OPENED);
    assert_eq!(logs.then(&[BEGINS]), RUNS);
    // the Push starts again: over
    assert_eq!(logs.then(&[DONE, START]), "");
}

// ---- messages

struct Panel {
    prepared: Cell<&'static str>,
    live: Cell<bool>,
    works: Cell<bool>,
    said: RefCell<Vec<(String, u64)>>,
}

impl Place for Panel {
    fn prepared(&self) -> &'static str {
        self.prepared.get()
    }
    fn live(&self) -> bool {
        self.live.get()
    }
    fn say(&self, lines: &[&str], time: Duration) -> bool {
        if self.works.get() {
            let said = (lines[0].into(), time.as_secs());
            self.said.borrow_mut().push(said);
        }
        self.works.get()
    }
}

/// One look each 2 seconds.
struct Time {
    warn: Warn,
    now: Instant,
    panel: Panel,
}

impl Time {
    fn new(power_on: bool) -> Time {
        Time {
            warn: Warn::new(power_on),
            now: Instant::now(),
            panel: Panel {
                prepared: Cell::new(""),
                live: Cell::new(true),
                works: Cell::new(true),
                said: RefCell::default(),
            },
        }
    }

    /// The first words of all messages in this time.
    fn pass(&mut self, seconds: u64, word: &'static str) -> Vec<(String, u64)> {
        for _ in 0..seconds / 2 {
            self.warn.step(word, false, self.now, &self.panel);
            self.now += Duration::from_secs(2);
        }
        self.panel.said.take()
    }
}

fn offer() -> Vec<(String, u64)> {
    vec![("ABLETONOS UPDATE OFFERED".into(), 6)]
}
fn run() -> Vec<(String, u64)> {
    vec![("THE UPDATE RUNS, OUR SCREEN IS STILL ON".into(), 8)]
}

#[test]
fn an_offer_is_told_once_at_each_power_on_when_live_is_there() {
    let mut t = Time::new(true);
    t.panel.live.set(false);
    assert_eq!(t.pass(20, OFFERED), []);
    t.panel.live.set(true);
    assert_eq!(t.pass(100, OFFERED), offer());
    // Live is restarted: no second time
    assert_eq!(t.pass(10, ""), []);
    assert_eq!(t.pass(100, OFFERED), []);
    // our own restart, no power on
    assert_eq!(Time::new(false).pass(100, OFFERED), []);
}

/// Our script is not in Live.
#[test]
fn an_offer_does_not_wait_for_live_for_ever() {
    let mut t = Time::new(true);
    t.panel.live.set(false);
    assert_eq!(t.pass(58, OFFERED), []);
    assert_eq!(t.pass(10, OFFERED), offer());
}

/// The picture at power on, or an add-on, has the screen.
#[test]
fn what_was_not_shown_is_tried_again() {
    let mut t = Time::new(true);
    t.panel.works.set(false);
    assert_eq!(t.pass(10, OFFERED), []);
    t.panel.works.set(true);
    assert_eq!(t.pass(10, OFFERED), offer());
}

#[test]
fn nothing_is_told_to_who_has_prepared() {
    for word in [OFFERED, PAGE] {
        for prepared in ["restart", "starting", "unchecked", "ready"] {
            let mut t = Time::new(true);
            t.panel.prepared.set(prepared);
            assert_eq!(t.pass(100, word), [], "{word} {prepared}");
        }
    }
    let mut t = Time::new(true);
    t.panel.prepared.set("ready");
    assert_eq!(t.pass(100, RUNS), []);
    // prepared, but the power cycle has not come: the hook is still in the Push app
    let mut t = Time::new(true);
    t.panel.prepared.set("restart");
    assert_eq!(t.pass(100, RUNS), run());
}

#[test]
fn the_update_page_is_told_at_once_and_each_time() {
    let mut t = Time::new(false);
    t.panel.live.set(false);
    assert_eq!(t.pass(2, PAGE), offer());
    assert_eq!(t.pass(100, PAGE), []);
    assert_eq!(t.pass(10, ""), []);
    assert_eq!(t.pass(10, PAGE), offer());
    // it had the same words: not again for the offer
    let mut t = Time::new(true);
    assert_eq!(t.pass(10, PAGE), offer());
    assert_eq!(t.pass(100, OFFERED), []);
}

#[test]
fn a_run_is_told_once_and_only_in_its_first_minute() {
    let mut t = Time::new(false);
    assert_eq!(t.pass(4000, RUNS), run());
    // stopped, and tried again
    assert_eq!(t.pass(10, OFFERED), []);
    assert_eq!(t.pass(100, RUNS), run());
    // the screen was not free in the first minute
    let mut t = Time::new(false);
    t.panel.works.set(false);
    assert_eq!(t.pass(60, RUNS), []);
    t.panel.works.set(true);
    assert_eq!(t.pass(4000, RUNS), []);
}

#[test]
fn a_run_from_before_our_start_is_not_told() {
    let mut t = Time::new(false);
    for _ in 0..50 {
        t.warn.step(RUNS, true, t.now, &t.panel);
    }
    assert_eq!(t.panel.said.take(), []);
}

/// 960 wide. A letter is 7, the first line is 3 times as large, the others 2 times. No glyph but ASCII.
#[test]
fn the_messages_fit_on_the_screen() {
    for lines in [TELL_OFFER, TELL_RUN] {
        for (i, line) in lines.iter().enumerate() {
            let size = if i == 0 { 3 } else { 2 };
            assert!(line.len() * 7 * size <= 940, "{line}");
            assert!(line.bytes().all(|b| (b' '..=b'~').contains(&b)), "{line}");
        }
    }
}

#[test]
fn all_who_ask_get_the_word() {
    let offer = Offer::default();
    assert_eq!(offer.word(), "");
    offer.set(RUNS);
    assert_eq!(offer.word(), RUNS);
}
