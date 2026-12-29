pub mod made;

use super::*;
use crate::run::Stop;
use crate::tests::go::until;
use crate::tests::part::Part;
use crate::web::busy;
use axum::http::Request;
use made::{ALL, Made, World, good, times};
use prefs::tests::sample;
use stack::{Action, NOT_SAFE};
use std::fs;
use std::sync::mpsc;

const LIVE: &str = "Live 12.4.25b1";
const ON: &str = r#"{"enabled": true}"#;
const OFF: &str = r#"{"enabled": false}"#;

/// `Live` over a made-up Push, without a guard. The turn is always free.
struct Bench {
    part: Part,
    made: Arc<Made>,
    live: Arc<Live>,
}

impl Bench {
    /// `on`: the switch in the file. None: no file.
    fn new(on: Option<u8>, made: Arc<Made>) -> Bench {
        Bench::with(on, made, times(), |_| {})
    }

    fn with(
        on: Option<u8>,
        made: Arc<Made>,
        times: Times,
        hello: impl FnOnce(&mut Value),
    ) -> Bench {
        let part = Part::with(hello);
        let live = Live::with(part.owner.clone(), made.clone(), times, None);
        let bench = Bench { part, made, live };
        if let Some(on) = on {
            fs::create_dir(bench.part.owner.paths.configs.join(LIVE)).unwrap();
            fs::write(bench.file(), sample(on)).unwrap();
        }
        bench
    }

    fn file(&self) -> PathBuf {
        let configs = &self.part.owner.paths.configs;
        configs.join(LIVE).join("Preferences.cfg")
    }

    fn begin(&self) -> Busy {
        self.part.owner.begin(Turn::Restart, |_| busy()).unwrap()
    }

    /// Until the turn is back.
    #[track_caller]
    fn idle(&self) {
        until("the turn is back", || self.part.owner.now() == Now::Nothing);
        assert!(!self.live.busy());
    }

    /// A restart whose changes only say "work".
    #[track_caller]
    fn restart(&self, scan: Option<bool>) {
        let made = self.made.clone();
        let work = Work::new(self.begin(), move |_| made.call("work"), || {});
        self.live.restart(work, scan).unwrap();
        self.idle();
    }

    fn ask(&self, method: &str, body: &str) -> (u16, String) {
        let request = Request::builder().method(method).uri("/api/vst3");
        let request = request.body(Body::from(body.to_owned())).unwrap();
        let answer = Part::ask(routes(self.live.clone()), request);
        let body = String::from_utf8(answer.body().to_vec()).unwrap();
        (answer.status().as_u16(), body)
    }

    fn get(&self) -> Value {
        let (status, body) = self.ask("GET", "");
        assert_eq!(status, 200);
        serde_json::from_str(&body).unwrap()
    }

    fn marked(&self) -> bool {
        self.live.stack().marked()
    }
}

/// Nobody can look, and the script always says yes.
fn blind() -> Arc<Made> {
    Made::blind(|_, _| Ok(()))
}

// ── the switch ────────────────────────────────────────

#[test]
fn vst3_state_and_plugins() {
    let b = Bench::new(Some(1), blind());
    for name in ["A.vst3", "B.vst3", "other", "C.vst3.new"] {
        fs::create_dir(b.part.owner.paths.vst3.join(name)).unwrap();
    }
    let want =
        json!({ "state": "on", "file": b.file(), "plugins": 2, "busy": false, "asks": false });
    assert_eq!((b.get(), b.live.scan()), (want, Scan::On));
    fs::write(b.file(), sample(0)).unwrap();
    assert_eq!(
        (&b.get()["state"], b.live.scan()),
        (&json!("off"), Scan::Off)
    );

    let b = Bench::new(None, blind());
    let want = json!({
        "state": "unknown", "plugins": 0, "busy": false, "asks": false,
        "error": "no Live Preferences.cfg found",
    });
    assert_eq!((b.get(), b.live.scan()), (want, Scan::Unknown));
}

