//! A store in a folder of its own, a plugin to install, and looks at what is there.

use super::*;

pub const VITAL: &str = "56535456697461766974616C00000000";
pub const SURGE: &str = "ABCDEF019182FAEB566D624153675854";
/// The program in a bundle.
pub const SO: &str = "Contents/x86_64-linux/a.so";
pub const ONE: &str = "Bass - One.vstpreset";
pub const TWO: &str = "Pad - Two.vstpreset";
/// Not ours and not root's, so that a missing owner shows.
pub const USER: u32 = 1234;

pub struct Shop {
    pub top: PathBuf,
    pub store: Option<Arc<Store>>,
    pub stop: Stop,
    pub link: Link,
    recipes: Vec<Recipe>,
    _go: Arc<std::os::fd::OwnedFd>,
    pub folder: Arc<Temp>,
}

impl std::ops::Deref for Shop {
    type Target = Arc<Store>;

    fn deref(&self) -> &Arc<Store> {
        self.store.as_ref().unwrap()
    }
}

/// name of a file, what is in it
pub type Files<'a> = &'a [(&'a str, &'a str)];

/// recipe: two bundles, one set inside, one with its own address.
pub fn recipe() -> Recipe {
    let presets = |name: &str, url: &str, size| Presets {
        name: name.into(),
        from: "**".into(),
        url: url.into(),
        size,
        ..Presets::default()
    };
    Recipe {
        id: "vital".into(),
        name: "Vital".into(),
        kind: "synth".into(),
        homepage: "https://vital.audio".into(),
        package: Package {
            url: "https://a.example/x.zip".into(),
            version: "1".into(),
            size: 100,
            bundles: vec!["lib/Vital.vst3".into(), "lib/Vital FX.vst3".into()],
            class_ids: vec![VITAL.into()],
            ..Package::default()
        },
        presets: vec![
            presets("Factory", "", 0),
            presets("muted.io", "https://b.example/y.zip", 20),
        ],
    }
}

/// A restart without an error.
#[derive(Debug, Default, PartialEq)]
pub struct Went {
    pub notes: Vec<String>,
    pub newest: Vec<String>,
}

pub fn no_sync() -> Arc<Steps> {
    Arc::new(steps::tests::watched(|_, _| Ok(())))
}

/// All below it, by name. A folder ends with "/", a link has its target.
pub fn tree(folder: impl AsRef<Path>) -> Vec<String> {
    fn add(folder: &Path, at: &str, all: &mut Vec<String>) {
        let Ok(names) = fs::read_dir(folder) else {
            return;
        };
        for e in names {
            let e = e.unwrap();
            let name = format!("{at}{}", e.file_name().display());
            all.push(name.clone());
            if e.file_type().unwrap().is_dir() {
                add(&e.path(), &format!("{name}/"), all);
            }
        }
    }
    let mut all = Vec::new();
    add(folder.as_ref(), "", &mut all);
    all.sort();
    all
}

impl Shop {
    pub fn new() -> Shop {
        Shop::with(vec![recipe()])
    }

    pub fn with(recipes: Vec<Recipe>) -> Shop {
        let folder = Temp::new();
        let top = fs::canonicalize(&folder.0).unwrap();
        let (link, go) = Link::for_tests();
        for name in ["vst3", "library"] {
            fs::create_dir(top.join(name)).unwrap();
        }
        let mut sh = Shop {
            top,
            store: None,
            stop: Stop::default(),
            link,
            recipes,
            _go: Arc::new(go),
            folder: Arc::new(folder),
        };
        sh.open_with(no_sync());
        fs::create_dir(sh.dir("tmp")).unwrap();
        sh
    }

    /// The same shop with this store, which ends with it.
    pub fn part(&self, store: Arc<Store>) -> Shop {
        Shop {
            top: self.top.clone(),
            store: Some(store),
            stop: self.stop.clone(),
            link: self.link.clone(),
            recipes: Vec::new(),
            _go: self._go.clone(),
            folder: self.folder.clone(),
        }
    }

