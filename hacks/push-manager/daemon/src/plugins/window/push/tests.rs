//! A window for the screen of the Push, with a made-up program: a script that speaks the lines of
//! window/src/mirror/push.rs. The file `mode` beside it says what its plugin does: `held` (a menu lies
//! over the window and stays), `web` (the window is a web page), `far` (a question comes up away from
//! the window, once), `stale` (it says `over` while somebody looks, once), `slow` (it does not go, and
//! does not say why), `late` (it goes half a second after `close`, and hears nothing before), else
//! nothing.

use super::super::tests::store;
use super::*;
use crate::live::Live;
use crate::tests::go::until;
use crate::tests::part::Part;
use axum::body::Body;
use rustix::process::getegid;
use std::os::unix::fs::PermissionsExt;
use std::thread::{JoinHandle, sleep};

const SCRIPT: &str = r#"#!/bin/bash
here=$(dirname "$0")
echo $$ > "$here/pid"
exec 3<>"$5" || exit 3
if [ "$(cat "$here/mode")" = web ]; then
    echo "cannot web"
    echo "its window is a web page" >&2
    exit 1
fi
echo own
echo "class 000102030405060708090a0b0c0d0e0f"
echo "open 1190 740 Made Up"
closes=0; rests=0; ended=0; said=free; part=
while :; do
    if [ $ended = 1 ]; then
        sleep 0.1
    elif read -r -t 0.1 more; then
        line="$part$more"; part=
        echo "$line" >> "$here/heard"
        case "$line" in
            rest) rests=1 ;;
            close) closes=1 ;;
            wake) rests=0; closes=0; said=free ;;
        esac
    elif [ $? -lt 128 ]; then
        echo end >> "$here/heard"
        ended=1; closes=1
    else
        part="$part$more" # the time ran out in the middle of a line: its start is not lost
    fi
    mode=$(cat "$here/mode")
    if [ "$mode" = stale ]; then echo over; echo plain > "$here/mode"; fi
    if [ "$mode" = far ]; then echo "open 1363 844 Made Up"; echo "look 1279 812"; echo plain > "$here/mode"; fi
    if [ $rests = 1 ] || [ $closes = 1 ]; then
        if [ "$mode" = held ] && [ $said = free ]; then echo over; said=over; fi
        if [ "$mode" != held ] && [ $said = over ]; then echo free; said=free; fi
        if [ $closes = 1 ] && [ "$mode" = late ]; then sleep 0.5; exit 0; fi
        if [ $closes = 1 ] && [ "$mode" != held ] && [ "$mode" != slow ]; then exit 0; fi
    fi
    echo alive
done
"#;

fn windows(part: &Part) -> Arc<Windows> {
    Windows::new(&part.owner, Live::new(part.owner.clone()))
}

/// One window with the made-up program, as `start` runs it.
struct Made {
    part: Part,
    all: Arc<Windows>,
    store: Arc<Store>,
    folder: PathBuf,
    secret: String,
    stop: Stop,
    done: Option<JoinHandle<Result<(), String>>>,
}

