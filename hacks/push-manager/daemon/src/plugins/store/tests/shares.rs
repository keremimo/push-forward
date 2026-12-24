use super::packs::unrename;
use super::*;

const NEW: &str = "Lead - New.vstpreset";
const EXTRA: &str = "extra";

/// Only the set Factory.
fn plain() -> Shop {
    let sh = Shop::new();
    sh.install_bare("1", FIRST);
    sh.factory();
    sh
}

#[test]
fn user_set_keeps_recipe_file() {
    let sh = plain();
    sh.add_files("Mine", &[(ONE, "preset 1"), (NEW, EXTRA)]);
    sh.want_pack("Mine", "user", 1, &["Mine/Lead - New.vstpreset"]);
    sh.remove_set("Factory");
    let all = ["Factory/Bass - One.vstpreset", "Mine/Lead - New.vstpreset"];
    sh.want_pack("Mine", "user", 0, &all);
    sh.remove_set("Mine");
    sh.want_presets(&[]);
}

#[test]
fn recipe_set_keeps_user_file() {
    let sh = Shop::new();
    sh.add_files("Mine", &[(ONE, "preset 1")]);
    sh.factory();
    sh.want_pack("Factory", "recipe", 1, &[]);
    sh.remove_set("Mine");
    sh.want_pack("Factory", "recipe", 0, &["Mine/Bass - One.vstpreset"]);
    sh.remove_set("Factory");
    sh.want_presets(&[]);
}

#[test]
fn three_sets_one_file() {
    let sh = plain();
    sh.add_files("A", &[(ONE, "preset 1")]);
    sh.add_files("B", &[(ONE, "preset 1")]);
    for (remove, next) in [("Factory", "A"), ("A", "B")] {
        sh.remove_set(remove);
        sh.want_pack(next, "user", 0, &["Factory/Bass - One.vstpreset"]);
    }
    sh.remove_set("B");
    sh.want_presets(&[]);
}

/// Not in a set of ours: never touched, whoever goes.
#[test]
fn same_of_users_own_file() {
    let sh = plain();
    let own = sh.top.join("library/own.vstpreset");
    fs::rename(sh.preset("Vital/Factory").join(ONE), &own).unwrap();
    sh.remove_set("Factory");
    sh.add_files("Mine", &[(ONE, "preset 1")]);
    assert_eq!(sh.state().packs[0].shares, [""; 0]);
    sh.remove_set("Mine");
    sh.want_file(own, "preset 1");
}

/// The user changed it: theirs now, no set gets it.
#[test]
fn changed_shared_file() {
    let sh = plain();
    sh.add_files("Mine", &[(ONE, "preset 1")]);
    let file = sh.put(sh.preset("Vital/Factory").join(ONE), "changed");
    assert_eq!(sh.remove_pack("Vital", "Factory"), Ok(Some(1)));
    sh.want_pack("Mine", "user", 1, &[]);
    assert_eq!(sh.state().packs[0].shares, [""; 0]);
    sh.remove_set("Mine");
    sh.want_file(file, "changed");
}

#[test]
fn remove_plugin_keeps_shared_files() {
    for clean_up in [false, true] {
        let sh = Shop::new();
        sh.install();
        sh.restarted();
        sh.add_files("Mine", &[(ONE, "preset 1"), (TWO, "preset 2")]);
        sh.mark_remove("vital").unwrap();
        sh.restarted();
        match clean_up {
            true => _ = sh.cleaned(),
            false => sh.tidied(),
        }
        let all = [
            "Factory/Bass - One.vstpreset",
            "muted.io/Pad - Two.vstpreset",
        ];
        sh.want_pack("Mine", "user", 0, &all);
        assert_eq!(sh.state().packs.len(), 1);
    }
}

