use super::super::tests::{hash, hash_canvas, push, recording};
use super::*;
use crate::tests::part::Part;
use push_draw::widgets::{ListView, render_list};
use push_draw::{encode, new_frame};
use serde_json::json;
use std::collections::HashMap;

fn number(v: &Value) -> usize {
    v.as_u64().unwrap_or(0) as usize
}

/// Milliseconds from now, below 0: before.
fn time(v: &Value) -> Option<Instant> {
    let ms = v.as_i64()?;
    let by = Duration::from_millis(ms.unsigned_abs());
    match ms < 0 {
        true => Instant::now().checked_sub(by),
        false => Some(Instant::now() + by),
    }
}

fn cursor(v: &Value) -> Cursor {
    Cursor {
        at: number(&v["cursor"]),
        scroll: number(&v["scroll"]),
    }
}

fn all<T>(v: &Value, f: impl Fn(&Value) -> T) -> Vec<T> {
    v.as_array().into_iter().flatten().map(f).collect()
}

fn texts(v: &Value) -> Vec<String> {
    all(v, |v| v.as_str().unwrap().into())
}

/// The same with small names: Go's structs have none for JSON here.
fn small_names(v: &Value) -> Value {
    match v {
        Value::Object(all) => {
            let one = |(k, v): (&String, &Value)| (k.to_lowercase(), small_names(v));
            all.iter()
                .map(one)
                .collect::<serde_json::Map<_, _>>()
                .into()
        }
        Value::Array(all) => all.iter().map(small_names).collect(),
        v => v.clone(),
    }
}

fn tab(kind: &str, v: &Value) -> Arc<dyn Tab> {
    let now = Some(Instant::now());
    match kind {
        "FilePanel" => {
            let file = |v: &Value| files::File {
                name: text(v, "name"),
                path: text(v, "path"),
                folder: yes(v, "isDir"),
                drive: yes(v, "isUSB"),
            };
            Arc::new(files::Files(Arc::new(Mutex::new(files::State {
                stack: texts(&v["stack"]),
                files: all(&v["entries"], file),
                cursor: cursor(v),
                copied: text(v, "clipboard"),
                said: said(v),
                delete: yes(v, "deleteConfirm"),
                ..Default::default()
            }))))
        }
        "StatsPanel" => system_tab(v),
        "MidiPanel" => {
            let hidden = [
                "hideSens",
                "hideSysex",
                "hideCC",
                "hideNote",
                "hideChanPres",
            ];
            Arc::new(midi::Midi(Mutex::new(midi::State {
                monitor: yes(v, "monitor"),
                hidden: hidden.map(|key| yes(v, key)),
            })))
        }
        "BrowserPanel" => {
            let preset = |v: &Value| browser::Preset {
                name: text(v, "Name"),
                category: text(v, "Category"),
                rack: yes(v, "IsRack"),
                sample: v["EntryType"] == "sample",
            };
            Arc::new(browser::Browser(Arc::new(Mutex::new(browser::State {
                presets: all(&v["entries"], preset),
                cursor: cursor(v),
                filter: number(&v["filterIdx"]),
                search: yes(v, "search"),
                query: text(v, "query"),
                key: number(&v["kbCursor"]),
                said: said(v),
                ..Default::default()
            }))))
        }
        "PluginsPanel" => {
            let mut question = Question::default();
            if !v["vst3Prompt"]["armedAt"].is_null() {
                question.press();
            }
            let inside = yes(v, "inPresets").then(|| (number(&v["pluginIdx"]), Cursor::default()));
            let root = &v["root"];
            Arc::new(plugins::Plugins(Arc::new(Mutex::new(plugins::State {
                root: (!root.is_null()).then(|| plugins::Node::read(&small_names(root))),
                trail: texts(&v["trail"]),
                before: all(&v["saved"], cursor),
                note: text(v, "note"),
                inside,
                cursor: cursor(v),
                status: text(v, "status"),
                busy: yes(v, "busy"),
                read: now,
                scan: text(v, "vst3State"),
                scan_busy: yes(v, "vst3Busy"),
                question,
                ..Default::default()
            }))))
        }
        "CatalogPanel" => {
            let hack = |v: &Value| catalog::Hack {
                id: text(v, "ID"),
                name: text(v, "Name"),
                version: text(v, "Version"),
                installed_version: text(v, "InstalledVersion"),
                update: yes(v, "UpdateAvailable"),
                author: text(v, "Author"),
                repo: text(v, "GithubRepo"),
            };
            let installed = v["installed"].as_object().into_iter().flatten();
            let done = |key: &str| v[key].as_i64().unwrap_or(0);
            Arc::new(catalog::Catalog(Arc::new(Mutex::new(catalog::State {
                hacks: all(&v["hacks"], hack),
                installed: installed
                    .map(|(id, _)| (id.clone(), yes(&v["enabled"], id)))
                    .collect(),
                cursor: cursor(v),
                status: text(v, "status"),
                busy: yes(v, "busy"),
                read: now,
                done: (done("progDone"), done("progTot")),
                looked: now,
                ..Default::default()
            }))))
        }
        "RemotePanel" => {
            let view = &small_names(&v["view"]);
            Arc::new(remote::Remote {
                label: text(v, "label"),
                port: 0,
                path: "/".into(),
                state: Arc::new(Mutex::new(remote::State {
                    view: remote::View {
                        title: text(view, "title"),
                        status: text(view, "status"),
                        rows: texts(&view["rows"]),
                        cursor: number(&view["cursor"]) as i64,
                        buttons: texts(&view["buttons"]),
                        hint: text(view, "hint"),
                    },
                    scroll: number(&v["scroll"]) as i64,
                    error: text(v, "err"),
                    read: now,
                    ..Default::default()
                })),
            })
        }
        kind => panic!("{kind}"),
    }
}

