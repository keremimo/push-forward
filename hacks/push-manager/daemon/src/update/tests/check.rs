use super::super::tests::{NEW, OLD, World};
use super::*;
use crate::update::apply;

pub fn releases_of(all: &Value) -> Vec<Release> {
    releases(all).unwrap()
}

const DAY: Duration = Duration::from_secs(25 * 3600);
const RELEASE: &str = "manifest.json.B633F52318D5418D.minisig";

/// Asks tomorrow, by hand.
fn ask(w: &World, c: &Checker) -> Result<(), String> {
    w.later(DAY);
    c.check(true)
}

#[track_caller]
fn offered(c: &Checker, want: &str) {
    let s = c.status();
    let yes = !want.is_empty();
    assert_eq!((s.available, s.visible()), (yes, yes), "{s:?}");
    assert!(!yes || s.latest.unwrap().version == want);
}

/// Not offered, says why, and an install by any way changes nothing.
#[track_caller]
fn refused(w: &World, c: &Checker, release: &Release, want: &str) {
    let s = c.status();
    assert_eq!((s.available, &*s.refused), (false, want));
    let error = apply::run(&w.setup(), Some(c), release, &|_| {}).unwrap_err();
    assert_eq!(error, want);
    w.all("old", &[]);
    assert!(!w.asked_for_archive());
}

#[test]
fn a_signed_release_is_offered_and_goes_in() {
    for key in ["release", "spare"] {
        let mut w = World::new("1.0.0");
        let release = w.add("1.2.0", "1.2.0", &[key]);
        let c = w.checker();
        ask(&w, &c).unwrap();
        offered(&c, "1.2.0");
        let c = w.checker(); // also after a restart, without a request
        offered(&c, "1.2.0");
        assert_eq!(w.server.pages().lists.len(), 1);
        apply::run(&w.setup(), Some(&c), &release, &|_| {}).unwrap();
        w.all("new", &[]);
    }
}

#[test]
fn what_is_not_signed_is_refused() {
    type Make = fn(&mut World) -> Release;
    let cases: [(&str, Make); 6] = [
        ("no signature file", |w| w.add("1.2.0", "1.2.0", &[])),
        ("unknown key only", |w| {
            w.keys = vec!["release"];
            w.add("1.2.0", "1.2.0", &["spare"])
        }),
        ("no keys built in", |w| {
            w.keys.clear();
            w.add("1.2.0", "1.2.0", &["release", "spare"])
        }),
        ("signature of another version", |w| {
            w.add("1.1.0", "1.1.0", &["release"]);
            let release = w.add("1.2.0", "1.2.0", &["release"]);
            let mut pages = w.server.pages();
            let other = pages.files[&format!("/1.1.0/{RELEASE}")].clone();
            pages.files.insert(format!("/1.2.0/{RELEASE}"), other);
            release
        }),
        ("unknown key under the name of ours", |w| {
            w.keys = vec!["release"];
            let release = w.add("1.2.0", "1.2.0", &["release"]);
            let mut pages = w.server.pages();
            let other = sign::tests::sign("spare", &pages.files["/1.2.0/manifest.json"]);
            pages.files.insert(format!("/1.2.0/{RELEASE}"), other);
            release
        }),
        ("manifest changed after signing", |w| {
            let release = w.add("1.2.0", "1.2.0", &["release"]);
            w.server
                .pages()
                .files
                .get_mut("/1.2.0/manifest.json")
                .unwrap()
                .push(b' ');
            release
        }),
    ];
    for (name, make) in cases {
        println!("{name}");
        let mut w = World::new("1.0.0");
        let release = make(&mut w);
        let c = w.checker();
        ask(&w, &c).unwrap();
        refused(&w, &c, &release, NOT_SIGNED);
        refused(&w, &w.checker(), &release, NOT_SIGNED);
    }
    // no checker: refused too
    let mut w = World::new("1.0.0");
    let release = w.add("1.2.0", "1.2.0", &["release"]);
    let error = apply::run(&w.setup(), None, &release, &|_| {}).unwrap_err();
    assert_eq!(error, NOT_SIGNED);
}

