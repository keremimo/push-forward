use super::*;
use crate::live::tests::made::{ALL, Bench, Made, World, good, index, times, web, wine};
use std::sync::Mutex;

const NOT_ENDED: &str = "Live could not be stopped, so no plugin changed. Live could not be started again: the old Live does not end. Turn Push off and on.";
const NOT_UP: &str = "Live could not be started again: Live did not come up. Turn Push off and on.";

/// After a stop, whatever it said: nothing moves and nothing starts before the old ones are gone, and
/// an old one never counts as "Live is back".
#[test]
fn old_live_ends_late() {
    const LIVE: &[Part] = &[Part::Live];
    const PUSH: &[Part] = &[Part::Push3];
    const HALF: &[Part] = &[Part::Push3, Part::Live];
    const WELL: &[&str] = &["stop", "work", "start"];
    // who stays for how many looks (None: for ever), no kill helps, kills
    type Case<'a> = (
        &'a str,
        bool,
        Option<u32>,
        &'a [Part],
        bool,
        usize,
        &'a [&'a str],
        &'a str,
    );
    let cases: &[Case] = &[
        ("at once", true, Some(0), &ALL, false, 0, WELL, ""),
        ("after 8 s", true, Some(8 * 5), &ALL, false, 0, WELL, ""),
        (
            "after 8 s, said no",
            false,
            Some(8 * 5),
            &ALL,
            false,
            0,
            WELL,
            "",
        ),
        (
            "only Live, 25 s",
            true,
            Some(25 * 5),
            LIVE,
            false,
            0,
            WELL,
            "",
        ),
        (
            "only Push3, 25 s",
            true,
            Some(25 * 5),
            PUSH,
            false,
            0,
            WELL,
            "",
        ),
        ("needs a kill", true, None, &ALL, false, 3, WELL, ""),
        ("never stopped", false, None, &ALL, false, 3, WELL, ""),
        ("stop hung half way", false, None, HALF, false, 2, WELL, ""),
        (
            "no kill helps, 60 s",
            true,
            Some(60 * 5),
            LIVE,
            true,
            1,
            &["stop", "start"],
            NOT_STOPPED,
        ),
        (
            "no kill helps",
            true,
            None,
            LIVE,
            true,
            1,
            &["stop"],
            NOT_ENDED,
        ),
    ];
    for &(name, said, late, stay, hard, kills, calls, page) in cases {
        let stay = stay.to_vec();
        let made = Made::new(move |w, action| {
            if action == Action::Start {
                assert_eq!(w.list, [], "{name}: start over them");
                w.up(&ALL);
                return Ok(());
            }
            let others: Vec<_> = ALL.into_iter().filter(|p| !stay.contains(p)).collect();
            w.gone(&others);
            if let Some(late) = late {
                w.after(late, |w| w.gone(&ALL));
            }
            if said { Ok(()) } else { Err("no".into()) }
        });
        made.world().hard = hard;
        let old = made.world().list.clone();
        let mut b = Bench::new(made.clone());
        b.stack.restart(|_, _| {
            // a panic here would only be logged
            let alone = made.world().list.is_empty();
            made.call(if alone { "work" } else { "work over them" });
        });
        assert_eq!(made.calls(), calls, "{name}");
        assert_eq!(b.page(), page, "{name}");
        let w = made.world();
        assert_eq!(w.killed.len(), kills, "{name}: {:?}", w.killed);
        assert!(w.killed.iter().all(|p| old.contains(p)), "{name}");
        let back = calls.contains(&"start");
        assert_eq!(b.stack.marked(), !back, "{name}");
        assert!(!back || w.list.len() == 3, "{name}: {:?}", w.list);
    }
}

/// Its command line goes first, and its threads still work for a while: not gone.
#[test]
fn ending_is_not_gone() {
    let made = Made::new(|w, action| {
        if action == Action::Start {
            return good(w, action);
        }
        w.ending = true;
        w.after(8 * 5, |w| {
            w.gone(&ALL);
            w.ending = false;
        });
        Ok(())
    });
    let mut b = Bench::new(made.clone());
    b.stack.restart(|_, _| {
        let alone = made.world().list.is_empty();
        made.call(if alone { "work" } else { "work over them" });
    });
    assert_eq!(made.calls(), ["stop", "work", "start"]);
    assert_eq!((b.page().as_str(), made.world().killed.len()), ("", 0));
}

