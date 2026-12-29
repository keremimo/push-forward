//! The window of the installer. The page (ui/) shows, this file calls push-connect. No install step is here:
//! the Push does the work alone, so the window can close at any moment.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use push_connect::{
    Code, Error, HOST, Keys, Link, MANAGER, Pairing, Release, Setup, SignIn, Work, follow,
    sign_ins as forward,
};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::process::Command;
use std::sync::Mutex;
use tauri::async_runtime::{self, JoinHandle};
use tauri::{AppHandle, Emitter, Manager, State, WebviewUrl, WebviewWindowBuilder};

const NAME: &str = env!("APP_NAME");
const SLUG: &str = env!("APP_SLUG");
const HELP: &str = env!("APP_HELP_URL");
const HOME: &str = env!("APP_HOME_URL");
/// The list of our releases. Empty: we never ask.
const UPDATES: &str = env!("APP_UPDATE_URL");

struct App {
    /// Key of this computer, and the Push that we know.
    keys: PathBuf,
    release: PathBuf,
    host: Mutex<String>,
    pairing: Mutex<Option<Pairing>>,
    /// Waits for sign-ins of plugins, and forwards them.
    signs: Mutex<Option<JoinHandle<()>>>,
}

type Said<T> = Result<T, String>;

fn text(e: impl std::fmt::Display) -> String {
    e.to_string()
}

impl App {
    fn keys(&self) -> Result<Keys, Error> {
        Keys::open(&self.keys, &format!("{SLUG}-installer"))
    }
    fn host(&self) -> String {
        self.host.lock().unwrap().clone()
    }
    async fn setup(&self) -> Result<Setup, Error> {
        Ok(Setup::new(
            Link::open(&self.host(), 22, &self.keys()?).await?,
        ))
    }
}

#[tauri::command]
fn brand() -> Value {
    json!({ "name": NAME, "host": HOST, "updates": UPDATES })
}

/// `list`: what UPDATES answers. A release that has an installer and is newer than the one in this app:
/// its version, and ours. Anything odd in the list is left out.
#[tauri::command]
fn newest(app: State<'_, App>, list: Value) -> Option<Value> {
    let ours = std::fs::read(app.release.join("manifest.json")).ok()?;
    let ours: Value = serde_json::from_slice(&ours).ok()?;
    let ours = ours["version"].as_str()?;
    Some(json!({ "version": newer_in(&list, ours)?, "has": ours }))
}

fn newer_in(list: &Value, ours: &str) -> Option<String> {
    let version = |release: &Value| {
        let version = release["tag_name"].as_str()?.strip_prefix('v')?;
        let numbers: Vec<_> = version.split('.').collect();
        // the page shows it
        let good = |n: &&str| (1..=5).contains(&n.len()) && n.chars().all(|c| c.is_ascii_digit());
        let good = numbers.len() == 3 && numbers.iter().all(good);
        let out = release["draft"] == false && release["prerelease"] == false;
        let has_app = release["assets"].as_array()?.iter().any(|file| {
            let name = file["name"].as_str().unwrap_or_default();
            name.contains("-Installer-")
        });
        (good && out && has_app && newer(version, ours) > 0).then(|| version.to_owned())
    };
    let all = list.as_array()?.iter().filter_map(version);
    all.max_by(|a, b| newer(a, b).cmp(&0))
}

/// Finds the Push and looks at it. `stage` says which page comes.
#[tauri::command]
async fn begin(app: State<'_, App>, host: Option<String>) -> Said<Value> {
    if let Some(host) = host {
        // it goes into an address
        let good = |c: char| c.is_ascii_alphanumeric() || ".-".contains(c);
        let host = host.trim();
        if host.is_empty() || !host.chars().all(good) {
            return Ok(json!({ "stage": "nothing" }));
        }
        *app.host.lock().unwrap() = host.into();
    }
    let mut opened = app.setup().await;
    if let Err(Error::NewKey { seen, first: true }) = &opened {
        app.keys().and_then(|keys| keys.trust(seen)).map_err(text)?;
        opened = app.setup().await;
    }
    let setup = match opened {
        Ok(setup) => setup,
        Err(Error::NotFound) => return Ok(json!({ "stage": "nothing" })),
        Err(Error::NewKey { seen, .. }) => return Ok(json!({ "stage": "new", "seen": seen })),
        Err(Error::NotPaired) => return Ok(json!({ "stage": "pair" })),
        Err(e) => return Err(text(e)),
    };
    let state = setup.state().await.map_err(text)?;
    if state["done"] == false {
        return Ok(json!({ "stage": "works", "state": state }));
    }
    let release = Release::read(&app.release).map_err(text)?;
    setup.put(&release).await.map_err(text)?;
    let look = setup.look().await.map_err(text)?;
    setup.close().await;
    let newer = newer(
        &release.version,
        look["version"].as_str().unwrap_or_default(),
    );
    Ok(json!({ "stage": "ready", "look": look, "has": release.version, "newer": newer }))
}