    pub fn paths(&self) -> Paths {
        let at = |name: &str| self.top.join(name);
        Paths {
            dir: at("p"),
            vst3: at("vst3"),
            library: at("library"),
            configs: at("configs"),
            database: at("db"),
            folders: at("folders.json"),
            racks: at("racks"),
            push_display: at("display"),
            backup: at("backup"),
            marker: at("p/live-stopped"),
        }
    }

    /// Push Manager starts again. The old store must have ended.
    pub fn open_with(&mut self, steps: Arc<Steps>) {
        self.store = None;
        let user = Owner {
            uid: USER,
            gid: USER,
            setgid: false,
        };
        let (paths, recipes) = (self.paths(), self.recipes.clone());
        let store = Store::open_for(user, &paths, recipes, &self.link, steps);
        self.store = Some(store.unwrap());
    }

    /// The next start.
    #[track_caller]
    pub fn start(&mut self) -> Vec<String> {
        self.open_with(no_sync());
        let first = self.fill_empty();
        let second = self.clean_up();
        assert_eq!((first.error, second.error), Default::default());
        [first.notes, second.notes].concat()
    }

    pub fn dir(&self, name: &str) -> PathBuf {
        self.top.join("p").join(name)
    }

    /// The program of a bundle in the plugin folder.
    pub fn so(&self, bundle: &str) -> PathBuf {
        self.top.join("vst3").join(bundle).join(SO)
    }

    pub fn staged_so(&self, bundle: &str) -> PathBuf {
        self.dir("staged").join(bundle).join(SO)
    }

    pub fn vst3(&self, name: &str) -> String {
        text(&self.top.join("vst3").join(name))
    }

    pub fn in_staged(&self, name: &str) -> String {
        text(&self.dir("staged").join(name))
    }

    pub fn preset(&self, name: &str) -> PathBuf {
        self.preset_root().join(name)
    }

