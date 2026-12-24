use super::*;
use crate::tests::go::Folder as Temp;
use std::io::Read;
use std::os::unix::fs::{MetadataExt, PermissionsExt, chown, symlink};
use std::os::unix::net::UnixListener;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

/// Roots music, other and media (one drive, "stick"), and a folder outside with a secret.
pub struct Box {
    pub top: Temp,
    pub roots: Roots,
}

impl Box {
    pub fn new() -> Box {
        let top = Temp::new();
        let at = |p: &str| top.0.join(p);
        let roots = Roots {
            allowed: vec![at("data/music"), at("other"), at("media")],
            files: at("data"),
            media: at("media"),
        };
        let b = Box { top, roots };
        b.write("data/music/a.txt", "a");
        b.write("data/music/set/kick.wav", "kick");
        b.write("data/private.txt", "private");
        b.write("other/o.txt", "o");
        b.write("media/stick/song/s.wav", "s");
        b.write("outside/secret", "secret");
        b.write("outside/folder/deep", "deep");
        b
    }

    pub fn at(&self, p: &str) -> PathBuf {
        self.top.0.join(p)
    }

    pub fn write(&self, p: &str, text: &str) {
        fs::create_dir_all(self.at(p).parent().unwrap()).unwrap();
        fs::write(self.at(p), text).unwrap();
    }

    pub fn link(&self, to: impl AsRef<Path>, p: &str) {
        symlink(to, self.at(p)).unwrap();
    }

    #[track_caller]
    pub fn has(&self, p: &str, want: &str) {
        let got = fs::read_to_string(self.at(p)).unwrap_or("-".into());
        assert_eq!(got, want, "{p}");
    }

    /// Nothing outside changed.
    #[track_caller]
    pub fn same(&self) {
        self.has("outside/secret", "secret");
        self.has("outside/folder/deep", "deep");
        self.has("data/private.txt", "private");
        assert_eq!(fs::read_dir(self.at("outside")).unwrap().count(), 2);
        assert_eq!(fs::read_dir(self.at("outside/folder")).unwrap().count(), 1);
    }

    fn folder(&self, p: &str) -> Folder {
        open_below(Path::new("/"), &fs::canonicalize(self.at(p)).unwrap()).unwrap()
    }

    fn ask(&self, p: &str) -> Result<Asked<'_>, Refused> {
        self.roots.ask(self.at(p).as_os_str(), false)
    }

    /// Text of the file, or status and text.
    fn read(&self, p: &str, advanced: bool) -> Result<String, (u16, String)> {
        let read = || {
            let place = self
                .roots
                .ask(self.at(p).as_os_str(), advanced)?
                .to_read()?;
            place.want_folder()?;
            place.folder.plain(&place.name)
        };
        let mut text = String::new();
        read().map_err(said)?.read_to_string(&mut text).unwrap();
        Ok(text)
    }

    /// Where a new file goes: its real folder and what is missing.
    fn make(&self, p: &str) -> Result<(String, usize), (u16, String)> {
        let place = self.ask(p).and_then(|a| a.to_write()).map_err(said)?;
        let inside = place.real.strip_prefix(&self.top.0).unwrap();
        Ok((inside.to_str().unwrap().into(), place.missing.len()))
    }

    fn remove(&self, p: &str) -> Result<(), (u16, String)> {
        let remove = || {
            let place = self.ask(p)?.to_write()?;
            place.may_go("delete")?;
            place.want_folder()?;
            place.folder.remove_tree(&place.name)
        };
        remove().map_err(said)
    }
}

fn said(r: Refused) -> (u16, String) {
    (r.status.as_u16(), r.text)
}

fn out<T>() -> Result<T, (u16, String)> {
    Err((403, LINK_OUT.into()))
}

fn owner(uid: u32, gid: u32) -> Owner {
    Owner {
        uid,
        gid,
        setgid: false,
    }
}