/// Of the release in the app over the one there: 1, 0 or -1. 1.0.0-beta.2 comes before 1.0.0.
fn newer(ours: &str, there: &str) -> i32 {
    let parts = |version: &str| {
        let (number, beta) = version.split_once('-').unwrap_or((version, "~")); // ~ is after all letters
        let numbers: Vec<u64> = number.split('.').map(|n| n.parse().unwrap_or(0)).collect();
        let beta: Vec<(u64, String)> = beta
            .split('.')
            .map(|p| (p.parse().unwrap_or(u64::MAX), p.into()))
            .collect();
        (numbers, beta)
    };
    parts(ours).cmp(&parts(there)) as i32
}

/// The user says that it is their Push, with a new key after an AbletonOS update.
#[tauri::command]
fn trust(app: State<'_, App>, seen: String) -> Said<()> {
    app.keys().and_then(|keys| keys.trust(&seen)).map_err(text)
}

// Pairing waits for the Push and for the user: not on the thread of the window.

#[tauri::command(async)]
fn ask_code(app: State<'_, App>) -> Said<()> {
    let mut pairing = Pairing::new(&app.host());
    pairing.ask().map_err(text)?;
    *app.pairing.lock().unwrap() = Some(pairing);
    Ok(())
}

#[tauri::command(async)]
fn answer(app: State<'_, App>, code: String) -> Said<Value> {
    let mut pairing = app.pairing.lock().unwrap();
    let said = pairing
        .as_mut()
        .ok_or("no code asked")?
        .answer(&code)
        .map_err(text)?;
    Ok(match said {
        Code::Right => json!({ "right": true }),
        Code::Wrong(left) => json!({ "left": left }),
        Code::Locked => json!({ "locked": true }),
    })
}

#[tauri::command(async)]
fn add_key(app: State<'_, App>) -> Said<bool> {
    let key = app.keys().and_then(|keys| keys.public()).map_err(text)?;
    let mut pairing = app.pairing.lock().unwrap();
    pairing
        .as_mut()
        .ok_or("not paired")?
        .add_key(&key)
        .map_err(text)
}

#[tauri::command]
async fn start(app: State<'_, App>, verb: String, purge: bool) -> Said<()> {
    let work = match &*verb {
        "install" => Work::Install,
        "repair" => Work::Repair,
        "uninstall" => Work::Uninstall { purge },
        _ => return Err("not known".into()),
    };
    app.setup()
        .await
        .map_err(text)?
        .start(work)
        .await
        .map_err(text)
}

/// Until the work ends. The page hears each state as `work`, and null while the Push is away.
#[tauri::command]
async fn watch(handle: AppHandle) -> Said<Value> {
    let follows = async |handle: AppHandle| {
        let app = handle.state::<App>();
        let see = |state: Option<&Value>| _ = handle.emit("work", state);
        let end = follow(async || app.setup().await, see).await?;
        if end["ok"] == true {
            // only space on the Push. The next start sends it again
            if let Ok(setup) = app.setup().await {
                let _ = setup.clean().await;
            }
        }
        Ok::<_, Error>(end)
    };
    // a thread of its own: the compiler cannot see that it may change threads
    let run = move || tauri::async_runtime::block_on(follows(handle));
    tauri::async_runtime::spawn_blocking(run)
        .await
        .map_err(text)?
        .map_err(text)
}

/// Saves it on this computer, and gives its path. Nothing is sent.
#[tauri::command]
async fn report(handle: AppHandle, app: State<'_, App>) -> Said<String> {
    let all = app
        .setup()
        .await
        .map_err(text)?
        .report()
        .await
        .map_err(text)?;
    let dir = handle
        .path()
        .download_dir()
        .or_else(|_| handle.path().home_dir())
        .map_err(text)?;
    let free = |n: u32| {
        let more = if n == 0 {
            String::new()
        } else {
            format!("-{n}")
        };
        let file = dir.join(format!("{SLUG}-report{more}.txt"));
        (!file.exists()).then_some(file)
    };
    let file = (0..1000).find_map(free).ok_or("too many reports there")?;
    std::fs::write(&file, all).map_err(text)?;
    Ok(file.display().to_string())
}

#[tauri::command]
async fn forget(app: State<'_, App>) -> Said<()> {
    let keys = app.keys().map_err(text)?;
    app.setup()
        .await
        .map_err(text)?
        .forget(&keys)
        .await
        .map_err(text)
}

/// While the user is on its page: a plugin on the Push that signs in gets the answer of the browser here. The
/// page hears each change as `sign-in`.
#[tauri::command]
async fn sign_ins(handle: AppHandle, app: State<'_, App>) -> Said<()> {
    let (host, keys) = (app.host(), app.keys().map_err(text)?);
    let see = move |now| {
        let now = match now {
            SignIn::None => json!({ "stage": "none" }),
            SignIn::Open { plugin, port } => {
                json!({ "stage": "open", "plugin": plugin, "port": port })
            }
            SignIn::Taken { plugin, port } => {
                json!({ "stage": "taken", "plugin": plugin, "port": port })
            }
        };
        let _ = handle.emit("sign-in", now);
    };
    let (end, mut ended) = async_runtime::channel(1);
    let run = async_runtime::spawn(async move {
        let waits = async {
            let link = Link::open(&host, 22, &keys).await?;
            forward(link, MANAGER, see).await
        };
        let _ = end.send(waits.await).await;
    });
    if let Some(old) = app.signs.lock().unwrap().replace(run) {
        old.abort();
    }
    // None: the user has left the page
    ended.recv().await.unwrap_or(Ok(())).map_err(text)
}

