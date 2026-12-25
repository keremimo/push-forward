use super::tree::build;
use super::*;
use crate::folders::Folder as Named;
use crate::tests::go::Folder;
use crate::tests::part::Part;
use axum::body::Body;
use std::fs;
use std::net::TcpListener;
use std::os::unix::fs::symlink;
use std::sync::{Arc, Mutex};
use std::thread;

/// A made-up script inside Live. It gives `says` to each request.
struct Fake {
    top: Folder,
    script: Arc<Script>,
    says: Arc<Mutex<String>>,
    heard: Arc<Mutex<Vec<Value>>>,
}

impl Fake {
    fn new() -> Fake {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let top = Folder::new();
        let script = Arc::new(Script {
            address: listener.local_addr().unwrap(),
            root: top.0.join("Remote Scripts"),
            folders: top.0.join("plugin-folders.json"),
        });
        let (says, heard) = (
            Arc::new(Mutex::new(String::new())),
            Arc::new(Mutex::new(Vec::new())),
        );
        let (answer, all) = (says.clone(), heard.clone());
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut line = String::new();
                BufReader::new(&stream).read_line(&mut line).unwrap();
                all.lock()
                    .unwrap()
                    .push(serde_json::from_str(&line).unwrap());
                let _ = (&stream).write_all(answer.lock().unwrap().as_bytes());
            }
        });
        Fake {
            top,
            script,
            says,
            heard,
        }
    }

    fn says(&self, text: &str) {
        *self.says.lock().unwrap() = format!("{text}\n");
    }
    fn data(&self, data: &str) {
        self.says(&format!(r#"{{"ok":true,"id":1,"data":{data}}}"#));
    }
    fn heard(&self) -> Value {
        self.heard.lock().unwrap().pop().unwrap()
    }
    fn put(&self, name: &str) {
        let folder = self.script.root.join(name);
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("__init__.py"), "x").unwrap();
    }

    fn ask(&self, method: &str, path: &str, body: &str) -> (u16, String) {
        let request = axum::http::Request::builder().method(method);
        let request = request
            .uri(format!("/api/live/{path}"))
            .body(Body::from(body.to_owned()));
        let answer = Part::ask(routes(self.script.clone()), request.unwrap());
        let text = String::from_utf8(answer.body().to_vec()).unwrap();
        (answer.status().as_u16(), text)
    }

    /// Without spaces and line breaks.
    #[track_caller]
    fn is(&self, method: &str, path: &str, body: &str, want: &str) {
        let (status, text) = self.ask(method, path, body);
        let text = serde_json::from_str::<Value>(&text).unwrap_or_else(|_| panic!("{text}"));
        assert_eq!((status, &*text.to_string()), (200, want));
    }
}

