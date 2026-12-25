use super::*;

const HAND: &str = "by hand";

#[test]
fn apply_restart_is_ready() {
    let sh = Shop::new();
    sh.install();
    let done = sh.restarted();
    assert_eq!(done.newest, ["Vital"]);
    sh.want_bundles(
        &sh.want_phase("vital", READY),
        &["Vital.vst3", "Vital FX.vst3"],
    );
    assert_eq!(sh.restarted(), Went::default());
}

#[test]
fn apply_swaps_staged() {
    let sh = Shop::new();
    sh.install();
    sh.restarted();
    sh.install_bare("2", SECOND);
    sh.want_phase("vital", WAITS);
    assert_eq!(sh.restarted().notes, [""; 0]);
    sh.want_file(sh.so("Vital.vst3"), "two");
    sh.want_file(sh.so("Vital FX.vst3"), "fx2");
    sh.want_bundles(
        &sh.want_phase("vital", READY),
        &["Vital.vst3", "Vital FX.vst3"],
    );
    assert_eq!(tree(sh.dir("staged")), [""; 0]);
    assert!(!sh.dir("replaced").exists());
    // old ones wait in tmp until Live is back. Folders of jobs are not touched
    assert_ne!(tree(sh.dir("tmp")), [""; 0]);
    sh.put(sh.dir("tmp/job-1/a"), "x");
    sh.tidied();
    assert_eq!(tree(sh.dir("tmp")), ["job-1", "job-1/a"]);
}

/// A bundle copied by hand, or changed since: kept, never deleted.
#[test]
fn apply_keeps_users_copy() {
    let sh = Shop::new();
    let kept = sh.dir("replaced/Vital.vst3");
    sh.put(sh.so("Vital.vst3"), HAND);
    sh.install();
    let notes = sh.restarted().notes;
    sh.want_file(sh.so("Vital.vst3"), "one");
    sh.want_file(kept.join(SO), HAND);
    sh.want_bundles(
        &sh.want_phase("vital", READY),
        &["Vital.vst3", "Vital FX.vst3"],
    );
    let told = |at: &Path| format!("Your own copy of Vital.vst3 is now {}.", at.display());
    assert_eq!(notes, [told(&kept)]);
    sh.put(sh.so("Vital.vst3"), "changed");
    sh.install_bare("1", FIRST);
    let notes = sh.restarted().notes;
    sh.tidied();
    sh.want_file(sh.so("Vital.vst3"), "one");
    // both copies: nothing leaves replaced/
    let second = sh.dir("replaced/Vital (2).vst3");
    sh.want_file(kept.join(SO), HAND);
    sh.want_file(second.join(SO), "changed");
    assert_eq!(notes, [told(&second)]);
}

#[test]
fn apply_removes_only_ours() {
    let sh = Shop::new();
    sh.install();
    sh.restarted();
    sh.add_files("Mine", &[("Lead - Mine.vstpreset", "lead")]);
    let other = sh.put(sh.so("Other.vst3"), "other");
    let changed = sh.put(sh.preset("Vital/Factory").join(ONE), "changed");
    assert_eq!(sh.mark_remove("other"), Ok(false));
    assert_eq!(sh.mark_remove("vital"), Ok(true));
    assert_eq!(sh.mark_remove("vital"), Ok(true));
    assert_eq!(sh.want_phase("vital", REMOVING).was, READY);
    sh.want_file(sh.so("Vital.vst3"), "one"); // only at the restart
    sh.restarted();
    sh.want_phase("vital", "");
    assert!(!sh.so("Vital.vst3").exists() && !sh.so("Vital FX.vst3").exists());
    sh.want_file(other, "other");
    // slow work waits for Live
    let leaving: Vec<_> = sh.state().packs.iter().map(|p| p.removing).collect();
    assert_eq!(leaving, [true, true, false]);
    assert!(sh.preset("Vital/muted.io").exists());
    let done = sh.tidy();
    let told = "Vital: 1 preset from Factory stay, because you changed them.";
    assert_eq!((done.error, done.notes), (String::new(), vec![told.into()]));
    let left = sh.state().packs;
    assert_eq!((left.len(), &left[0].source[..]), (1, "user"));
    sh.want_presets(&[
        "Vital",
        "Vital/Factory",
        "Vital/Factory/Bass - One.vstpreset",
        "Vital/Mine",
        "Vital/Mine/Lead - Mine.vstpreset",
    ]);
    sh.want_file(changed, "changed");
}