fn said(v: &Value) -> Said {
    Said(time(&v["statusTime"]).map(|t| (text(v, "status"), t)))
}

fn system_tab(v: &Value) -> Arc<dyn Tab> {
    let float = |v: &Value| match v {
        Value::String(s) => s.parse::<f64>().unwrap(),
        v => v.as_f64().unwrap_or(0.0),
    };
    let c = small_names(&v["cache"]);
    let stats = json!({
        "cpu_percent": float(&c["cpupercent"]),
        "memory": c["memory"],
        "disk": c["disk"],
        "battery": c["battery"],
        "uptime_seconds": float(&c["uptimeseconds"]),
        "ip_addresses": c["ipaddresses"],
        "hotspot_password": c["hotspotpassword"],
    });
    let s = &v["script"];
    let script = json!({
        "installed": s["Installed"],
        "running": s["Running"],
        "running_version": s["RunningVersion"],
        "needs_restart": s["NeedsRestart"],
    });
    let u = &v["prep"];
    let mut question = Question::default();
    if !u["prompt"]["armedAt"].is_null() {
        question.press();
    }
    Arc::new(system::System {
        facts: Arc::new(Mutex::new(system::Facts {
            stats,
            script,
            loaded: yes(v, "loaded"),
            busy: true, // reads nothing
            read: None,
        })),
        prepare: Arc::new(Mutex::new(system::Prepare {
            prepared: text(&u["state"], "Prepared"),
            loaded: yes(u, "loaded"),
            busy: yes(u, "busy"),
            question,
            note: time(&u["noteUntil"]).map(|t| (text(u, "note"), t)),
            ..Default::default()
        })),
        phone: Arc::default(),
    })
}

fn update_bar(v: &Value, check: Option<&Value>) -> update::Bar {
    let r = &v["Result"];
    update::Bar {
        info: update::Info {
            pending: text(v, "Pending"),
            installer: text(v, "NeedsInstaller"),
            no_address: check.is_some_and(|c| c[1] == true),
            refused: check
                .map(|c| c[2].as_str().unwrap().into())
                .unwrap_or_default(),
            phase: text(v, "Phase"),
            version: text(v, "Version"),
            error: text(v, "Error"),
            result: r.is_object().then(|| update::Ended {
                ok: yes(r, "OK"),
                version: text(r, "Version"),
                error: text(r, "Error"),
                at: "1999".into(),
            }),
        },
        asks: yes(v, "Asks").then(|| Instant::now() + Duration::from_secs(15)),
        note: v["Notice"]
            .as_str()
            .map(|t| (t.into(), Instant::now() + SAID)),
        ..Default::default()
    }
}