#[test]
fn paths_are_cleaned_as_in_go() {
    for (path, want) in [
        ("", "."),
        (".", "."),
        ("/", "/"),
        ("//a//b/", "/a/b"),
        ("/a/./b/../c", "/a/c"),
        ("/../a", "/a"),
        ("/a/../../..", "/"),
        ("a/../..", ".."),
        ("../../a", "../../a"),
        ("/a/..b/...", "/a/..b/..."),
        ("a.wav/", "a.wav"),
    ] {
        assert_eq!(clean(OsStr::new(path)).as_os_str(), want, "{path}");
    }
    let folder = Path::new("/a/b");
    for (more, want) in [
        ("c/d", "/a/b/c/d"),
        ("..", "/a"),
        ("/", "/a/b"),
        ("/etc", "/a/b/etc"),
    ] {
        assert_eq!(join(folder, OsStr::new(more)).as_os_str(), want, "{more}");
    }
}

#[test]
fn text_outside_the_roots_is_refused() {
    let b = Box::new();
    for p in [
        "data",
        "data/musical",
        "data/music/../private.txt",
        "outside",
        "",
    ] {
        let (status, text) = b.ask(p).map(|_| ()).map_err(said).unwrap_err();
        assert_eq!(status, 500);
        let want = "path not allowed: ";
        assert!(text.starts_with(want) && text.ends_with(" (must be under an allowed root)"));
    }
    for p in ["a.txt", "", ".", ".."] {
        assert!(b.roots.ask(OsStr::new(p), true).is_err(), "{p}");
    }
    for p in [
        "data/music/..x",
        "data/music/...",
        "data/music/set/../a.txt",
        "other/",
    ] {
        assert!(b.ask(p).is_ok(), "{p}"); // F6
    }
    // advanced: all of data, but no more, and only to read
    assert_eq!(b.read("data/private.txt", true).unwrap(), "private");
    assert_eq!(b.read("outside/secret", true).unwrap_err().0, 500);
}

#[test]
fn a_link_out_is_refused() {
    let b = Box::new();
    b.link(b.at("outside"), "data/music/out");
    b.link("../../outside", "data/music/rel");
    b.link(b.at("outside/secret"), "data/music/file");
    b.link(b.at("data"), "data/music/up");
    b.link("/proc/self/root", "data/music/magic");
    for advanced in [false, true] {
        for p in [
            "out/secret",
            "rel/secret",
            "rel",
            "out/folder/deep",
            "out/none",
            "file",
        ] {
            assert_eq!(b.read(&format!("data/music/{p}"), advanced), out(), "{p}");
        }
        assert_eq!(b.read("data/music/magic/etc/passwd", advanced), out());
    }
    // to the rest of data: only advanced
    assert_eq!(b.read("data/music/up/private.txt", false), out());
    assert_eq!(
        b.read("data/music/up/private.txt", true).unwrap(),
        "private"
    );
    let up = b.at("data/music/up/private.txt");
    let up = b.roots.ask(up.as_os_str(), true).unwrap();
    assert_eq!(up.to_read_in_roots().map(|_| ()).map_err(said), out());
    for p in ["out/new", "out/folder/a/b", "rel/secret", "up/private.txt"] {
        assert_eq!(b.make(&format!("data/music/{p}")), out(), "{p}");
        assert_eq!(b.remove(&format!("data/music/{p}")), out(), "{p}");
    }
    b.same();
}

#[test]
fn links_between_roots_work() {
    let b = Box::new();
    b.link(b.at("other"), "data/music/l");
    b.link("../media/stick", "other/stick");
    b.link("a.txt", "data/music/a2");
    assert_eq!(b.read("data/music/l/o.txt", false).unwrap(), "o");
    assert_eq!(b.read("data/music/l/stick/song/s.wav", false).unwrap(), "s");
    assert_eq!(b.read("data/music/a2", false).unwrap(), "a");
    let want = ("media/stick/song/new/x".into(), 1);
    assert_eq!(b.make("data/music/l/stick/song/new/x").unwrap(), want);
    // the name itself is not followed
    assert_eq!(
        b.make("data/music/a2").unwrap(),
        ("data/music/a2".into(), 0)
    );
}

