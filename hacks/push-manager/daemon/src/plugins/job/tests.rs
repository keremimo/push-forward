//! What a job needs, to play with: files to download, a helper, a look into bundles. The helper is the
//! real one, but for `try`. And tests of what install and add share.

use super::super::helper::{Helper, Python, Source};
use super::super::recipe::{Package, Presets, Recipe};
use super::super::store::tests::shop::{SO, SURGE, Shop, VITAL};
use super::*;
use crate::helpers::Class;
use crate::run::{Run, User};
use flate2::Crc;
use rustix::process::{getegid, geteuid};
use sha2::{Digest, Sha256};
use std::io::{self, Read};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

pub const PRESET1: &str = r#"{"preset_style": "Bass", "settings": {"volume": 1}}"#;
pub const PRESET2: &str = r#"{"preset_style": "Pad", "settings": {"volume": 2}}"#;

pub type Say<T> = Result<T, String>;
pub type Looks = Arc<dyn Fn(&Path) -> Say<Info> + Send + Sync>;
/// None: the real helper does it.
type Helps = Arc<dyn Fn(&[&OsStr]) -> Option<Say<Vec<u8>>> + Send + Sync>;
type Opens = Arc<dyn Fn(&str, &Stop) -> io::Result<Box<dyn Read>> + Send + Sync>;

pub struct Bench {
    pub shop: Shop,
    pub files: Arc<Mutex<HashMap<String, Vec<u8>>>>,
    /// downloads
    pub hits: Arc<AtomicU32>,
    /// bundles that were looked into
    pub checks: Arc<Mutex<Vec<PathBuf>>>,
    pub looks: Looks,
    pub helps: Helps,
    pub opens: Option<Opens>,
    pub limits: Limits,
    /// hears of each step
    pub on: Arc<dyn Fn(&str) + Send + Sync>,
}

impl std::ops::Deref for Bench {
    type Target = Shop;

    fn deref(&self) -> &Shop {
        &self.shop
    }
}

pub fn classes(all: &[&str]) -> Info {
    let class = |uid: &&str| Class {
        uid: (*uid).into(),
        ..Class::default()
    };
    Info {
        classes: all.iter().map(class).collect(),
        ..Info::default()
    }
}

pub fn sum(data: &[u8]) -> String {
    let sum = Sha256::digest(data);
    sum.iter().map(|b| format!("{b:02x}")).collect()
}

/// name, what is in it. Nothing is packed.
pub fn zipped(files: &[(&str, &[u8])]) -> Vec<u8> {
    let (mut all, mut list) = (Vec::new(), Vec::new());
    for (name, data) in files {
        let mut crc = Crc::new();
        crc.update(data);
        let mut head = Vec::new();
        head.extend(20u16.to_le_bytes());
        head.extend([0; 4]); // flags, stored
        head.extend([0, 0, 0x21, 0]); // time, 1980-01-01
        head.extend(crc.sum().to_le_bytes());
        head.extend((data.len() as u32).to_le_bytes());
        head.extend((data.len() as u32).to_le_bytes());
        head.extend((name.len() as u16).to_le_bytes());
        head.extend([0; 2]);
        list.extend(b"PK\x01\x02\x14\x00");
        list.extend(&head);
        list.extend([0; 10]);
        list.extend((all.len() as u32).to_le_bytes());
        list.extend(name.as_bytes());
        all.extend(b"PK\x03\x04");
        all.extend(&head);
        all.extend(name.as_bytes());
        all.extend(*data);
    }
    let (at, n) = (all.len() as u32, files.len() as u16);
    all.extend(&list);
    all.extend(b"PK\x05\x06\0\0\0\0");
    all.extend(n.to_le_bytes());
    all.extend(n.to_le_bytes());
    all.extend((list.len() as u32).to_le_bytes());
    all.extend(at.to_le_bytes());
    all.extend([0; 2]);
    all
}

pub fn as_me() -> User {
    User {
        name: "root".into(),
        uid: geteuid().as_raw(),
        gid: getegid().as_raw(),
        home: "/tmp".into(),
    }
}