fn save(p: &Push, name: &str, w: u32, h: u32, pixels: &str) {
    let file = std::fs::File::create(p.at.icons.join(name)).unwrap();
    let mut png = png::Encoder::new(file, w, h);
    png.set_color(png::ColorType::Rgba);
    let byte = |i: usize| u8::from_str_radix(&pixels[i..i + 2], 16).unwrap();
    let data: Vec<u8> = (0..pixels.len()).step_by(2).map(byte).collect();
    png.write_header().unwrap().write_image_data(&data).unwrap();
}

/// All tabs, as Go drew them: pictures, frames and lights.
#[test]
fn same_as_go() {
    let (p, _part) = push();
    let lines = recording("screens.txt");
    let (mut case, mut check, mut drawn) = (String::new(), None, None);
    let mut known = HashMap::new(); // hash of an icon: its line
    let mut calls = None;
    let (mut icons, mut screens, mut wrong) = (0, 0, Vec::new());
    for line in &lines {
        match line[0].as_str().unwrap() {
            "case" => (case, check) = (line[1].as_str().unwrap().into(), None),
            "icon" => _ = known.insert(line[1].as_str().unwrap(), line),
            "loadSuiIcon" if !line[1].is_null() => {
                let [from, want] = [1, 2].map(|i| known[line[i].as_str().unwrap()]);
                let name: &'static str = case.strip_prefix("icon/").unwrap().to_string().leak();
                let size = |i: usize| number(&from[i]) as u32;
                save(&p, name, size(2), size(3), from[4].as_str().unwrap());
                let got = p.icon(name).unwrap();
                let pixel = |c: &Rgba| format!("{:02x}{:02x}{:02x}{:02x}", c.r, c.g, c.b, c.a);
                let pixels: String = got.pixels().iter().map(pixel).collect();
                assert_eq!(
                    json!([got.width(), got.height(), pixels]),
                    json!([want[2], want[3], want[4]])
                );
                icons += 1;
            }
            "update check" => check = Some(line),
            "input" if line[1]["Tabs"].is_array() => {
                let v = &line[1];
                let front = tab(v["Kind"].as_str().unwrap(), &v["Panel"]);
                assert_eq!(front.label(), v["Tabs"][number(&v["Active"])], "{case}");
                let (p, _part) = if v["Events"].is_null() {
                    (p.clone(), None)
                } else {
                    fresh()
                };
                show_events(&p, &v["Midi"], &v["Events"]);
                *lock(&p.list.update.0) = update_bar(&v["Update"], check);
                let names = texts(&v["Tabs"]);
                let names: Vec<_> = names.iter().map(|s| &**s).collect();
                calls = Some(Canvas::new(FRAME_W, FRAME_H));
                let mut c = Canvas::new(FRAME_W, FRAME_H);
                p.picture(&mut c, &names, number(&v["Active"]), &*front);
                drawn = Some((
                    c,
                    p.list.update.lights(front.lights(&p), front.has_button_8()),
                ));
                screens += 1;
            }
            "FillRect" | "Draw" => {
                if let Some(calls) = &mut calls {
                    call(calls, line);
                }
            }
            // Go's list without rows, with the words of today
            "RenderList" if case == "Catalog/loading" || case == "Catalog/empty" => {
                let a = &line[1];
                assert!(a[0] == "default" && a[1]["Rows"].as_array().unwrap().is_empty());
                let text = |name: &str| new_words(a[1][name].as_str().unwrap_or(""));
                let [crumb, status, empty] = ["Breadcrumb", "Status", "EmptyText"].map(text);
                let view = ListView {
                    rows: &[],
                    cursor: 0,
                    scroll: 0,
                    breadcrumb: &crumb,
                    status: &status,
                    empty_text: &empty,
                };
                let int = |i: usize| a[i].as_i64().unwrap() as i32;
                let to = calls.as_mut().unwrap();
                render_list(to, &Theme::DEFAULT, &view, int(2), int(3), int(4), int(5));
            }
            "end" => {
                if let Some((c, _)) = &drawn {
                    let calls = calls.take().unwrap();
                    if case == "Files/long path" {
                        continue; // cut with "..." now, see `own_words_are_ascii`
                    }
                    if case.starts_with("Midi/monitor")
                        || case.starts_with("System/")
                        || case.starts_with("Plugins/scan o")
                        || case == "Catalog/loading"
                        || case == "Catalog/empty"
                    {
                        // one event has a value that no button has, see `call`. Else `above` is enough.
                        // System: "Restart Live" is newer. Catalog: "add-ons", see `new_words`
                        let above = FRAME_W * BOTTOM as usize;
                        if c.pixels()[..above] != calls.pixels()[..above] {
                            wrong.push(case.clone());
                        }
                        continue;
                    }
                    let mut frame = new_frame();
                    encode(c, &mut frame);
                    if hash_canvas(c) != line[1] || hash(frame.iter().copied()) != line[2] {
                        wrong.push(case.clone());
                    }
                }
            }
            "leds" => {
                let (_, mut lights) = drawn.take().unwrap();
                if case.starts_with("System/") {
                    // "Restart Live" is newer, and so are the two codes
                    (lights[2], lights[4], lights[6]) = (0, 0, 0);
                }
                if json!(lights) != line[1] {
                    wrong.push(format!("{case}: lights {lights:?}, not {}", line[1]));
                }
            }
            _ => {}
        }
    }
    assert_eq!(wrong, Vec::<String>::new());
    assert_eq!((icons, screens), (14, 111));
}