#[test]
fn a_root_can_be_a_link() {
    let mut b = Box::new();
    b.link("other", "root");
    b.roots.allowed = vec![b.at("root")];
    assert_eq!(b.read("root/o.txt", false).unwrap(), "o");
    assert_eq!(b.make("root").unwrap(), ("other".into(), 0));
    assert_eq!(b.remove("root").unwrap_err().0, 500);
    // one root in another, through a link: its real name is protected too
    b.link("music/set", "data/inner");
    b.roots.allowed = vec![b.at("data/inner"), b.at("data/music")];
    assert_eq!(b.remove("data/music/set").unwrap_err().0, 500);
    b.has("data/music/set/kick.wav", "kick");
    b.has("other/o.txt", "o");
}

#[test]
fn what_is_not_there() {
    let mut b = Box::new();
    b.roots.allowed.insert(0, b.at("gone/root"));
    b.link(b.at("gone/root/x"), "data/music/later");
    b.link(b.at("outside/none"), "data/music/broken-out");
    b.link(b.at("data/music/none"), "data/music/broken");
    b.link("loop", "data/music/loop");
    for p in [
        "gone/root",
        "gone/root/x/y",
        "data/music/later",
        "data/music/none",
        "data/music/none/x",
    ] {
        assert_eq!(
            b.read(p, false).unwrap_err(),
            (404, "not found".into()),
            "{p}"
        );
    }
    for p in ["broken", "broken-out", "broken-out/x"] {
        assert_eq!(
            b.read(&format!("data/music/{p}"), false).unwrap_err().0,
            404,
            "{p}"
        );
    }
    assert_eq!(b.read("data/music/loop", false).unwrap_err().0, 500);
    let not_a_folder = (500, "a.txt: Not a directory".into());
    assert_eq!(b.make("data/music/a.txt/x/y").unwrap_err().0, 500);
    assert_eq!(b.make("data/music/a.txt/x").unwrap_err(), not_a_folder);
    let long = format!("data/music/{}", "n".repeat(256));
    let (status, text) = b.make(&format!("{long}/x")).unwrap_err();
    assert_eq!(
        (status, text.ends_with(": File name too long")),
        (500, true)
    );
    let zero = b.at("data/music").join(OsStr::from_bytes(b"a\0b"));
    let place = b.roots.ask(zero.as_os_str(), false).unwrap().to_read();
    let said = place.map(|_| ()).map_err(said).unwrap_err();
    assert_eq!(said, (500, "a b: Invalid argument".into()));
}

#[test]
fn only_plain_files_are_read() {
    let b = Box::new();
    rustix::fs::mknodat(CWD, b.at("data/music/pipe"), FileType::Fifo, Mode::RWXU, 0).unwrap();
    let _socket = UnixListener::bind(b.at("data/music/socket")).unwrap();
    b.link("pipe", "data/music/to-pipe");
    for p in ["pipe", "socket", "set", "to-pipe", ""] {
        let got = b.read(&format!("data/music/{p}"), false);
        assert_eq!(got, Err((403, NOT_PLAIN.into())), "{p}");
    }
}

#[test]
fn roots_and_drives_stay() {
    let mut b = Box::new();
    fs::create_dir(b.at("media/empty")).unwrap();
    b.link(b.at("media"), "data/music/drives");
    b.link("stick", "media/link");
    b.write("data/music/up/root/x", "x");
    b.roots.allowed.push(b.at("data/music/up/root"));
    for p in [
        "data/music",
        "other",
        "media",
        "media/stick",
        "media/empty",
        "media/none",
        "media/link",
        "media/x/../stick",
        "data/music/drives/stick",
        "data/music/up",
        "data/music/up/root",
    ] {
        let want = "cannot delete an allowed root directory or a drive";
        assert_eq!(b.remove(p), Err((500, want.into())), "{p}");
    }
    b.has("media/stick/song/s.wav", "s");
    b.has("data/music/up/root/x", "x");
    // a plain file beside the drives, and what is on them, can go
    b.write("media/lost", "x");
    b.remove("media/lost").unwrap();
    b.remove("media/stick/song").unwrap();
    b.has("media/lost", "-");
    b.has("media/stick/song/s.wav", "-");
}