impl Made {
    fn new(mode: &str) -> Made {
        let part = Part::new();
        let (all, store) = (windows(&part), store(&part));
        let plugin = part.owner.paths.vst3.join("A.vst3/Contents/x86_64-linux");
        fs::create_dir_all(plugin).unwrap();
        let folder = fs::canonicalize(&part.folder.0).unwrap().join("made");
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("mode"), mode).unwrap();
        fs::write(folder.join("heard"), "").unwrap();
        fs::write(folder.join("link.sock"), "").unwrap();
        let program = folder.join("program");
        fs::write(&program, SCRIPT).unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
        let mut session = Session::new("A.vst3".into(), Some(7));
        (session.push, session.linked) = (Some(OnPush::new()), Some(7));
        session.number = 1;
        let (secret, stop) = (session.secret.clone(), session.stop.clone());
        {
            let mut all = all.all();
            (all.number, all.session) = (1, Some(session));
        }
        let done = thread::spawn({
            let (all, folder, stop) = (all.clone(), folder.clone(), stop.clone());
            move || {
                let me = User {
                    name: "me".into(),
                    uid: geteuid().as_raw(),
                    gid: getegid().as_raw(),
                    home: folder.clone(),
                };
                let rooms = [folder.as_path()];
                let what = What {
                    program: &folder.join("program"),
                    bundle: Path::new("/made/A.vst3"),
                    windows: false,
                    socket: &folder.join("link.sock"),
                    live: None,
                    user: &me,
                    rooms: &rooms,
                };
                let ended = Shown::begin(&what).and_then(|shown| shown.watch(&all, 1, &stop));
                // as `start` does
                all.with(1, |s| (s.phase, s.input) = (Phase::Ended, None));
                ended
            }
        });
        Made {
            part,
            all,
            store,
            folder,
            secret,
            stop,
            done: Some(done),
        }
    }

    fn tell(&self, lines: &str) -> Result<Value, Refused> {
        self.all
            .push_tell(&self.store, [self.secret.clone(), lines.into()])
    }

    fn state(&self) -> Value {
        self.tell("").unwrap()
    }

    fn open(self) -> Made {
        until("the window is open", || self.state()["phase"] == "open");
        self
    }

    fn heard(&self) -> String {
        fs::read_to_string(self.folder.join("heard")).unwrap()
    }

    fn hears(&self, end: &str) {
        until(&format!("the program hears {end:?}"), || {
            self.heard().ends_with(end)
        });
    }

    fn lives(&self) -> bool {
        let pid = fs::read_to_string(self.folder.join("pid")).unwrap();
        Path::new("/proc").join(pid.trim()).exists()
    }

    fn end(&mut self) -> Result<(), String> {
        self.done.take().unwrap().join().unwrap()
    }
}

#[test]
fn the_screen_may_only_move_the_mouse() {
    for line in [
        "at 1 2",
        "at -5 900",
        "down 1",
        "up 3",
        "wheel -2",
        "strip 10 20 200",
    ] {
        assert!(is_line(line), "{line}");
    }
    for line in [
        "",
        "at",
        "at 1",
        "at 1 2 3",
        "at a b",
        " at 1 2",
        "down 1 ",
        "load /etc/passwd",
        "keep /x",
        "rest",
        "wake",
        "close",
        "send",
        "size 1 2 3",
    ] {
        assert!(!is_line(line), "{line:?}");
    }
}

#[test]
fn a_window_opens_takes_lines_rests_and_goes_when_asked() {
    let mut made = Made::new("").open();
    let state = made.state();
    assert_eq!(
        (&state["width"], &state["height"]),
        (&json!(1190), &json!(740))
    );
    assert_eq!(
        (&state["over"], &state["rests"]),
        (&json!(false), &json!(false))
    );
    // the picture is there for the screen, and its file has no name any more
    let strip = made.part.app.strip.get().unwrap();
    assert_eq!(strip.metadata().unwrap().len(), strip::SIZE);
    let names = fs::read_dir(&made.folder).unwrap().flatten();
    let named = |e: &fs::DirEntry| e.file_name().to_string_lossy().starts_with("push-hack-");
    assert_eq!(names.filter(named).count(), 0);
    // the page's list does not have it
    let ask = axum::http::Request::builder().uri("/api/plugins/window");
    let router = made.all.clone().router(|| None);
    let answer = Part::ask(router, ask.body(Body::empty()).unwrap());
    let answer: Value = serde_json::from_slice(answer.body()).unwrap();
    assert_eq!(answer["window"], Value::Null);
    // the route that the screen asks takes its texts, and says the same as `tell`
    let body = json!({ "window": made.secret, "lines": "" }).to_string();
    let ask = axum::http::Request::builder()
        .method("POST")
        .uri("/inside/window/tell")
        .header("content-type", "application/json");
    let router = made.all.clone().router({
        let store = made.store.clone();
        move || Some(store.clone())
    });
    let answer = Part::ask(router, ask.body(Body::from(body)).unwrap());
    assert_eq!(answer.status(), StatusCode::OK);
    let answer: Value = serde_json::from_slice(answer.body()).unwrap();
    assert_eq!(answer["phase"], "open");

    made.tell("at 5 6\ndown 1\nup 1").unwrap();
    made.hears("at 5 6\ndown 1\nup 1\n");
    for bad in ["load /etc/passwd", "at 1 2\n\nat 3 4", "rest"] {
        assert_eq!(made.tell(bad).unwrap_err().status, StatusCode::BAD_REQUEST);
    }
    assert!(made.tell(&"at 1 2\n".repeat(LINES / 7 + 1)).is_err());

    // at rest it gets no lines
    let rest = |made: &Made| {
        made.all
            .push_rest(&made.store, [made.secret.clone()])
            .unwrap()
    };
    rest(&made);
    rest(&made);
    made.hears("up 1\nrest\n");
    assert_eq!(made.tell("at 9 9").unwrap()["rests"], true);
    assert_eq!(made.heard(), "at 5 6\ndown 1\nup 1\nrest\n", "one rest");
    // the same window again: it wakes
    let again = ["A.vst3".into(), "7".into()];
    let woke = made.all.push_open(&made.store, again).unwrap();
    assert_eq!(
        (&woke["window"], &woke["over"]),
        (&json!(made.secret), &json!(false))
    );
    made.hears("rest\nwake\n");
    assert_eq!(made.state()["rests"], false);

    // somebody needs its device: not while the screen shows it
    assert!(!made.all.push_gives_back("A.vst3", 7));
    rest(&made);
    assert!(made.all.push_gives_back("A.vst3", 7));
    assert_eq!(made.end(), Ok(()));
    let all = "at 5 6\ndown 1\nup 1\nrest\nwake\nrest\nclose\n";
    assert_eq!(made.heard(), all);
    assert!(made.part.app.strip.get().is_none());
    assert!(!made.lives());
}