/// With no events.
fn fresh() -> (Arc<Push>, Option<Part>) {
    let (p, part) = push();
    (p, Some(part))
}

/// Of the question about the scan.
const NEW_TEXT: &str = "Live restarts. If your Set has changes, it asks if it should save them.";

/// Users read "add-ons" now. Go wrote "hacks".
fn new_words(text: &str) -> String {
    let text = text.replace("Hacks stop now", "Add-ons stop now");
    let text = text.replace("Catalog - 0 hacks", "Catalog - 0 add-ons");
    text.replace("No hacks - is", "No add-ons - is")
}

/// Does what Go did.
fn call(c: &mut Canvas, line: &Value) {
    let a = &line[1];
    let int = |i: usize| a[i].as_i64().unwrap() as i32;
    let color = |i: usize| {
        let n = u32::from_str_radix(&a[i].as_str().unwrap()[1..], 16).unwrap();
        let [r, g, b, a] = n.to_be_bytes();
        Rgba { r, g, b, a }
    };
    if line[0] == "FillRect" {
        c.fill(int(0), int(1), int(2), int(3), color(4));
    } else {
        let text = a[2].as_str().unwrap().replace("31 12C", "31 2C");
        let text = text.replace("Live restarts. The current set is lost.", NEW_TEXT);
        let text = new_words(&text);
        draw(c, int(0), int(1), &text, color(3));
    }
}

fn show_events(p: &Push, on: &Value, events: &Value) {
    p.filter.set(yes(on, "Intercept"), p.filter.pass());
    lock(&p.midi.forward).0 = yes(on, "Forward");
    for e in events.as_array().into_iter().flatten().rev() {
        let data = all(&e["Data"], |v| v.as_u64().unwrap() as u8);
        let dir: &'static str = text(e, "Dir").leak();
        p.midi.say(dir, number(&e["Len"]), data, text(e, "Decoded"));
    }
}

#[test]
fn lines_of_text() {
    let mut seen = 0;
    for line in recording("screens.txt") {
        let Some(from) = line[1].as_str() else {
            continue;
        };
        match line[0].as_str().unwrap() {
            "prepLines" => assert_eq!(system::lines(from), texts(&line[2])),
            "asciiLine" => assert_eq!(ascii(from, 120), line[2]),
            _ => continue,
        }
        seen += 1;
    }
    assert_eq!(seen, 9);
}

fn open(tabs: Vec<Arc<dyn Tab>>) -> (Arc<Push>, Part) {
    let (p, part) = push();
    p.list.put(tabs, 0);
    lock(&p.list.now).active = true;
    (p, part)
}