#[test]
fn vst3_set_changes_flag_and_restarts() {
    let b = Bench::new(Some(0), blind());
    let yes = "{\n  \"restarting\": true\n}\n";
    assert_eq!(b.ask("POST", ON), (200, yes.into()));
    b.idle();
    assert_eq!(b.get()["state"], "on");
    assert_eq!(b.made.calls(), ["stop", "start"]);
    let backup = &b.part.owner.paths.backup;
    assert_eq!(fs::read(backup).unwrap(), sample(0));
    b.part.took(&["Restart", "Restart over"]);
}

/// Scanned plugins do not show on Push without its Plugins category. Off leaves it as it is.
#[test]
fn vst3_on_shows_the_plugins_category() {
    let b = Bench::new(Some(0), blind());
    let folder = b.part.owner.paths.push_display.clone();
    let flag = folder.join(crate::plugins::FLAG);
    let ask = |body| {
        assert_eq!(b.ask("POST", body).0, 200);
        b.idle();
        b.get()
    };
    // no Push Display: scanning goes on all the same
    fs::remove_dir(&folder).unwrap();
    let state = ask(ON);
    assert_eq!(
        (&state["state"], &state["error"]),
        (&json!("on"), &json!(null))
    );
    assert!(!folder.exists());
    fs::create_dir(&folder).unwrap();
    assert_eq!(ask(OFF)["state"], "off");
    assert!(!flag.exists());
    assert_eq!(ask(ON)["state"], "on");
    assert!(flag.exists());
    assert_eq!(ask(OFF)["state"], "off");
    assert!(flag.exists());
    // cannot be written: the page says so, and scanning is on
    fs::remove_file(&flag).unwrap();
    std::os::unix::fs::symlink("no/such", &flag).unwrap();
    let state = ask(ON);
    let error = state["error"].as_str().unwrap_or_default();
    let no = "Push's own Plugins category could not be turned on: No such file or directory";
    assert!(error.starts_with(no), "{state}");
    assert_eq!(state["state"], "on");
}

#[test]
fn vst3_same_value_does_nothing() {
    let b = Bench::new(Some(1), blind());
    let no = "{\n  \"restarting\": false\n}\n";
    assert_eq!(b.ask("POST", ON), (200, no.into()));
    assert!(b.made.calls().is_empty() && b.part.turns.log().is_empty());
    assert!(!b.part.owner.paths.backup.exists());
}

#[test]
fn vst3_bad_layout_never_stops_live() {
    let b = Bench::new(Some(0), blind());
    fs::write(b.file(), "garbage").unwrap();
    let layout = "unexpected Preferences.cfg layout";
    let (status, body) = b.ask("POST", ON);
    assert_eq!((status, body.trim()), (422, layout));
    let state = b.get();
    assert_eq!(
        (&state["state"], &state["error"]),
        (&json!("unknown"), &json!(layout))
    );
    fs::remove_file(b.file()).unwrap();
    let (status, body) = b.ask("POST", ON);
    assert_eq!(
        (status, body.trim()),
        (422, "no Live Preferences.cfg found")
    );
    assert!(b.made.calls().is_empty() && b.part.turns.log().is_empty());
}

#[test]
fn vst3_backup_failure_never_stops_live() {
    let b = Bench::new(Some(0), blind());
    fs::write(b.part.owner.paths.backup.parent().unwrap(), "").unwrap(); // a file, not a folder
    let (status, body) = b.ask("POST", ON);
    assert_eq!(status, 500);
    assert!(body.starts_with("backup: "), "{body}");
    assert!(b.made.calls().is_empty() && b.part.turns.log().is_empty());
}

#[test]
fn vst3_stop_failure_still_starts() {
    let made = Made::blind(|_, action| match action {
        Action::Stop => Err("boom".into()),
        Action::Start => Ok(()),
    });
    let b = Bench::new(Some(0), made);
    assert_eq!(b.ask("POST", ON).0, 200);
    b.idle();
    assert_eq!(b.made.calls(), ["stop", "start"]);
    assert_eq!(b.get()["state"], "off");
}

