use super::*;
use crate::tests::part::Part;
use axum::body::{Body, Bytes};
use axum::http::Request;
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::thread;

const WHOLE: &str = "/api/live/plugin-folders";
const ADD: &str = "/api/live/plugin-folders/add";
const REMOVE: &str = "/api/live/plugin-folders/remove";

fn file(part: &Part) -> std::path::PathBuf {
    part.owner.paths.folders.clone()
}

fn open(part: &Part) -> File {
    File::at(&part.owner, &(Arc::new(|| true) as May)).unwrap()
}

fn ask(part: &Part, method: Method, path: &str, body: &str) -> (u16, String) {
    let request = Request::builder().method(method).uri(path);
    let request = request.body(Body::from(body.to_string())).unwrap();
    let answer = Part::ask(routes(part.owner.clone()), request);
    let text = |b: &Bytes| String::from_utf8(b.to_vec()).unwrap();
    (answer.status().as_u16(), text(answer.body()))
}

fn post(part: &Part, path: &str, body: &str) -> (u16, String) {
    ask(part, Method::POST, path, body)
}

fn path(names: &[&str]) -> Vec<String> {
    names.iter().map(|n| n.to_string()).collect()
}

fn recorded() -> Value {
    serde_json::from_str(include_str!("recorded.json")).unwrap()
}

#[test]
fn the_file_has_the_same_bytes_as_from_go() {
    let all = recorded();
    let all = all["files"].as_array().unwrap();
    assert_eq!(all.len(), 6);
    for one in all {
        let part = Part::new();
        if one["In"] != "" {
            fs::write(file(&part), one["In"].as_str().unwrap()).unwrap();
        }
        let file = open(&part);
        let mut tree = file.load().unwrap();
        if one["Plugin"] != "" {
            let path = one["Path"].as_array().unwrap().iter();
            let path: Vec<_> = path.map(|p| p.as_str().unwrap().to_string()).collect();
            tree.add(&path, one["Plugin"].as_str().unwrap()).unwrap();
        }
        file.save(&tree).unwrap();
        let text = fs::read_to_string(&part.owner.paths.folders).unwrap();
        assert_eq!(text, one["Text"]);
        assert_eq!(file.load().unwrap(), tree);
    }
}

#[test]
fn bad_names_are_refused_as_in_go() {
    let all = recorded();
    for one in all["bad"].as_array().unwrap() {
        let e = Tree::read(&json!({ "folders": [{ "name": one["In"] }] })).unwrap_err();
        assert_eq!(e, one["Error"]);
        let mut tree = Tree::default();
        let name = one["In"].as_str().unwrap().to_string();
        assert_eq!(tree.add(&[name], "P").unwrap_err(), one["Error"]);
        assert_eq!(tree, Tree::default());
    }
    let mut tree = Tree::default();
    assert!(tree.add(&[], "P").is_err() && tree.add(&path(&["A"]), "").is_err());
    assert!(valid(&"x".repeat(40)));
}

/// Go builds the tree for the screen from this file, and refuses all of it with 8.
#[test]
fn seven_levels_and_no_more() {
    let nested = |levels| {
        let mut all = json!({ "name": "x" });
        for _ in 1..levels {
            all = json!({ "name": "x", "folders": [all] });
        }
        Tree::read(&json!({ "folders": [all] }))
    };
    assert!(nested(7).is_ok());
    assert_eq!(nested(8).unwrap_err(), "folders nested deeper than 8");
    let part = Part::new();
    let add = |levels| {
        let body = json!({ "plugin": "P", "path": vec!["x"; levels] });
        post(&part, ADD, &body.to_string()).0
    };
    assert_eq!(add(7), 200);
    let before = fs::read(file(&part)).unwrap();
    assert_eq!((add(8), add(9)), (400, 400));
    assert_eq!(fs::read(file(&part)).unwrap(), before);
}