struct Helped(Python, Helps);

impl Helper for Helped {
    fn run(&self, args: &[&OsStr]) -> Say<Vec<u8>> {
        (self.1)(args).unwrap_or_else(|| self.0.run(args))
    }
}

struct Looked(Looks, Arc<Mutex<Vec<PathBuf>>>);

impl Check for Looked {
    fn info(&self, bundle: &Path) -> Say<Info> {
        self.1.lock().unwrap().push(bundle.into());
        (self.0)(bundle)
    }
}

struct Served(Opens);

impl Source for Served {
    fn open(&self, url: &str, _: u64, stop: &Stop) -> io::Result<Box<dyn Read>> {
        (self.0)(url, stop)
    }
}

/// `try` finds all good.
pub fn tries(args: &[&OsStr]) -> Option<Say<Vec<u8>>> {
    if args[0] != "try" {
        return None;
    }
    assert!(exists(args[1]), "{args:?}");
    Some(Ok(br#"{"ok": 1, "bad": []}"#.to_vec()))
}

/// A helper that is quick. It does what the real one does with the files of `recipe`.
pub fn quick(args: &[&OsStr]) -> Option<Say<Vec<u8>>> {
    let write = |path: PathBuf, data: &str| {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, data).unwrap();
    };
    let said = match args[0].to_str().unwrap() {
        "unpack" => {
            for name in ["Vital", "Vital FX"] {
                let bundle = Path::new(args[2]).join(format!("lib/{name}.vst3"));
                write(bundle.join(SO), name);
            }
            r#"{"files": 2, "bytes": 5}"#.into()
        }
        "digests" => r#"{"digests": {}}"#.into(),
        "convert" => {
            // each set has another preset
            let n = args[2].to_str().unwrap().rsplit('-').next().unwrap();
            let file = Path::new(args[2])
                .join(VITAL)
                .join(format!("{n}.vstpreset"));
            write(file.clone(), n);
            format!(r#"{{"made": [{{"file": {file:?}, "class_id": "{VITAL}"}}]}}"#)
        }
        "originals" => "{}".into(),
        "try" => r#"{"bad": []}"#.into(),
        "scan" => {
            let bundle = Path::new(args[1]).join("lib/Vital.vst3");
            format!(r#"{{"bundles": [{{"path": {bundle:?}, "system": "linux"}}], "presets": 1}}"#)
        }
        other => panic!("{other}"),
    };
    Some(Ok(said.into_bytes()))
}

impl Bench {
    pub fn new() -> Bench {
        let own = |id: &str, name: &str, class: &str| Recipe {
            id: id.into(),
            name: name.into(),
            package: Package {
                class_ids: vec![class.into()],
                ..Package::default()
            },
            ..Recipe::default()
        };
        let recipes = vec![
            own("vital", "Vital", VITAL),
            own("surge", "Surge XT", SURGE),
        ];
        Bench {
            shop: Shop::with(recipes),
            files: Arc::default(),
            hits: Arc::default(),
            checks: Arc::default(),
            looks: Arc::new(|bundle| match exists(bundle.join(SO)) {
                true => Ok(classes(&[VITAL])),
                false => Err("no such file".into()),
            }),
            helps: Arc::new(tries),
            opens: None,
            limits: LIMITS,
            on: Arc::new(|_| {}),
        }
    }

    pub fn serve(&self, url: &str, data: Vec<u8>) -> (String, String, u64) {
        let (hash, size) = (sum(&data), data.len() as u64);
        self.files.lock().unwrap().insert(url.into(), data);
        (url.into(), hash, size)
    }

    /// Two bundles, one set inside, one with its own address.
    pub fn recipe(&self) -> Recipe {
        let fx = format!("lib/Vital FX.vst3/{SO}");
        let one = format!("lib/Vital.vst3/{SO}");
        let package = zipped(&[
            (&one, b"one"),
            (&fx, b"fx"),
            ("share/Bass/One.vital", PRESET1.as_bytes()),
            ("bin/Vital", b"not needed"),
        ]);
        let bank = zipped(&[("Two.vital", PRESET2.as_bytes())]);
        let muted = zipped(&[("m/a.vitalbank", &bank), ("m/README", b"x")]);
        let (url, sha256, size) = self.serve("https://a.example/vital.zip", package);
        let factory = Presets {
            name: "Factory".into(),
            from: "share/**".into(),
            ..Presets::default()
        };
        let package = Package {
            url,
            sha256,
            size,
            version: "1".into(),
            bundles: vec!["lib/Vital.vst3".into(), "lib/Vital FX.vst3".into()],
            class_ids: vec![VITAL.into()],
            ..Package::default()
        };
        let (url, sha256, size) = self.serve("https://b.example/muted.zip", muted);
        let muted = Presets {
            name: "muted.io".into(),
            from: "**/*.vitalbank".into(),
            url,
            sha256,
            size,
        };
        Recipe {
            id: "vital".into(),
            name: "Vital".into(),
            kind: "synth".into(),
            package,
            presets: vec![factory, muted],
            ..Recipe::default()
        }
    }

    pub fn tools(&self, stop: &Stop) -> Tools {
        let mut run = Run::helper(Duration::from_secs(60));
        run.user = Some(as_me());
        run.stop = stop.clone();
        let dir = self.dir("");
        let (files, hits) = (self.files.clone(), self.hits.clone());
        let serves: Opens = Arc::new(move |url, _| {
            hits.fetch_add(1, Ordering::Relaxed);
            let data = files.lock().unwrap().get(url).cloned();
            let data = data.ok_or_else(|| io::Error::other("the server answered 404 Not Found"))?;
            Ok(Box::new(io::Cursor::new(data)) as _)
        });
        Tools {
            helper: Box::new(Helped(Python { dir, run }, self.helps.clone())),
            check: Box::new(Looked(self.looks.clone(), self.checks.clone())),
            source: Box::new(Served(self.opens.clone().unwrap_or(serves))),
        }
    }

    pub fn order(&self, stop: &Stop) -> Order<'_> {
        let on = self.on.clone();
        Order {
            store: &self.shop,
            tools: self.tools(stop),
            stop: stop.clone(),
            report: Box::new(move |step, _, _| on(step)),
            limits: self.limits,
        }
    }

    /// From now on: stops the job when this step begins.
    pub fn stops_at(&mut self, step: &'static str) -> Stop {
        let stop = Stop::default();
        let ends = stop.clone();
        self.on = Arc::new(move |now| {
            if now == step {
                ends.stop();
            }
        });
        stop
    }
}

pub fn did(plugins: &[&str], packs: &[&str], notes: &[&str]) -> Did {
    let all = |names: &[&str]| names.iter().map(|name| (*name).to_owned()).collect();
    Did {
        plugins: all(plugins),
        packs: all(packs),
        notes: all(notes),
    }
}

pub fn notes(all: &[&str]) -> Did {
    did(&[], &[], all)
}

#[test]
fn a_panic_takes_all_back() {
    let bench = Bench::new();
    let taken = Arc::new(Mutex::new(Vec::new()));
    let say = taken.clone();
    let done = run(bench.order(&Stop::default()), None, |work| {
        for n in 1..=2 {
            let say = say.clone();
            work.undos.push(Undo::new(move || {
                say.lock().unwrap().push(n);
                if n == 1 {
                    Err("one\ntwo".into())
                } else {
                    Ok(())
                }
            }));
        }
        panic!("boom")
    });
    let e = done.unwrap_err();
    assert_eq!(
        e,
        "panic: boom (not all of it could be taken back: one; two)"
    );
    assert_eq!(*taken.lock().unwrap(), [2, 1]);
    bench.clean();
}

/// Stopped after the last step, but before it was done: it is taken back.
#[test]
fn a_stop_in_the_last_moment_counts() {
    let bench = Bench::new();
    let stop = Stop::default();
    let done = run(bench.order(&stop), None, |work| {
        work.undos.push(Undo::new(|| Ok(())));
        stop.stop();
        Ok(())
    });
    assert_eq!(done, Err("The job was stopped.".into()));
}