/// Cut when the new owner is saved and nothing is deleted yet.
#[test]
fn crash_at_handover() {
    let mut sh = plain();
    sh.set_of_recipe("Two", &[(TWO, "z")]);
    let mut state = sh.state();
    let two = state.packs.pop().unwrap(); // Factory has two files, one is only its own
    state.packs[0].files.extend(two.files);
    sh.write(&state);
    sh.add_files("Mine", &[(ONE, "preset 1")]);
    let store = sh.store.take().unwrap();
    let (done, steps) = cut::at(How::Kill, 5, move || store.remove_pack("Vital", "Factory"));
    assert_eq!((done, &steps[4][..]), (None, "remove Pad - Two.vstpreset"));
    sh.open_with(no_sync());
    sh.want_pack("Mine", "user", 0, &["Factory/Bass - One.vstpreset"]);
    assert!(sh.preset("Vital/Two").join(TWO).exists());
    sh.cleaned(); // marked: it goes on
    assert_eq!(sh.state().packs.len(), 1);
    sh.want_presets(&[
        "Vital",
        "Vital/Factory",
        "Vital/Factory/Bass - One.vstpreset",
    ]);
    sh.want_pack("Mine", "user", 0, &["Factory/Bass - One.vstpreset"]);
}

/// Cut in `add_pack`: the finished set still knows what it counts on.
#[test]
fn pending_keeps_shares() {
    let sh = plain();
    let p = sh.add_files("Mine", &[(ONE, "preset 1"), (NEW, EXTRA)]);
    unrename(&sh, &p);
    sh.put(sh.preset("Vital/Mine/own"), "x"); // the name is used by now
    sh.cleaned();
    sh.remove_set("Factory");
    let all = [
        "Factory/Bass - One.vstpreset",
        "Mine (2)/Lead - New.vstpreset",
    ];
    sh.want_pack("Mine (2)", "user", 0, &all);
}

#[test]
fn old_state_without_shares() {
    let sh = plain();
    sh.add_files("Mine", &[(ONE, "preset 1")]);
    let mut state = sh.state();
    state.packs.iter_mut().for_each(|p| p.shares.clear());
    sh.write(&state);
    // added again: counted once, and known from now on
    sh.add_files("Mine", &[(ONE, "preset 1")]);
    sh.want_pack("Mine", "user", 1, &[]);
    sh.remove_set("Factory");
    sh.want_pack("Mine", "user", 0, &["Factory/Bass - One.vstpreset"]);
}

/// A file named like the recipe's set is a set of its own, both ways.
#[test]
fn same_name_other_source() {
    let sh = plain();
    sh.add_files("Factory", &[(ONE, "preset 1")]);
    sh.want_pack("Factory (2)", "user", 1, &[]);
    sh.remove_set("Factory");
    sh.want_pack("Factory (2)", "user", 0, &["Factory/Bass - One.vstpreset"]);

    let sh = Shop::new();
    sh.add_files("Factory", &[(ONE, "preset 1")]);
    assert!(!sh.state().has_recipe_pack("Vital", "Factory"));
    sh.factory();
    sh.want_pack("Factory (2)", "recipe", 1, &[]);
    assert!(sh.state().has_recipe_pack("Vital", "Factory"));
}

/// Stopped job: a set that was there is as before.
#[test]
fn undo_takes_shares_back() {
    let sh = plain();
    sh.add_files("Mine", &[(NEW, EXTRA)]);
    let before = sh.state();
    let job = sh.new_job();
    let (p, undo) = sh.set(&job, "Mine", "user", &[(ONE, "preset 1")]);
    assert_eq!((p.shares.len(), p.same), (1, 1));
    sh.want_pack("Mine", "user", 1, &["Mine/Lead - New.vstpreset"]);
    let (_, zed) = sh.set(&job, "Zed", "user", &[(ONE, "preset 1")]);
    assert_eq!(take_back(vec![undo, zed]), "");
    assert_eq!(sh.state(), before);
}

/// A set is on its way out, but one file could not be deleted. The same presets again are a new set.
#[test]
fn add_what_is_being_removed() {
    let sh = Shop::new();
    let files: Files = &[(ONE, "preset 1"), (TWO, "preset 2")];
    sh.add_files("Mine", files);
    let file = sh.preset("Vital/Mine").join(TWO);
    let done = cut::unreadable(&file, || sh.remove_pack("Vital", "Mine"));
    want_err(done, "Input/output error");
    assert!(sh.state().packs[0].removing);
    let left: Files = &[(TWO, "preset 2")];
    let p = sh.add_files("Mine", left);
    assert_eq!((&p.name[..], p.removing), ("Mine (2)", false));
    let done = sh.tidy();
    assert_eq!((done.notes, done.error), Default::default());
    sh.want_file(&file, "preset 2");
    assert_eq!(sh.state().packs.len(), 1);
    sh.want_pack("Mine (2)", "user", 0, &[&format!("Mine/{TWO}")]);
}