/// When we kill, the launcher goes first: it would start Live again. Then all of ours that was below it,
/// also what came after the stop. Nobody else, whatever its name is.
#[test]
fn kill_takes_children_too() {
    let late = || Part::Child("/opt/push3/late".into());
    let [launcher, push, live] = ALL;
    type Case = (&'static str, fn(&mut World), Vec<Part>);
    let cases: Vec<Case> = vec![
        (
            "stop did nothing",
            |_| {},
            vec![launcher.clone(), push.clone(), live.clone(), index(), web()],
        ),
        (
            "one came later",
            |w| {
                w.up(&[Part::Child("/opt/push3/late".into())]);
                w.below(w.list[1].number); // 0 is the stranger
            },
            vec![
                launcher.clone(),
                push.clone(),
                live.clone(),
                index(),
                web(),
                late(),
            ],
        ),
        (
            "launcher brought a new Live",
            |w| {
                w.gone(&[Part::Live]);
                w.up(&[Part::Live]);
                w.below(w.list[1].number);
            },
            vec![launcher.clone(), push.clone(), live.clone(), index(), web()],
        ),
        (
            "launcher gone, Live not",
            |w| w.gone(&[Part::Launcher, Part::Push3]),
            vec![live, index(), web()],
        ),
        (
            "only children are left",
            |w| w.gone(&ALL),
            vec![index(), web()],
        ),
        (
            "stop did all of its work",
            |w| {
                let stranger = w.list[0].clone();
                w.list.retain(|p| p.part == wine() || *p == stranger);
            },
            vec![],
        ),
    ];
    for (name, stop, mut want) in cases {
        let made = Made::new(move |w, action| {
            if action == Action::Stop {
                stop(w);
            } else {
                assert_eq!(w.list.len(), 2, "{name}: start beside {:?}", w.list);
                w.up(&[Part::Launcher, Part::Push3, Part::Live, index(), web()]);
            }
            Ok(())
        });
        let (stranger, server) = {
            let mut w = made.world();
            w.list.clear();
            w.up(&[index()]); // the same name
            w.up(&[
                Part::Launcher,
                Part::Push3,
                Part::Live,
                index(),
                web(),
                wine(),
            ]);
            // of Wine. It ends when its last plugin has ended, never by us
            (w.list[0].clone(), w.list[6].clone())
        };
        let mut b = Bench::new(made.clone());
        b.restart();
        let w = made.world();
        let mut parts: Vec<_> = w.killed.iter().map(|p| p.part.clone()).collect();
        assert!(
            !parts.contains(&Part::Launcher) || parts[0] == Part::Launcher,
            "{name}: {parts:?}"
        );
        let sort = |all: &mut Vec<Part>| all.sort_by_key(|p| p.to_string());
        sort(&mut parts);
        sort(&mut want);
        assert_eq!(parts, want, "{name}");
        assert!(
            w.list.contains(&stranger) && w.list.contains(&server),
            "{name}"
        );
        assert_eq!((w.list.len(), b.stack.marked()), (7, false), "{name}");
    }
}

/// A child that no kill ends does not keep Live off.
#[test]
fn child_does_not_hold() {
    let with_index = |made: &Made| {
        let mut w = made.world();
        w.list.clear();
        w.up(&[Part::Launcher, Part::Push3, Part::Live, index()]);
    };
    let made = Made::new(good);
    with_index(&made);
    made.world().hard = true;
    let mut b = Bench::new(made.clone());
    b.restart();
    let w = made.world();
    assert_eq!(w.calls, ["stop", "work", "start"]);
    assert!(
        !b.stack.marked() && w.looks <= 30 * LOOKS && !w.killed.is_empty(),
        "{}",
        w.looks
    );
    drop(w);

    // also not when we kill: 30 s, and no 5 s more for the child
    let stopped = Mutex::new(0);
    let made = Made::new(move |w, action| {
        let mut stopped = stopped.lock().unwrap();
        if action == Action::Stop {
            *stopped = w.looks;
        } else {
            assert!(
                w.looks - *stopped <= (30 + 3) * LOOKS,
                "{}",
                w.looks - *stopped
            );
            w.up(&ALL);
        }
        Ok(())
    });
    with_index(&made);
    made.world().hard_children = true;
    let mut b = Bench::new(made.clone());
    b.restart();
    assert!(!b.stack.marked() && has(&made.world().killed, &index()));
}

/// Before another try: Push3 that is alone goes, with its children.
#[test]
fn alone_goes_with_children() {
    let made = Made::new(|w, action| {
        if action == Action::Stop {
            w.gone(&ALL);
        } else if w.count("start") == 2 {
            assert_eq!(w.list, []);
            return good(w, action);
        } else {
            w.up(&[Part::Push3, web()]);
            w.below(w.list[0].number);
        }
        Ok(())
    });
    Bench::new(made.clone()).restart();
    let w = made.world();
    assert_eq!((w.count("start"), w.list.len()), (2, 3));
}

/// A process that we did not see before the stop is not ours to kill. No second Live beside it.
#[test]
fn stranger_is_not_killed() {
    let made = Made::new(|w, _| {
        w.gone(&ALL);
        w.up(&ALL); // somebody types "push3 start" at this moment
        Ok(())
    });
    let mut b = Bench::new(made.clone());
    b.restart();
    assert_eq!(
        (made.calls(), made.world().killed.len()),
        (vec!["stop".into()], 0)
    );
    assert_eq!((b.page().as_str(), b.stack.marked()), (NOT_STOPPED, false));
}

/// Live is back when Live itself is there and stays, not when its launcher is.
#[test]
fn back_is_live_itself() {
    type Case = (
        &'static str,
        fn(&mut World, usize),
        usize,
        &'static str,
        usize,
    );
    let cases: &[Case] = &[
        (
            "slow, 50 s",
            |w, _| {
                w.up(&[Part::Launcher]);
                w.after(5 * 5, |w| w.up(&[Part::Push3]));
                w.after(50 * 5, |w| w.up(&[Part::Live]));
            },
            1,
            "",
            3,
        ),
        (
            "launcher after 2 s",
            |w, _| w.after(2 * 5, |w| w.up(&ALL)),
            1,
            "",
            3,
        ),
        (
            "launcher ends",
            |w, _| {
                w.up(&[Part::Launcher]);
                w.after(5, |w| w.gone(&ALL));
            },
            3,
            NOT_UP,
            0,
        ),
        (
            "launcher ends, Push3 stays",
            |w, n| {
                assert_eq!(w.list, [], "start {n}");
                w.up(&ALL);
                if n < 3 {
                    w.after(5, |w| w.gone(&[Part::Launcher, Part::Live]));
                }
            },
            3,
            "",
            3,
        ),
        (
            "launcher brings no Live",
            |w, _| w.up(&[Part::Launcher, Part::Push3]),
            1,
            NOT_UP,
            2,
        ),
        (
            "Live ends after 2 s, launcher brings it again",
            |w, _| {
                w.up(&ALL);
                w.after(2 * 5, |w| w.gone(&[Part::Live]));
                w.after(4 * 5, |w| w.up(&[Part::Live]));
            },
            1,
            "",
            3,
        ),
        (
            "Live ends after 2 s, all gone",
            |w, n| {
                w.up(&ALL);
                if n == 1 {
                    w.after(2 * 5, |w| w.gone(&ALL));
                }
            },
            2,
            "",
            3,
        ),
    ];
    for &(name, start, starts, page, stack) in cases {
        let made = Made::new(move |w, action| {
            match action {
                Action::Stop => w.gone(&ALL),
                Action::Start => start(w, w.count("start")),
            }
            Ok(())
        });
        let mut b = Bench::new(made.clone());
        b.restart();
        assert_eq!(b.page(), page, "{name}");
        assert_eq!(b.stack.marked(), !page.is_empty(), "{name}");
        let w = made.world();
        assert_eq!((w.count("start"), w.list.len()), (starts, stack), "{name}");
        // the page must not wait 60 s for each try
        assert!(w.looks <= 70 * LOOKS, "{name}: {} s", w.looks / LOOKS);
    }
}

/// Live crashes each second, and the launcher brings it again. That has an end too.
#[test]
fn live_that_never_stays_does_not_hold_us() {
    fn again(w: &mut World) {
        w.gone(&[Part::Live]);
        w.up(&[Part::Live]);
        w.after(5, again);
    }
    let made = Made::new(|w, action| {
        good(w, action)?;
        if action == Action::Start {
            w.after(5, again);
        }
        Ok(())
    });
    let mut b = Bench::new(made.clone());
    b.restart();
    assert_eq!((b.page().as_str(), b.stack.marked()), (NOT_UP, true));
    assert!(made.world().looks <= 130 * LOOKS, "{}", made.world().looks);
    assert_eq!(made.world().count("start"), 1);
}

/// Even right in front of us an old Live is no answer.
#[test]
fn old_is_never_new() {
    let made = Made::new(good);
    let mut b = Bench::new(made.clone());
    b.stack.old = made.world().list.clone();
    assert_eq!(b.stack.comes_up(true), Up::No);
    made.world().up(&[Part::Live]);
    assert_eq!(b.stack.comes_up(false), Up::Yes);
}

/// Nothing starts while the system goes down. The next boot brings Live.
#[test]
fn no_start_at_shutdown() {
    let made = Made::new(good);
    made.world().down = true;
    let mut b = Bench::new(made.clone());
    b.restart();
    assert_eq!(made.calls(), ["stop", "work"]);
    assert!(b.stack.marked());
}

/// push3 start gives 0 as soon as it has made a process. That is no Live.
#[test]
fn start_says_yes_but_nothing() {
    for (good_at, page) in [(1, ""), (2, ""), (3, ""), (4, NOT_UP)] {
        let made = Made::new(move |w, action| {
            w.gone(&ALL);
            if action == Action::Start && w.count("start") >= good_at {
                w.up(&ALL);
            }
            Ok(())
        });
        let mut b = Bench::new(made.clone());
        b.restart();
        assert_eq!(made.world().count("start"), good_at.min(3));
        assert_eq!(
            (b.page().as_str(), b.stack.marked()),
            (page, !page.is_empty())
        );
    }
}

/// A start can say no and run Live all the same. It must not be started over that, and the user must
/// not switch Push off.
#[test]
fn start_says_no() {
    for (good_at, starts) in [(1, 1), (3, 3), (4, 3)] {
        let made = Made::new(move |w, action| {
            if action == Action::Stop {
                w.gone(&ALL);
                return Ok(());
            }
            if w.count("start") == good_at {
                w.up(&ALL);
            }
            Err("already running".into())
        });
        let mut b = Bench::new(made.clone());
        b.restart();
        let bad = good_at > 3;
        assert_eq!(made.world().count("start"), starts);
        assert_eq!(
            (b.page().is_empty(), b.stack.marked()),
            (!bad, bad),
            "{}",
            b.page()
        );
    }
}

/// Nobody can look: the script's word counts, and nothing changes over a stop that failed.
#[test]
fn look_not_possible() {
    let made = Made::blind(|_, action| match action {
        Action::Stop => Err("no".into()),
        Action::Start => Ok(()),
    });
    let mut b = Bench::new(made.clone());
    b.restart();
    assert_eq!(made.calls(), ["stop", "start"]);
    assert!(!b.stack.marked());
}

#[test]
fn start_is_retried() {
    for (fails, page) in [
        (1, ""),
        (2, ""),
        (
            3,
            "Live could not be started again: push3 start: no way; really. Turn Push off and on.",
        ),
    ] {
        let made = Made::blind(move |w, action| {
            let fails = action == Action::Start && w.count("start") <= fails;
            if fails {
                Err("no way\n really.\n".into())
            } else {
                Ok(())
            }
        });
        let mut b = Bench::new(made.clone());
        let mut marked = false;
        b.stack.restart(|s, _| marked = s.marked());
        assert!(marked);
        assert_eq!(b.page(), page);
        assert_eq!(made.calls().len(), 1 + 3.min(fails + 1));
        assert_eq!(b.stack.marked(), fails == 3);
        if fails == 3 {
            b.stack.restart(|_, _| {}); // a good start clears it
            assert_eq!((b.page().as_str(), b.stack.marked()), ("", false));
        }
    }
}

/// No marker on the disk, no stop: else nobody knows that Live must come back.
#[test]
fn no_marker_no_stop() {
    let made = Made::new(good);
    let mut b = Bench::new(made.clone());
    fs::write(b.stack.marker.parent().unwrap(), "").unwrap(); // a file, not a folder
    b.restart();
    assert_eq!((made.calls().len(), b.page().as_str()), (0, NOT_SAFE));
}

/// The marker has the old ones in it, for the guard and our next start.
#[test]
fn marker_has_old_ones() {
    let noted = Arc::new(Mutex::new(String::new()));
    let mut b = Bench::new(Made::new(|_, _| Ok(())));
    let (marker, seen) = (b.stack.marker.clone(), noted.clone());
    {
        let mut w = b.made.world();
        w.list.clear();
        w.up(&[Part::Launcher, Part::Push3, Part::Live, index()]);
        w.script = Some(Box::new(move |w, action| {
            *seen.lock().unwrap() += &fs::read_to_string(&marker).unwrap();
            w.list.clear();
            good(w, action)
        }));
    }
    let old = b.made.world().list.clone();
    b.restart();
    let lines: String = old.iter().map(|p| format!("{p}\n")).collect();
    assert_eq!(
        *noted.lock().unwrap(),
        format!("boot this-boot\n{lines}").repeat(2)
    );
    assert!(lines.contains(" child /opt/push3/Ableton Index\n") && lines.contains(" launcher\n"));

    let process = |number, start, part| Process {
        number,
        start,
        part,
    };
    let want = vec![process(12, 34, Part::Live), process(13, 35, index())];
    let good = "12 34 Live\n13 35 child /opt/push3/Ableton Index\n";
    let odd = "x\n1 5 Live\n\n0 1 Live\n-7 1 Live\n7 1 x\n8 1 child /usr/bin/wineserver\n";
    for (text, want) in [
        (format!("boot this-boot\n{good}"), &want),
        (format!("boot this-boot\n{odd}{good}5 "), &want),
        (format!("boot other-boot\n{good}"), &vec![]), // number and time are of somebody else
        (good.into(), &vec![]),                        // from a version that did not write it
        (format!("boot \n{good}"), &vec![]),
        (format!("boot\n{good}"), &vec![]),
        (format!("\nboot this-boot\n{good}"), &vec![]),
        (format!("boot this-boot-2\n{good}"), &vec![]),
        (format!("boot this-boo\n{good}"), &vec![]),
        (String::new(), &vec![]),
    ] {
        fs::write(&b.stack.marker, &text).unwrap();
        assert_eq!(b.stack.read_old(), *want, "{text:?}");
    }

    // number of the boot not known: nothing in the marker counts, and no stop
    b.made.world().boot = None;
    fs::write(&b.stack.marker, format!("boot \n{good}")).unwrap();
    assert_eq!(b.stack.read_old(), []);
    b.stack.unmark();
    b.made.clear();
    b.restart();
    assert_eq!((b.made.calls().len(), b.made.world().killed.len()), (0, 0));
    assert_eq!((b.page().as_str(), b.stack.marked()), (NOT_SAFE, false));
}

const EARLY: Duration = Duration::from_secs(20);
const LATER: Duration = Duration::from_secs(600);

/// Live before all else only when we left it stopped and no boot brings it.
#[test]
fn live_first() {
    let b = Bench::new(Made::new(good));
    assert!(!b.stack.left_off(LATER));
    b.stack.mark().unwrap();
    assert!(b.stack.left_off(EARLY) && b.stack.left_off(LATER));
    b.made.world().boot = Some("next-boot".into());
    assert!(!b.stack.left_off(EARLY) && b.stack.left_off(LATER));
}

/// We died before the stop, and Live crashed: the launcher has a new one.
#[test]
fn never_stopped() {
    let mut b = Bench::new(Made::new(good));
    b.stack.old = b.made.world().list.clone();
    b.stack.mark().unwrap();
    b.made.world().gone(&[Part::Live]);
    b.made.world().up(&[Part::Live]);
    assert!(b.stack.not_stopped());
    assert!(!b.stack.marked() && b.made.calls().is_empty());
}

/// Stopped by one that died. Up for how long, what happened since, is there a start, kills, the boot in
/// the marker.
#[test]
fn recover() {
    fn never(_: &mut World) {}
    fn off(w: &mut World) {
        w.gone(&ALL);
    }
    fn half(w: &mut World) {
        w.gone(&[Part::Launcher, Part::Live]);
    }
    fn new_live(w: &mut World) {
        w.up(&[Part::Live]);
        w.below(w.list[0].number);
    }
    #[derive(Clone, Copy, PartialEq)]
    enum Mark {
        No,
        This,
        Other,
        Old,
    }
    use Mark::{No, Old, Other, This};
    let (boot, later) = (Duration::from_secs(5), Duration::from_secs(3600));
    type Case = (&'static str, Mark, Duration, fn(&mut World), bool, usize);
    let cases: &[Case] = &[
        ("no marker", No, later, never, false, 0),
        ("stopped", This, later, off, true, 0),
        ("died before the stop", This, later, never, false, 0),
        (
            "new one runs",
            This,
            later,
            |w| {
                off(w);
                w.up(&ALL)
            },
            false,
            0,
        ),
        (
            "new one comes",
            This,
            later,
            |w| {
                off(w);
                w.up(&[Part::Launcher]);
                w.after(99, |w| w.up(&[Part::Live]));
            },
            false,
            0,
        ),
        (
            "old one ends after 8 s",
            This,
            later,
            |w| w.after(40, off),
            true,
            0,
        ),
        ("half of it is left", This, later, half, true, 1),
        (
            "stop hung half way",
            This,
            later,
            |w| w.gone(&[Part::Launcher]),
            true,
            2,
        ),
        // Live crashed after the note, its launcher is well: nobody stopped anything
        (
            "launcher brought a new Live",
            This,
            later,
            |w| {
                w.gone(&[Part::Live]);
                new_live(w)
            },
            false,
            0,
        ),
        (
            // seen on the Push: 1 s after a crash of Live
            "launcher brought Live and Push3",
            This,
            later,
            |w| {
                w.gone(&[Part::Live, Part::Push3]);
                w.after(LOOKS, |w| {
                    w.up(&[Part::Push3]);
                    w.below(w.list[0].number);
                    new_live(w);
                });
            },
            false,
            0,
        ),
        (
            "new Live after 20 s",
            This,
            later,
            |w| {
                w.gone(&[Part::Live]);
                w.after(100, new_live)
            },
            false,
            0,
        ),
        (
            "launcher without Live",
            This,
            later,
            |w| w.gone(&[Part::Live]),
            true,
            2,
        ),
        (
            "boot brings it",
            Other,
            boot,
            |w| {
                off(w);
                w.after(3, |w| w.up(&ALL))
            },
            false,
            0,
        ),
        ("boot has the numbers", Other, boot, never, false, 0),
        ("boot does not", Other, boot, off, true, 0),
        // numbers of another boot belong to somebody else now. Push3 alone goes before a start, by its
        // command line, not by the marker
        ("other boot, look-alikes", Other, later, half, true, 1),
        ("other boot, Live runs", Other, later, never, false, 0),
        ("old marker, Live runs", Old, later, never, false, 0),
        ("old marker, Live off", Old, later, off, true, 0),
        ("same boot, but early", This, boot, half, true, 1),
    ];
    for &(name, mark, up, now, start, kills) in cases {
        let mut b = Bench::new(Made::new(good));
        if mark != No {
            b.stack.old = b.made.world().list.clone();
            b.stack.mark().unwrap();
            b.stack.old.clear();
            let text = fs::read_to_string(&b.stack.marker).unwrap();
            let text = match mark {
                Other => text.replace("this-boot", "other-boot"),
                Old => text.split_once('\n').unwrap().1.into(),
                _ => text,
            };
            fs::write(&b.stack.marker, text).unwrap();
        }
        now(&mut b.made.world());
        b.stack.recover(up);
        let want: &[&str] = if start { &["start"] } else { &[] };
        let w = b.made.world();
        assert_eq!(
            (&w.calls[..], w.killed.len()),
            (
                &want.iter().map(|s| s.to_string()).collect::<Vec<_>>()[..],
                kills
            ),
            "{name}: {:?}",
            w.killed
        );
        assert!(
            !b.stack.marked() && b.page().is_empty(),
            "{name}: {}",
            b.page()
        );
        assert!(mark != No || w.looks == 0, "{name}");
    }
    // the start fails: the marker stays for the next time
    let mut b = Bench::new(Made::blind(|_, _| Err("no".into())));
    b.stack.mark().unwrap();
    b.stack.recover(later);
    assert!(b.stack.marked() && !b.page().is_empty());
}

/// Push Manager and guard died, and the stop script still hangs. It would end Live later, when nobody
/// has a marker. So it goes first, and then we look again.
#[test]
fn recover_ends_a_stop_that_hangs() {
    const END: &str = "end the stop";
    fn nothing(_: &mut World) {}
    type Case = (&'static str, fn(&mut World), fn(&mut World), bool, usize);
    // before we end the script; with its end; is there a start; kills
    let cases: &[Case] = &[
        ("it did nothing yet", nothing, nothing, false, 0),
        (
            "its last kill works",
            nothing,
            |w| w.after(2 * LOOKS, |w| w.gone(&ALL)),
            true,
            0,
        ),
        (
            "it ended the launcher",
            nothing,
            |w| w.gone(&[Part::Launcher]),
            true,
            2,
        ),
        ("all are gone", |w| w.gone(&ALL), nothing, true, 0),
    ];
    for &(name, before, after, start, kills) in cases {
        let mut b = Bench::new(Made::new(good));
        b.stack.old = b.made.world().list.clone();
        b.stack.mark().unwrap();
        let marker = b.stack.marker.clone();
        {
            let mut w = b.made.world();
            before(&mut w);
            w.hangs = Some(Box::new(move |w| {
                assert!(marker.exists(), "{name}: the marker went too early");
                after(w);
            }));
        }
        b.stack.recover(LATER);
        let want: &[&str] = if start { &[END, "start"] } else { &[END] };
        assert_eq!(b.made.calls(), want, "{name}");
        let w = b.made.world();
        assert_eq!(
            (w.killed.len(), w.list.len()),
            (kills, 3),
            "{name}: {:?}",
            w.killed
        );
        assert!(!b.stack.marked(), "{name}");
    }
}

/// Live needs a pause between the end of the old one and the start of the new one, whoever starts it.
#[test]
fn pause_before_start() {
    const PAUSE: Duration = Duration::from_millis(60);
    let up = Duration::from_secs(3600);
    type Case = (&'static str, fn(&mut World), fn(&mut Stack, Duration));
    let gives_up = |s: &mut Stack, _| {
        assert!(!s.await_gone(true));
        s.start();
    };
    let cases: &[Case] = &[
        (
            "recover, old one ends late",
            |w| w.after(40, |w| w.gone(&ALL)),
            Stack::recover,
        ),
        (
            "recover, old one is killed",
            |w| w.gone(&[Part::Live]),
            Stack::recover,
        ),
        (
            "recover, old one ends after the kill",
            |w| {
                w.gone(&[Part::Launcher]);
                w.hard = true;
                w.after(190, |w| w.gone(&ALL));
            },
            Stack::recover,
        ),
        (
            "old one ends after the 35 s",
            |w| {
                w.hard = true;
                w.after(60 * LOOKS, |w| w.gone(&ALL));
            },
            gives_up,
        ),
    ];
    for (name, now, run) in cases {
        let gone = Arc::new(Mutex::new(None));
        let seen = gone.clone();
        let mut b = Bench::new(Made::new(move |w, action| {
            *seen.lock().unwrap() = w.gone;
            good(w, action)
        }));
        b.stack.times.pause = PAUSE;
        b.stack.old = b.made.world().list.clone();
        b.stack.mark().unwrap();
        now(&mut b.made.world());
        run(&mut b.stack, up);
        let (gone, started) = (
            gone.lock().unwrap().unwrap(),
            b.made.world().started.unwrap(),
        );
        assert!(started - gone >= PAUSE, "{name}: {:?}", started - gone);
    }
    // the last one ends just after we gave up: nobody is left at the start, and yet the pause
    let mut b = Bench::new(Made::new(good));
    b.stack.times.pause = PAUSE;
    b.stack.old = b.made.world().list.clone();
    b.made.world().hard = true;
    assert!(!b.stack.await_gone(true));
    b.made.world().gone(&ALL);
    let gone = Instant::now();
    b.stack.start();
    assert!(b.made.world().started.unwrap() - gone >= PAUSE);
}

/// Our own restart must not count as a failed start: a note before the stop, a new one before each
/// start (the first can be too old by then).
#[test]
fn planned_before_stop_and_start() {
    const ONCE: &[&str] = &["planned", "stop", "planned", "start"];
    let again: &[&str] = &["planned", "stop", "planned", "start", "planned", "start"];
    type Case<'a> = (fn() -> Result<(), String>, usize, &'a [&'a str]);
    let cases: &[Case] = &[
        (|| Ok(()), 0, ONCE),
        (|| Ok(()), 1, again),
        (|| Err("no".into()), 0, ONCE),
        (|| panic!("no"), 0, ONCE),
    ];
    for &(planned, fails, want) in cases {
        let made = Made::blind(move |w, action| {
            let fails = action == Action::Start && w.count("start") <= fails;
            if fails { Err("no".into()) } else { Ok(()) }
        });
        made.world().planned = Some(planned);
        Bench::new(made.clone()).stack.restart(|_, _| {});
        assert_eq!(made.calls(), want);
    }
    // Live left stopped by one that died
    let made = Made::blind(|_, _| Ok(()));
    made.world().planned = Some(|| Ok(()));
    let mut b = Bench::new(made.clone());
    b.stack.mark().unwrap();
    b.stack.recover(LATER);
    assert_eq!(made.calls(), ["planned", "start"]);
}

/// Live quits by itself, or asks first. Only then comes the stop, and only then a change.
#[test]
fn quits_first() {
    fn ask(w: &mut World) {
        w.windows.as_mut().unwrap().push(window(2, "Live"));
    }
    fn answer(w: &mut World) {
        w.windows.as_mut().unwrap().retain(|w| w.id == 1);
    }
    fn live_ends(w: &mut World) {
        answer(w);
        w.gone(&[Part::Live]);
    }
    fn file(w: &mut World) {
        answer(w);
        w.windows
            .as_mut()
            .unwrap()
            .push(window(3, "Save Live Set As:"));
    }
    fn saves(w: &mut World) {
        w.quits = Some(live_ends);
        w.windows = Some(vec![window(1, "Myth - Ableton Live")]);
    }
    const DONE: &[&str] = &["quit", "stop", "work", "start"];
    let never = &["quit", "close Save Live Set As:", "save"];
    let saved = [&never[..], DONE].concat();
    // name, what Live does, the button Save, calls, page
    type Case<'a> = (
        &'a str,
        fn(&mut World),
        Option<fn(&mut World)>,
        &'a [&'a str],
        &'a str,
    );
    let cases: &[Case] = &[
        ("nothing to save", live_ends, None, DONE, ""),
        ("hangs", |_| {}, None, DONE, ""),
        (
            "answered late",
            |w| {
                ask(w);
                w.after(400, live_ends);
            },
            None,
            DONE,
            "",
        ),
        (
            "cancel",
            |w| {
                ask(w);
                w.after(20, answer);
            },
            None,
            &["quit"],
            NOT_QUIT,
        ),
        (
            "nobody answers",
            ask,
            None,
            &["quit", "close Live"],
            NOT_QUIT,
        ),
        (
            "save without a name",
            |w| {
                ask(w);
                w.after(20, file);
            },
            Some(saves),
            &saved,
            "",
        ),
        (
            "save does not work",
            |w| {
                ask(w);
                w.after(20, file);
            },
            None,
            never,
            NEVER_SAVED,
        ),
        (
            "save changes nothing",
            file,
            Some(|_| {}),
            never,
            NEVER_SAVED,
        ),
        (
            "no look at its windows",
            |w| w.windows = None,
            None,
            &["quit"],
            NOT_QUIT,
        ),
    ];
    for &(name, quits, saves, calls, page) in cases {
        let made = Made::new(good);
        {
            let mut w = made.world();
            (w.quits, w.saves) = (Some(quits), saves);
            w.windows = Some(vec![window(1, "Untitled* - Ableton Live")]);
        }
        let mut b = Bench::new(made.clone());
        b.restart();
        assert_eq!(made.calls(), calls, "{name}");
        assert_eq!(b.page(), page, "{name}");
        assert!(!b.stack.marked() && !b.stack.asks.load(Relaxed), "{name}");
        let live = made.world().list.iter().any(|p| p.part == Part::Live);
        assert!(live, "{name}");
    }
}

/// Push Manager ended while Live asked. The question is there still, at the next restart.
#[test]
fn an_old_question() {
    let made = Made::new(good);
    let all = [window(1, "Untitled* - Ableton Live"), window(2, "Live")];
    made.world().windows = Some(all.into());
    made.world().quits = Some(|_| {}); // and it asks nothing new
    let mut b = Bench::new(made.clone());
    b.restart();
    assert_eq!(made.calls(), ["quit", "close Live"]);
    assert_eq!(b.page(), NOT_QUIT);
}

/// The guard closes what Live asks, also when it comes late, and nothing else.
#[test]
fn cancel() {
    fn ask(w: &mut World) {
        let all = w.windows.as_mut().unwrap();
        all.extend([
            window(2, "Live"),
            window(3, "Save Live Set As:"),
            window(4, "Vital"),
        ]);
    }
    fn none(_: &mut World) {}
    let both: &[&str] = &["close Live", "close Save Live Set As:"];
    for (late, comes, want) in [
        (0, ask as fn(&mut World), both),
        (5, ask, both),
        (0, none, &[]),
    ] {
        let made = Made::new(good);
        made.world().windows = Some(vec![window(1, "Untitled* - Ableton Live")]);
        let mut b = Bench::new(made.clone());
        b.stack.protect().unwrap();
        match late {
            0 => comes(&mut made.world()),
            _ => made.world().after(late, comes),
        }
        b.stack.cancel();
        assert_eq!(made.calls(), want);
        assert!(b.stack.not_stopped() && !b.stack.marked());
    }
}

fn window(id: u32, title: &str) -> Window {
    Window {
        id,
        title: title.into(),
    }
}

/// The real note: start-guard gets its folder. Not there or empty: an old install.
#[test]
fn planned_runs_start_guard() {
    let t = crate::tests::go::Folder::new();
    let push = Real {
        proc: Proc::default(),
        script: "/no/such/script".into(),
        environment: Vec::new(),
        push_display: t.0.clone(),
        save: Box::new(|| false),
    };
    assert_eq!(push.planned(), Ok(()));
    fs::write(t.0.join("start-guard"), "").unwrap();
    assert_eq!(push.planned(), Ok(()));
    fs::write(
        t.0.join("start-guard"),
        "echo \"$1\" >\"$GUARD_DIR/note\"\n",
    )
    .unwrap();
    assert_eq!(push.planned(), Ok(()));
    assert_eq!(fs::read_to_string(t.0.join("note")).unwrap(), "planned\n");
    fs::write(t.0.join("start-guard"), "echo why >&2; exit 3\n").unwrap();
    assert_eq!(push.planned(), Err("exit status 3: why".into()));
}

/// The seconds of the rules, and the guard never takes over in the middle of a good restart.
#[test]
fn limits() {
    let real = Times::REAL;
    let seconds = |s: u64| Duration::from_secs(s);
    assert_eq!(
        (real.tick, real.pause, real.retry, real.settle),
        (seconds(1), seconds(5), seconds(3), seconds(10))
    );
    assert_eq!(
        (real.limit, real.changes, real.silence),
        (seconds(30), seconds(60), seconds(180))
    );
    assert_eq!((real.word, real.frozen), (seconds(2), seconds(30)));
    let looks = |n: u32| real.tick * n / LOOKS;
    assert_eq!(
        [GONE, KILLED, LAST, UP, ALONE, STAYS].map(looks),
        [30, 5, 300, 60, 5, 3].map(seconds)
    );
    assert_eq!(
        [QUIT, ASKS, ANSWERED, SAVED, FROZEN].map(looks),
        [120, 3, 10, 15, 30].map(seconds)
    );
    let stop = real.limit + real.word + looks(GONE + 2 * KILLED) + real.pause + real.changes;
    assert!(real.silence >= stop + seconds(20), "{stop:?}");
    let start = real.limit + real.word + looks(2 * UP) + real.retry;
    assert!(real.silence >= start + seconds(20), "{start:?}");
    let starts = 3 * (real.limit + real.word + looks(2 * UP + 2 * KILLED) + real.retry);
    let most = 2 * real.limit + looks(GONE + 2 * KILLED + LAST) + real.pause + starts;
    assert!(real.guard >= most, "{most:?}");
    assert_eq!(times().silence, Duration::ZERO);
}