#[test]
fn apply_leaves_changed_bundle() {
    let sh = Shop::new();
    sh.install();
    sh.put(sh.so("Vital.vst3"), "changed");
    sh.mark_remove("vital").unwrap(); // phase restart
    let notes = sh.restarted().notes;
    sh.want_phase("vital", "");
    sh.want_file(sh.so("Vital.vst3"), "changed");
    assert!(!sh.so("Vital FX.vst3").exists());
    let told = "Vital.vst3 was changed, so it stays. Push Manager does not manage it any more.";
    assert_eq!(notes, [told]);
    sh.tidied();
    sh.want_presets(&[]);
}

#[test]
fn remove_staged() {
    let sh = Shop::new();
    sh.put(sh.so("Vital.vst3"), HAND);
    sh.install();
    sh.mark_remove("vital").unwrap();
    let p = sh.want_phase("vital", REMOVING);
    assert_eq!(sh.intact(&p, &recipe(), true).as_deref(), Some(WAITS)); // takes it back
    sh.restarted();
    sh.want_phase("vital", "");
    sh.tidied();
    sh.want_file(sh.so("Vital.vst3"), HAND);
    assert_eq!(tree(sh.dir("staged")), [""; 0]);
    sh.want_presets(&[]);
}

/// Install asks `intact`, and saves the phase that it gives.
#[test]
fn install_takes_back_removal() {
    let sh = Shop::new();
    sh.install();
    for phase in [RESTART, READY] {
        sh.want_phase("vital", phase);
        sh.mark_remove("vital").unwrap();
        let p = sh.want_phase("vital", REMOVING);
        assert_eq!(sh.intact(&p, &recipe(), true).as_deref(), Some(phase));
        let mut state = sh.state();
        state.plugins[0].phase = phase.into();
        state.plugins[0].was.clear();
        sh.write(&state);
        sh.restarted();
    }
    let p = sh.want_phase("vital", READY);
    sh.put(sh.so("Vital.vst3"), "changed");
    assert_eq!(sh.intact(&p, &recipe(), true), None);
    assert_eq!(sh.intact(&p, &recipe(), false).as_deref(), Some(READY));
    let mut other = recipe();
    other.package.version = "2".into();
    assert_eq!(sh.intact(&p, &other, false), None);
}

/// A cut at any point: after `clean_up` an old or a new bundle is there, and the next restart ends the
/// job. All points: cuts.rs.
#[test]
fn apply_power_cut() {
    let old_out = |sh: &Shop| {
        fs::create_dir_all(sh.dir("tmp/trash-1")).unwrap();
        fs::rename(sh.vst3("Vital.vst3"), sh.dir("tmp/trash-1/Vital.vst3")).unwrap();
    };
    type Cut<'a> = (&'a str, &'a dyn Fn(&Shop), &'a str, &'a str, &'a str);
    // phase and file after `clean_up`, file after the next restart
    let cuts: [Cut; 5] = [
        ("before", &|_| {}, WAITS, HAND, "one"),
        ("old is out", &old_out, RESTART, "one", "one"),
        (
            "new is in",
            &|sh| {
                old_out(sh);
                fs::rename(sh.in_staged("Vital.vst3"), sh.vst3("Vital.vst3")).unwrap();
            },
            READY,
            "one",
            "one",
        ),
        (
            "nothing staged",
            &|sh| sh.remove(sh.dir("staged")),
            "",
            HAND,
            HAND,
        ),
        (
            "staged is damaged",
            &|sh| _ = sh.put(sh.staged_so("Vital.vst3"), "bad"),
            "",
            HAND,
            HAND,
        ),
    ];
    for (name, cut, phase, file, after) in cuts {
        println!("{name}");
        let sh = Shop::new();
        sh.put(sh.so("Vital.vst3"), HAND);
        sh.install_bare("1", LONE);
        cut(&sh);
        sh.cleaned();
        sh.clean();
        sh.want_file(sh.so("Vital.vst3"), file);
        let p = sh.want_phase("vital", phase);
        if [RESTART, READY].contains(&phase) {
            sh.want_bundles(&p, &["Vital.vst3"]);
        }
        sh.restarted();
        sh.want_file(sh.so("Vital.vst3"), after);
        assert_eq!(tree(sh.dir("staged")), [""; 0]);
        // nothing goes in there: it is not made again
        assert_eq!(sh.dir("staged").exists(), name != "nothing staged");
    }
}

