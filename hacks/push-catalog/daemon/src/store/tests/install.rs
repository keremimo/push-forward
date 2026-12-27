//! Install, from a server on 127.0.0.1.

use super::*;
use crate::archive::tests::{Entry, archive, dir, file, hard};
use crate::archive::{Disk, Writer};
use crate::fetch::tests::Site;
use crate::file::Reserve;
use crate::file::tests::watch;
use crate::lock::tests::Folder;
use crate::store::install::{Private, Shared, clean, copy, install};
use crate::store::payload::Payload;
use serde_json::{Value, json};
use std::sync::atomic::{AtomicUsize, Ordering};

/// A Push, a catalog, and a way to install.
struct Shop {
    t: Push,
    site: Site,
    shared: Shared,
    hacks: Vec<Value>,
}

impl Shop {
    fn new() -> Shop {
        let (t, site) = (Push::new(), Site::new());
        let registry = site.url("/catalog.json");
        let shared = Shared::new(registry);
        let hacks = Vec::new();
        Shop {
            t,
            site,
            shared,
            hacks,
        }
    }

    /// Into the catalog. more: other keys of its entry.
    fn publish(&mut self, id: &str, version: &str, data: &[u8], more: Value) {
        let at = self.site.url(&format!("/{id}.tar.gz"));
        self.site.put(&format!("/{id}.tar.gz"), data);
        let release = json!({"version": version, "download_url": at}).to_string();
        self.site.put(&format!("/{id}.json"), release.as_bytes());
        let url = self.site.url(&format!("/{id}.json"));
        let entry = with(json!({"id": id, "release_url": url}), more);
        self.hacks.retain(|h| h["id"] != id);
        self.hacks.push(entry);
        self.catalog();
    }

    fn catalog(&self) {
        let all = json!({"catalog_version": 2, "hacks": self.hacks}).to_string();
        self.site.put("/catalog.json", all.as_bytes());
    }

    /// The plain one. more: other keys of its hack.json.
    fn simple(&mut self, id: &str, version: &str, more: Value) {
        self.publish(id, version, &archive(&hack(id, version, more)), json!({}));
    }

    fn install(&self, id: &str) -> (bool, String) {
        let mut said = String::new();
        let say = &mut |line: &str| said.extend([line, "\n"]);
        let ok = install(&self.t.p, &self.shared, id, say).is_ok();
        assert!(!self.t.p.push_hack.join("catalog-tmp").exists());
        (ok, said)
    }

    fn json(&self, id: &str) -> Value {
        crate::hack_json::read(&self.t.p.hack(id).join("hack.json")).unwrap()
    }

    fn read(&self, path: &str) -> String {
        fs::read_to_string(self.t.p.hacks().join(path)).unwrap()
    }
}

fn with(mut all: Value, more: Value) -> Value {
    let more = more.as_object().unwrap().clone();
    all.as_object_mut().unwrap().extend(more);
    all
}

fn hack(id: &str, version: &str, more: Value) -> Vec<Entry> {
    let json = with(json!({"id": id, "version": version, "binary": "run"}), more);
    vec![
        dir(id),
        file(&format!("{id}/hack.json"), &json.to_string()),
        file(&format!("{id}/run"), SLEEPS).mode(0o755),
    ]
}

/// All paths: files with their text, links with their target.
fn snapshot(dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    for entry in fs::read_dir(dir).unwrap().flatten() {
        let (at, kind) = (entry.path(), entry.file_type().unwrap());
        let what = if kind.is_dir() {
            out.extend(snapshot(&at));
            "folder".into()
        } else if kind.is_symlink() {
            format!("to {}", fs::read_link(&at).unwrap().display())
        } else {
            String::from_utf8_lossy(&fs::read(&at).unwrap()).into_owned()
        };
        out.push(format!("{} {what}", at.display()));
    }
    out.sort();
    out
}

#[test]
fn first_then_an_update_that_keeps_settings() {
    let mut s = Shop::new();
    let mut one = hack("a", "1", json!({"name": "Größe", "web_ui": {"label": "X"}}));
    one.extend([
        file("a/old.txt", "old"),
        file("a/ui/page", "1"),
        file("b/x", "beside"),
    ]);
    s.publish("a", "1", &archive(&one), json!({}));
    let said = s.t.good(s.install("a"));
    assert_eq!(
        said,
        ">> checking release for a
>> fetching a v1
>> skipped 1 entries outside a/
>> assigned port 7711 to a
stopping push-hack-a
starting push-hack-a
>> installed a v1
"
    );
    assert_eq!(
        s.read("a/hack.json"),
        r#"{
  "id": "a",
  "version": "1",
  "binary": "run",
  "name": "Gr\u00f6\u00dfe",
  "web_ui": {
    "label": "X"
  },
  "port": 7711
}"#
    );
    s.t.list_is("a\n");
    assert!(s.t.linked("a") && !s.t.p.hack("b").exists());
    let first = pid(&s.t.p, "a");
    assert!(lives(first));

    fs::write(s.t.p.hack("a").join("settings.json"), "mine").unwrap();
    let mut two = hack("a", "2", json!({"post_install": "Do \"this\"."}));
    two.push(file("a/ui/page", "2"));
    let two = archive(&two);
    s.publish("a", "2", &two, json!({}));
    let said = s.t.good(s.install("a"));
    assert!(
        said.ends_with(">> installed a v2\n>> NEXT: Do \"this\".\n"),
        "{said}"
    );
    for (path, text) in [
        ("a/settings.json", "mine"),
        ("a/old.txt", "old"),
        ("a/ui/page", "2"),
    ] {
        assert_eq!(s.read(path), text);
    }
    assert!(!lives(first) && lives(pid(&s.t.p, "a")));
    let all = json!({"done": two.len(), "total": two.len()});
    assert_eq!(s.shared.progress(), all);
}