#[test]
fn a_rest_that_comes_before_the_program_is_told_later() {
    let made = Made::new("");
    // its thread has only just begun: the program's input is not the session's yet
    made.all
        .push_rest(&made.store, [made.secret.clone()])
        .unwrap();
    made.hears("rest\n");
    assert_eq!(made.state()["rests"], true);
    assert_eq!(made.heard(), "rest\n");
}

#[test]
fn a_window_that_was_told_to_close_ends_without_a_fault() {
    // this program hears `close`, and reads nothing more until it has gone
    let mut made = Made::new("late").open();
    made.all
        .push_rest(&made.store, [made.secret.clone()])
        .unwrap();
    made.all.with(1, |s| s.push.as_mut().unwrap().goes = true);
    made.hears("rest\nclose\n");
    // the screen wants it again, too late: that is no error of the plugin, and it is opened anew
    let again = ["A.vst3".into(), "7".into()];
    let woke = made.all.push_open(&made.store, again).unwrap();
    assert_eq!(woke["window"], json!(made.secret));
    assert_eq!(made.end(), Ok(()));
    assert_eq!(made.heard(), "rest\nclose\n");
}

#[test]
fn a_menu_that_is_said_while_somebody_looks_does_not_count() {
    let made = Made::new("stale").open();
    until("the program said it", || {
        fs::read_to_string(made.folder.join("mode")).unwrap().trim() == "plain"
    });
    // a later line of the program is here: the one before it was read
    fs::write(made.folder.join("mode"), "far").unwrap();
    until("the later line", || {
        made.all
            .with(1, |s| s.push.as_ref().unwrap().look.is_some())
            == Some(true)
    });
    assert_eq!(made.state()["over"], false);
    // nothing holds it: it can give its device back
    made.all
        .push_rest(&made.store, [made.secret.clone()])
        .unwrap();
    assert!(made.all.push_gives_back("A.vst3", 7));
}

#[test]
fn only_a_look_that_says_so_ends_a_window() {
    assert!(gone(&io::Error::from(io::ErrorKind::NotFound)));
    assert!(gone(&io::Error::from_raw_os_error(
        Errno::SRCH.raw_os_error()
    )));
    // no room for one more open file, no memory: we could not look
    for no in [Errno::MFILE, Errno::NFILE, Errno::NOMEM, Errno::ACCESS] {
        assert!(!gone(&io::Error::from_raw_os_error(no.raw_os_error())));
    }
}