#[test]
fn the_transport_is_that_of_live() {
    let f = Fake::new();
    f.data(r#"{"playing":true,"tempo":128.0,"beat":7.25}"#);
    f.is("GET", "playing", "", r#"{"ok":true,"playing":true}"#);
    assert_eq!(
        f.heard(),
        json!({ "id": 1, "ns": "transport", "cmd": "get" })
    );
    f.is("GET", "tempo", "", r#"{"bpm":128,"ok":true}"#);
    f.data(r#"{"playing":false,"tempo":97.5}"#);
    f.is("GET", "tempo", "", r#"{"bpm":97.5,"ok":true}"#);
    f.says(r#"{"ok":true,"id":1}"#);
    for command in ["play", "stop"] {
        f.is("POST", command, "", r#"{"ok":true}"#);
        assert_eq!(f.heard()["cmd"], command);
        assert_eq!(
            f.ask("GET", command, ""),
            (200, "{\n  \"ok\": true\n}\n".into())
        );
    }
}

#[test]
fn the_scale_must_be_one() {
    let f = Fake::new();
    f.data(
        r#"{"supported":true,"root":9,"name":"Minor","intervals":[0,2,3,5,7,8,10],"mode":true}"#,
    );
    f.is("GET", "scale", "", r#"{"intervals":[0,2,3,5,7,8,10],"mode":true,"name":"Minor","ok":true,"root":9,"supported":true}"#);
    f.data(r#"{"supported":false}"#);
    f.is(
        "GET",
        "scale",
        "",
        r#"{"intervals":null,"mode":false,"name":"","ok":true,"root":0,"supported":false}"#,
    );
    f.data(r#"{"supported":true,"root":40,"name":"x","intervals":[0]}"#);
    assert!(f.ask("GET", "scale", "").1.contains("implausible scale"));
}

#[test]
fn a_load_goes_where_the_category_says() {
    let f = Fake::new();
    f.data(r#"{"loaded":"x"}"#);
    let ok = r#"{"ok":true}"#;
    for (body, want) in [
        (
            r#"{"name":"Wobble","category":"Instruments"}"#,
            json!({ "cmd": "load", "name": "Wobble", "scope": "instruments" }),
        ),
        (
            r#"{"name":"Wobble","type":"preset"}"#,
            json!({ "cmd": "load", "name": "Wobble" }),
        ),
        (
            r#"{"name":"kick.wav","type":"sample"}"#,
            json!({ "cmd": "load_sample", "name": "kick.wav" }),
        ),
        (
            r#"{"name":"Vendor: Synth","type":"plugin","preset":"A:B"}"#,
            json!({ "cmd": "load_plugin", "plugin": "Vendor: Synth", "preset": "A:B" }),
        ),
        (
            r#"{"name":"Synth","type":"plugin"}"#,
            json!({ "cmd": "load_plugin", "plugin": "Synth" }),
        ),
    ] {
        f.is("POST", "load", body, ok);
        let mut want = want;
        want["id"] = json!(1);
        want["ns"] = json!("browser");
        assert_eq!(f.heard(), want);
    }
    for body in ["", "{}", r#"{"name":1}"#] {
        assert_eq!(f.ask("POST", "load", body), (400, "name required\n".into()));
    }
    assert_eq!(f.ask("GET", "load", "").0, 405);
    f.says(r#"{"ok":false,"id":1,"error":"not_found"}"#);
    let no = r#"{"error":"no matching item in Live's browser","ok":false}"#;
    f.is("POST", "load", r#"{"name":"Nope"}"#, no);
}

#[test]
fn an_old_script_or_none_is_said() {
    let mut f = Fake::new();
    for says in ["OK", "ERROR", "pong", "120.0000", "{}", "[]"] {
        f.says(says);
        assert_eq!(f.script.hello().unwrap_err(), OLD, "{says}");
        assert!(
            f.ask("GET", "listen", "")
                .1
                .contains("install PushHack, or update it")
        );
    }
    f.says(r#"{"ok":false,"error":"unknown_ns"}"#);
    assert!(f.ask("GET", "scale", "").1.contains("too old"));
    f.says(r#"{"ok":true,"id":1,"data":{"protocol":1,"script_version":"0.2.0"}}"#);
    assert_eq!(f.script.hello(), Ok(("0.2.0".into(), 1)));
    assert_eq!(f.heard(), json!({ "id": 1, "cmd": "hello" }));
    Arc::make_mut(&mut f.script).address = "127.0.0.1:1".parse().unwrap();
    f.is(
        "GET",
        "tempo",
        "",
        r#"{"error":"dial tcp 127.0.0.1:1: connect: connection refused","ok":false}"#,
    );
}

#[test]
fn listen_gives_the_answer_of_the_script() {
    let f = Fake::new();
    f.data(r#"{"ok":true,"on":true,"input":"1-Piano","monitoring":0.0,"a":[{"c":1.5,"b":2}]}"#);
    let want = r#"{"a":[{"b":2,"c":1.5}],"input":"1-Piano","monitoring":0,"ok":true,"on":true}"#;
    f.is(
        "POST",
        "listen",
        r#"{"on":true,"port":"Stacks Listen"}"#,
        want,
    );
    assert_eq!(
        f.heard(),
        json!({ "id": 1, "ns": "listen", "cmd": "on", "port": "Stacks Listen" })
    );
    f.is("POST", "listen", r#"{"on":false}"#, want);
    assert_eq!(f.heard()["cmd"], "off");
    f.is("GET", "listen", "", want);
    assert_eq!(f.heard()["cmd"], "get");
    for port in [r#""a\nb""#, r#""""#] {
        let body = format!(r#"{{"on":true,"port":{port}}}"#);
        let no = (400, "port: a MIDI port name is needed\n".into());
        assert_eq!(f.ask("POST", "listen", &body), no);
    }
    assert_eq!(f.ask("POST", "listen", "x").0, 400);
}

// ── plugins ─────────────────────────────────────────────────────────────────

fn plugin(vendor: &str, name: &str) -> Plugin {
    Plugin {
        vendor: vendor.into(),
        name: name.into(),
        presets: Value::Null,
    }
}

fn folder(name: &str, plugins: &[&str], folders: &[Named]) -> Named {
    Named {
        name: name.into(),
        plugins: plugins.iter().map(|p| (*p).into()).collect(),
        folders: folders.into(),
    }
}

/// "Name[plugins](folders)"
fn shape(node: &tree::Node) -> String {
    let names: Vec<_> = node.plugins.iter().map(|p| &*p.name).collect();
    let below: Vec<_> = node.folders.iter().map(shape).collect();
    format!("{}[{}]({})", node.name, names.join(","), below.join(" "))
}

#[test]
fn folders_come_first_then_vendors() {
    let abc = [plugin("a", "A"), plugin("a", "B"), plugin("a", "C")];
    for (plugins, folders, want) in [
        (
            &abc[..],
            &[folder("Z", &["C", "A"], &[]), folder("Y", &["B"], &[])][..],
            "[](Z[C,A]() Y[B]())",
        ),
        (
            &abc[..1],
            &[folder("F", &["Ghost", "A"], &[])],
            "[](F[A]())",
        ),
        (
            &abc[..1],
            &[
                folder("Outer", &[], &[folder("Inner", &["Ghost"], &[])]),
                folder("Keep", &["A"], &[]),
            ],
            "[](Keep[A]())",
        ),
        (&abc[..2], &[folder("F", &["A"], &[])], "[](F[A]() a[B]())"),
        (
            &[
                plugin("zed", "z1"),
                plugin("", "o1"),
                plugin("Acme", "b"),
                plugin("Acme", "A"),
                plugin("Acme", "A"),
            ],
            &[],
            "[](Acme[A,b]() Other[o1]() zed[z1]())",
        ),
        (
            &[
                plugin("airwindows", "Reverb"),
                plugin("airwindows", "Extra"),
            ],
            &[folder(
                "Airwindows",
                &[],
                &[folder("Reverb", &["Reverb"], &[])],
            )],
            "[](Airwindows[Extra](Reverb[Reverb]()))",
        ),
        (
            &abc[..1],
            &[folder("One", &["A"], &[]), folder("Two", &["A"], &[])],
            "[](One[A]() Two[A]())",
        ),
    ] {
        let tree = build(plugins, folders);
        assert_eq!(shape(&tree), want);
    }
    let tree = build(&abc[..1], &[folder("A", &[], &[folder("B", &["A"], &[])])]);
    assert_eq!(tree.find(&["A", "B"]).map(|n| n.plugins.len()), Some(1));
    assert!(tree.find(&[]) == Some(&tree) && tree.find(&["A", "Nope"]).is_none());
}

#[test]
fn a_bad_folders_file_is_a_note() {
    let f = Fake::new();
    f.data(r#"{"plugins":[{"vendor":"Acme","name":"Synth","presets":["Warm"]},{"vendor":"","name":"x"}]}"#);
    f.is("GET", "plugins", "", r#"{"ok":true,"plugins":[{"vendor":"Acme","name":"Synth","presets":["Warm"]},{"vendor":"","name":"x","presets":null}]}"#);
    let synth = r#"{"vendor":"Acme","name":"Synth","presets":["Warm"]}"#;
    let other =
        r#"{"name":"Other","folders":[],"plugins":[{"vendor":"","name":"x","presets":null}]}"#;
    let tree = |name: &str| {
        format!(
            r#""tree":{{"name":"","folders":[{{"name":"{name}","folders":[],"plugins":[{synth}]}},{other}],"plugins":[]}}}}"#
        )
    };
    f.is(
        "GET",
        "plugin-tree",
        "",
        &format!(r#"{{"note":"","ok":true,{}"#, tree("Acme")),
    );
    fs::write(
        &f.script.folders,
        r#"{"folders":[{"name":"Mine","plugins":["Synth"]}]}"#,
    )
    .unwrap();
    f.is(
        "GET",
        "plugin-tree",
        "",
        &format!(r#"{{"note":"","ok":true,{}"#, tree("Mine")),
    );
    fs::write(&f.script.folders, r#"{"folders":[{"name":"café"}]}"#).unwrap();
    let (_, text) = f.ask("GET", "plugin-tree", "");
    let all: Value = serde_json::from_str(&text).unwrap();
    let note = all["note"].as_str().unwrap();
    assert!(
        note.starts_with("plugin-folders.json is not valid: bad folder name") && note.is_ascii()
    );
    assert_eq!(all["tree"]["folders"][0]["name"], "Acme");
    f.data("{}");
    f.is("GET", "plugins", "", r#"{"ok":true,"plugins":[]}"#);
    assert!(f.top.0.exists());
}

// ── the files ───────────────────────────────────────────────────────────────

#[test]
fn the_page_sees_what_is_installed_and_what_runs() {
    let f = Fake::new();
    f.says("");
    let nothing = r#"{"installed":false,"installed_version":"","running":false,"running_version":"","protocol":0,"needs_restart":false,"old_scripts":[]}"#;
    f.is("GET", "script", "", nothing);
    [
        "PushHack",
        "PushHackBrowser",
        "PushHackArrangement",
        "ClyphX_Pro",
    ]
    .iter()
    .for_each(|name| f.put(name));
    let protocol = f.script.root.join("PushHack/protocol.py");
    fs::write(protocol, "PROTOCOL = 1\nSCRIPT_VERSION = \"0.2.0\"\n").unwrap();
    let want = |running: &str, restart: bool| {
        format!(
            r#"{{"installed":true,"installed_version":"0.2.0",{running},"needs_restart":{restart},"old_scripts":["PushHackArrangement","PushHackBrowser"]}}"#
        )
    };
    f.is(
        "GET",
        "script",
        "",
        &want(r#""running":false,"running_version":"","protocol":0"#, true),
    );
    for (version, restart) in [("0.1.0", true), ("0.2.0", false)] {
        f.data(&format!(r#"{{"protocol":1,"script_version":"{version}"}}"#));
        let running = format!(r#""running":true,"running_version":"{version}","protocol":1"#);
        f.is("GET", "script", "", &want(&running, restart));
    }
}

#[test]
fn only_an_old_script_of_ours_can_go() {
    let f = Fake::new();
    f.says("");
    let remove = |name: &str| {
        f.ask(
            "POST",
            "script/remove-old",
            &json!({ "name": name }).to_string(),
        )
    };
    let there = |name: &str| f.script.root.join(name).join("__init__.py").exists();
    f.put("PushHackBrowser");
    assert_eq!(
        remove("PushHackBrowser"),
        (409, "PushHack is not installed\n".into())
    );
    assert!(there("PushHackBrowser"));
    ["PushHack", "PushHackArrangement", "ClyphX_Pro"]
        .iter()
        .for_each(|name| f.put(name));
    for name in [
        "ClyphX_Pro",
        "PushHack",
        "../PushHack",
        "",
        "PushHackBrowser/../PushHack",
    ] {
        assert_eq!(
            remove(name),
            (400, "not an old Push Hack script\n".into()),
            "{name}"
        );
    }
    let (status, text) = remove("PushHackBrowser");
    assert!(status == 200 && text.contains("\"PushHackArrangement\"") && !there("PushHackBrowser"));
    assert!(there("PushHack") && there("PushHackArrangement") && there("ClyphX_Pro"));
    assert_eq!(remove("PushHackBrowser"), (404, "not installed\n".into()));
    let elsewhere = f.top.0.join("elsewhere");
    fs::create_dir(&elsewhere).unwrap();
    symlink(&elsewhere, f.script.root.join("PushHackBrowser")).unwrap();
    assert_eq!(remove("PushHackBrowser").0, 404);
    assert!(elsewhere.exists());
    assert_eq!(
        f.ask("GET", "script/remove-old", ""),
        (405, "POST only\n".into())
    );
    assert_eq!(
        f.ask("POST", "script/remove-old", "x"),
        (400, "bad JSON\n".into())
    );
}