/// What counts is what comes at the install.
#[test]
fn a_release_can_be_another_one_after_the_offer() {
    let mut w = World::new("1.0.0");
    let release = w.add("1.2.0", "1.2.0", &["release"]);
    let c = w.checker();
    ask(&w, &c).unwrap();
    offered(&c, "1.2.0");
    w.files
        .insert("push-manager/push-manager".into(), b"evil".into());
    w.server.pages().files.clear();
    w.add("1.2.0", "1.2.0", &[]);
    let old = sign::tests::sign("release", b"the manifest of before");
    w.server
        .pages()
        .files
        .insert(format!("/1.2.0/{RELEASE}"), old);
    let error = apply::run(&w.setup(), Some(&c), &release, &|_| {}).unwrap_err();
    assert_eq!(error, NOT_SIGNED);
    w.all("old", &[]);
}

#[test]
fn an_old_release_cannot_come_back() {
    let mut w = World::new("1.0.0");
    // the list calls an old one new
    let release = w.add("9.9.9", "1.2.0", &["release"]);
    let c = w.checker();
    ask(&w, &c).unwrap();
    refused(&w, &c, &release, "manifest is for \"1.2.0\", not 9.9.9");
    w.list.clear(); // 9.9.9 was never signed, so it is not the newest seen
    w.add("1.3.0", "1.3.0", &["release"]);
    ask(&w, &c).unwrap();
    offered(&c, "1.3.0");
    w.list.clear();
    let old = w.add("1.2.0", "1.2.0", &["release"]);
    ask(&w, &c).unwrap();
    refused(&w, &c, &old, OLDER);
    let c = w.checker();
    refused(&w, &c, &old, OLDER);
    w.list.clear();
    w.add("1.3.0", "1.3.0", &["spare"]); // the same again is fine
    ask(&w, &c).unwrap();
    offered(&c, "1.3.0");
}

fn edit(w: &World, change: impl Fn(&mut Value)) -> Checker {
    let file = w.setup().state;
    let mut all: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    change(&mut all);
    std::fs::write(&file, all.to_string()).unwrap();
    w.checker()
}

/// No number to compare with: the installed version still counts, and so does the signature.
#[test]
fn the_newest_seen_can_be_missing_or_damaged() {
    for damaged in [Value::Null, json!(""), json!("1.3"), json!(5)] {
        let mut w = World::new("1.0.0");
        w.add("1.2.0", "1.2.0", &["release"]);
        ask(&w, &w.checker()).unwrap();
        let text = std::fs::read_to_string(w.setup().state).unwrap();
        assert!(text.contains("\n  \"highest\": \"1.2.0\""), "{text}");
        let c = edit(&w, |all| all["highest"] = damaged.clone());
        w.list.clear();
        let bad = w.add("1.4.0", "1.4.0", &[]);
        ask(&w, &c).unwrap();
        refused(&w, &c, &bad, NOT_SIGNED);
        for (version, offer) in [("1.3.0", "1.3.0"), ("1.2.0", "")] {
            w.list.clear();
            w.add(version, version, &["release"]);
            ask(&w, &c).unwrap();
            offered(&c, offer);
        }
    }
}

#[test]
fn a_saved_offer_needs_a_key_of_this_build() {
    let mut w = World::new("1.0.0");
    w.add("1.2.0", "1.2.0", &["spare"]);
    ask(&w, &w.checker()).unwrap();
    offered(&w.checker(), "1.2.0");
    for keys in [vec!["release"], vec![]] {
        w.keys = keys;
        offered(&w.checker(), "");
    }
    w.keys = vec!["release", "spare"];
    offered(&edit(&w, |all| all["verdict"] = Value::Null), "");
}

/// Bench builds trust a key that is public. Their releases stay among themselves.
#[test]
fn bench_and_normal_do_not_mix() {
    for (ours, theirs, offer) in [
        ("1.0.0", "1.2.0-bench", ""),
        ("1.0.0-bench", "1.2.0", ""),
        ("1.0.0-bench", "1.2.0-bench", "1.2.0-bench"),
    ] {
        let mut w = World::new(ours);
        let release = w.add(theirs, theirs, &["release"]);
        let c = w.checker();
        ask(&w, &c).unwrap();
        offered(&c, offer);
        if offer.is_empty() {
            assert!(apply::run(&w.setup(), Some(&c), &release, &|_| {}).is_err());
            let text = std::fs::read_to_string(w.setup().state).unwrap();
            assert!(!text.contains("\"highest\": \"1.2.0"), "{text}");
        }
    }
}