#[test]
fn a_question_away_from_the_window_is_told_to_the_screen_once() {
    let made = Made::new("plain").open();
    assert_eq!(made.state()["look"], Value::Null);
    // the program found one in the middle of Live's screen
    fs::write(made.folder.join("mode"), "far").unwrap();
    let said = std::cell::RefCell::new(Value::Null);
    until("the screen hears where it is", || {
        *said.borrow_mut() = made.state();
        said.borrow()["look"] != Value::Null
    });
    let said = said.into_inner();
    assert_eq!(said["look"], json!([1279, 812]));
    // with the size that reaches it, never before it
    assert_eq!(
        (&said["width"], &said["height"]),
        (&json!(1363), &json!(844))
    );
    assert_eq!(made.state()["look"], Value::Null, "once");
}

#[test]
fn a_menu_holds_the_window_and_nobody_ends_it() {
    let mut made = Made::new("held").open();
    made.all
        .push_rest(&made.store, [made.secret.clone()])
        .unwrap();
    until("it says that a menu is open", || {
        made.state()["over"] == true
    });
    // nobody takes its place, and nobody gets its device
    let other = ["A.vst3".into(), "8".into()];
    let no = made.all.push_open(&made.store, other).unwrap_err();
    assert_eq!(no.status, StatusCode::CONFLICT);
    assert!(no.text.starts_with("A still has a menu"), "{}", no.text);
    assert!(!made.all.push_gives_back("A.vst3", 7));
    // the screen opens it again, and hears that a menu is there
    let again = ["A.vst3".into(), "7".into()];
    assert_eq!(
        made.all.push_open(&made.store, again).unwrap()["over"],
        true
    );
    made.hears("rest\nwake\n");

    // Push Manager wants it gone: it is asked, and stays while the menu is there
    made.stop.stop();
    made.hears("wake\nclose\n");
    sleep(Duration::from_millis(700));
    assert!(made.lives());
    assert!(!made.done.as_ref().unwrap().is_finished());
    // the menu goes: so does the window, by itself
    fs::write(made.folder.join("mode"), "").unwrap();
    assert_eq!(made.end(), Ok(()));
    assert!(!made.lives());
}

#[test]
fn another_window_comes_only_when_this_one_has_gone() {
    let mut made = Made::new("").open();
    // another device of the plugin. This build has no program for it, which is its own error
    let other = ["A.vst3".into(), "8".into()];
    let new = made.all.push_open(&made.store, other).unwrap();
    assert_ne!(new["window"], json!(made.secret));
    // ours was asked to go, and the new one waited for its end: it was never put away while it ran
    assert_eq!(made.end(), Ok(()));
    assert_eq!(made.heard(), "rest\nclose\n");
    assert!(made.stop.stopped());
    assert!(made.tell("").is_err());
}

#[test]
fn a_page_does_not_take_a_window_that_the_push_shows() {
    let mut made = Made::new("").open();
    let no = made.all.push_away(true).unwrap_err();
    assert_eq!((no.status, &*no.text), (StatusCode::CONFLICT, ON_PUSH));
    assert_eq!(made.heard(), "", "it was not even put to rest");
    assert_eq!(made.state()["rests"], false);
    // nobody looks at it any more: it goes first, then the page gets its window
    made.all
        .push_rest(&made.store, [made.secret.clone()])
        .unwrap();
    assert!(made.all.push_away(true).is_ok());
    assert_eq!(made.end(), Ok(()));
    assert_eq!(made.heard(), "rest\nclose\n");
}

#[test]
fn a_window_that_does_not_go_in_time_keeps_its_place() {
    // a menu that the program has not told of yet: it holds the window, and nothing says why
    let mut made = Made::new("slow").open();
    let other = ["A.vst3".into(), "8".into()];
    let no = made.all.push_open(&made.store, other).unwrap_err();
    assert_eq!(no.status, StatusCode::CONFLICT);
    assert!(no.text.starts_with("A is still closing"), "{}", no.text);
    // it is still the session, and can be woken
    assert!(made.lives());
    assert_eq!(made.state()["phase"], "open");
    let again = ["A.vst3".into(), "7".into()];
    assert_eq!(
        made.all.push_open(&made.store, again).unwrap()["window"],
        json!(made.secret)
    );
    made.hears("rest\nclose\nwake\n");
    made.stop.stop();
    fs::write(made.folder.join("mode"), "").unwrap();
    assert_eq!(made.end(), Ok(()));
}