#[test]
fn keys_and_questions() {
    let system = Arc::new(system::System::default());
    lock(&system.prepare).loaded = true;
    let files = Arc::new(files::Files::default());
    let file = |name: &str| files::File {
        name: name.into(),
        path: format!("/data/{name}"),
        ..Default::default()
    };
    lock(&files.0).files = (0..9).map(|i| file(&i.to_string())).collect();
    let (p, _part) = open(vec![files.clone(), system.clone()]);
    let key = |cc| p.list.key(&p, cc, 127);
    for _ in 0..20 {
        p.list.key(&p, CC_JOG_WHEEL, 1);
    }
    assert_eq!(lock(&files.0).cursor, Cursor { at: 8, scroll: 2 });
    key(CC_SCREEN_BOT_3);
    assert!(lock(&files.0).delete);
    key(CC_DPAD_UP);
    assert!(!lock(&files.0).delete);

    key(CC_SCREEN_TOP_1 + 1);
    key(CC_SCREEN_TOP_1 + 5); // no such tab
    assert_eq!(lock(&p.list.now).at, 1);
    key(CC_SCREEN_BOT_1);
    assert!(lock(&system.prepare).question.open());
    p.list.key(&p, CC_SCREEN_BOT_1, 0); // let go: still asks
    assert!(lock(&system.prepare).question.open());
    key(CC_SCREEN_BOT_3); // another question, only one is open
    let open = || {
        let u = lock(&system.prepare);
        (u.question.open(), u.restart.open())
    };
    assert_eq!(open(), (false, true));
    key(CC_SCREEN_BOT_1);
    assert_eq!(open(), (true, false));
    key(CC_SCREEN_TOP_1); // another tab: no more
    assert!(!lock(&system.prepare).question.open());
}

/// "Start the update" and "turn it off" are wrong words while it runs.
#[test]
fn the_tab_tells_of_a_system_update() {
    let u = |prepared: &str, offer: &str| {
        let prepare = system::Prepare {
            prepared: prepared.into(),
            offer: offer.into(),
            loaded: true,
            ..Default::default()
        };
        let lines = prepare.lines();
        assert!(lines.iter().all(|l| l.is_ascii() && l.len() <= 135));
        lines.join(" ")
    };
    let offer = "An AbletonOS update is offered. Press PREPARE UPDATE before you start it.";
    let runs = "An AbletonOS update runs. Let it finish.";
    assert_eq!(u("", ""), "");
    assert_eq!(
        (u("", "offered"), u("", "page")),
        (offer.into(), offer.into())
    );
    for prepared in ["", "restart", "ready"] {
        assert_eq!(u(prepared, "runs"), runs);
    }
    assert_eq!(u("ready", "offered"), u("ready", ""));
}

#[test]
fn an_update_needs_two_buttons() {
    let files = Arc::new(files::Files::default());
    let (p, _part) = open(vec![files]);
    lock(&p.list.update.0).info.pending = "1.3.0".into();
    let asks = || lock(&p.list.update.0).asks();
    assert!(!p.update_key(CC_SCREEN_BOT_7, 127)); // for the tab
    assert!(p.update_key(CC_SCREEN_BOT_8, 127));
    assert!(p.update_key(CC_SCREEN_BOT_8, 0));
    assert!(asks());
    assert!(p.update_key(CC_SCREEN_BOT_1, 127)); // nothing else while it asks
    assert!(asks());
    assert!(p.update_key(CC_SCREEN_BOT_8, 127)); // cancel
    assert!(!asks());
    assert!(p.update_key(CC_SCREEN_BOT_8, 127));
    lock(&p.list.update.0).asks = Some(Instant::now()); // 15 s are over
    assert!(!asks());
    assert!(!p.update_key(CC_SCREEN_BOT_7, 127));
}