#[test]
fn a_link_goes_and_never_its_target() {
    let b = Box::new();
    for to in [
        "outside",
        "outside/secret",
        "nowhere",
        "media/stick",
        "data/music/set",
    ] {
        b.link(b.at(to), "data/music/l");
        b.remove("data/music/l").unwrap();
        assert!(fs::symlink_metadata(b.at("data/music/l")).is_err(), "{to}");
    }
    b.link(b.at("outside"), "data/music/set/in");
    b.link(b.at("media/stick"), "data/music/set/drive");
    b.remove("data/music/set").unwrap();
    assert!(!b.at("data/music/set").exists());
    b.has("media/stick/song/s.wav", "s");
    b.same();
}

#[test]
fn new_folders_have_owner_and_mode() {
    let b = Box::new();
    let set = b.at("data/music/set");
    chown(&set, Some(1234), Some(1235)).unwrap();
    fs::set_permissions(&set, PermissionsExt::from_mode(0o2700)).unwrap();
    let place = b
        .ask("data/music/set/one/two/x")
        .unwrap()
        .to_write()
        .unwrap();
    let made = place.make_folders(&b.folder("data")).unwrap();
    for p in ["one", "one/two"] {
        let m = fs::metadata(set.join(p)).unwrap();
        let got = (m.uid(), m.gid(), m.mode() & 0o7777);
        assert_eq!(got, (1234, 1235, 0o2755), "{p}");
    }
    assert_eq!(
        made.folder().stat().unwrap().st_ino,
        fs::metadata(set.join("one/two")).unwrap().ino()
    );
    // and away again, but not when somebody uses them
    let mut made = made;
    b.write("data/music/set/one/x", "x");
    made.take_back();
    assert!(!set.join("one/two").exists());
    b.has("data/music/set/one/x", "x");
    assert_eq!(fs::read_dir(&set).unwrap().count(), 2);
}

/// Somebody looks all the time, not only our own requests: no folder is seen half finished.
#[test]
fn a_new_folder_is_seen_finished_only() {
    let b = Box::new();
    chown(b.at("other"), Some(1234), Some(1235)).unwrap();
    let hidden = b.folder("data");
    let stop = AtomicBool::new(false);
    thread::scope(|s| {
        let _stop = Stop(&stop); // also when we fail
        let looks = s.spawn(|| {
            let mut seen = 0;
            while !stop.load(Ordering::Relaxed) {
                for e in fs::read_dir(b.at("other")).unwrap().flatten() {
                    assert!(!is_temporary(&e.file_name()));
                    let Ok(m) = fs::symlink_metadata(e.path()) else {
                        continue;
                    };
                    if m.is_dir() {
                        seen += 1;
                        let got = (m.uid(), m.gid(), m.mode() & 0o7777);
                        assert_eq!(got, (1234, 1235, 0o755));
                    }
                }
            }
            seen
        });
        let makers: Vec<_> = (0..4)
            .map(|_| {
                s.spawn(|| {
                    for n in 0..300 {
                        let place = b.ask(&format!("other/{n}/deep/x")).unwrap().to_write();
                        place.unwrap().make_folders(&hidden).unwrap();
                    }
                })
            })
            .collect();
        for m in makers {
            m.join().unwrap();
        }
        stop.store(true, Ordering::Relaxed);
        assert!(looks.join().unwrap() > 0);
    });
    let left = fs::read_dir(b.at("data")).unwrap().flatten();
    assert_eq!(left.filter(|e| is_temporary(&e.file_name())).count(), 0);
}

#[test]
fn a_rename_never_replaces() {
    let b = Box::new();
    let from = b.ask("data/music/a.txt").unwrap().to_write().unwrap();
    let to = b.ask("other/o.txt").unwrap().to_write().unwrap();
    let done = rename_new(&from.folder, &from.name, &to.folder, &to.name);
    assert_eq!(done, Err(Errno::EXIST));
    b.has("data/music/a.txt", "a");
    b.has("other/o.txt", "o");
    b.link("nowhere", "other/l");
    let done = rename_new(&from.folder, &from.name, &to.folder, OsStr::new("l"));
    assert_eq!(done, Err(Errno::EXIST));
    assert_eq!(
        to.folder
            .make_folder(OsStr::new("l"), 0o755, owner(0, 0), &to.folder)
            .err(),
        Some(Errno::EXIST)
    );
    rename_new(&from.folder, &from.name, &to.folder, OsStr::new("new")).unwrap();
    b.has("other/new", "a");
}