/// Staged bundle lost, the old one is ours: back to it, and Install works again.
#[test]
fn staged_lost_goes_back() {
    let sh = Shop::new();
    sh.install();
    sh.restarted();
    sh.install_bare("2", SECOND);
    sh.remove(sh.in_staged("Vital.vst3")); // one of two
    let notes = sh.cleaned();
    let p = sh.want_phase("vital", READY);
    sh.want_bundles(&p, &["Vital.vst3", "Vital FX.vst3"]);
    assert_eq!(tree(sh.dir("staged")), [""; 0]);
    let told = "Vital could not be replaced: the new files are gone. Install it again.";
    assert_eq!(notes, [told]);
    assert_eq!(p.version, "");
}

/// Cut after the plugin left the state, before its sets were gone.
#[test]
fn clean_up_ends_pack_removal() {
    for settle in [false, true] {
        let sh = Shop::new();
        sh.install();
        let mut state = sh.state();
        state.plugins.clear();
        state.packs.iter_mut().for_each(|p| p.removing = true);
        sh.write(&state);
        sh.remove(sh.top.join("vst3"));
        if settle {
            // Install: half a set does not count
            let (state, notes) = sh.settled().unwrap();
            assert_eq!((state, notes.len()), (State::default(), 0));
        } else {
            sh.cleaned();
        }
        sh.nothing();
    }
}

#[test]
fn apply_failed_rename_keeps_old() {
    let sh = Shop::new();
    sh.put(sh.so("Vital.vst3"), HAND);
    sh.install();
    sh.put(sh.dir("replaced"), "a file, no folder"); // the old one cannot go there
    assert_eq!(sh.restart().error, "replaced is not a plain folder");
    sh.want_file(sh.so("Vital.vst3"), HAND);
    sh.want_phase("vital", WAITS);
    fs::remove_file(sh.dir("replaced")).unwrap();
    sh.restarted();
    sh.want_file(sh.so("Vital.vst3"), "one");
    sh.want_phase("vital", READY);
}

#[test]
fn seen_by_live() {
    let sh = Shop::new();
    sh.install();
    let later = SystemTime::now() + Duration::from_secs(60);
    let seen = |paths: &[String], live| sh.seen_by_live(paths, live).unwrap();
    seen(
        &[sh.vst3("Vital.vst3x"), "/usr/lib/vst3/Vital.vst3".into()],
        later,
    );
    sh.want_phase("vital", RESTART);
    // a row from before: Live has not started since (G29)
    let mine = [disk::text(&sh.so("Vital.vst3"))];
    seen(&mine, SystemTime::now() - Duration::from_secs(60));
    sh.want_phase("vital", RESTART);
    seen(&mine, later);
    sh.want_phase("vital", READY);
    sh.mark_remove("vital").unwrap();
    seen(&[sh.vst3("Vital.vst3")], later);
    sh.want_phase("vital", REMOVING);
}

/// Every change stops at a set that cannot be finished: Install says so before the download.
#[test]
fn install_bad_pending() {
    let sh = Shop::new();
    sh.write(&State {
        pending: Some(pending("..", "P", "x")),
        ..State::default()
    });
    want_err(sh.settled(), "was not finished");
    want_err(sh.finish(), "was not finished");
    assert!(sh.restart().error.contains("was not finished"));
    let job = sh.new_job();
    want_err(
        sh.place_as(&job, sh.vital("1", FIRST), FIRST),
        "was not finished",
    );
}