/// These two have a button 8 of their own, so an update is offered in the other tabs only.
#[test]
fn an_update_leaves_button_8_to_a_tab_that_has_it() {
    let files = Arc::new(files::Files::default());
    let plugins = Arc::new(plugins::Plugins::default());
    let presets = Arc::new(presets::Presets::default());
    let tabs: [(Arc<dyn Tab>, bool); 3] = [(files, false), (plugins, true), (presets, true)];
    for (tab, own) in tabs {
        let label = tab.label().to_string();
        let (p, _part) = open(vec![tab.clone()]);
        lock(&p.list.update.0).info.pending = "1.3.0".into();
        let (soft, _) = p.list.update.strip(tab.strip(&p), tab.has_button_8());
        assert_eq!(soft[7].label == "UPDATE", !own, "{label}");
        let lights = p.list.update.lights(tab.lights(&p), tab.has_button_8());
        assert_eq!(lights == tab.lights(&p), own, "{label}");
        assert_eq!(p.update_key(CC_SCREEN_BOT_8, 127), !own, "{label}");
        assert_eq!(lock(&p.list.update.0).asks(), !own, "{label}");
    }
}

#[test]
fn remove_asks_first() {
    let catalog = Arc::new(catalog::Catalog::default());
    let hack = |id: &str| catalog::Hack {
        id: id.into(),
        name: id.to_uppercase(),
        ..Default::default()
    };
    {
        let mut s = lock(&catalog.0);
        s.hacks = vec![hack("riffs"), hack("stacks")];
        s.installed = [("riffs".into(), true)].into();
        s.read = Some(Instant::now());
    }
    let (p, _part) = open(vec![catalog.clone()]);
    let key = |cc| p.list.key(&p, cc, 127);
    let state = || {
        let s = lock(&catalog.0);
        (s.question.open(), s.busy)
    };
    key(CC_SCREEN_BOT_2);
    assert_eq!(state(), (true, false));
    let (soft, hint) = catalog.strip(&p);
    assert_eq!(soft[1], Soft::new("CONFIRM?", Look::Confirm));
    assert_eq!(hint, "press again to remove RIFFS");
    assert_eq!(catalog.lights(&p)[1], GREEN_LIT);
    p.list.key(&p, CC_SCREEN_BOT_2, 0); // let go: still asks
    assert_eq!(state(), (true, false));
    key(CC_DPAD_DOWN); // another key: no more
    assert_eq!(state(), (false, false));
    key(CC_SCREEN_BOT_2); // not installed: nothing to ask
    assert_eq!(state(), (false, false));
    key(CC_DPAD_UP);
    key(CC_SCREEN_BOT_2);
    p.list.key(&p, CC_JOG_WHEEL, 1);
    assert_eq!(state(), (false, false));
    p.list.key(&p, CC_JOG_WHEEL, 127);
    key(CC_SCREEN_BOT_2);
    key(CC_SCREEN_BOT_2);
    let s = lock(&catalog.0);
    assert!(!s.question.open());
    assert_eq!(s.acting, "removing riffs");
}

/// The list came new and another add-on is under the cursor: the second press must not remove that one.
#[test]
fn remove_forgets_the_question_when_the_list_changes() {
    let hack = |id: &str| catalog::Hack {
        id: id.into(),
        ..Default::default()
    };
    let mut s = catalog::State {
        hacks: vec![hack("riffs"), hack("stacks")],
        ..Default::default()
    };
    s.question.press();
    s.replace(vec![hack("riffs"), hack("stacks"), hack("chords")]);
    assert!(s.question.open());
    s.replace(vec![hack("chords"), hack("riffs")]);
    assert!(!s.question.open());
}

/// The panel has pictures for ASCII only.
#[test]
fn own_words_are_ascii() {
    let crumb = |path: &str| {
        let s = files::State {
            stack: vec![path.into()],
            ..Default::default()
        };
        s.crumb()
    };
    let short = "/data/Music/Ableton";
    assert_eq!(crumb(short), short);
    let long = format!("/data/Music/{}/end", "x".repeat(60));
    let cut = crumb(&long);
    assert_eq!(cut, format!("...{}", &long[long.len() - 47..]));
    // letters of more than one byte are cut between letters
    let cut = crumb(&format!("/data/{}", "\u{e4}".repeat(60)));
    assert_eq!(cut, format!("...{}", "?".repeat(47)));

    let browser = browser::Browser::default();
    let (p, _part) = push();
    let mut s = lock(&browser.0); // its answer waits for this lock
    browser.refresh(&p, &mut s);
    assert_eq!(s.said.text(), "Refreshing...");
}