/// Refused: nothing has been touched.
#[test]
fn the_turn_comes_before_the_stop() {
    let (part, made) = (Part::new(), blind());
    let live = Live::with(part.owner.clone(), made.clone(), times(), None);
    fs::create_dir(part.owner.paths.configs.join(LIVE)).unwrap();
    let file = part.owner.paths.configs.join(LIVE).join("Preferences.cfg");
    fs::write(file, sample(0)).unwrap();
    let _update = part.app.link.turn(Turn::Update).unwrap();
    let no = live.switch(true).unwrap_err();
    assert_eq!(
        (no.status, no.text.as_str()),
        (StatusCode::CONFLICT, crate::turns::UPDATE)
    );
    assert!(made.calls().is_empty());
    assert_eq!(part.owner.now(), Now::Nothing);
}

/// F36, F34 and the methods.
#[test]
fn vst3_bad_requests() {
    let b = Bench::new(Some(0), blind());
    let long = format!("{ON}{}", " ".repeat(MOST));
    for body in [
        "",
        "{}",
        "null",
        "true",
        "[true]",
        r#"{"enabled": 1}"#,
        r#"{"enabled": "true"}"#,
        r#"{"enabled": null}"#,
        r#"{"Enabled": true}"#,
        r#"{"enabled": true} x"#,
        r#"{"enabled": true}{}"#,
        r#"{"enabled": true"#,
        &long,
    ] {
        let (status, text) = b.ask("POST", body);
        let want = (400, r#"bad JSON: need {"enabled": bool}"#);
        assert_eq!((status, text.trim()), want, "{body:.40}");
    }
    for method in ["PUT", "DELETE", "PATCH"] {
        let (status, text) = b.ask(method, ON);
        assert_eq!((status, text.trim()), (405, "GET or POST only"));
    }
    assert!(b.made.calls().is_empty());
    let more = r#" {"more": [1], "enabled": true} "#;
    assert_eq!(b.ask("POST", more).0, 200);
    b.idle();
    assert_eq!(b.get()["state"], "on");

    let read_only = |hello: &mut Value| hello["read_only"] = json!(true);
    let b = Bench::with(Some(0), blind(), times(), read_only);
    let (status, text) = b.ask("POST", "x");
    assert_eq!((status, text.trim()), (403, "read-only mode"));
    assert_eq!(b.get()["state"], "off");
}

/// F35, and who else is at work. Nothing stops, nobody asks for the turn.
#[test]
fn vst3_refused_while_something_goes_on() {
    let b = Bench::new(Some(0), blind());
    let no = |want: &str| {
        let (status, text) = b.ask("POST", ON);
        assert_eq!((status, text.trim()), (409, want));
    };
    let other = "Something else is being changed. Try again in a moment.";
    for (turn, text) in [
        (
            Turn::Job,
            "A plugin job is running. Try again when it is done.",
        ),
        (Turn::Change, other),
        (Turn::Restart, other), // Live is back, the rest is not done
    ] {
        let turn = b.part.owner.begin(turn, |_| busy()).unwrap();
        no(text);
        drop(turn);
    }
    b.live.lock().busy = true;
    let turn = b.begin();
    no("a restart is already running");
    drop(turn);
    b.live.lock().busy = false;
    b.part.owner.started(Err("No room.".into()));
    no("No room.");
    assert!(b.made.calls().is_empty());

    let app = &b.part.app;
    let starts = Owner::new(app).unwrap(); // nobody said `started`
    let live = Live::with(starts, blind(), times(), None);
    let text = live.switch(true).unwrap_err().text;
    assert_eq!(
        text,
        "Push Manager is still starting. Try again in a moment."
    );
}

/// The switch is so already: an installer that waits for the user goes on.
#[test]
fn a_switch_that_changes_nothing_ends_nothing() {
    let b = Bench::new(Some(0), blind());
    let stop = Stop::default();
    let _job = b.part.owner.begin(Turn::Job, |_| busy()).unwrap();
    let _lent = b.part.owner.lend(&stop);
    assert!(matches!(b.live.switch(false), Ok(false)));
    assert!(!stop.stopped());
}

// ── restart ────────────────────────────────────────────

#[test]
fn restart() {
    let b = Bench::new(Some(0), blind());
    let (say, go) = mpsc::channel::<()>();
    let made = b.made.clone();
    let work = move |_| {
        made.call("work");
        go.recv().unwrap();
    };
    let work = Work::new(b.begin(), work, || {});
    b.live.restart(work, None).unwrap();
    // shares busy with the switch
    let (status, text) = b.ask("POST", ON);
    assert_eq!((status, text.trim()), (409, "a restart is already running"));
    assert!(b.live.busy() && b.get()["busy"] == true);
    say.send(()).unwrap();
    b.idle();
    assert_eq!(b.made.calls(), ["stop", "work", "start"]);
    assert_eq!(b.get()["state"], "off");
    assert!(!b.part.owner.paths.backup.exists());
}

#[test]
fn restart_starts_live_after_a_panic() {
    let b = Bench::new(Some(1), blind());
    let (made, live) = (b.made.clone(), b.live.clone());
    let after = move || made.call(if live.busy() { "still busy" } else { "after" });
    let work = Work::new(b.begin(), |_| panic!("boom"), after);
    b.live.restart(work, Some(true)).unwrap();
    b.idle();
    assert_eq!(b.made.calls(), ["stop", "start", "after"]);
    assert!(!b.marked());
}

/// Live is not gone: nothing is done, but the turn and `after` come.
#[test]
fn no_work_when_live_does_not_end() {
    let made = Made::new(|_, _| Ok(()));
    made.world().hard = true;
    let b = Bench::new(Some(0), made);
    let (made, after) = (b.made.clone(), b.made.clone());
    let work = Work::new(
        b.begin(),
        move |_| made.call("work"),
        move || after.call("after"),
    );
    b.live.restart(work, Some(true)).unwrap();
    b.idle();
    assert_eq!(b.made.calls(), ["stop", "after"]);
    let state = b.get();
    assert_eq!(state["state"], "off");
    let error = state["error"].as_str().unwrap();
    assert!(error.starts_with(stack::NOT_STOPPED), "{error}");
    assert!(b.marked());
}

#[test]
fn restart_with_scan() {
    let b = Bench::new(Some(0), blind());
    let (live, seen) = (b.live.clone(), Arc::new(Mutex::new(Scan::Unknown)));
    let see = seen.clone();
    let work = move |_| *see.lock().unwrap() = live.scan();
    let work = Work::new(b.begin(), work, || {});
    b.live.restart(work, Some(true)).unwrap();
    b.idle();
    assert_eq!(b.made.calls(), ["stop", "start"]);
    assert_eq!((*seen.lock().unwrap(), b.live.scan()), (Scan::On, Scan::On));
    assert!(b.part.owner.paths.backup.exists());
}

#[test]
fn restart_unknown_flag() {
    let b = Bench::new(Some(0), blind());
    fs::write(b.file(), "garbage").unwrap();
    let made = b.made.clone();
    let work = Work::new(b.begin(), |_| {}, move || made.call("after"));
    let no = b.live.restart(work, Some(true)).unwrap_err();
    assert_eq!(no.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(b.part.owner.now(), Now::Nothing);
    assert!(b.made.calls().is_empty() && !b.live.busy());
    b.restart(None); // needs no switch
    assert_eq!(b.made.calls(), ["stop", "work", "start"]);
}

#[test]
fn set_writes_marker() {
    let made = Made::blind(|_, _| Ok(()));
    let b = Bench::new(Some(0), made);
    let marker = b.part.owner.paths.marker.clone();
    b.made.world().script = Some(Box::new(move |_, action| {
        assert!(marker.exists(), "no marker at {action:?}");
        Ok(())
    }));
    assert_eq!(b.ask("POST", ON).0, 200);
    b.idle();
    assert_eq!((b.made.calls().len(), b.marked()), (2, false));
}

#[test]
fn flag_fails_is_shown() {
    let b = Bench::new(Some(0), blind());
    let configs = b.part.owner.paths.configs.clone();
    b.made.world().script = Some(Box::new(move |_, action| {
        if action == Action::Stop {
            fs::remove_dir_all(configs.join(LIVE)).unwrap(); // gone while Live is stopped
        }
        Ok(())
    }));
    b.restart(Some(true));
    let want = "Plugin scanning could not be switched on: no Live Preferences.cfg found.";
    assert_eq!(b.live.trouble(), want);
    assert_eq!(b.made.calls(), ["stop", "work", "start"]);
}

/// Live saves its settings until it is stopped. The switch must change one byte of that file, not
/// bring back the one from before.
#[test]
fn flag_uses_fresh_file() {
    let behind = |text: &str, on| [text.as_bytes(), &sample(on)].concat();
    let saved = "Live saved this just now";
    for (now, want) in [
        (behind(saved, 0), behind(saved, 1)),
        (behind("x", 1), behind("x", 1)),
        (b"another format".to_vec(), b"another format".to_vec()),
        (Vec::new(), Vec::new()),
        (sample(0), sample(1)),
    ] {
        for switch in [true, false] {
            let b = Bench::new(Some(0), blind());
            let (file, data) = (b.file(), now.clone());
            b.made.world().script = Some(Box::new(move |_, action| {
                if action == Action::Stop {
                    fs::write(&file, &data).unwrap();
                }
                Ok(())
            }));
            if switch {
                assert_eq!(b.ask("POST", ON).0, 200);
                b.idle();
                assert_eq!(b.made.calls(), ["stop", "start"]);
            } else {
                b.restart(Some(true));
            }
            assert_eq!(fs::read(b.file()).unwrap(), want);
            let bad = prefs::flag(&now).is_err();
            let page =
                "Plugin scanning could not be switched on: unexpected Preferences.cfg layout.";
            assert_eq!(b.live.trouble(), if bad { page } else { "" });
            // a good backup is not lost for a bad file
            let backup = fs::read(&b.part.owner.paths.backup).unwrap();
            assert!(prefs::flag(&backup).is_ok(), "{backup:?}");
        }
    }
}

/// `stopped` gets the end of its time: 60 s from the end of the old Live, the pause is in it.
#[test]
fn changes_have_an_end() {
    let time = |pause, changes| Times {
        pause: Duration::from_millis(pause),
        changes: Duration::from_millis(changes),
        ..times()
    };
    let b = Bench::with(Some(0), Made::new(good), time(50, 5000), |_| {});
    let (say, hear) = mpsc::channel();
    let work = move |until| say.send((Instant::now(), until)).unwrap();
    let work = Work::new(b.begin(), work, || {});
    b.live.restart(work, None).unwrap();
    b.idle();
    let (now, until) = hear.recv().unwrap();
    let gone = b.made.world().gone;
    assert_eq!(gone, None); // Live runs
    let left = until - now;
    assert!(
        left <= Duration::from_millis(4950) && left > Duration::from_millis(3000),
        "{left:?}"
    );

    // all of it is used up
    let b = Bench::with(Some(0), Made::new(good), time(40, 20), |_| {});
    assert_eq!(b.ask("POST", ON).0, 200);
    b.idle();
    assert_eq!(b.live.scan(), Scan::Off);
    let page = "Plugin scanning could not be switched on: there was not enough time.";
    assert_eq!(b.live.trouble(), page);
    // the next one clears it
    b.restart(None);
    assert_eq!(b.live.trouble(), "");
}

/// We gave up after 60 s, and then Live came. The page must not say "Turn Push off and on" for ever,
/// and the marker goes.
#[test]
fn live_comes_after_we_gave_up() {
    let made = Made::new(|w, action| {
        w.gone(&ALL);
        if action == Action::Start {
            w.up(&ALL[..2]);
        }
        Ok(())
    });
    let old = made.world().list[2].clone();
    let b = Bench::new(Some(0), made);
    b.restart(None);
    let still = |when: &str, change: fn(&mut World)| {
        change(&mut b.made.world());
        assert!(b.get()["error"].is_string() && b.marked(), "{when}");
    };
    still("no Live", |_| {});
    b.made.world().list.push(old);
    still("only the old one", |_| {});
    still("not 3 s old", |w| {
        w.gone(&[look::Part::Live]);
        w.up(&[look::Part::Live]);
        w.young = true;
    });
    still("no look possible", |w| (w.young, w.blind) = (false, true));
    b.live.lock().busy = true;
    still("a restart goes on", |w| w.blind = false);
    b.live.lock().busy = false;
    assert_eq!(b.get().get("error"), None);
    assert!(!b.marked());
    b.made.world().gone(&ALL); // Live ended later: another story
    assert_eq!(b.live.trouble(), "");
}

/// We ended in the half second before the stop: Live is left alone.
#[test]
fn no_stop_when_we_have_ended() {
    let times = Times {
        answer: Duration::from_millis(300),
        ..times()
    };
    let b = Bench::with(Some(0), blind(), times, |_| {});
    let made = b.made.clone();
    let after = b.made.clone();
    let work = Work::new(
        b.begin(),
        move |_| made.call("work"),
        move || after.call("after"),
    );
    b.live.restart(work, None).unwrap();
    b.part.end();
    b.idle();
    assert_eq!((b.made.calls(), b.marked()), (vec!["after".into()], false));
}

/// A bug of ours while Live is off: Live comes back, and so does the turn.
#[test]
fn a_panic_of_ours_leaves_no_live_off() {
    let b = Bench::new(Some(0), Made::new(good));
    // the first start panics in the middle, before Live is there
    b.made.world().script = Some(Box::new(|w, action| {
        w.gone(&ALL);
        if action == Action::Start {
            // the script must be put back first, so the second one finds it
            w.script = Some(Box::new(good));
            panic!("asked for");
        }
        Ok(())
    }));
    let after = b.made.clone();
    let work = Work::new(b.begin(), |_| {}, move || after.call("after"));
    b.live.restart(work, None).unwrap();
    b.idle();
    assert_eq!(b.made.calls(), ["stop", "start", "start", "after"]);
    assert!(!b.marked() && b.live.number().is_some());
}

/// No marker on the disk: said on the page, and `after` comes.
#[test]
fn not_safe_is_shown() {
    let b = Bench::with(Some(0), Made::new(good), times(), |hello| {
        let marker = hello["plugins"]["backup"].as_str().unwrap().to_owned() + "/no/marker";
        hello["plugins"]["marker"] = json!(marker);
    });
    let backup = &b.part.owner.paths.backup;
    fs::create_dir(backup.parent().unwrap()).unwrap();
    fs::write(backup, "").unwrap();
    let made = b.made.clone();
    let after = b.made.clone();
    let work = Work::new(
        b.begin(),
        move |_| made.call("work"),
        move || after.call("after"),
    );
    b.live.restart(work, None).unwrap();
    b.idle();
    assert_eq!(b.made.calls(), ["after"]);
    assert_eq!(b.get()["error"], NOT_SAFE);
}

/// The marker is there from one that died. Live comes back also beside another turn, and
/// although nothing else of ours can work.
#[test]
fn recover_needs_no_turn() {
    let long = Duration::from_secs(3600);
    for ends in [false, true] {
        let part = Part::new();
        let _update = part.app.link.turn(Turn::Update).unwrap();
        if ends {
            part.end();
        }
        part.owner.started(Err("Broken.".into()));
        let made = Made::new(good);
        let live = Live::with(part.owner.clone(), made.clone(), times(), None);
        live.recover_after(long);
        assert!(made.calls().is_empty() && !live.is_off());
        live.stack().mark().unwrap();
        made.world().gone(&ALL);
        assert!(live.is_off());
        live.recover_after(long);
        assert_eq!(made.calls(), ["start"], "{ends}");
        assert!(!live.is_off() && !live.busy() && live.trouble().is_empty());
        part.took(&["Update", "Recover", "Recover over"]);
    }
}

/// It does not come back: the page says so.
#[test]
fn recover_says_what_is_wrong() {
    let b = Bench::new(Some(0), Made::blind(|_, _| Err("no".into())));
    b.live.stack().mark().unwrap();
    b.live.recover_after(Duration::from_secs(3600));
    let page = "Live could not be started again: push3 start: no. Turn Push off and on.";
    assert_eq!((b.live.trouble().as_str(), b.marked()), (page, true));
}

#[test]
fn which_live_runs_now() {
    let b = Bench::new(None, Made::new(good));
    let live = b.made.world().list[2].clone();
    assert_eq!(b.live.number(), Some(live.number));
    let ago = b.live.started().unwrap().elapsed().unwrap();
    assert!(
        ago >= Duration::from_secs(3) && ago < Duration::from_secs(5),
        "{ago:?}"
    );
    b.made.world().gone(&[look::Part::Live]);
    assert_eq!((b.live.number(), b.live.started()), (None, None));
    b.made.world().blind = true;
    assert_eq!(b.live.number(), None);
}

/// Script, folders and environment of the real one: what hello says.
#[test]
fn the_guard_gets_the_environment_of_hello() {
    let part = Part::with(|hello| hello["environment"] = json!(["RUNLEVEL=5", "A=b=c"]));
    let live = Live::new(part.owner.clone());
    let stack = live.stack();
    let command = stack.guard.as_ref().unwrap()(&stack);
    let we = format!("/proc/{}/exe", std::process::id());
    assert_eq!(command.get_program(), we.as_str());
    let paths = &part.owner.paths;
    let want = [
        GUARD.as_ref(),
        paths.marker.as_os_str(),
        paths.push_display.parent().unwrap().as_os_str(),
    ];
    assert_eq!(command.get_args().collect::<Vec<_>>(), want);
    let all = command
        .get_envs()
        .map(|(name, value)| (name, value.unwrap()));
    let all: Vec<_> = all
        .map(|(n, v)| (n.to_str().unwrap(), v.to_str().unwrap()))
        .collect();
    assert_eq!(all, [("A", "b=c"), ("RUNLEVEL", "5")]);
    assert_eq!(command.get_current_dir(), Some(Path::new("/")));
}

/// The off switch too.
#[test]
fn switches_off() {
    let b = Bench::new(Some(1), blind());
    assert_eq!(b.ask("POST", OFF).0, 200);
    b.idle();
    assert_eq!(
        (b.live.scan(), fs::read(b.file()).unwrap()),
        (Scan::Off, sample(0))
    );
}

// ── the frame ──────────────────────────────────────────────────────────────

/// A restart whose `stopped` holds the store, and whose `after` needs it. Gives what ran.
fn ran(part: &Part, go: impl FnOnce(Work), panics: bool) -> Vec<&'static str> {
    let turn = part.owner.begin(Turn::Restart, |_| busy()).unwrap();
    let ran = Arc::new(Mutex::new(Vec::new()));
    let store = Arc::new(()); // one more has it: it is taken
    let (steady, first) = (store.clone(), ran.clone());
    let stopped = move |_| {
        let _steady = steady;
        first.lock().unwrap().push("stopped");
        assert!(!panics, "asked for");
    };
    let (owner, last) = (part.owner.clone(), ran.clone());
    let after = move || {
        assert_eq!(Arc::strong_count(&store), 1, "the store is still taken");
        assert_eq!(owner.now(), Now::Does(Turn::Restart));
        last.lock().unwrap().push("after");
        assert!(!panics, "asked for");
    };
    go(Work::new(turn, stopped, after));
    assert_eq!(part.owner.now(), Now::Nothing);
    std::mem::take(&mut *ran.lock().unwrap())
}

#[test]
fn the_store_is_free_after_live_and_the_turn_comes_back() {
    let part = Part::new();
    let run = |work: Work| work.stopped(Instant::now()).after();
    assert_eq!(ran(&part, run, false), ["stopped", "after"]);
    assert_eq!(ran(&part, run, true), ["stopped", "after"]);
    // the old Live did not end
    assert_eq!(ran(&part, |work| work.skipped().after(), false), ["after"]);
    // refused, or the thread of the restart ended early
    assert_eq!(ran(&part, drop, false), [""; 0]);
    part.took(&["Restart", "Restart over"].repeat(4));
}
