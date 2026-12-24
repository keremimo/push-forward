//! One change at a time, and the end of Go.

use super::*;
use crate::tests::go::until;
use crate::tests::part::Part;
use std::thread;

/// G27: before Live stops the store is taken, and a cut set is ended.
#[test]
fn hold_waits_and_finishes() {
    let sh = Shop::new();
    let p = sh.add("Vital", "P", &["A"]);
    super::packs::unrename(&sh, &p);
    let steady = sh.hold(Duration::ZERO).unwrap();
    assert_eq!(sh.state().pending, None);
    // nobody else gets it
    let start = Instant::now();
    let busy = "Push Manager is busy. Try again in a moment.";
    want_err(sh.hold(Duration::from_millis(50)).map(drop), busy);
    assert!(start.elapsed() < Duration::from_secs(3));
    let store = sh.store.clone().unwrap();
    let change = thread::spawn(move || store.mark_remove("vital"));
    thread::sleep(Duration::from_millis(50));
    assert!(!change.is_finished());
    sh.load().unwrap(); // the page does not wait
    sh.rows(&sh.state());
    drop(steady);
    assert_eq!(change.join().unwrap(), Ok(false));
}

#[test]
fn a_panic_frees_the_store() {
    let sh = Shop::new();
    let (done, _) = cut::at(How::Kill, 1, || sh.try_add("Vital", "P", &["A"]));
    assert!(done.is_none());
    sh.hold(Duration::ZERO).unwrap();
    let steady = sh.hold(Duration::ZERO).unwrap();
    sh.put(sh.dir("staged/x"), "");
    let (done, _) = cut::at(How::Kill, 1, || {
        let _steady = steady;
        sh.disk.make(&top(&sh.dir("")).unwrap(), "new").map(drop)
    });
    assert!(done.is_none());
    sh.hold(Duration::ZERO).unwrap();
}

/// While Live is stopped a sync waits for nobody. After it, again in turn with the others.
#[test]
fn a_restart_syncs_at_once() {
    let sh = Shop::new();
    let steady = sh.hold(Duration::ZERO).unwrap();
    assert!(!sh.disk.at_once.load(Ordering::Relaxed));
    let _ = steady.apply(Instant::now());
    assert!(!sh.disk.at_once.load(Ordering::Relaxed));
}

/// The link closes in the middle of a swap: that step ends, no new one begins. All the others: cuts.rs.
#[test]
fn go_ends_in_the_middle() {
    let part = Arc::new(Part::new());
    let (steps, paths) = (part.app.steps(), part.app.hello.plugins.clone().unwrap());
    let user = Owner {
        uid: USER,
        gid: USER,
        setgid: false,
    };
    let mut sh = Shop::new();
    sh.store = None;
    sh.top = paths.dir.parent().unwrap().into();
    let store = Store::open_for(user, &paths, vec![recipe()], &part.app.link, steps);
    sh.store = Some(store.unwrap());
    sh.put(sh.so("Vital.vst3"), "by hand");
    sh.put(sh.so("Vital FX.vst3"), "by hand too");
    sh.install_bare("1", FIRST);
    let ends = part.clone();
    let on = move |step: &str| {
        // the old one is out
        if step == "rename too Vital FX.vst3" && ends.app.link.open() {
            ends.end();
        }
    };
    let done = cut::with(on, || sh.restart());
    assert!(done.error.contains("Push Manager has ended"), "{done:?}");
    until("closed", || !part.app.link.open());
    sh.want_file(sh.so("Vital FX.vst3"), "fx"); // its place is not empty
    sh.want_file(sh.so("Vital.vst3"), "by hand");
    sh.want_file(sh.dir("replaced/Vital FX.vst3").join(SO), "by hand too");
    let before = tree(&sh.top);
    want_err(sh.mark_remove("vital"), "Push Manager has ended");
    want_err(sh.new_folder("job"), "Push Manager has ended");
    assert_ne!(sh.clean_up().error, "");
    assert_eq!(tree(&sh.top), before);
}