#[test]
fn a_device_that_is_gone_ends_the_window_at_once() {
    let mut made = Made::new("held").open();
    fs::remove_file(made.folder.join("link.sock")).unwrap();
    assert_eq!(made.end(), Err(NOT_IN_SET.into()));
    // nothing in Live can wait for it any more: it was not asked
    assert!(!made.lives());
    assert_eq!(made.heard(), "");
    assert!(made.part.app.strip.get().is_none());
}

#[test]
fn a_window_that_is_a_web_page_says_so() {
    let mut made = Made::new("web");
    assert_eq!(made.end(), Err(WEB.into()));
    assert!(made.part.app.strip.get().is_none());
    assert_eq!(made.state()["phase"], "ended");
}

#[test]
fn a_window_in_a_page_is_not_the_screens() {
    let part = Part::new();
    let (all, store) = (windows(&part), store(&part));
    let plugin = part.owner.paths.vst3.join("A.vst3/Contents/x86_64-linux");
    fs::create_dir_all(plugin).unwrap();
    let mut session = Session::new("A.vst3".into(), Some(7));
    (session.phase, session.linked) = (Phase::Open, Some(7));
    let secret = session.secret.clone();
    all.all().session = Some(session);
    // the screen of the Push does not take it away, and cannot speak to it
    let open = |device: &str| all.push_open(&store, ["A.vst3".into(), device.into()]);
    let no = open("7").unwrap_err();
    assert_eq!((no.status, &*no.text), (StatusCode::CONFLICT, IN_PAGE));
    let no = all.push_tell(&store, [secret.clone(), "at 1 2".into()]);
    assert_eq!(no.unwrap_err().status, StatusCode::NOT_FOUND);
    assert!(all.push_rest(&store, [secret.clone()]).is_ok());
    assert!(all.push_away(false).is_ok() && all.push_away(true).is_ok());
    assert!(!all.push_gives_back("A.vst3", 7));
    assert!(all.mine(&secret, |s| s.push.is_none()).unwrap());
    // nothing has the other devices
    assert!(all.push_gives_back("A.vst3", 8));
    assert!(all.push_gives_back("B.vst3", 7));
    // no such plugin, no number
    assert!(open("x").is_err());
    let none = all.push_open(&store, ["Nope.vst3".into(), "7".into()]);
    assert_eq!(none.unwrap_err().status, StatusCode::NOT_FOUND);
    // a window that nobody has: refused, also on the route that the screen asks
    let body = json!({ "window": "nobody", "lines": "" }).to_string();
    let ask = axum::http::Request::builder()
        .method("POST")
        .uri("/inside/window/tell")
        .header("content-type", "application/json");
    let router = all.clone().router({
        let store = store.clone();
        move || Some(store.clone())
    });
    let answer = Part::ask(router, ask.body(Body::from(body)).unwrap());
    assert_eq!(answer.status(), StatusCode::FORBIDDEN);
}

#[test]
fn the_picture_gets_a_new_file_that_is_ours() {
    let part = Part::new();
    let folder = fs::canonicalize(&part.folder.0).unwrap();
    let me = User {
        name: "me".into(),
        uid: geteuid().as_raw(),
        gid: getegid().as_raw(),
        home: folder.clone(),
    };
    // the first folder is not there: the next one
    let rooms = [Path::new("/nowhere/at/all"), folder.as_path()];
    let (file, path) = room(&rooms, &me).unwrap();
    assert_eq!(path.parent(), Some(folder.as_path()));
    let is = fs::symlink_metadata(&path).unwrap();
    assert!(is.is_file());
    assert_eq!(is.permissions().mode() & 0o777, 0o600);
    assert_eq!(file.metadata().unwrap().len(), strip::SIZE);
    assert_eq!(strip::head(&file), None, "no picture yet");
    // another name each time
    let (_, other) = room(&rooms, &me).unwrap();
    assert_ne!(path, other);
    assert!(room(&rooms[..1], &me).is_err());
}