/// A name is one name: no way to another folder.
#[test]
fn no_path_as_a_name() {
    let b = Box::new();
    let from = b.ask("data/music/a.txt").unwrap().to_write().unwrap();
    let (folder, a) = (&from.folder, OsStr::new("a.txt"));
    for bad in ["", ".", "..", "/", "../new", "x/y", "a.txt/"] {
        let bad = OsStr::new(bad);
        let want = (bad != ".").then_some(Errno::INVAL); // a root is asked by that name
        assert_eq!(folder.look(bad).err(), want, "{bad:?}");
        for (old, new) in [(a, bad), (bad, OsStr::new("new"))] {
            let done = rename_new(folder, old, folder, new);
            assert_eq!(done, Err(Errno::INVAL), "{bad:?}");
            let done = rename_over(folder, old, folder, new);
            assert_eq!(done, Err(Errno::INVAL), "{bad:?}");
        }
    }
    b.has("data/music/a.txt", "a");
}

#[test]
fn temporary_names() {
    let name = temporary();
    assert!(is_temporary(&name) && name != temporary());
    for bad in [
        ".push-upload-",
        ".push-upload-notes",
        "x",
        ".push-upload-abcdefghijklmnopqrstuvwxyz",
    ] {
        assert!(!is_temporary(OsStr::new(bad)), "{bad}");
    }
}

struct Stop<'a>(&'a AtomicBool);

impl Drop for Stop<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// Exchanges two names until the end.
fn swapping(a: PathBuf, b: PathBuf, stop: &AtomicBool) -> usize {
    let mut n = 0;
    while !stop.load(Ordering::Relaxed) {
        let done = renameat_with(CWD, &a, CWD, &b, RenameFlags::EXCHANGE);
        n += usize::from(done.is_ok());
        thread::sleep(Duration::from_micros(20));
    }
    n
}

#[test]
fn a_link_that_comes_meanwhile_leads_nowhere() {
    let b = Box::new();
    fs::create_dir_all(b.at("data/music/swap/folder")).unwrap();
    b.link(b.at("outside"), "data/music/away");
    let stop = AtomicBool::new(false);
    thread::scope(|s| {
        let _stop = Stop(&stop); // also when we fail
        let swaps = s.spawn(|| swapping(b.at("data/music/swap"), b.at("data/music/away"), &stop));
        let end = Instant::now() + Duration::from_secs(3);
        let (mut good, mut refused) = (0, 0);
        while Instant::now() < end {
            for p in ["swap/secret", "swap/folder/deep"] {
                let p = format!("data/music/{p}");
                assert!(!matches!(
                    b.read(&p, false).as_deref(),
                    Ok("secret" | "deep")
                ));
                match b.remove(&p) {
                    Ok(()) => good += 1,
                    Err((403 | 404 | 409, _)) => refused += 1,
                    Err(e) => panic!("{e:?}"),
                }
            }
            if let Ok(place) = b.ask("data/music/swap/new/x").unwrap().to_write()
                && let Ok(made) = place.make_folders(&b.folder("data"))
            {
                made.folder().new_file(&temporary()).unwrap();
                good += 1;
            }
            let _ = b.remove("data/music/swap/new");
        }
        stop.store(true, Ordering::Relaxed);
        assert!(
            swaps.join().unwrap() > 1000 && good > 100 && refused > 100,
            "{good} {refused}"
        );
    });
    b.same();
}