#[test]
fn the_system_tab_shows_the_temperature() {
    let system = system::System::default();
    let (p, _part) = push();
    let shown = |stats: Value| {
        let mut f = lock(&system.facts);
        (f.stats, f.loaded) = (stats, true);
        drop(f);
        let [left, _] = system.lines(&p);
        let cpu = left.into_iter().find(|(name, _)| *name == "CPU");
        cpu.expect("a line CPU").1
    };
    assert_eq!(shown(json!({"cpu_percent": 12.34})), "12.3%");
    let got = shown(json!({"cpu_percent": 12.34, "temperature": 54}));
    assert_eq!(got, "12.3%, 54 C");
}

#[test]
fn the_system_tab_shows_the_load_of_live_and_the_time_left() {
    let system = system::System::default();
    let (p, _part) = push();
    let shown = |stats: Value| {
        let mut f = lock(&system.facts);
        (f.stats, f.loaded) = (stats, true);
        drop(f);
        let [left, _] = system.lines(&p);
        assert!(
            left.len() <= 6,
            "the yellow bar would be over the last line"
        );
        let line = |what: &str| {
            let found = left.iter().find(|(name, _)| *name == what);
            found.map(|(_, value)| value.clone()).unwrap_or_default()
        };
        [line("Live"), line("Battery")]
    };
    let all = json!({"total": 9, "used": 1});
    let mut stats = json!({
        "temperature": 54, "memory": all, "disk": all,
        "battery": {"percent": 62, "status": "Discharging", "minutes_left": 75},
        "live": {"average": 16.6, "peak": 20.4, "heaviest": ["Lead", "Bass"]},
    });
    assert_eq!(
        shown(stats.clone()),
        ["17%, peak 20%. Most: Lead", "62% Discharging, 75 min left"]
    );
    stats["live"]["heaviest"] = json!([]);
    stats["battery"] = json!({"percent": 62, "status": "Discharging"});
    assert_eq!(shown(stats), ["17%, peak 20%", "62% Discharging"]);
    assert_eq!(shown(json!({})), ["", ""]);
}

/// Makes a report at once.
struct Reports;

impl super::super::ask::Ask for Reports {
    fn ask(&self, method: &str, path: &str, _: &[u8], _: Duration) -> super::super::ask::Answer {
        assert_eq!((method, path), ("POST", "/api/report"));
        Ok((
            200,
            br#"{"id": "0123456789ab", "short": "/r/0123456789ab"}"#.to_vec(),
        ))
    }
}

/// The squares of the code of `address`, as the tab draws them. No address: no white at all.
#[track_caller]
fn shows_code(system: &system::System, p: &Arc<Push>, address: Option<&str>) {
    let mut c = Canvas::new(FRAME_W, FRAME_H);
    system.draw(p, &mut c);
    let at = |x: i32, y: i32| c.pixels()[y as usize * FRAME_W + x as usize];
    let Some(address) = address else {
        // letters are white too, but never 20 pixels in a row
        let band = |y: i32| (0..110).any(|x| (x..x + 20).all(|x| at(x, y) == WHITE));
        assert!(!(TOP..BOTTOM).any(band), "a code is there");
        return;
    };
    let code = crate::qr::Code::of(&address.to_uppercase()).unwrap();
    let side = code.side() as i32;
    let top = TOP + (HIGH - side * 4) / 2;
    assert!(
        top >= TOP && top + side * 4 <= BOTTOM,
        "{address}: {side} squares"
    );
    for y in 0..side {
        for x in 0..side {
            let want = if code.dark(x as usize, y as usize) {
                BLACK
            } else {
                WHITE
            };
            for inside in [0, 3] {
                let got = at(8 + x * 4 + inside, top + y * 4 + inside);
                assert_eq!(got, want, "square {x},{y} of {address}");
            }
        }
    }
    // what a user can type, in small letters
    let mut said = Canvas::new(FRAME_W, FRAME_H);
    draw(&mut said, 0, 20, address, WHITE);
    let (left, line) = (8 + side * 4 + 16, TOP + 24 + 2 * 20);
    for y in 0..13 {
        for x in 0..width(address) {
            let want = said.pixels()[(20 - 12 + y) as usize * FRAME_W + x as usize];
            assert_eq!(
                at(left + x, line - 12 + y) == WHITE,
                want == WHITE,
                "letters of {address}"
            );
        }
    }
}