/// The new version has one bundle less.
#[test]
fn dropped_bundle_goes() {
    for staged in [true, false] {
        let sh = Shop::new();
        sh.install();
        sh.restarted();
        if !staged {
            sh.remove(sh.vst3("Vital.vst3"));
        }
        sh.install_bare("2", LONE);
        sh.want_file(sh.so("Vital FX.vst3"), "fx");
        sh.restarted();
        sh.want_bundles(&sh.want_phase("vital", READY), &["Vital.vst3"]);
        assert!(!sh.so("Vital FX.vst3").exists());
    }
}

/// Two bundles, cut after the first one: the other still waits.
#[test]
fn power_cut_between_bundles() {
    let sh = Shop::new();
    sh.put(sh.so("Vital.vst3"), HAND);
    sh.put(sh.so("Vital FX.vst3"), HAND);
    sh.install();
    sh.remove(sh.vst3("Vital.vst3")); // moved out, new one not in yet
    sh.cleaned();
    sh.want_phase("vital", WAITS);
    sh.want_file(sh.so("Vital.vst3"), "one");
    sh.want_file(sh.so("Vital FX.vst3"), HAND);
    sh.restarted();
    sh.want_bundles(
        &sh.want_phase("vital", READY),
        &["Vital.vst3", "Vital FX.vst3"],
    );
    sh.want_file(sh.so("Vital FX.vst3"), "fx");
    // removal, cut after the first rename
    sh.mark_remove("vital").unwrap();
    sh.remove(sh.vst3("Vital.vst3"));
    sh.cleaned();
    sh.want_phase("vital", REMOVING);
    sh.restarted();
    sh.want_phase("vital", "");
    sh.cleaned(); // cut before `tidy`
    sh.want_presets(&[]);
    assert_eq!(tree(sh.top.join("vst3")), [""; 0]);
}

/// No time: what is not done stays as it was, and comes at the next restart.
#[test]
fn apply_deadline() {
    let sh = Shop::new();
    sh.put(sh.so("Vital.vst3"), HAND);
    sh.install();
    sh.add_plugin("Syn", "s");
    let before = sh.want_phase("vital", WAITS);
    let done = cut::with_hash_time(Duration::ZERO, || sh.restarted());
    assert_eq!(sh.want_phase("vital", WAITS), before);
    sh.want_phase("user-syn", READY); // needs no time
    sh.want_file(sh.so("Vital.vst3"), HAND);
    let told = "There was not enough time for Vital. Press Restart Live again.";
    assert_eq!(done.notes, [told]);
    sh.restarted();
    sh.want_file(sh.so("Vital.vst3"), "one");
    sh.want_phase("vital", READY);
}

#[test]
fn hash_stops() {
    let sh = Shop::new();
    let big = sh.dir("Big.vst3");
    sh.put(big.join("a"), &"x".repeat(1 << 20));
    let folder = top(&sh.dir("")).unwrap();
    let late = Clock(Some(Instant::now()));
    assert_eq!(
        disk::hash_tree(&folder, "Big.vst3".as_ref(), late),
        Err(Fault::Late)
    );
    let time = Clock(Some(Instant::now() + Duration::from_secs(60)));
    assert_eq!(
        disk::hash_tree(&folder, "Big.vst3".as_ref(), time),
        hash_at(&big)
    );
}