/// Between the look at the path and its use.
#[test]
fn a_folder_that_became_a_link_is_409() {
    let b = Box::new();
    b.link(b.at("outside"), "data/music/l");
    let top = b.at("data/music");
    for folder in ["l", "l/folder"] {
        let got = open_below(&top, &top.join(folder))
            .map(|_| ())
            .map_err(said);
        assert_eq!(got, Err((409, CHANGED.into())), "{folder}");
    }
    let got = open_below(&top.join("l"), &top.join("l"))
        .map(|_| ())
        .map_err(said);
    assert_eq!(got.unwrap_err().0, 409);
    let folder = open_below(&top, &top).unwrap();
    assert_eq!(folder.open(OsStr::new("l")).err(), Some(Errno::LOOP));
    assert_eq!(
        folder.plain(OsStr::new("l")).map_err(said).unwrap_err().0,
        403
    );
    b.link("a.txt", "data/music/l2");
    assert!(folder.same_file(OsStr::new("l2"), 1, 1).is_err());
    // a link that comes after the look
    for l in ["l", "l2"] {
        let got = folder.open_file(OsStr::new(l)).err();
        assert_eq!(got, Some(Errno::LOOP));
        assert!(folder.open_new(OsStr::new(l)).is_err());
    }
}

/// Our file on the shelf: another one, or one that is not whole, is not taken.
#[test]
fn a_file_is_known_again() {
    let b = Box::new();
    let folder = b.folder("data/music");
    let number = fs::metadata(b.at("data/music/a.txt")).unwrap().ino();
    let same = |number, size| {
        folder
            .same_file(OsStr::new("a.txt"), number, size)
            .map(drop)
    };
    same(number, 1).unwrap();
    assert_eq!(same(number + 1, 1), Err(Errno::NOENT));
    assert_eq!(same(number, 2), Err(Errno::NOENT));
}

/// For a disk that has no rename that never replaces.
#[test]
fn look_and_then_rename() {
    let b = Box::new();
    let (from, to) = (b.folder("data/music"), b.folder("other"));
    let rename = |new: &str| look_and_rename(&from, OsStr::new("a.txt"), &to, OsStr::new(new));
    assert_eq!(rename("o.txt"), Err(Errno::EXIST));
    b.has("other/o.txt", "o");
    b.has("data/music/a.txt", "a");
    assert_eq!(free(Err(Errno::IO)), Err(Errno::IO)); // the look says nothing: no rename
    rename("new").unwrap();
    b.has("other/new", "a");
}

#[test]
fn opened_anew_is_not_the_same_opening() {
    let b = Box::new();
    let folder = b.folder("other");
    fcntl_setfl(&folder, OFlags::NONBLOCK).unwrap();
    let has = |f: Folder| {
        rustix::fs::fcntl_getfl(&f)
            .unwrap()
            .contains(OFlags::NONBLOCK)
    };
    assert!(has(folder.again().unwrap()) && !has(folder.anew().unwrap()));
    let same = |f: Folder| f.stat().unwrap().st_ino;
    assert_eq!(same(folder.anew().unwrap()), same(folder));
}

/// A folder that is moved while we are in it: we do not go on somewhere else.
#[test]
fn a_folder_that_moves_is_409() {
    let b = Box::new();
    b.write("other/a/in/x", "x");
    b.write("other/a/y", "y");
    let seen = walk(b.folder("other/a"), Wanted::Users, |seen| {
        if let Seen::Into(..) = seen {
            fs::rename(b.at("other/a/in"), b.at("data/in")).unwrap();
        }
        assert!(!matches!(seen, Seen::Out));
        Ok(())
    });
    assert_eq!(seen.map_err(said), Err((409, CHANGED.into())));
}

/// Needs the right to mount, in a container only.
struct Mounted(PathBuf);

impl Mounted {
    fn new(b: &Box, from: Option<&str>, p: &str) -> Mounted {
        use rustix::mount::{MountFlags, mount, mount_bind};
        let at = b.at(p);
        if from.is_none_or(|f| b.at(f).is_dir()) {
            fs::create_dir_all(&at).unwrap();
        } else {
            b.write(p, "");
        }
        match from {
            Some(from) => mount_bind(b.at(from), &at).unwrap(),
            None => mount("tmpfs", &at, "tmpfs", MountFlags::empty(), None).unwrap(),
        }
        Mounted(at)
    }
}