#[test]
fn other_addresses_are_refused() {
    for part in ["manifest.json", ".minisig", ".tar.gz"] {
        let mut w = World::new("1.0.0");
        let mut release = w.add("1.2.0", "1.2.0", &["release"]);
        for asset in &mut release.assets {
            if asset.name.ends_with(part) {
                asset.url = "http://127.0.0.1:1/x".into();
            }
        }
        let error = w.run(&release).unwrap_err();
        assert!(
            error.contains("is not an allowed download address"),
            "{part}: {error}"
        );
        w.all("old", &[]);
    }
    let w = World::new("1.0.0");
    let mut setup = w.setup();
    setup.allowed = vec!["https://github.com/".into()];
    for (url, want) in [
        ("https://github.com/a/b/releases/download/v1/x", true),
        ("https://github.com/new-name/b/x", true),
        ("http://github.com/a/b", false),
        ("https://github.com.evil.example/a", false),
        ("https://github.com@evil.example/a", false),
        ("https://evil.example/https://github.com/", false),
        ("https://api.github.com/a", false),
        ("file:///etc/passwd", false),
        ("", false),
    ] {
        assert_eq!(setup.allows(url).is_ok(), want, "{url}");
    }
}

/// No answer for the manifest is a failed check, not a verdict.
#[test]
fn a_signature_that_does_not_come_is_no_verdict() {
    let mut w = World::new("1.0.0");
    w.add("1.2.0", "1.2.0", &["release"]);
    w.server.pages().fail = ".minisig".into();
    let c = w.checker();
    let error = ask(&w, &c).unwrap_err();
    assert_eq!(
        error,
        format!("{RELEASE}: answered 500 Internal Server Error")
    );
    offered(&c, "");
    let (s, now) = (c.status(), w.fake.now());
    assert_eq!(
        (s.last_error, s.next_check),
        (error, Some(now + FIRST_PAUSE))
    );
    w.server.pages().fail.clear();
    ask(&w, &c).unwrap();
    offered(&c, "1.2.0");
    w.server.pages().fail = "manifest.json".into(); // later trouble does not take the offer away
    ask(&w, &c).unwrap_err();
    offered(&c, "1.2.0");
}

/// The switch changes which release is the newest: look at that one soon, not tomorrow.
#[test]
fn the_switch_asks_for_the_other_release() {
    let mut w = World::new("1.0.0");
    w.add("1.1.0", "1.1.0", &["release"]);
    w.add("1.2.0-beta.1", "1.2.0-beta.1", &["release"]);
    let c = w.checker();
    let settings = &c.setup.settings;
    settings.set(None, Some(false)).unwrap();
    ask(&w, &c).unwrap();
    offered(&c, "1.1.0");
    settings.set(None, Some(true)).unwrap();
    offered(&c, "");
    assert_eq!(c.status().refused, NOT_CHECKED);
    c.check(false).unwrap();
    offered(&c, "1.2.0-beta.1");
    assert_eq!(c.check(false), Err(NOT_DUE.into()));
}

/// A reason is of the program that looked. A new one must look again: it may take the release.
#[test]
fn a_verdict_of_another_version_does_not_count() {
    let mut w = World::new("1.0.0");
    w.files.insert("later/file".into(), b"x".into());
    w.add("1.2.0", "1.2.0", &["release"]);
    let c = w.checker();
    ask(&w, &c).unwrap();
    let why = r#"manifest lists "later/file", which this version does not know"#;
    assert_eq!(c.status().refused, why);
    w.installed = "1.1.0".into();
    let c = w.checker();
    assert_eq!(c.status().refused, NOT_CHECKED);
    w.files.remove("later/file");
    w.list.clear();
    w.add("1.2.0", "1.2.0", &["release"]);
    c.check(false).unwrap(); // at once, not tomorrow
    offered(&c, "1.2.0");
    w.installed = "1.1.1".into();
    offered(&w.checker(), "");
    w.installed = "1.1.0".into();
    offered(&w.checker(), "1.2.0");
    // from a build that did not save its version, or the layout
    for key in ["installed", "layout"] {
        let c = edit(&w, |all| all["verdict"][key] = Value::Null);
        offered(&c, "");
        c.check(false).unwrap();
        offered(&c, "1.2.0");
    }
}

#[track_caller]
fn installer(c: &Checker, version: &str) {
    let s = c.status();
    assert!(s.needs_installer && !s.available && s.visible(), "{s:?}");
    assert_eq!(
        (&*s.refused, s.latest.unwrap().version),
        (NEEDS_INSTALLER, version.into())
    );
}