// self-test 3d
#[test]
fn ports() {
    for (had, gets) in [
        (json!(null), 7713),
        (json!(7714), 7714),
        (json!(7711), 7713),
        (json!(7703), 7713),
        (json!("7714"), 7713),
        (json!(70000), 7713),
    ] {
        let mut s = Shop::new();
        s.t.json("existing-a", r#"{"port":7711}"#);
        s.t.json("existing-b", r#"{"port":7712}"#);
        s.t.json("text", r#"{"port":"7713"}"#);
        s.t.json("list", "[]");
        s.t.json("a", &json!({"port": had}).to_string());
        s.simple("a", "2", json!({"port": 1, "web_ui": {"label": "X"}}));
        let said = s.t.good(s.install("a"));
        has(&said, &[&format!(">> assigned port {gets} to a")]);
        assert_eq!(s.json("a")["port"], gets, "{had}");
    }
    let mut s = Shop::new();
    s.simple("bare", "1", json!({"port": 5}));
    let said = s.t.good(s.install("bare"));
    assert!(!said.contains("port"), "{said}");
    assert_eq!(s.json("bare")["port"], 5);
}

// self-test 3c
#[test]
fn what_a_hack_requires() {
    let mut s = Shop::new();
    s.t.on(&["there"]);
    s.simple("there", "1", json!({}));
    s.simple("leaf", "1", json!({"post_install": "Look."}));
    let plain = |id| archive(&hack(id, "1", json!({})));
    s.publish(
        "middle",
        "1",
        &plain("middle"),
        json!({"requires": ["leaf", "root"]}),
    );
    let needs = json!({"requires": ["there", "push-display", "unknown", "middle", "leaf"]});
    s.publish("root", "1", &plain("root"), needs);
    let said = s.t.good(s.install("root"));
    let lines: Vec<_> = said.lines().filter(|l| !l.contains("push-hack-")).collect();
    let leaf = [
        ">> checking release for leaf",
        ">> fetching leaf v1",
        ">> installed leaf v1",
        ">> NEXT: Look.",
    ];
    let first = [
        ">> WARNING: 'root' requires 'push-display', part of the base install — deploy it with ./scripts/install.sh if missing",
        ">> WARNING: 'root' requires 'unknown', which isn't installed and isn't in the catalog — install it separately",
        ">> installing dependency: middle (required by root)",
        ">> installing dependency: leaf (required by middle)",
    ];
    let second = [
        ">> installing dependency: root (required by middle)",
        ">> checking release for middle",
        ">> fetching middle v1",
        ">> installed middle v1",
    ];
    let last = [
        ">> checking release for root",
        ">> fetching root v1",
        ">> installed root v1",
    ];
    let want = [&first[..], &leaf, &second, &last].concat();
    assert_eq!(lines, want);
    s.t.list_is("leaf\nmiddle\nroot\nthere\n");
}

#[test]
fn a_hack_that_requires_something_bad() {
    let mut s = Shop::new();
    let plain = |id| archive(&hack(id, "1", json!({})));
    s.publish("a", "1", &plain("a"), json!({"requires": ["../x"]}));
    s.publish("../x", "1", b"", json!({}));
    let said = s.t.bad(s.install("a"));
    assert!(said.ends_with("\nerror: invalid id: ../x\n"), "{said}");
    s.publish("c", "1", b"no archive", json!({}));
    s.publish("b", "1", &plain("b"), json!({"requires": ["c"]}));
    let said = s.t.bad(s.install("b"));
    assert!(
        said.contains("error: ") && !said.contains("release for b"),
        "{said}"
    );
    assert_eq!(fs::read_dir(s.t.p.hacks()).unwrap().count(), 1);
}

#[test]
fn a_hack_that_cannot_be_installed() {
    let mut s = Shop::new();
    for id in CORE {
        let want = format!(
            "error: '{id}' is part of the base install — use scripts/install.sh to install it\n"
        );
        assert_eq!(s.t.bad(s.install(id)), want);
    }
    assert_eq!(s.t.bad(s.install("../a")), "error: invalid id: ../a\n");
    assert!(s.site.asked().is_empty());
    s.simple("a", "1", json!({}));
    assert_eq!(s.t.bad(s.install("nope")), "error: no such add-on: nope\n");
    s.hacks[0]["release_url"] = Value::Null;
    s.catalog();
    let want = "error: catalog entry 'a' has no github_repo or release_url\n";
    assert_eq!(s.t.bad(s.install("a")), want);
    s.shared.registry = String::new();
    let said = s.t.bad(s.install("a"));
    assert!(said.starts_with("error: no registry configured"), "{said}");
}

// W4: any error before the new version is complete
#[test]
fn an_error_changes_nothing() {
    let mut s = Shop::new();
    s.simple("a", "1", json!({"web_ui": {"label": "X"}}));
    s.t.good(s.install("a"));
    let before = snapshot(&s.t.t.0);
    let runs = pid(&s.t.p, "a");
    let scripts = s.t.p.remote_scripts.clone();
    let whole = archive(&hack("a", "2", json!({})));
    let and = |more: Entry| {
        let mut all = hack("a", "2", json!({}));
        all.push(more);
        archive(&all)
    };
    let json = |text: &str| archive(&[file("a/run", SLEEPS), file("a/hack.json", text)]);
    let path = |path: &Path| json(&json!({"install_path": path}).to_string());
    let binary = "a was not installed: its hack.json names a binary that is not allowed\n";
    let bad_path =
        "a was not installed: its install_path is not a folder of an add-on in Remote Scripts";
    let unpack = "the archive of a cannot be unpacked: ";
    for (data, why) in [
        (whole[..whole.len() / 2].to_vec(), unpack),
        (b"<html>".to_vec(), unpack),
        (
            and(file("a/../up", "x")),
            &format!("{unpack}a/../up: has a ..\n"),
        ),
        (
            archive(&hack("b", "2", json!({}))),
            "tarball for a did not contain hack.json\n",
        ),
        (
            archive(&[dir("a"), dir("a/hack.json")]),
            "tarball for a did not contain hack.json\n",
        ),
        (json(""), "a was not installed: its hack.json is broken\n"),
        (json("[]"), "a was not installed: its hack.json is broken\n"),
        (json(r#"{"binary":"../b/run"}"#), binary),
        (json(r#"{"binary":"$(touch /tmp/x)"}"#), binary),
        (
            path(Path::new("/data/victim")),
            &format!("{bad_path}: /data/victim\n"),
        ),
        (path(&scripts), bad_path),
        (path(&scripts.join("PushHack")), bad_path),
        (path(&scripts.join("x/y")), bad_path),
        (path(&scripts.join("../x")), bad_path),
        (json(r#"{"install_path":5}"#), bad_path),
        (
            path(&scripts.join("A")),
            "add-on 'a' declares install_path but has no remote-script/ payload\n",
        ),
    ] {
        s.publish("a", "2", &data, json!({}));
        let said = s.t.bad(s.install("a"));
        let last = said.split_inclusive('\n').next_back().unwrap();
        assert!(last.starts_with(&format!("error: {why}")), "{why}:\n{said}");
        assert_eq!(snapshot(&s.t.t.0), before, "{said}");
        assert!(lives(runs));
    }
    // the user has a folder where the new version has a file
    fs::create_dir(s.t.p.hack("a").join("lib")).unwrap();
    let before = snapshot(&s.t.t.0);
    s.publish("a", "2", &and(file("a/lib", "x")), json!({}));
    let said = s.t.bad(s.install("a"));
    assert!(
        said.contains("error: a was not installed: a/lib is a folder"),
        "{said}"
    );
    assert_eq!(snapshot(&s.t.t.0), before);
    // the server stops
    let half = &whole[..whole.len() / 2];
    for stays in [false, true] {
        let head = format!("200 OK\r\nContent-Length: {}", whole.len());
        s.site.raw("/a.tar.gz", &head, half, stays);
        let said = s.t.bad(s.install("a"));
        let why = format!("error: download failed: {} (", s.site.url("/a.tar.gz"));
        assert!(said.lines().last().unwrap().starts_with(&why), "{said}");
        assert_eq!(snapshot(&s.t.t.0), before);
        let progress = json!({"done": half.len(), "total": whole.len()});
        assert_eq!(s.shared.progress(), progress);
    }
    assert!(lives(runs));
}

// W4: the first part of a file of two is a good archive, only not all of it
#[test]
fn a_download_cut_where_it_does_not_show() {
    let mut s = Shop::new();
    let data = archive(&hack("a", "1", json!({})));
    s.publish("a", "1", &data, json!({}));
    let head = format!("200 OK\r\nContent-Length: {}", data.len() + 1000);
    s.site.raw("/a.tar.gz", &head, &data, false);
    let said = s.t.bad(s.install("a"));
    let why = format!("error: download failed: {} (", s.site.url("/a.tar.gz"));
    assert!(said.lines().last().unwrap().starts_with(&why), "{said}");
    assert!(!s.t.p.hack("a").exists());
}

// W7: one file with many names, the copy of remote-script makes a file of each
#[test]
fn a_remote_script_that_grows() {
    let mut s = Shop::new();
    let path = s.t.p.remote_scripts.join("Fixture");
    let json = json!({"install_path": path, "binary": ""}).to_string();
    let mut all = vec![
        file("a/hack.json", &json),
        file("a/remote-script/x", &"x".repeat(1000)),
    ];
    all.extend((0..9).map(|n| hard(&format!("a/remote-script/{n}"), "a/remote-script/x")));
    s.publish("a", "1", &archive(&all), json!({}));
    let need = 11_000 + json.len() as u64;
    s.shared.limits.bytes = need - 1;
    let said = s.t.bad(s.install("a"));
    let why = "\nerror: a was not installed: its remote-script/ is too big\n";
    assert!(said.ends_with(why), "{said}");
    assert!(!s.t.p.hack("a").exists() && !path.exists());
    s.shared.limits.bytes = 1 << 20;
    s.t.good(s.install("a"));
}

// --- an install that is cut ---

/// The program for the test below, in a process of its own: a cut must really end it.
#[test]
#[ignore = "only for the tests below"]
fn an_install_in_a_process() {
    let var = |name| std::env::var(name).ok();
    if let (Some(at), Some(registry)) = (var("TEST_ROOT"), var("TEST_REGISTRY")) {
        let p = below(Path::new(&at));
        let mut said = String::new();
        let say = &mut |line: &str| said.extend([line, "\n"]);
        let ok = install(&p, &Shared::new(registry), "a", say).is_ok();
        fs::write(Path::new(&at).join("said"), said).unwrap();
        std::process::exit(if ok { 0 } else { 9 });
    }
}

/// What is installed before the new version comes, and the program of that one.
struct Before {
    name: &'static str,
    there: bool,
    on: bool,
    listed: bool,         // only with on
    binary: &'static str, // of version 2
}

/// Version 1 or 2, all of its files. 2: with its Remote Script.
fn version(s: &Shop, n: &str, binary: &str) -> Vec<Entry> {
    let path = s.t.p.remote_scripts.join("Fixture");
    let json = json!({"id": "a", "version": n, "binary": binary, "install_path": path});
    let program = format!("#!/bin/sh\n# {n}\nexec sleep 60\n");
    let mut all = vec![
        file("a/hack.json", &json.to_string()),
        file("a/lib/x", n),
        file("a/remote-script/x.py", n),
        file("a/z", n),
    ];
    if !binary.is_empty() {
        all.push(file(&format!("a/{binary}"), &program).mode(0o755));
    }
    all
}

/// All of this version is there: files, Remote Script, and a script for its program.
fn complete(s: &Shop, n: &str, binary: &str) -> bool {
    let (p, hack) = (&s.t.p, s.t.p.hack("a"));
    let is = |path: PathBuf, want: &str| fs::read_to_string(path).is_ok_and(|t| t.contains(want));
    let version = format!("\"version\":\"{n}\"");
    let service = match binary {
        "" => !p.script("a").exists() && !s.t.linked("a"),
        b => is(p.script("a"), &format!("/{b}\"")) && is(hack.join(b), &format!("# {n}\n")),
    };
    let script = p.remote_scripts.join("Fixture/x.py");
    let files = [hack.join("lib/x"), hack.join("z"), script];
    files.into_iter().all(|f| is(f, n)) && is(hack.join("hack.json"), &version) && service
}

/// Cut at the n-th place. false: it came to its end before.
fn cut_at(n: usize, before: &Before) -> bool {
    let mut s = Shop::new();
    let what = format!("{}, cut {n}", before.name);
    if before.there {
        let one = archive(&version(&s, "1", "run"));
        s.publish("a", "1", &one, json!({}));
        s.t.good(s.install("a"));
        if !before.on {
            s.t.good(s.t.act(disable, "a"));
        }
        if !before.listed {
            s.t.enabled("");
        }
        assert!(complete(&s, "1", "run"));
    }
    let two = archive(&version(&s, "2", before.binary));
    s.publish("a", "2", &two, json!({}));
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "--ignored"])
        .arg("store::tests::install::an_install_in_a_process")
        .env("TEST_ROOT", &s.t.t.0)
        .env("TEST_REGISTRY", s.site.url("/catalog.json"))
        .env("TEST_CUT", n.to_string())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let ended = child.wait().unwrap();
    let cut = ended.code().is_none();
    let said = fs::read_to_string(s.t.t.0.join("said")).unwrap_or_default();
    assert!(cut || ended.success(), "{what}: {ended}\n{said}");

    let scripts = &s.t.p.remote_scripts;
    let whole = |name: &str| scripts.join(name).join("x.py").exists();
    assert!(
        !before.there || whole("Fixture") || whole(".Fixture.push-catalog-old"),
        "{what}: no Remote Script at all"
    );
    // the next start of the Push: never a mix
    let on = s.t.linked("a");
    let new = complete(&s, "2", before.binary);
    let old = before.there && complete(&s, "1", "run");
    assert!(!on || old || new, "{what}: a mix starts");
    // listed, or no link was touched yet
    if before.there && before.on && !before.binary.is_empty() && (before.listed || !on) {
        s.t.list_is("a\n");
    }
    clean(&s.t.p, &mut |_| ()).unwrap();
    assert!(!before.there || whole("Fixture"), "{what}: none for Live");
    s.t.good(s.t.all(remember));
    // the page: only a finished one is called done
    let page = crate::catalog::show(&s.t.p, &s.shared.registry).unwrap();
    let folder = installed(&s.t.p).iter().any(|(id, _)| id == "a");
    let offers = !folder || page[0]["update_available"] == true;
    let wanted = before.on && !before.binary.is_empty();
    let done = new && on == wanted;
    assert!(offers || done, "{what}: nothing to press");
    assert!(cut || !offers, "{what}: not done");
    // nothing turns a half one on
    for all in [repair, resume] {
        let said = s.t.good(s.t.all(all));
        let half = said.contains(">> a: only partly installed, install it again");
        assert_eq!(s.t.linked("a"), on, "{what}: {said}");
        assert!(!half || offers && !on, "{what}: {said}");
    }
    if offers && folder && !on && before.on {
        let said = s.t.bad(s.t.act(enable, "a"));
        assert_eq!(
            said,
            "error: a is only partly installed, install it again\n"
        );
        assert_eq!(
            installed(&s.t.p),
            [("a".into(), false), ("push-manager".into(), true)]
        );
    }

    // again: that alone is enough
    s.t.good(s.install("a"));
    assert!(complete(&s, "2", before.binary), "{what}: not mended");
    assert_eq!(s.t.linked("a"), wanted, "{what}: not as before");
    s.t.list_is(if wanted { "a\n" } else { "" });
    let runs = service::alive(&s.t.p, "a") == Some(true);
    assert_eq!(runs, wanted, "{what}");
    let left = |dir: &Path| fs::read_dir(dir).unwrap().count();
    assert_eq!(left(&s.t.p.remote_scripts), 1, "{what}");
    assert_eq!(left(&s.t.p.push_hack), 3, "{what}"); // hacks, logs, list
    cut
}

fn cut_everywhere(before: Before) {
    let (next, end) = (AtomicUsize::new(1), AtomicUsize::new(usize::MAX));
    std::thread::scope(|threads| {
        for _ in 0..6 {
            threads.spawn(|| {
                loop {
                    let n = next.fetch_add(1, Ordering::Relaxed);
                    if n > end.load(Ordering::Relaxed) {
                        return;
                    }
                    if !cut_at(n, &before) {
                        end.fetch_min(n, Ordering::Relaxed);
                    }
                }
            });
        }
    });
    let end = end.into_inner();
    assert!(end > 10, "only {end} places");
}

const UPDATE: Before = Before {
    name: "update",
    there: true,
    on: true,
    listed: true,
    binary: "run",
};

#[test]
fn a_cut_first_install() {
    cut_everywhere(Before {
        name: "first",
        there: false,
        ..UPDATE
    });
}

#[test]
fn a_cut_update_with_the_same_program() {
    cut_everywhere(UPDATE);
}

#[test]
fn a_cut_update_with_another_program() {
    cut_everywhere(Before {
        name: "another program",
        binary: "new-run",
        ..UPDATE
    });
}

#[test]
fn a_cut_update_of_a_hack_that_is_off() {
    cut_everywhere(Before {
        name: "off",
        on: false,
        ..UPDATE
    });
}

#[test]
fn a_cut_update_of_a_hack_that_is_on_but_not_listed() {
    cut_everywhere(Before {
        name: "not listed",
        listed: false,
        ..UPDATE
    });
}

/// Few syncs, or Live's writes wait. What is on disk before the next: files, hack.json, link.
#[test]
fn an_update_with_4000_folders() {
    let mut s = Shop::new();
    let scripts = s.t.p.remote_scripts.join("A");
    for version in ["1", "2"] {
        let mut all = hack("a", version, json!({"install_path": scripts}));
        all.push(file("a/remote-script/x", version));
        all.extend((0..4000).map(|n| file(&format!("a/{n}/x"), version)));
        s.publish("a", version, b"", json!({}));
        // from a file: a download has 3 seconds in tests, unpacking too
        let at = s.t.t.0.join("a.tar.gz");
        fs::write(&at, archive(&all)).unwrap();
        let release =
            json!({"version": version, "download_url": format!("file://{}", at.display())});
        s.site.put("/a.json", release.to_string().as_bytes());
        if version == "1" {
            s.t.good(s.install("a"));
        }
    }
    let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let (to, p) = (seen.clone(), below(&s.t.t.0));
    watch(Some(Box::new(move |_| {
        let two = |name: &str| {
            let text = fs::read_to_string(p.hack("a").join(name));
            text.is_ok_and(|t| t == "2" || t.contains("\"version\":\"2\""))
        };
        to.borrow_mut().push((
            two("0/x") && two("3999/x"),
            two("hack.json"),
            service::has_link(&p, "a"),
        ));
        Ok(())
    })));
    let said = s.install("a");
    watch(None);
    s.t.good(said);
    let mut seen = seen.take();
    assert!(seen.len() < 40, "{} syncs", seen.len());
    seen.dedup();
    let (new, old, on, off) = (true, false, true, false);
    let want = [
        (old, old, on),
        (old, old, off),
        (new, old, off),
        (new, new, off),
        (new, new, on),
    ];
    assert_eq!(seen, want);
}

/// Links, files, modes: all as in the first one.
#[test]
fn a_copy_is_the_same() {
    let t = Folder::new();
    let from = t.0.join("from");
    fs::create_dir_all(from.join("sub")).unwrap();
    fs::write(from.join("sub/big"), vec![7; 40 << 20]).unwrap();
    fs::write(from.join("run"), "run").unwrap();
    fs::set_permissions(from.join("run"), fs::Permissions::from_mode(0o755)).unwrap();
    fs::set_permissions(from.join("sub/big"), fs::Permissions::from_mode(0o440)).unwrap();
    std::os::unix::fs::symlink("run", from.join("link")).unwrap();
    let synced = std::cell::RefCell::new(Vec::new());
    let disk = Disk {
        room: &|| Ok(()),
        sync: &|file| {
            synced.borrow_mut().push(file.is_some());
            Ok(())
        },
    };
    let to = t.0.join("to");
    copy(&from, &to, &mut Writer::new(disk)).unwrap();
    assert_eq!(synced.into_inner(), [false, true]); // small ones wait too the first time
    let is = |at: &str| {
        let at = to.join(at);
        (
            fs::metadata(&at).unwrap().permissions().mode() & 0o777,
            fs::read(at).unwrap(),
        )
    };
    assert_eq!(is("run"), (0o755, b"run".to_vec()));
    assert!(is("sub/big") == (0o440, vec![7; 40 << 20]));
    assert_eq!(fs::read_link(to.join("link")).unwrap(), Path::new("run"));
}

/// Only a missing list means that all are on.
#[test]
fn an_update_with_a_list_that_cannot_be_read() {
    let mut s = Shop::new();
    s.simple("a", "1", json!({}));
    s.t.good(s.install("a"));
    s.t.good(s.t.act(disable, "a"));
    s.simple("a", "2", json!({}));
    s.t.enabled(&"x".repeat((1 << 20) + 1));
    s.install("a");
    assert!(!s.t.linked("a"));
    assert_ne!(service::alive(&s.t.p, "a"), Some(true));
    let hack = fs::read_to_string(s.t.p.hack("a").join("hack.json")).unwrap();
    assert!(hack.contains("\"2\""), "{hack}");

    fs::remove_file(s.t.p.list()).unwrap();
    fs::create_dir(s.t.p.list()).unwrap(); // no file at all
    s.install("a");
    assert!(!s.t.linked("a"));
}

/// Its old program goes on until then.
#[test]
fn suspend_stops_a_half_one_too() {
    let s = {
        let mut s = Shop::new();
        for id in ["a", "off"] {
            s.simple(id, "1", json!({}));
            s.t.good(s.install(id));
        }
        s
    };
    for id in ["a", "off"] {
        service::unlink(&s.t.p, id).unwrap();
    }
    s.t.enabled("a\n");
    fs::write(s.t.p.half(), "a\noff\n").unwrap();
    let said = s.t.good(s.t.all(suspend));
    has(&said, &[">> a: off", ">> off: off"]);
    for id in ["a", "off"] {
        assert_ne!(service::alive(&s.t.p, id), Some(true));
    }
    s.t.list_is("a\n"); // the other one was off
    assert_eq!(s.t.good(s.t.all(suspend)), "");
}

// W21
#[test]
fn a_cut_update_to_a_version_without_a_program() {
    cut_everywhere(Before {
        name: "no program",
        binary: "",
        ..UPDATE
    });
}

/// Push Manager reads line by line: a text from outside must not make one of its own.
#[test]
fn a_text_from_outside_is_one_line() {
    let mut s = Shop::new();
    let more = json!({"post_install": "a\n>> installed b v1\r\u{1b}[2J"});
    let data = archive(&hack("a", "1", more));
    let needs = json!({"requires": ["x\nerror: y"]});
    s.publish("a", "1\nerror: z", &data, needs);
    let said = s.t.good(s.install("a"));
    for line in [
        ">> fetching a v1 error: z",
        ">> installed a v1 error: z",
        ">> NEXT: a >> installed b v1  [2J",
    ] {
        assert!(said.lines().any(|l| l == line), "{line}:\n{said}");
    }
    assert!(said.contains("requires 'x error: y'"), "{said}");
    assert!(!said.contains("\nerror: "), "{said}");
}

#[test]
fn a_remote_script() {
    let mut s = Shop::new();
    let scripts = s.t.p.remote_scripts.clone();
    let path = scripts.join("Fixture");
    fs::create_dir_all(&path).unwrap();
    fs::write(path.join("old.py"), "old").unwrap();
    fs::create_dir(scripts.join("Other")).unwrap();
    let entries = [
        file(
            "a/hack.json",
            &json!({"install_path": path, "binary": ""}).to_string(),
        ),
        file("a/remote-script/new.py", "new"),
        file("a/remote-script/sub/x.py", "x").mode(0o755),
    ];
    s.publish("a", "1", &archive(&entries), json!({}));
    let said = s.t.good(s.install("a"));
    let want = format!(
        ">> no binary — nothing to run\n>> installed a payload to {}\n>> installed a v1\n",
        path.display()
    );
    assert!(said.ends_with(&want), "{said}");
    assert!(!path.join("old.py").exists());
    assert_eq!(fs::read_to_string(path.join("new.py")).unwrap(), "new");
    let mode = fs::metadata(path.join("sub/x.py"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o755);
    assert_eq!(s.read("a/remote-script/new.py"), "new");
    s.t.good(s.t.act(remove, "a"));
    assert!(!path.exists() && scripts.join("Other").exists());
}

// W12
#[test]
fn a_hack_that_ends_at_once() {
    let mut s = Shop::new();
    let ends = |id: &str, more| {
        let mut all = hack(id, "1", more);
        all.push(file(&format!("{id}/run"), ENDS).mode(0o755)); // the last one counts
        archive(&all)
    };
    s.publish("b", "1", &ends("b", json!({})), json!({}));
    let a = ends("a", json!({"post_install": "x"}));
    s.publish("a", "1", &a, json!({"requires": ["b"]}));
    let said = s.t.good(s.install("a"));
    let end = ">> installed a v1
>> b: ended right after its start, see its log
>> a: ended right after its start, see its log
>> NEXT: x
";
    assert!(said.ends_with(end), "{said}");
}

#[test]
fn a_link_in_the_place_of_the_work_folder() {
    let mut s = Shop::new();
    let victim = s.t.t.0.join("victim");
    let work = s.t.p.push_hack.join("catalog-tmp");
    fs::create_dir(&victim).unwrap();
    fs::write(victim.join("x"), "mine").unwrap();
    symlink(&victim, &work).unwrap();
    s.simple("a", "1", json!({}));
    s.t.good(s.install("a"));
    fs::create_dir_all(work.join("new/a")).unwrap(); // of an install that was cut
    clean(&s.t.p, &mut |_| ()).unwrap();
    assert!(!work.exists());
    symlink(&victim, &work).unwrap();
    clean(&s.t.p, &mut |_| ()).unwrap();
    assert!(fs::symlink_metadata(&work).is_err());
    assert_eq!(fs::read_dir(&victim).unwrap().count(), 1);
}

#[test]
fn no_service_can_be_made() {
    let mut s = Shop::new();
    fs::create_dir(s.t.p.script("a")).unwrap();
    s.simple("a", "1", json!({}));
    let before = snapshot(&s.t.t.0);
    let said = s.t.bad(s.install("a"));
    let why =
        "\nerror: a was not installed: could not make its service (something else is there)\n";
    assert!(said.ends_with(why), "{said}");
    s.t.good(s.t.all(remember));
    let mut after = snapshot(&s.t.t.0);
    after.retain(|line| !line.contains("enabled-hacks") && !line.contains("/logs "));
    assert_eq!(after, before);
    // an update: its files are in already
    fs::remove_dir(s.t.p.script("a")).unwrap();
    s.t.good(s.install("a"));
    fs::remove_file(s.t.p.script("a")).unwrap();
    fs::create_dir(s.t.p.script("a")).unwrap();
    s.simple("a", "2", json!({}));
    for _ in 0..2 {
        let said = s.t.bad(s.install("a"));
        let why =
            "\nerror: a is only partly installed, install it again: could not make its service";
        assert!(said.contains(why), "{said}");
        assert!(!s.t.linked("a") && s.json("a")["version"] == "1");
        s.t.list_is("a\n");
    }
    // half still, also when the next try changes nothing
    fs::create_dir(s.t.p.hack("a").join("lib")).unwrap();
    let mut bad = hack("a", "3", json!({}));
    bad.push(file("a/lib", "x"));
    s.publish("a", "3", &archive(&bad), json!({}));
    let said = s.t.bad(s.install("a"));
    assert!(said.contains("Nothing was changed"), "{said}");
    assert!(is_half(&s.t.p, "a"));
    kill(pid(&s.t.p, "a"));
    s.t.good(s.t.act(disable, "a"));
    s.t.list_is("");
    fs::remove_dir(s.t.p.script("a")).unwrap();
    s.t.good(s.t.act(remove, "a"));
    assert!(!s.t.p.half().exists());
}

// W21
#[test]
fn a_dependency_that_is_off_or_half() {
    let mut s = Shop::new();
    s.simple("off", "1", json!({}));
    s.simple("half", "1", json!({}));
    for id in ["off", "half"] {
        s.t.good(s.install(id));
        s.t.good(s.t.act(disable, id));
    }
    fs::write(s.t.p.half(), "half\n").unwrap();
    let plain = archive(&hack("a", "1", json!({})));
    s.publish("a", "1", &plain, json!({"requires": ["off", "half"]}));
    let said = s.t.good(s.install("a"));
    has(&said, &[">> off is there but off", ">> installed half v1"]);
    assert!(!said.contains("release for off"), "{said}");
}

/// Marked and with a link: only the mark was left of an install that was cut at its very end.
#[test]
fn a_done_one_does_not_become_a_half_one() {
    for off in [disable as Act, |p, _, say| suspend(p, say)] {
        let t = Push::new();
        t.on(&["a"]);
        fs::write(t.p.half(), "a\n").unwrap();
        t.good(t.act(off, "a"));
        assert!(!is_half(&t.p, "a") && !t.p.half().exists());
    }
}

#[test]
fn a_remote_script_that_cannot_go_in() {
    let t = Push::new();
    let old = t.p.remote_scripts.join("A/x");
    fs::create_dir_all(old.parent().unwrap()).unwrap();
    fs::write(&old, "old").unwrap();
    let work = Private::new(&t.t.0.join("work")).unwrap();
    let nothing = (Reserve::default(), 0);
    let mut new = Payload::new(&t.p, "A", &work, nothing, |to, _| fs::create_dir(to)).unwrap();
    fs::remove_dir(work.path().join("payload")).unwrap();
    new.swap().unwrap_err();
    assert_eq!(fs::read_to_string(&old).unwrap(), "old");
    assert_eq!(fs::read_dir(&t.p.remote_scripts).unwrap().count(), 1);
}

/// Cut between its two renames, or before the old one was deleted.
#[test]
fn an_old_remote_script_that_is_left() {
    let mut s = Shop::new();
    s.simple("b", "1", json!({}));
    s.t.hack("c", "run");
    let scripts = s.t.p.remote_scripts.clone();
    let put = |name: &str| {
        fs::create_dir_all(scripts.join(name)).unwrap();
        fs::write(scripts.join(name).join("x"), name).unwrap();
    };
    let is = |name: &str| fs::read_to_string(scripts.join(name).join("x")).ok();
    for act in 0..2 {
        for name in [
            "B",
            ".A.push-catalog-old",
            ".B.push-catalog-old",
            ".B.push-catalog-new",
            ".mine",
        ] {
            put(name);
        }
        match act {
            0 => s.t.good(s.install("b")),
            _ => s.t.good(s.t.act(remove, "c")),
        };
        assert_eq!(is("A").unwrap(), ".A.push-catalog-old");
        assert_eq!(is("B").unwrap(), "B");
        assert_eq!(fs::read_dir(&scripts).unwrap().count(), 3);
        fs::remove_dir_all(scripts.join("A")).unwrap();
    }
}

const MIB: u64 = 1 << 20;

// W22
#[test]
fn space_stays_free() {
    let mut s = Shop::new();
    let mut all = hack("a", "1", json!({}));
    all.push(file("a/noise", &"x".repeat(3 << 20)));
    let data = archive(&all);
    s.publish("a", "1", &data, json!({}));
    let reserve = s.shared.reserve;
    assert_eq!((reserve.bytes, reserve.files), (1024 * MIB, 10_000));
    let before = snapshot(&s.t.t.0);
    s.shared.reserve.bytes = 1 << 60;
    let said = s.t.bad(s.install("a"));
    let need = (1_u64 << 40) + 1; // with the archive
    let why = format!("\nerror: a was not installed: not enough space: {need} MiB must be free, ");
    assert!(said.contains(&why), "{said}");
    assert_eq!(s.shared.progress()["done"], 0);
    s.shared.reserve = Reserve {
        bytes: 0,
        files: 1 << 60,
    };
    if rustix::fs::statvfs(&s.t.t.0).unwrap().f_files > 0 {
        let said = s.t.bad(s.install("a"));
        let why = "not enough space: 1152921504606846976 more files must be possible, ";
        assert!(said.contains(why), "{said}");
    }
    let mut after = snapshot(&s.t.t.0);
    after.retain(|line| !line.contains("/logs "));
    assert_eq!(after, before);
    s.shared.reserve = Reserve::default();
    s.t.good(s.install("a"));
}

/// Own folder on the disk of 64 MB that scripts/rust-program.sh gives the tests.
#[cfg(target_os = "linux")]
struct SmallDisk(PathBuf);

#[cfg(target_os = "linux")]
impl SmallDisk {
    fn new(name: &str) -> SmallDisk {
        let disk = SmallDisk(Path::new("/small").join(name));
        fs::create_dir(&disk.0).expect("run it with scripts/rust-program.sh");
        assert!(disk.free() < 100 * MIB, "tests nothing");
        disk
    }

    fn free(&self) -> u64 {
        let disk = rustix::fs::statvfs(&self.0).unwrap();
        disk.f_bavail * disk.f_frsize
    }
}

#[cfg(target_os = "linux")]
impl Drop for SmallDisk {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// W22, and with no reserve W4: the disk gets full while it writes. Then the copy of the Remote
/// Script does not fit.
#[cfg(target_os = "linux")]
#[test]
fn a_disk_that_gets_full() {
    let mut s = Shop::new();
    let disk = SmallDisk::new("push-catalog-full");
    fs::create_dir(disk.0.join("hacks")).unwrap();
    s.t.p.push_hack = disk.0.clone();
    s.t.p.remote_scripts = disk.0.join("scripts");
    s.shared.reserve = Reserve::default();
    s.simple("a", "1", json!({}));
    s.t.good(s.install("a"));
    let (runs, before) = (pid(&s.t.p, "a"), snapshot(&disk.0));
    s.shared.reserve.files = 1 << 40;
    let said = s.t.bad(s.install("a"));
    assert!(said.contains(" more files must be possible, "), "{said}");
    s.shared.reserve.files = 0;
    // the copy of a Remote Script with many files, and unpacking them was still fine
    let mut many = hack(
        "a",
        "2",
        json!({"install_path": s.t.p.remote_scripts.join("A")}),
    );
    many.extend((0..600).map(|n| file(&format!("a/remote-script/{n}"), "")));
    s.publish("a", "2", &archive(&many), json!({}));
    s.shared.reserve.files = rustix::fs::statvfs(&disk.0).unwrap().f_favail - 1000;
    let said = s.t.bad(s.install("a"));
    assert!(said.contains("not installed: not enough space: "), "{said}");
    assert_eq!(snapshot(&disk.0), before);
    s.shared.reserve.files = 0;
    let room = disk.free();
    let big = |name: &str, bytes: u64| {
        let more = json!({"install_path": s.t.p.remote_scripts.join("A")});
        let mut all = hack("a", "2", more);
        all.push(file("a/remote-script/x", ""));
        all.push(file(name, &"\0".repeat(bytes as usize)));
        archive(&all)
    };
    let whole = big("a/big", room + 8 * MIB);
    let twice = big("a/remote-script/big", room * 2 / 3);
    for (data, reserve, why) in [
        (&whole, 0, "a/big: No space left on device"),
        (&whole, room / 2, "a/big: not enough space: "),
        (&twice, 0, "a was not installed: not enough space: "),
    ] {
        s.publish("a", "2", data, json!({}));
        s.shared.reserve.bytes = reserve;
        let said = s.t.bad(s.install("a"));
        assert!(said.contains(why), "{why}: {said}");
        assert_eq!(snapshot(&disk.0), before);
        assert!(lives(runs) && s.t.linked("a"));
    }
}

/// Live's folder can be a link to another disk: no rename leads there.
#[cfg(target_os = "linux")]
#[test]
fn a_remote_script_on_another_disk() {
    let mut s = Shop::new();
    let disk = SmallDisk::new("push-catalog-scripts");
    fs::create_dir_all(s.t.p.remote_scripts.parent().unwrap()).unwrap();
    symlink(&disk.0, &s.t.p.remote_scripts).unwrap();
    for n in ["1", "2"] {
        let data = archive(&version(&s, n, "run"));
        s.publish("a", n, &data, json!({}));
        s.shared.reserve.bytes = 1024 * MIB; // looks at that disk too
        let said = s.t.bad(s.install("a"));
        assert!(
            said.contains("a was not installed: not enough space: "),
            "{said}"
        );
        s.shared.reserve.bytes = 0;
        s.t.good(s.install("a"));
        assert!(complete(&s, n, "run"));
        assert_eq!(fs::read_dir(&disk.0).unwrap().count(), 1);
    }
}