/// Nothing listens on this computer after it.
#[tauri::command]
fn stop_sign_ins(app: State<'_, App>) {
    if let Some(old) = app.signs.lock().unwrap().take() {
        old.abort();
    }
}

/// Opens a page in the browser, or the folder of the report. Only what we know.
#[tauri::command(async)]
fn show(handle: AppHandle, app: State<'_, App>, what: String) -> Said<()> {
    let to = match &*what {
        "push" => format!("http://{}:7701/", app.host()),
        "help" => HELP.into(),
        "app" => format!("{HOME}/releases/latest"),
        "downloads" => handle
            .path()
            .download_dir()
            .map_err(text)?
            .display()
            .to_string(),
        _ => return Err("not known".into()),
    };
    let program = match std::env::consts::OS {
        "macos" => "open",
        "windows" => "explorer",
        _ => "xdg-open",
    };
    Command::new(program)
        .arg(to)
        .spawn()
        .map(drop)
        .map_err(text)
}

/// The Windows setup starts us with this: an open app ends. Windows itself says we may not be closed.
const CLOSE: &str = "--close";

fn front(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

fn main() {
    tauri::Builder::default()
        // Opened a second time: show the window that is there. Two would work on one Push.
        .plugin(tauri_plugin_single_instance::init(|app, args, _| {
            if args.iter().any(|a| a == CLOSE) {
                app.exit(0) // work goes on, on the Push
            } else {
                front(app)
            }
        }))
        .invoke_handler(tauri::generate_handler![
            brand,
            newest,
            begin,
            trust,
            ask_code,
            answer,
            add_key,
            start,
            watch,
            report,
            forget,
            show,
            sign_ins,
            stop_sign_ins
        ])
        .setup(|app| {
            if std::env::args().any(|a| a == CLOSE) {
                std::process::exit(0) // none was open
            }
            let path = app.path();
            app.manage(App {
                keys: path.app_local_data_dir()?,
                release: path.resource_dir()?.join("release"),
                host: Mutex::new(HOST.into()),
                pairing: Mutex::new(None),
                signs: Mutex::new(None),
            });
            WebviewWindowBuilder::new(app, "main", WebviewUrl::default())
                .title(format!("{NAME} Installer"))
                .inner_size(720.0, 620.0)
                .min_inner_size(560.0, 500.0)
                .center()
                .build()?;
            front(app.handle()); // the Windows setup starts us behind its own window
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("no window");
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    #[test]
    fn newer() {
        let cases = [
            ("1.0.0", "1.0.0", 0),
            ("1.0.0", "0.2.1-alpha", 1),
            ("1.0.0-beta.2", "1.0.0", -1),
            ("1.0.0-beta.10", "1.0.0-beta.2", 1),
            ("1.10.0", "1.9.9", 1),
            ("1.0.0", "", 1),
        ];
        for (ours, there, want) in cases {
            assert_eq!(super::newer(ours, there), want, "{ours} {there}");
        }
    }

    #[test]
    fn a_newer_app() {
        let app = |tag: &str| {
            json!({ "tag_name": tag, "draft": false, "prerelease": false,
                "assets": [{ "name": "manifest.json" }, { "name": "Demo-Installer-1-Windows.exe" }] })
        };
        let with = |tag: &str, key: &str, value: Value| {
            let mut release = app(tag);
            release[key] = value;
            release
        };
        let list = json!([
            app("v1.9.0"),
            app("v1.10.1"),
            app("v1.10.0"),
            with("v3.0.0", "draft", true.into()),
            with("v3.0.1", "prerelease", true.into()),
            with("v3.0.2", "assets", json!([{ "name": "manifest.json" }])),
            with("v3.0.3", "assets", Value::Null),
            app("v3.0"),
            app("v3.0.4-beta.1"),
            app("v3.0.<b>5</b>"),
            app("v3.0.999999"),
            app("3.0.6"),
            json!({}),
            Value::Null,
        ]);
        let newest = |ours: &str| super::newer_in(&list, ours);
        assert_eq!(newest("1.1.1").as_deref(), Some("1.10.1"));
        assert_eq!(newest("1.10.1-beta.1").as_deref(), Some("1.10.1"));
        assert_eq!(newest("1.10.1"), None);
        assert_eq!(newest("2.0.0"), None);
        for odd in [json!([]), json!({ "message": "rate limit" }), Value::Null] {
            assert_eq!(super::newer_in(&odd, "1.0.0"), None);
        }
    }
}