#[test]
fn a_higher_layout_needs_the_installer() {
    let mut w = World::new("1.0.0");
    // a new layout often comes with files that we do not know: the installer is the answer
    w.files.insert("later/file".into(), b"x".into());
    let (mut manifest, packed) = w.build("1.2.0");
    manifest["layout"] = json!(2);
    let release = w.put("1.2.0", &manifest, &packed, &["release"]);
    let c = w.checker();
    ask(&w, &c).unwrap();
    installer(&c, "1.2.0");
    refused(&w, &c, &release, NEEDS_INSTALLER);
    installer(&w.checker(), "1.2.0");
    c.dismiss("1.2.0");
    assert!(!c.status().visible());
    c.dismiss("");
    let layout = |n: i64| {
        w.fake.layout.store(n, std::sync::atomic::Ordering::Relaxed);
        w.later(Duration::from_secs(10));
    };
    layout(2); // --repair of the new version: no new check needed
    assert!(c.status().refused.contains("later/file") && !c.status().needs_installer);
    layout(0); // a system update takes the scripts away
    installer(&c, "1.2.0");
}

/// What counts is the number at the install, not that of the offer.
#[test]
fn the_layout_can_be_gone_after_the_offer() {
    let mut w = World::new("1.0.0");
    let release = w.add("1.2.0", "1.2.0", &["release"]);
    let c = w.checker();
    ask(&w, &c).unwrap();
    offered(&c, "1.2.0");
    w.fake.layout.store(0, std::sync::atomic::Ordering::Relaxed);
    let error = apply::run(&w.setup(), Some(&c), &release, &|_| {}).unwrap_err();
    assert_eq!(error, NEEDS_INSTALLER);
}

#[test]
fn a_manifest_without_a_layout_is_refused() {
    for layout in [Value::Null, json!(0), json!(-1), json!("1"), json!(1.5)] {
        let mut w = World::new("1.0.0");
        let (mut manifest, packed) = w.build("1.2.0");
        manifest["layout"] = layout;
        let release = w.put("1.2.0", &manifest, &packed, &["release"]);
        let c = w.checker();
        ask(&w, &c).unwrap();
        let why = c.status().refused;
        assert!(!why.is_empty() && !c.status().needs_installer);
        refused(&w, &c, &release, &why);
    }
}

// ── the list ────────────────────────────────────────────────────────────────

/// A list with drafts and other tags beside the release.
fn listed() -> (World, Checker) {
    let mut w = World::new(OLD);
    w.add(NEW, NEW, &["release"]);
    for (tag, draft) in [
        ("v0.1.10", false),
        ("v0.1.12-alpha", true),
        ("not-a-version", false),
    ] {
        let one = json!({ "tag_name": tag, "draft": draft, "html_url": "https://x", "assets": [] });
        w.list.push(one);
    }
    w.publish();
    w.server.pages().etag = "\"e1\"".into();
    let c = w.checker();
    (w, c)
}

#[test]
fn the_newest_counts_without_drafts_and_other_tags() {
    let (w, c) = listed();
    c.check(true).unwrap();
    let s = c.status();
    let latest = s.latest.unwrap();
    assert!(s.available && latest.prerelease);
    assert_eq!((&*latest.tag, latest.assets.len()), ("v0.1.11-alpha", 3));
    assert_eq!(s.last_check, Some(w.fake.now()));
    let tags: Vec<_> = c
        .lock()
        .state
        .releases
        .iter()
        .map(|r| r.tag.clone())
        .collect();
    assert_eq!(tags, ["v0.1.11-alpha", "v0.1.10"]);
    let head = w.server.pages().lists.remove(0);
    for want in [
        "user-agent: push-hack/0.1.10-alpha",
        "accept: application/vnd.github+json",
    ] {
        assert!(head.contains(&want.into()), "{head:?}");
    }
    // switch: no request
    c.setup.settings.set(None, Some(false)).unwrap();
    assert_eq!(c.status().latest.unwrap().tag, "v0.1.10");
    for installed in [NEW, "0.2.0", "dev"] {
        let mut w = World::new(installed);
        w.add(NEW, NEW, &["release"]);
        let c = w.checker();
        c.check(true).unwrap();
        assert!(
            !c.status().available && c.status().refused.is_empty(),
            "{installed}"
        );
    }
}

