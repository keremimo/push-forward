//! Install, from a server on 127.0.0.1.

use super::*;
use crate::archive::tests::{Entry, archive, dir, file, hard};
use crate::fetch::tests::Site;
use crate::store::install::{Shared, clean, install};
use serde_json::{Value, json};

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
        // again, as always: it was not there when this list began
        ">> installing dependency: leaf (required by root)",
    ];
    let last = [
        ">> checking release for root",
        ">> fetching root v1",
        ">> installed root v1",
    ];
    let want = [&first[..], &leaf, &second, &leaf, &last].concat();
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
    assert_eq!(s.t.bad(s.install("nope")), "error: no such hack: nope\n");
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
        "a was not installed: its install_path is not a folder of a hack in Remote Scripts";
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
            "hack 'a' declares install_path but has no remote-script/ payload\n",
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
    clean(&s.t.p).unwrap();
    assert!(!work.exists());
    symlink(&victim, &work).unwrap();
    clean(&s.t.p).unwrap();
    assert!(fs::symlink_metadata(&work).is_err());
    assert_eq!(fs::read_dir(&victim).unwrap().count(), 1);
}

#[test]
fn no_service_can_be_made() {
    let mut s = Shop::new();
    fs::create_dir(s.t.p.script("a")).unwrap();
    s.simple("a", "1", json!({}));
    let said = s.t.bad(s.install("a"));
    assert!(
        said.ends_with("\n>> a: could not make its service\n"),
        "{said}"
    );
    assert!(!s.t.linked("a"));
}
