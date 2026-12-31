use super::*;

/// Looks with these facts, and what was said.
fn told(watch: &mut Watch, facts: Facts, looks: usize) -> Vec<(Kind, i64)> {
    let mut said = Vec::new();
    for _ in 0..looks {
        watch.step(&facts, |kind, room| {
            said.push((kind, room));
            true
        });
    }
    said
}

fn battery(level: i64) -> Facts {
    Facts {
        battery: Some(level),
        ..Default::default()
    }
}

#[test]
fn once_and_again_only_when_it_is_worse() {
    let mut w = Watch::default();
    assert_eq!(told(&mut w, battery(21), 9), []);
    assert_eq!(told(&mut w, battery(20), 9), [(Kind::Battery, 20)]);
    assert_eq!(told(&mut w, battery(15), 9), []);
    assert_eq!(told(&mut w, battery(10), 9), [(Kind::Battery, 10)]);
    assert_eq!(told(&mut w, battery(3), 9), []);
}

#[test]
fn worse_at_once_is_one_message() {
    let mut w = Watch::default();
    assert_eq!(told(&mut w, battery(8), 9), [(Kind::Battery, 8)]);
}

#[test]
fn a_moment_is_no_trouble() {
    let mut w = Watch::default();
    for _ in 0..5 {
        assert_eq!(told(&mut w, battery(20), LOOKS as usize - 1), []);
        assert_eq!(told(&mut w, battery(21), 1), []);
    }
    // not known now: neither good nor bad
    assert_eq!(told(&mut w, battery(20), 2), []);
    assert_eq!(told(&mut w, Facts::default(), 5), []);
    assert_eq!(told(&mut w, battery(20), 1), [(Kind::Battery, 20)]);
}

#[test]
fn new_after_there_was_much_room_again() {
    let mut w = Watch::default();
    let memory = |mb| Facts {
        memory: Some(mb),
        ..Default::default()
    };
    assert_eq!(told(&mut w, memory(400), 3).len(), 1);
    assert_eq!(told(&mut w, memory(900), 3), []);
    assert_eq!(told(&mut w, memory(400), 9), []); // it only swings
    assert_eq!(told(&mut w, memory(1000), 1), []);
    assert_eq!(told(&mut w, memory(400), 3).len(), 1);
    // on a plug, and off it again
    assert_eq!(told(&mut w, battery(20), 3).len(), 1);
    assert_eq!(told(&mut w, battery(100), 1), []);
    assert_eq!(told(&mut w, battery(20), 3).len(), 1);
}

#[test]
fn not_shown_comes_again_and_two_come_one_after_the_other() {
    let mut w = Watch::default();
    let facts = Facts {
        battery: Some(9),
        disk: Some(100),
        ..Default::default()
    };
    for _ in 0..300 {
        w.step(&facts, |kind, _| {
            assert_eq!(kind, Kind::Battery);
            false
        });
    }
    assert_eq!(
        told(&mut w, facts, 9),
        [(Kind::Battery, 9), (Kind::Disk, 100)]
    );
}

/// The screen has only ASCII, 45 large letters in the first line and 68 in the second.
#[test]
fn words_fit_on_the_screen() {
    for (kind, low, worse) in RULES {
        for room in [low, worse, 0] {
            for minutes in [None, Some(3), Some(117)] {
                let [first, second] = words(kind, room, minutes);
                assert!((1..=45).contains(&first.len()), "{first}");
                assert!((1..=68).contains(&second.len()), "{second}");
                assert!(first.is_ascii() && second.is_ascii());
            }
        }
    }
    let said = |kind, room, minutes| words(kind, room, minutes).join(" / ");
    assert_eq!(
        said(Kind::Battery, 20, Some(27)),
        "BATTERY 20 % / About 25 minutes left. Save your Set."
    );
    assert_eq!(
        said(Kind::Battery, 10, None),
        "BATTERY 10 % / Save your Set, and plug in the Push."
    );
    assert!(said(Kind::Disk, 1900, None).starts_with("DISK: 1.9 GB LEFT / "));
    assert!(said(Kind::Disk, 480, None).starts_with("DISK: 480 MB LEFT / "));
    assert!(said(Kind::Heat, 4, None).starts_with("THE PUSH IS HOT: 96 C / "));
}

/// A percent each `seconds`, heard each 10 s, from 80 on.
fn fall(d: &mut Drain, start: Instant, seconds: u64, percent: u64) -> (Instant, Option<u32>) {
    let mut last = (start, None);
    for t in (0..=seconds * percent).step_by(10) {
        let now = start + Duration::from_secs(t);
        last = (now, d.hear(now, Some(80 - (t / seconds) as u8)));
    }
    last
}

#[test]
fn time_left_from_how_fast_it_falls() {
    let mut d = Drain::default();
    // two hours for all of it
    let (now, left) = fall(&mut d, Instant::now(), 72, 30);
    let left = left.expect("known");
    assert!((57..=63).contains(&left), "{left}"); // 50 of them, 72 s each
    // on the plug: nothing to say, and the old speed does not count after it
    assert_eq!(d.hear(now, None), None);
    assert_eq!(d.hear(now, Some(50)), None);
}

#[test]
fn time_left_only_when_enough_was_seen() {
    let mut d = Drain::default();
    // three changes, and the first one only says where a percent begins
    assert_eq!(fall(&mut d, Instant::now(), 70, 3).1, None);
    let mut d = Drain::default();
    assert!(fall(&mut d, Instant::now(), 70, 4).1.is_some());
}

#[test]
fn time_left_follows_the_last_minutes() {
    let mut d = Drain::default();
    let start = Instant::now();
    fall(&mut d, start, 120, 20); // 80 to 60 in 40 minutes
    let mut left = None;
    for t in (10..=60 * 20).step_by(10) {
        let now = start + Duration::from_secs(2400 + t);
        left = d.hear(now, Some(60 - (t / 60) as u8)); // twice as fast: 40 after 20 minutes
    }
    let left = left.unwrap();
    assert!((38..=43).contains(&left), "{left}");
}

#[test]
fn a_level_that_goes_up_begins_anew() {
    let mut d = Drain::default();
    let (now, left) = fall(&mut d, Instant::now(), 72, 6);
    assert!(left.is_some());
    assert_eq!(d.hear(now, Some(90)), None);
}