#[test]
fn a_look_has_its_time() {
    let (w, c) = listed();
    c.check(true).unwrap();
    w.later(Duration::from_secs(30));
    assert_eq!(c.check(true), Err(TOO_SOON.into()));
    w.later(Duration::from_secs(31));
    c.check(true).unwrap();
    w.later(Duration::from_secs(23 * 3600));
    assert_eq!(c.check(false), Err(NOT_DUE.into()));
    assert_eq!(w.checker().check(false), Err(NOT_DUE.into())); // also after a restart
    assert_eq!(w.server.pages().lists.len(), 2);
    w.later(Duration::from_secs(2 * 3600));
    c.check(false).unwrap(); // 304: keeps the list
    let head = w.server.pages().lists.remove(2);
    assert!(head.contains(&"if-none-match: \"e1\"".into()), "{head:?}");
    let s = c.status();
    assert!(s.available && s.last_check == Some(w.fake.now()));
}

#[test]
fn failures_come_later_and_later_and_keep_the_offer() {
    let (w, c) = listed();
    c.check(true).unwrap();
    w.server.pages().status = 500;
    for hours in [1, 2, 4, 8, 16, 24, 24, 24] {
        w.later(DAY);
        let error = c.check(false).unwrap_err();
        assert_eq!(error, "github answered 500 Internal Server Error");
        let next = w.fake.now() + Duration::from_secs(hours * 3600);
        assert_eq!(c.status().next_check, Some(next), "{hours}");
    }
    assert!(c.status().available);
    w.server.pages().status = 200;
    w.later(DAY);
    c.check(false).unwrap();
    let s = c.status();
    assert_eq!(
        (&*s.last_error, s.next_check),
        ("", Some(w.fake.now() + EVERY))
    );

    // the server says when
    w.later(DAY);
    let reset = w.fake.now() + Duration::from_secs(7200);
    let secs = reset.duration_since(UNIX_EPOCH).unwrap().as_secs();
    {
        let mut pages = w.server.pages();
        pages.status = 403;
        pages.headers = vec![
            ("X-RateLimit-Remaining".into(), "0".into()),
            ("X-RateLimit-Reset".into(), secs.to_string()),
        ];
    }
    c.check(true).unwrap_err();
    assert_eq!(c.status().next_check, Some(reset));
}

#[test]
fn no_answer_or_nonsense_is_a_failure() {
    let (w, c) = listed();
    w.server.pages().slow = LIMIT + Duration::from_secs(1);
    c.check(true).unwrap_err();
    assert!(!c.status().last_error.is_empty());
    let mut pages = w.server.pages();
    (pages.slow, pages.list) = (Duration::ZERO, r#"{"not":"a list""#.into());
    drop(pages);
    let error = ask(&w, &c).unwrap_err();
    assert!(error.starts_with("bad release list: "), "{error}");
}

#[test]
fn the_state_is_that_of_go() {
    let (w, c) = listed();
    // as Go wrote it: an offset, nanoseconds, never
    let go = r#"{
  "last_check": "2026-12-22T11:00:00.123456789+01:00",
  "last_try": "0001-01-01T00:00:00Z",
  "next_check": "2027-12-23T10:00:00Z",
  "etag": "\"e1\"",
  "failures": 0,
  "last_error": "",
  "dismissed": "0.1.11-alpha",
  "releases": null,
  "format": 1,
  "highest": "0.1.11-alpha",
  "verdict": {
    "version": "",
    "installed": "",
    "key": "",
    "refused": "",
    "layout": 0
  }
}"#;
    std::fs::write(w.setup().state, go).unwrap();
    let c2 = w.checker();
    assert_eq!(c2.check(false), Err(NOT_DUE.into()));
    let ours = go.replace("11:00:00.123456789+01:00", "10:00:00.123456789Z");
    assert_eq!(c2.lock().state.text(), ours.replace("null", "[]"));
    std::fs::write(w.setup().state, "{broken").unwrap();
    assert!(w.checker().status().latest.is_none());
    // dismissed stays, a newer one shows again
    c.check(true).unwrap();
    c.dismiss(NEW);
    assert!(!w.checker().status().visible());
    let mut w = w;
    w.add("0.1.12-alpha", "0.1.12-alpha", &["release"]);
    w.server.pages().etag = "\"e2\"".into();
    ask(&w, &c).unwrap();
    assert!(c.status().visible());
}