/// Old one is out, new one is damaged: the old one comes back.
#[test]
fn damaged_staged_puts_old_back() {
    for ours in [true, false] {
        let mut sh = Shop::new();
        let old = if ours { "one" } else { HAND };
        if ours {
            sh.install_bare("1", LONE);
            sh.restarted();
        } else {
            sh.put(sh.so("Vital.vst3"), old);
        }
        sh.install_bare("2", &[("Vital.vst3", "two")]);
        sh.want_phase("vital", WAITS);
        let mut left = false;
        for n in 1.. {
            let store = sh.store.take().unwrap();
            let steady = store.hold(Duration::ZERO).unwrap();
            drop(store);
            let until = Instant::now() + Duration::from_secs(60);
            let done = cut::at(How::Kill, n, || steady.apply(until));
            sh.open_with(no_sync());
            assert_eq!(done.0, None, "never out");
            left = !sh.so("Vital.vst3").exists();
            if left {
                break;
            }
        }
        assert!(left);
        sh.tidied(); // the staged one could still come: the old one is kept
        sh.put(sh.staged_so("Vital.vst3"), "bad");
        sh.cleaned();
        sh.want_file(sh.so("Vital.vst3"), old);
        sh.clean();
        match ours {
            true => {
                let p = sh.want_phase("vital", READY);
                sh.want_bundles(&p, &["Vital.vst3"]);
            }
            false => _ = sh.want_phase("vital", ""),
        }
    }
}

#[test]
fn clean_up_error_keeps_trash() {
    let sh = Shop::new();
    let old = sh.put(sh.dir("tmp/trash-1/1-Vital.vst3/a"), "x");
    sh.put(sh.dir("tmp/job-1/a"), "x");
    sh.write(&State {
        pending: Some(pending("..", "P", "x")),
        ..State::default()
    });
    assert!(sh.clean_up().error.contains("pending"));
    assert!(old.exists() && !sh.dir("tmp/job-1").exists());
}

/// Before Live starts: only the empty place, nothing slow.
#[test]
fn fill_empty_only() {
    let sh = Shop::new();
    sh.put(sh.so("Vital.vst3"), HAND);
    sh.install();
    // nothing is empty: nothing is hashed or changed
    sh.put(sh.staged_so("Vital FX.vst3"), "damaged"); // the hash would tell
    let mut state = sh.state();
    let fx = sh.put(sh.so("Vital FX.vst3"), HAND);
    assert_eq!(sh.fill_empty(), Applied::default());
    assert_eq!(sh.state(), state);
    sh.put(sh.staged_so("Vital FX.vst3"), "fx");
    sh.remove(sh.vst3("Vital.vst3"));
    state.packs[0].removing = true;
    state.pending = Some(pending("..", "P", "x")); // must not stop it
    sh.write(&state);
    let junk = sh.put(sh.dir("tmp/trash-1/a"), "x");
    assert_eq!(sh.fill_empty(), Applied::default());
    sh.want_file(sh.so("Vital.vst3"), "one");
    sh.want_file(fx, HAND);
    let now = sh.state();
    assert!(now.packs.len() == 2 && now.pending.is_some() && junk.exists());
    assert!(sh.preset("Vital/Factory").exists());
    sh.remove(sh.dir(""));
    assert_eq!(sh.fill_empty(), Applied::default());
}

/// Live must come back 60 s after its stop, and somebody else may start it then. So no bundle moves
/// after that. Whatever the moment: nothing is lost, and the next restart does the rest.
#[test]
fn no_rename_too_late() {
    for n in 0.. {
        let sh = Shop::new();
        sh.install();
        sh.add_plugin("Syn", "s");
        sh.add_plugin("Gone", "g");
        sh.restarted();
        sh.put(sh.so("Vital FX.vst3"), "changed by hand"); // to replaced/
        sh.install_bare("2", SECOND);
        sh.mark_remove("user-gone").unwrap();
        sh.put(sh.so("Hand.vst3"), "h"); // in no list

        let (done, late) = cut::in_looks(n, || sh.restarted());
        let told = done
            .notes
            .last()
            .is_some_and(|t| t.contains("not enough time"));
        assert_eq!(told, late, "{n}: {:?}", done.notes);
        let good: [(&str, &[&str]); 4] = [
            ("Vital.vst3", &["one", "two"]),
            ("Vital FX.vst3", &["changed by hand", "fx2"]),
            ("Syn.vst3", &["s"]),
            ("Hand.vst3", &["h"]),
        ];
        for (name, want) in good {
            let got = fs::read_to_string(sh.so(name)).unwrap_or("-".into());
            assert!(want.contains(&&got[..]), "{n}: {name}: {got}");
        }
        sh.restarted();
        sh.want_bundles(
            &sh.want_phase("vital", READY),
            &["Vital.vst3", "Vital FX.vst3"],
        );
        sh.want_file(sh.so("Vital.vst3"), "two");
        sh.want_file(sh.dir("replaced/Vital FX.vst3").join(SO), "changed by hand");
        sh.want_phase("user-gone", "");
        assert_eq!(tree(sh.dir("staged")), [""; 0]);
        assert!(!sh.so("Gone.vst3").exists(), "{n}");
        if !late {
            assert!(n >= 3, "only {n} looks at the clock"); // one for each rename
            return;
        }
    }
}