#[test]
fn a_missing_file_is_empty_and_a_bad_one_an_error() {
    let part = Part::new();
    let load = || open(&part).load();
    assert_eq!(load().unwrap(), Tree(None));
    for bad in [
        "{not json",
        "",
        "[]",
        r#"{"folders":[{"name":"café","plugins":["A"]}]}"#,
        r#"{"folders":{}}"#,
        r#"{"folders":[{"name":"A","plugins":[1]}]}"#,
        r#"{"Folders":[{"name":"A"}]}"#, // Go reads it, so it may not look empty
        r#"{"folders":[{"name":"A","PLUGINS":["P"]}]}"#,
    ] {
        fs::write(file(&part), bad).unwrap();
        assert!(load().is_err(), "{bad}");
    }
    fs::remove_file(file(&part)).unwrap();
    let other = file(&part).with_file_name("other.json");
    fs::write(&other, "mine").unwrap();
    symlink(&other, file(&part)).unwrap();
    assert!(load().is_err());
    let e = open(&part).save(&Tree::default()).unwrap_err();
    assert!(e.ends_with("this is not a plain file"), "{e}");
    assert_eq!(fs::read_link(file(&part)).unwrap(), other);
    assert_eq!(fs::read(&other).unwrap(), b"mine");
}

#[test]
fn saved_whole_with_nothing_left_over() {
    let part = Part::new();
    let file = open(&part);
    for name in ["Old", "New"] {
        let mut tree = Tree::default();
        tree.add(&path(&[name]), "P").unwrap();
        file.save(&tree).unwrap();
        assert_eq!(file.load().unwrap(), tree);
    }
    let path = &part.owner.paths.folders;
    let mode = fs::metadata(path).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o644);
    let names = fs::read_dir(path.parent().unwrap()).unwrap();
    let names = names.map(|e| e.unwrap().file_name().into_string().unwrap());
    assert!(
        !names
            .into_iter()
            .any(|n| n.contains("tmp-") || n.ends_with(".tmp"))
    );
    let hidden = fs::read_dir(path.with_file_name("files-tmp"));
    assert_eq!(hidden.map_or(0, |all| all.count()), 0);
}