    pub fn put(&self, path: impl AsRef<Path>, data: &str) -> PathBuf {
        let path = path.as_ref();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, data).unwrap();
        path.into()
    }

    pub fn remove(&self, path: impl AsRef<Path>) {
        fs::remove_dir_all(path).unwrap();
    }

    pub fn new_job(&self) -> Job {
        self.try_job().unwrap()
    }

    pub fn try_job(&self) -> Result<Job, String> {
        let dir = self.new_folder("job")?;
        let report = Box::new(|_: &str, _, _| {});
        Ok(Job::new(dir, self.stop.clone(), report))
    }

    /// A folder of a job with these preset files.
    pub fn files(&self, job: &Job, files: Files) -> PathBuf {
        let folder = job.path(&job.work, "out");
        fs::create_dir(&folder).unwrap();
        for (name, data) in files {
            self.put(folder.join(name), data);
        }
        folder
    }

    /// Adds a set of the user with these files, named without the ending.
    #[track_caller]
    pub fn add(&self, plugin: &str, name: &str, files: &[&str]) -> Pack {
        self.try_add(plugin, name, files).unwrap()
    }

    pub fn try_add(&self, plugin: &str, name: &str, files: &[&str]) -> Result<Pack, String> {
        let job = self.new_job();
        let files: Vec<_> = files
            .iter()
            .map(|name| (format!("{name}.vstpreset"), format!("data of {name}")))
            .collect();
        let files: Vec<_> = files.iter().map(|(a, b)| (&a[..], &b[..])).collect();
        let p = Pack {
            plugin: plugin.into(),
            class_id: VITAL.into(),
            name: name.into(),
            source: "user".into(),
            same: 1,
            ..Pack::default()
        };
        let from = self.files(&job, &files);
        let done = self.add_pack(&job, p, &from);
        self.drop_folder(&job.dir);
        done.map(|(p, _)| p)
    }

    /// As Install and Add do it: files that the User Library has count as `same`.
    #[track_caller]
    pub fn set(&self, job: &Job, name: &str, source: &str, files: Files) -> (Pack, Undo) {
        let (p, from) = self.sorted(job, name, source, files);
        self.add_pack(job, p, &from).unwrap()
    }

    pub fn sorted(&self, job: &Job, name: &str, source: &str, files: Files) -> (Pack, PathBuf) {
        let library = self.top.join("library");
        let known = tree(&library).into_iter().rev().filter_map(|path| {
            let path = library.join(path);
            Some((fs::read_to_string(&path).ok()?, text(&path)))
        });
        let known: BTreeMap<_, _> = known.collect();
        let mut p = Pack {
            plugin: "Vital".into(),
            class_id: VITAL.into(),
            name: name.into(),
            source: source.into(),
            ..Pack::default()
        };
        let mut new = Vec::new();
        for (name, data) in files {
            match known.get(*data) {
                Some(path) => {
                    p.same += 1;
                    p.shares.push(path.clone());
                }
                None => new.push((*name, *data)),
            }
        }
        (p, self.files(job, &new))
    }

    #[track_caller]
    pub fn add_files(&self, name: &str, files: Files) -> Pack {
        let job = self.new_job();
        let p = self.set(&job, name, "user", files).0;
        self.drop_folder(&job.dir);
        p
    }

    /// Bundles in a folder of the job: name, what is in its program.
    pub fn bundles(&self, job: &Job, bundles: Files) -> Vec<PathBuf> {
        let folder = job.path(&job.work, "unpacked");
        let make = |(name, data): &(&str, &str)| {
            let bundle = folder.join(name);
            self.put(bundle.join(SO), data);
            bundle
        };
        bundles.iter().map(make).collect()
    }

    /// Puts bundles in.
    pub fn place_as(&self, job: &Job, p: Plugin, bundles: Files) -> Result<Undo, String> {
        let from = self.bundles(job, bundles);
        self.place(job, p, &from)
    }

    pub fn vital(&self, version: &str, bundles: Files) -> Plugin {
        let last = bundles.last().unwrap().0;
        Plugin {
            id: "vital".into(),
            name: "Vital".into(),
            version: version.into(),
            classes: [(VITAL.into(), last.into())].into(),
            ..Plugin::default()
        }
    }

    /// A version of the plugin of the recipe, without sets.
    #[track_caller]
    pub fn install_bare(&self, version: &str, bundles: Files) {
        let job = self.new_job();
        let done = self.place_as(&job, self.vital(version, bundles), bundles);
        done.map(drop).unwrap();
        self.drop_folder(&job.dir);
    }

    #[track_caller]
    pub fn factory(&self) {
        self.set_of_recipe("Factory", &[(ONE, "preset 1")]);
    }

    #[track_caller]
    pub fn set_of_recipe(&self, name: &str, files: Files) {
        let job = self.new_job();
        let _ = self.set(&job, name, "recipe", files);
        self.drop_folder(&job.dir);
    }

    /// Version 1 with both sets, those that are not there.
    #[track_caller]
    pub fn install(&self) {
        self.install_bare("1", FIRST);
        self.factory();
        self.set_of_recipe("muted.io", &[(TWO, "preset 2")]);
    }

    /// Any other plugin, as Add does it.
    #[track_caller]
    pub fn add_plugin(&self, name: &str, data: &str) {
        let (job, bundle) = (self.new_job(), format!("{name}.vst3"));
        let p = Plugin {
            id: format!("user-{}", name.to_lowercase()),
            name: name.into(),
            ..Plugin::default()
        };
        self.place_as(&job, p, &[(&bundle, data)])
            .map(drop)
            .unwrap();
        self.drop_folder(&job.dir);
    }

    /// A restart of Live, up to its start.
    pub fn restart(&self) -> Applied {
        let steady = self.hold(Duration::from_secs(5)).unwrap();
        steady.apply(Instant::now() + Duration::from_secs(60))
    }

    #[track_caller]
    pub fn restarted(&self) -> Went {
        let done = self.restart();
        assert_eq!(done.error, "");
        Went {
            notes: done.notes,
            newest: done.newest,
        }
    }

    #[track_caller]
    pub fn tidied(&self) {
        assert_eq!(self.tidy().error, "");
    }

    #[track_caller]
    pub fn cleaned(&self) -> Vec<String> {
        let done = self.clean_up();
        assert_eq!(done.error, "");
        done.notes
    }

    #[track_caller]
    pub fn state(&self) -> State {
        self.load().unwrap()
    }

    #[track_caller]
    pub fn write(&self, state: &State) {
        self.save(state).unwrap();
    }

    /// "": it is not in the state.
    #[track_caller]
    pub fn want_phase(&self, id: &str, phase: &str) -> Plugin {
        let state = self.state();
        let p = state.plugins.iter().find(|p| p.id == id).cloned();
        let p = p.unwrap_or_default();
        assert_eq!(p.phase, phase, "{id}: {state:?}");
        p
    }

    /// `p` has exactly these, in the plugin folder, with the hash of what is there.
    #[track_caller]
    pub fn want_bundles(&self, p: &Plugin, names: &[&str]) {
        let there = names.iter().map(|name| {
            let path = self.vst3(name);
            (path.clone(), hash_at(path).unwrap())
        });
        assert_eq!(p.bundles, there.collect());
    }

    #[track_caller]
    pub fn want_file(&self, path: impl AsRef<Path>, data: &str) {
        let got = fs::read_to_string(&path).unwrap_or("-".into());
        assert_eq!(got, data, "{}", path.as_ref().display());
    }

    #[track_caller]
    pub fn want_presets(&self, want: &[&str]) {
        assert_eq!(tree(self.preset_root()), want);
    }

    /// No leftovers of a job.
    #[track_caller]
    pub fn clean(&self) {
        assert_eq!(tree(self.dir("tmp")), [""; 0]);
    }

    /// Nothing is in place, nothing in the state.
    #[track_caller]
    pub fn nothing(&self) {
        self.clean();
        assert_eq!(tree(self.top.join("vst3")), [""; 0]);
        assert_eq!(tree(self.dir("staged")), [""; 0]);
        assert_eq!(self.state(), State::default());
        self.want_presets(&[]);
    }

    #[track_caller]
    pub fn remove_set(&self, name: &str) {
        assert_eq!(self.remove_pack("Vital", name), Ok(Some(0)), "{name}");
    }

    /// The set has these files of its own, whole, and counts `same` more.
    #[track_caller]
    pub fn want_pack(&self, name: &str, source: &str, same: u64, files: &[&str]) {
        let state = self.state();
        let i = state.pack("Vital", name);
        let p = &state.packs[i.unwrap_or_else(|| panic!("no set {name}: {state:?}"))];
        for (path, hash) in &p.files {
            assert_eq!(hash_of(&fs::read_to_string(path).unwrap()), *hash, "{path}");
        }
        let own = files
            .iter()
            .map(|name| text(&self.preset("Vital").join(name)));
        let own: Vec<_> = own.collect();
        let got: Vec<_> = p.files.keys().cloned().collect();
        assert_eq!((&p.source[..], p.same, got), (source, same, own), "{name}");
    }
}

pub const FIRST: Files = &[("Vital.vst3", "one"), ("Vital FX.vst3", "fx")];
pub const SECOND: Files = &[("Vital.vst3", "two"), ("Vital FX.vst3", "fx2")];
/// Only one bundle.
pub const LONE: Files = &[("Vital.vst3", "one")];

pub fn hash_at(path: impl AsRef<Path>) -> Done<String> {
    let path = path.as_ref();
    let folder = top(path.parent().unwrap())?;
    disk::hash_tree(&folder, path.file_name().unwrap(), Clock(None))
}

#[track_caller]
pub fn want_err<T>(done: Result<T, String>, word: &str) {
    match done {
        Ok(_) => panic!("no error, want {word:?}"),
        Err(e) => assert!(e.contains(word), "{e:?}, want {word:?}"),
    }
}

pub fn pending(plugin: &str, name: &str, folder: &str) -> Pending {
    Pending {
        plugin: plugin.into(),
        name: name.into(),
        folder: folder.into(),
    }
}