/// F38: what cannot be read has not changed.
#[test]
fn unreadable_is_not_changed() {
    let sh = Shop::new();
    sh.install();
    sh.restarted();
    sh.install_bare("2", SECOND);
    let before = sh.want_phase("vital", WAITS);
    let told = "Vital could not be read, so it did not change. Press Restart Live again.";
    // each bundle that is hashed for it, there and in staged/
    for bundle in ["Vital.vst3", "Vital FX.vst3"] {
        for path in [sh.vst3(bundle), sh.in_staged(bundle)] {
            let done = cut::unreadable(&path, || sh.restarted());
            assert_eq!(done.notes, [told], "{path}");
            assert_eq!(sh.want_phase("vital", WAITS), before);
            sh.want_file(sh.so("Vital.vst3"), "one");
            // an undo changes nothing either
        }
    }
    sh.mark_remove("vital").unwrap();
    let path = sh.vst3("Vital.vst3");
    assert_eq!(cut::unreadable(&path, || sh.restarted()).notes, [told]);
    sh.want_phase("vital", REMOVING);
    sh.want_file(sh.so("Vital.vst3"), "one");
    sh.want_file(sh.so("Vital FX.vst3"), "fx");
    assert!(!sh.dir("replaced").exists());
}

/// F51: the copy with the hash of the state first, whatever the clock says.
#[test]
fn old_copy_by_hash_not_by_clock() {
    let sh = Shop::new();
    sh.install_bare("1", LONE);
    sh.restarted();
    sh.install_bare("2", &[("Vital.vst3", "two")]);
    let store = |trash: &str, data: &str, at: u64| {
        let place = sh.dir(&format!("tmp/{trash}/1-Vital.vst3"));
        sh.put(place.join(SO), data);
        let record = serde_json::json!({ "from": sh.vst3("Vital.vst3"), "at": disk::text(&place) });
        let note = sh.put(sh.dir(&format!("tmp/{trash}/2.json")), &record.to_string());
        let time = SystemTime::UNIX_EPOCH + Duration::from_secs(at);
        fs::File::options()
            .write(true)
            .open(note)
            .unwrap()
            .set_modified(time)
            .unwrap();
    };
    store("trash-a", "one", 1_000);
    store("trash-b", "older, but the clock says newer", 2_000_000);
    sh.remove(sh.vst3("Vital.vst3"));
    sh.put(sh.staged_so("Vital.vst3"), "bad");
    sh.cleaned();
    sh.want_file(sh.so("Vital.vst3"), "one");
    sh.want_bundles(&sh.want_phase("vital", READY), &["Vital.vst3"]);
}

/// Killed while an old bundle is deleted: no record tells of the half that is left.
#[test]
fn records_go_before_bundles() {
    let mut sh = Shop::new();
    sh.install();
    sh.restarted();
    sh.install_bare("2", SECOND);
    sh.restarted();
    let notes = |sh: &Shop| {
        let all = tree(sh.dir("tmp")).into_iter();
        all.filter(|name| name.ends_with(".json")).count()
    };
    assert_eq!(notes(&sh), 2);
    let store = sh.store.take().unwrap();
    let (done, steps) = cut::at(How::Kill, 3, move || store.tidy());
    assert!(
        done.is_none() && steps[2].starts_with("remove tree trash-"),
        "{steps:?}"
    );
    assert_eq!(notes(&sh), 0);
    assert_ne!(tree(sh.dir("tmp")), [""; 0]);
    sh.start();
    sh.clean();
}