#[test]
fn a_cut_leaves_the_old_file_or_the_new_one() {
    for n in 0.. {
        let part = Part::new();
        fs::write(file(&part), r#"{"folders":[{"name":"Old"}]}"#).unwrap();
        let left = Mutex::new(n);
        let may: May = Arc::new(move || {
            let mut left = left.lock().unwrap();
            *left -= 1;
            *left >= 0
        });
        let mut tree = Tree::default();
        tree.add(&path(&["New"]), "P").unwrap();
        let done = File::at(&part.owner, &may).unwrap().save(&tree);
        let now = open(&part).load().unwrap();
        assert_eq!(now == tree, done.is_ok());
        assert!(now == tree || now.0.unwrap()[0].name == "Old");
        if done.is_ok() {
            assert!(n >= 2);
            return;
        }
    }
}

#[test]
fn plugins_come_and_go() {
    let mut tree = Tree::default();
    tree.remove(&path(&["Missing"]), "P");
    assert_eq!(tree, Tree(None));
    tree.add(&path(&["A", "B"]), "P").unwrap();
    tree.add(&path(&["A", "B"]), "P").unwrap();
    tree.add(&path(&["Top"]), "Solo").unwrap();
    assert_eq!(tree.path_of("P").unwrap(), ["A", "B"]);
    assert_eq!(tree.path_of("Solo").unwrap(), ["Top"]);
    assert_eq!(tree.path_of("Nope"), None);
    let b = |tree: &Tree| tree.0.as_ref().unwrap()[0].folders[0].plugins.len();
    assert_eq!(b(&tree), 1);
    tree.remove(&path(&["A", "C"]), "P");
    tree.remove(&path(&["A"]), "P");
    tree.remove(&[], "P");
    assert_eq!(b(&tree), 1);
    tree.remove(&path(&["A", "B"]), "P");
    assert_eq!(b(&tree), 0); // the folder stays
}

#[test]
fn routes_change_the_file() {
    let part = Part::new();
    let empty = "{\n  \"config\": {\n    \"folders\": []\n  },\n  \"ok\": true\n}\n";
    assert_eq!(ask(&part, Method::GET, WHOLE, ""), (200, empty.into()));
    assert!(!file(&part).exists());
    let ok = (200, "{\n  \"ok\": true\n}\n".to_string());
    let body = r#"{"plugin":"A","path":["Fx","Verb"]}"#;
    assert_eq!(post(&part, ADD, body), ok);
    let text = ask(&part, Method::GET, WHOLE, "").1;
    let all: Value = serde_json::from_str(&text).unwrap();
    let want = json!([{ "name": "Fx", "folders": [{ "name": "Verb", "plugins": ["A"] }] }]);
    assert_eq!(all["config"]["folders"], want);
    assert_eq!(post(&part, REMOVE, body), ok);
    assert!(!fs::read_to_string(file(&part)).unwrap().contains("\"A\""));
    let new = r#"{"folders":[{"name":"New"}],"more":1}"#;
    assert_eq!(ask(&part, Method::PUT, WHOLE, new), ok);
    assert_eq!(open(&part).load().unwrap().0.unwrap()[0].name, "New");
}

#[test]
fn a_bad_request_changes_nothing() {
    let part = Part::new();
    post(&part, ADD, r#"{"plugin":"A","path":["Fx"]}"#);
    let before = fs::read(file(&part)).unwrap();
    for body in [
        r#"{"plugin":"A","path":["a/b"]}"#,
        r#"{"plugin":"A","path":["café"]}"#,
        r#"{"plugin":"A","path":[]}"#,
        r#"{"plugin":"","path":["Fx"]}"#,
        r#"{"path":["Fx"]}"#,
        r#"{"plugin":"B","path":["Fx"]} more"#,
        r#"{"Plugin":"B","path":["Fx"]}"#,
        r#"{"plugin":"B","path":[1]}"#,
        "not json",
        "",
    ] {
        let (status, text) = post(&part, ADD, body);
        assert_eq!(status, 400, "{body}");
        assert!(text.ends_with(",\"ok\":false}\n"), "{text}");
    }
    for body in [
        r#"{"folders":[{"name":"bad/name"}]}"#,
        r#"{"Folders":[]}"#,
        r#"{"folders":null}"#,
        "{}",
        r#"{"folders":[]}{}"#,
    ] {
        assert_eq!(ask(&part, Method::PUT, WHOLE, body).0, 400, "{body}");
    }
    let long = format!(r#"{{"plugin":"{}","path":["Fx"]}}"#, "x".repeat(EDIT));
    assert_eq!(post(&part, ADD, &long).0, 400);
    assert_eq!(fs::read(file(&part)).unwrap(), before);
    let e = (405, "GET or PUT required\n".to_string());
    let got = post(&part, WHOLE, "");
    assert_eq!((got.0, got.1.trim_end()), (e.0, e.1.trim_end()));
    assert_eq!(ask(&part, Method::GET, ADD, "").0, 405);
}

#[test]
fn a_file_that_is_not_valid_stays() {
    let part = Part::new();
    fs::write(file(&part), "{broken").unwrap();
    for path in [ADD, REMOVE] {
        let (status, text) = post(&part, path, r#"{"plugin":"A","path":["Fx"]}"#);
        assert_eq!(status, 422);
        assert!(
            text.contains("plugin-folders.json is not valid: "),
            "{text}"
        );
    }
    assert_eq!(ask(&part, Method::GET, WHOLE, "").0, 422);
    assert_eq!(fs::read(file(&part)).unwrap(), b"{broken");
}

#[test]
fn many_at_once_lose_nothing() {
    let part = Part::new();
    let router = routes(part.owner.clone());
    thread::scope(|all| {
        for n in 0..20 {
            let router = router.clone();
            all.spawn(move || {
                let body = format!(r#"{{"plugin":"P{n}","path":["F"]}}"#);
                let request = Request::post(ADD).body(body.into()).unwrap();
                assert_eq!(Part::ask(router, request).status(), 200);
            });
        }
    });
    let tree = open(&part).load().unwrap().0.unwrap();
    assert_eq!((tree.len(), tree[0].plugins.len()), (1, 20));
}

#[test]
fn read_only_and_a_start_that_is_not_done() {
    let part = Part::with(|hello| hello["read_only"] = json!(true));
    let (status, text) = post(&part, ADD, r#"{"plugin":"A","path":["Fx"]}"#);
    assert_eq!((status, text.contains("read-only mode")), (403, true));
    assert_eq!(ask(&part, Method::PUT, WHOLE, r#"{"folders":[]}"#).0, 403);
    assert!(!file(&part).exists());
    assert_eq!(ask(&part, Method::GET, WHOLE, "").0, 200);

    let part = Part::new();
    let starts = Owner::new(&part.app).unwrap();
    let get = || {
        let request = Request::get(WHOLE).body(Body::empty()).unwrap();
        let answer = Part::ask(routes(starts.clone()), request);
        let text = String::from_utf8(answer.body().to_vec()).unwrap();
        (answer.status().as_u16(), text)
    };
    let (status, text) = get();
    assert_eq!((status, text.contains(STARTS)), (409, true));
    starts.started(Err("no disk".into()));
    let (status, text) = get();
    assert_eq!((status, text.contains("no disk")), (409, true));
}