#[test]
fn codes_for_a_phone() {
    let system = Arc::new(system::System::default());
    {
        let mut f = lock(&system.facts);
        f.stats = json!({ "ip_addresses": ["wlan0: 192.168.100.123", "usb0: 10.0.0.2"] });
        (f.loaded, f.busy) = (true, true); // reads nothing
    }
    let (p, _part) = super::super::tests::push_with(Box::new(Reports), |_| {});
    p.list.put(vec![system.clone()], 0);
    lock(&p.list.now).active = true;
    let key = |cc| p.list.key(&p, cc, 127);
    let shown = || {
        let phone = lock(&system.phone);
        (phone.path.clone(), phone.at)
    };
    let lights = || {
        let all = system.lights(&p);
        (all[4], all[6])
    };
    shows_code(&system, &p, None);
    assert_eq!(lights(), (LIT, LIT));

    // our page: each address of the Push, then it goes
    key(CC_SCREEN_BOT_5);
    assert_eq!(shown(), (Some(String::new()), 0));
    shows_code(&system, &p, Some("http://192.168.100.123:7701"));
    assert_eq!(lights(), (GREEN_LIT, LIT));
    key(CC_SCREEN_BOT_5);
    shows_code(&system, &p, Some("http://10.0.0.2:7701"));
    key(CC_SCREEN_BOT_5);
    assert_eq!(shown().0, None);
    shows_code(&system, &p, None);

    // a report: made first, then its short address
    key(CC_SCREEN_BOT_5);
    key(CC_SCREEN_BOT_7);
    for _ in 0..500 {
        if !lock(&system.phone).busy {
            break;
        }
        sleep(Duration::from_millis(10));
    }
    assert_eq!(shown(), (Some("/r/0123456789ab".into()), 0));
    shows_code(
        &system,
        &p,
        Some("http://192.168.100.123:7701/r/0123456789ab"),
    );
    assert_eq!(lights(), (LIT, GREEN_LIT));
    key(CC_SCREEN_BOT_7);
    shows_code(&system, &p, Some("http://10.0.0.2:7701/r/0123456789ab"));
    // the other button: the page again, from the first address
    key(CC_SCREEN_BOT_5);
    assert_eq!(shown(), (Some(String::new()), 0));

    // any other key, the wheel, and a question take it away
    key(CC_DPAD_UP);
    assert_eq!(shown().0, None);
    key(CC_SCREEN_BOT_5);
    p.list.key(&p, CC_JOG_WHEEL, 1);
    assert_eq!(shown().0, None);
    key(CC_SCREEN_BOT_5);
    key(CC_SCREEN_BOT_3);
    assert_eq!(shown().0, None);
    assert!(lock(&system.prepare).restart.open());
    key(CC_SCREEN_BOT_5); // and a code closes the question
    assert!(!lock(&system.prepare).restart.open());
    assert_eq!(shown().0, Some(String::new()));
}

#[test]
fn no_network_and_no_report_say_so() {
    let system = Arc::new(system::System::default());
    lock(&system.facts).busy = true; // reads nothing
    let (p, _part) = open(vec![system.clone()]);
    p.list.key(&p, CC_SCREEN_BOT_5, 127);
    assert_eq!(lock(&system.phone).path, Some(String::new()));
    shows_code(&system, &p, None);
    p.list.key(&p, CC_SCREEN_BOT_5, 127);
    assert_eq!(lock(&system.phone).path, None);
    // nobody answers: no code, and a line that says why
    p.list.key(&p, CC_SCREEN_BOT_7, 127);
    for _ in 0..500 {
        if !lock(&system.phone).busy {
            break;
        }
        sleep(Duration::from_millis(10));
    }
    assert_eq!(lock(&system.phone).path, None);
    assert!(lock(&system.prepare).note.is_some());
}