/// One error at any step of a restart, also in its save. Then the user removes the plugin: it goes.
#[test]
fn remove_after_a_failed_restart() {
    type Ready<'a> = (&'a str, &'a dyn Fn(&Shop));
    let ready: [Ready; 4] = [
        ("over a copy of the user", &|sh| {
            sh.put(sh.so("Vital.vst3"), HAND);
            sh.install_bare("1", LONE);
        }),
        ("an update", &|sh| {
            sh.install_bare("1", FIRST);
            sh.restarted();
            sh.install_bare("2", SECOND);
        }),
        ("an update with a bundle less", &|sh| {
            sh.install_bare("1", FIRST);
            sh.restarted();
            sh.install_bare("2", &[("Vital.vst3", "two")]);
        }),
        ("a removal", &|sh| {
            sh.install_bare("1", FIRST);
            sh.restarted();
            sh.mark_remove("vital").unwrap();
        }),
    ];
    for (name, ready) in ready {
        let shop = || {
            let sh = Shop::new();
            ready(&sh);
            sh
        };
        let sh = shop();
        let (_, all) = cut::steps(|| sh.restarted());
        assert!(all.len() > 4, "{name}: {all:?}");
        for n in 1..=all.len() {
            let at = format!("{name}: {n}, {}", all[n - 1]);
            let sh = shop();
            let _ = cut::at(How::Fail, n, || sh.restart());
            if !sh.state().plugins.is_empty() {
                sh.mark_remove("vital").unwrap();
                assert_eq!(sh.restarted().notes, [""; 0], "{at}");
            }
            sh.want_phase("vital", "");
            let left = tree(sh.top.join("vst3")).into_iter();
            for path in left.filter(|path| path.ends_with(".so")) {
                sh.want_file(sh.top.join("vst3").join(path), HAND);
            }
            assert_eq!(tree(sh.dir("staged")), [""; 0], "{at}");
        }
    }
}

/// The swap was done, its save was not. Then the user installs once more: the bundle in its place is
/// ours, not a copy of the user.
#[test]
fn install_after_a_failed_save() {
    let ready = || {
        let sh = Shop::new();
        sh.install_bare("1", FIRST);
        sh.restarted();
        sh.install_bare("2", SECOND);
        sh
    };
    let sh = ready();
    let (_, all) = cut::steps(|| sh.restarted());
    let mut swapped = 0;
    for n in 1..=all.len() {
        for third in [SECOND, LONE] {
            let sh = ready();
            let _ = cut::at(How::Fail, n, || sh.restart());
            let state = sh.state();
            let old = state.plugins.iter().any(|p| p.phase == WAITS);
            let new = fs::read_to_string(sh.so("Vital.vst3")).is_ok_and(|data| data == "two");
            swapped += u32::from(old && new);
            sh.install_bare("3", third);
            let went = sh.restarted();
            let at = format!("{n}, {}", all[n - 1]);
            assert_eq!(went.notes, [""; 0], "{at}");
            assert!(!sh.dir("replaced").exists(), "{at}");
            assert_eq!(sh.so("Vital FX.vst3").exists(), third.len() == 2, "{at}");
        }
    }
    assert!(swapped > 0, "{all:?}");
}

/// A bundle in staged/ that no plugin waits for goes at the next start, one that waits stays.
#[test]
fn staged_without_a_plugin_goes() {
    let mut sh = Shop::new();
    sh.install_bare("1", LONE);
    sh.restarted();
    sh.install_bare("2", &[("Vital.vst3", "two")]);
    sh.put(sh.staged_so("Other.vst3"), "nobody's");
    assert_eq!(sh.start(), [""; 0]);
    assert!(!sh.dir("staged/Other.vst3").exists());
    sh.want_file(sh.staged_so("Vital.vst3"), "two");
    sh.restarted();
    sh.want_file(sh.so("Vital.vst3"), "two");
}