impl Drop for Mounted {
    fn drop(&mut self) {
        let _ = rustix::mount::unmount(&self.0, rustix::mount::UnmountFlags::DETACH);
    }
}

#[test]
#[ignore = "mounts: make test-rust"]
fn real_disks_in_a_folder_stay() {
    for from in [None, Some("elsewhere"), Some("elsewhere/x")] {
        let b = Box::new();
        b.write("elsewhere/x", "x");
        b.write("data/music/f/a", "a");
        b.write("data/music/f/z", "z");
        let _one = Mounted::new(&b, from, "data/music/usb");
        let _two = Mounted::new(&b, from, "data/music/f/deep/usb");
        let file = from == Some("elsewhere/x");
        if !file {
            b.write("data/music/usb/disk", "disk");
            b.write("data/music/f/deep/usb/disk", "disk");
        }
        for p in ["usb", "f", "f/deep", "f/deep/usb"] {
            let got = b.remove(&format!("data/music/{p}"));
            assert_eq!(got, Err((409, MOUNTED.into())), "{from:?} {p}");
        }
        b.has("data/music/f/a", "a");
        b.has("data/music/f/z", "z");
        if file {
            b.has("data/music/usb", "x");
            continue;
        }
        b.has("data/music/usb/disk", "disk");
        b.has("data/music/f/deep/usb/disk", "disk");
        // the second look, when one comes after the first
        let f = b.ask("data/music/f/x").unwrap().to_write().unwrap().folder;
        assert_eq!(
            f.remove(OsStr::new("deep"), f.mount().unwrap())
                .unwrap_err()
                .1,
            Errno::XDEV
        );
        b.has("data/music/f/deep/usb/disk", "disk");
        // on the other disk itself all is as always
        b.write("data/music/usb/d/x", "x");
        b.remove("data/music/usb/d").unwrap();
    }
    // an empty disk has no file that gives it away
    let b = Box::new();
    b.write("data/music/f/a", "a");
    b.write("data/music/f/z", "z");
    let _empty = Mounted::new(&b, None, "data/music/f/m");
    assert_eq!(b.remove("data/music/f"), Err((409, MOUNTED.into())));
    b.has("data/music/f/a", "a");
    b.has("data/music/f/z", "z");
}

#[test]
#[ignore = "mounts: make test-rust"]
fn real_disks_must_be_there_for_something_new() {
    let b = Box::new();
    let _drive = Mounted::new(&b, None, "media/real");
    b.write("media/beside", "x");
    b.link(b.at("media/stick"), "data/music/l");
    let make = |p: &str| b.ask(p).unwrap().to_make().map(|_| ()).map_err(said);
    let wrong = Err((409, NO_DRIVE.into()));
    for p in [
        "media/stick/x",
        "media/stick/song/new/x",
        "media/none/x",
        "media/x",
        "data/music/l/x",
    ] {
        assert_eq!(make(p), wrong, "{p}");
    }
    make("media/real/x").unwrap();
    make("media/real/new/x").unwrap();
    make("data/music/new/x").unwrap();
    let to = |p: &str| b.ask(p).unwrap().to_move().map(|_| ()).map_err(said);
    to("media/beside2").unwrap();
    assert_eq!(to("media/stick/x"), wrong);
}

/// A link that is swapped in on one drive does not lead to another one.
#[test]
fn a_swap_stays_on_the_drive() {
    let b = Box::new();
    b.write("media/bad/l/x", "x");
    b.link("..", "media/bad/away");
    let stop = AtomicBool::new(false);
    thread::scope(|s| {
        let _stop = Stop(&stop); // also when we fail
        s.spawn(|| swapping(b.at("media/bad/l"), b.at("media/bad/away"), &stop));
        let end = Instant::now() + Duration::from_secs(2);
        while Instant::now() < end {
            let _ = b.remove("media/bad/l/stick");
        }
        stop.store(true, Ordering::Relaxed);
    });
    b.has("media/stick/song/s.wav", "s");
}
