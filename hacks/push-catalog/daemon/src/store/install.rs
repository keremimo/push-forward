//! Install. All that can go wrong comes before the old version is touched.

use super::*;
use crate::archive::{self, Disk, Limits, Steps, Unpacked, Writer};
use crate::catalog::{self, Release};
use crate::fetch::{Body, Client, one_line};
use crate::file::Reserve;
use payload::Payload;
use serde_json::json;
use std::fs::{DirBuilder, File, OpenOptions};
use std::io::{self, Read};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt, symlink};
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

const LIMITS: Limits = Limits {
    bytes: 4 << 30,
    entries: 50_000,
};
/// A song must still be saved, and /data is the disk of all.
const RESERVE: Reserve = Reserve {
    bytes: 1 << 30,
    files: 10_000,
};
const STEPS: Steps = Steps {
    step: &file::cut_here,
    sync: &file::sync_open,
};
/// 7701 to 7710 are for the base install.
const FIRST_PORT: u64 = 7711;

/// What an install shares with the program around it.
#[derive(Default)]
pub struct Shared {
    pub registry: String, // address of the catalog
    done: AtomicU64,      // bytes of the archive
    total: AtomicU64,     // 0: not known
    pub limits: Limits,   // of an archive
    pub reserve: Reserve, // only tests change it
    /// Held while new files go over old ones. TERM waits for it.
    pub placing: Mutex<()>,
}

impl Shared {
    pub fn new(registry: String) -> Shared {
        Shared {
            registry,
            limits: LIMITS,
            reserve: RESERVE,
            ..Shared::default()
        }
    }

    /// Of the last archive, also when it is done.
    pub fn progress(&self) -> Value {
        let get = |n: &AtomicU64| n.load(Ordering::Relaxed);
        json!({"done": get(&self.done), "total": get(&self.total)})
    }

    fn starts(&self, total: u64) {
        self.done.store(0, Ordering::Relaxed);
        self.total.store(total, Ordering::Relaxed);
    }
}

pub fn install(p: &Places, shared: &Shared, id: &str, say: Say) -> Done {
    // versions, names and reasons come from anybody
    let say: Say = &mut |line| say(&one_line(line));
    check(id, say)?;
    if is_core(id) {
        let why =
            format!("'{id}' is part of the base install — use scripts/install.sh to install it");
        return fail(say, &why); // before any request
    }
    shared.starts(0);
    let client = catalog::client(&shared.registry);
    let hacks = or_say(catalog::load(&client, &shared.registry), say)?;
    let mut all = Install {
        p,
        shared,
        client,
        hacks,
        started: Vec::new(),
    };
    let done = all.with_required(id, &mut Vec::new(), say);
    all.say_ended(say); // if it did not come so far
    done
}

fn or_say<T>(result: Result<T, String>, say: Say) -> Result<T, ()> {
    result.map_err(|why| say(&format!("error: {why}")))
}

struct Install<'a> {
    p: &'a Places,
    shared: &'a Shared,
    client: Client,
    hacks: Vec<Value>, // of the catalog
    started: Vec<(String, Instant)>,
}

impl Install<'_> {
    /// First what it requires. chain: those that wait for this one, so a circle ends.
    fn with_required(&mut self, id: &str, chain: &mut Vec<String>, say: Say) -> Done {
        if chain.iter().any(|c| c == id) {
            return Ok(());
        }
        check(id, say)?;
        let Some(entry) = catalog::find(&self.hacks, id).cloned() else {
            return fail(say, &format!("no such add-on: {id}"));
        };
        chain.push(id.into());
        for dep in entry["requires"].as_array().into_iter().flatten() {
            let dep = dep.as_str().map_or_else(|| dep.to_string(), String::from);
            // looks each time: one before it can have brought it
            let there = installed(self.p).into_iter().find(|(id, _)| *id == dep);
            if let Some((dep, on)) = there.filter(|(id, _)| !is_half(self.p, id)) {
                if !on {
                    say(&format!(">> {dep} is there but off"));
                }
                continue;
            }
            // core first: never from the catalog, even if listed
            if is_core(&dep) {
                say(&format!(
                    ">> WARNING: '{id}' requires '{dep}', part of the base install — deploy it with ./scripts/install.sh if missing"
                ));
            } else if catalog::find(&self.hacks, &dep).is_some() {
                say(&format!(
                    ">> installing dependency: {dep} (required by {id})"
                ));
                self.with_required(&dep, chain, say)?;
            } else {
                say(&format!(
                    ">> WARNING: '{id}' requires '{dep}', which isn't installed and isn't in the catalog — install it separately"
                ));
            }
        }
        chain.pop();
        self.one(id, &entry, chain.is_empty(), say)
    }

    fn one(&mut self, id: &str, entry: &Value, last: bool, say: Say) -> Done {
        let p = self.p;
        let Some(url) = catalog::address(entry) else {
            let why = format!("catalog entry '{id}' has no github_repo or release_url");
            return fail(say, &why);
        };
        say(&format!(">> checking release for {id}"));
        let release = or_say(catalog::release(&self.client, &url), say)?;
        for dir in [p.hacks(), p.logs()] {
            let made = fs::create_dir_all(&dir);
            or_say(made.map_err(|e| format!("{}: {e}", dir.display())), say)?;
        }
        say(&format!(">> fetching {id} v{}", release.version));
        payload::mend(p, say);
        let work = work_folder(p);
        let work = Private::new(&work).map_err(|e| format!("{}: {e}", work.display()));
        let work = or_say(work, say)?;
        let (new, bytes) = self.unpack(id, &release, &work, say)?;
        let (hack, mut payload) = or_say(self.ready(id, &new, bytes, &work, say), say)?;
        let on = self.place(id, &new, &hack, payload.as_mut(), say)?;

        if hack.binary() == Binary::None {
            say(">> no binary — nothing to run");
        } else if !on {
            say(&format!(">> {id} stays off, as before"));
        } else if call(p, id, "restart", Group::Own, say) {
            self.started.push((id.into(), Instant::now()));
        } else {
            say(&format!(">> {id}: did not start")); // installed all the same
        }
        record(p, id, say)?;
        if let Some(payload) = payload {
            let to = payload.to();
            say(&format!(">> installed {id} payload to {}", to.display()));
        }
        say(&format!(">> installed {id} v{}", release.version));
        if last {
            self.say_ended(say);
        }
        let next = hack.get("post_install").and_then(Value::as_str);
        if let Some(next) = next.filter(|n| !n.is_empty()) {
            say(&format!(">> NEXT: {next}"));
        }
        Ok(())
    }

    /// Download and unpack in one go. Gives the folder of the hack, and the bytes in it.
    fn unpack(
        &self,
        id: &str,
        release: &Release,
        work: &Private,
        say: Say,
    ) -> Result<(PathBuf, u64), ()> {
        let (length, body) = or_say(self.client.open(&release.archive), say)?;
        let room = |more| work.room(self.shared.reserve, more);
        let first = room(length.unwrap_or(0));
        or_say(
            first.map_err(|e| format!("{id} was not installed: {e}")),
            say,
        )?;
        self.shared.starts(length.unwrap_or(0));
        let mut body = Download {
            from: body,
            shared: self.shared,
            failed: None,
        };
        let into = work.path().join("new");
        let made = fs::create_dir(&into).map_err(|e| e.to_string());
        let disk = Disk {
            room: &|| room(0),
            sync: &|file| work.write_out(file),
        };
        let done =
            made.and_then(|()| archive::unpack(&mut body, id, &into, self.shared.limits, disk));
        // also when it could be unpacked: the first part of a gzip file can look like all of it
        let done = match body.failed.take().or(body.from.cut.take()) {
            Some(why) => Err(why),
            None => done.map_err(|why| format!("the archive of {id} cannot be unpacked: {why}")),
        };
        let Unpacked { skipped, bytes } = or_say(done, say)?;
        if skipped > 0 {
            say(&format!(">> skipped {skipped} entries outside {id}/"));
        }
        Ok((into.join(id), bytes))
    }

    /// Looks at the new version and makes it complete. Gives its Remote Script too.
    fn ready(
        &self,
        id: &str,
        new: &Path,
        bytes: u64, // in it
        work: &Private,
        say: Say,
    ) -> Result<(HackJson, Option<Payload>), String> {
        let not = |why: &str| format!("{id} was not installed: {why}");
        let io = |e: io::Error| not(&e.to_string());
        let json = new.join("hack.json");
        if !json.is_file() {
            return Err(format!("tarball for {id} did not contain hack.json"));
        }
        if let Some(why) = trouble(new) {
            return Err(not(&why));
        }
        let load = || HackJson::load(new).ok_or_else(|| not("its hack.json is broken"));
        let hack = load()?;
        let owner = fs::metadata(self.p.hacks()).map_err(io)?;
        let mut payload = None;
        if let Some(path) = install_path(&hack) {
            let Some(name) = own_folder(self.p, Path::new(&path)) else {
                let path = path.escape_debug();
                return Err(not(&format!(
                    "its install_path is not a folder of an add-on in Remote Scripts: {path}"
                )));
            };
            let from = new.join("remote-script");
            if !fs::symlink_metadata(&from).is_ok_and(|m| m.is_dir()) {
                return Err(format!(
                    "add-on '{id}' declares install_path but has no remote-script/ payload"
                ));
            }
            // a file with many names is there once, its copy many times
            let copied = size(&from).map_err(io)?;
            if copied > self.shared.limits.bytes - bytes {
                return Err(not("its remote-script/ is too big"));
            }
            let fill = |to: &Path, disk: Disk| {
                copy(&from, to, &mut Writer::new(disk))?;
                archive::give(to, owner.uid(), owner.gid())
            };
            payload = Some(
                Payload::new(self.p, name, work, (self.shared.reserve, copied), fill)
                    .map_err(io)?,
            );
        }
        if hack.needs_port() {
            let port = self.port(id);
            let mode = fs::metadata(&json).map_err(io)?.permissions().mode() & 0o777;
            service::replace(&json, &load()?.with_port(port), mode).map_err(io)?;
            say(&format!(">> assigned port {port} to {id}"));
        }
        archive::give(new, owner.uid(), owner.gid()).map_err(io)?;
        work.sync().map_err(io)?;
        Ok((hack, payload))
    }

    /// The one it has, else the lowest that no other hack has.
    fn port(&self, id: &str) -> u64 {
        let port = |dir: &Path| HackJson::load(dir)?.get("port")?.as_u64();
        let all = fs::read_dir(self.p.hacks()).into_iter().flatten().flatten();
        let others = all.filter(|e| e.file_name() != id);
        let used: Vec<u64> = others.filter_map(|e| port(&e.path())).collect();
        let free = |n: &u64| !used.contains(n);
        let had = port(&self.p.hack(id)).filter(|n| (FIRST_PORT..=65535).contains(n));
        let lowest = || (FIRST_PORT..).find(free).unwrap_or(FIRST_PORT);
        had.filter(free).unwrap_or_else(lowest)
    }

    /// The files change now, hack.json last: until then the hack says that it is the old version.
    /// Without a start link all the time, and marked: a cut leaves nothing that starts, and the
    /// page offers to install it. Gives if it is on.
    fn place(
        &self,
        id: &str,
        new: &Path,
        hack: &HackJson,
        mut payload: Option<&mut Payload>,
        say: Say,
    ) -> Result<bool, ()> {
        let p = self.p;
        let placing = self.shared.placing.lock();
        let placing = placing.unwrap_or_else(|e| e.into_inner());
        remember(p, say)?;
        let before = Before::of(p, id);
        let mut changed = false;
        let mut swap = |say: Say| -> Result<(), String> {
            mark_half(p, id, true, say).map_err(|()| "cannot write that it begins")?;
            if before.folder && before.linked {
                // on, maybe not listed: after a cut only the list knows it
                note(p, id, true, say).map_err(|()| "cannot write down that it is on")?;
            }
            service::unlink(p, id).map_err(|e| e.to_string())?;
            let service = |say: Say| match hack.binary() {
                Binary::Is(binary) => {
                    let made = service::make(p, id, binary);
                    made.map_err(|e| format!("could not make its service ({e})"))?;
                    let _ = note(p, id, before.on, say);
                    Ok(())
                }
                _ => Ok::<_, String>(()),
            };
            let mut payload = || match payload.as_deref_mut() {
                Some(new) => new
                    .swap()
                    .map_err(|e| format!("{}: {e}", new.to().display())),
                None => Ok(()),
            };
            let mut files = || {
                let placed = archive::place(new, &p.hack(id), STEPS);
                placed.map_err(|not| {
                    changed |= not.changed;
                    not.why
                })
            };
            if !before.folder {
                // all of it comes in one step, so the rest first
                service(say)?;
                payload()?;
                return files();
            }
            files()?;
            changed = true;
            payload()?;
            service(say)?;
            self.give(id, say);
            archive::finish(new, &p.hack(id), STEPS).map_err(|e| e.to_string())
        };
        if let Err(why) = swap(say) {
            if changed {
                return fail(say, &format!("{id} is {HALF}: {why}")).map(|()| false);
            }
            if let Some(new) = payload {
                new.undo();
            }
            before.back(p, id);
            return fail(say, &format!("{id} was not installed: {why}")).map(|()| false);
        }
        if hack.binary() == Binary::None {
            drop(placing);
            self.end_service(id, say)?;
        } else if before.on {
            service::link(p, id);
        }
        let _ = mark_half(p, id, false, say); // has its link: counts as done all the same
        if let Some(new) = payload {
            new.done(say);
        }
        Ok(before.on)
    }

    /// What was there before too, as always.
    fn give(&self, id: &str, say: Say) {
        let owner = fs::metadata(self.p.hacks());
        let given = owner.and_then(|m| archive::give(&self.p.hack(id), m.uid(), m.gid()));
        if let Err(e) = given {
            say(&format!(">> {id}: {e}")); // it is there and can run
        }
    }

    /// W21: the new version has no program, the one before had one.
    fn end_service(&self, id: &str, say: Say) -> Done {
        let p = self.p;
        if p.script(id).is_file() {
            call(p, id, "stop", Group::Own, say);
            if service::alive(p, id) == Some(true) {
                say(&format!(
                    ">> {id}: its old program still runs, until the next start of your Push"
                ));
            }
            delete(&p.script(id), say)?;
        }
        note(p, id, false, say)
    }

    /// W12, a second after the last start.
    fn say_ended(&mut self, say: Say) {
        if let Some((_, last)) = self.started.last() {
            sleep(Duration::from_secs(1).saturating_sub(last.elapsed()));
        }
        for (id, at) in self.started.drain(..) {
            if let Some(line) = ended(self.p, &id, at) {
                say(&line);
            }
        }
    }
}

/// What was there before an install.
struct Before {
    folder: bool,
    /// Has a link or is listed. Never there, or never had a program: on, nobody has turned it off.
    on: bool,
    linked: bool,
    listed: bool,
    script: bool,
    half: bool, // of an install before this one
}

impl Before {
    fn of(p: &Places, id: &str) -> Before {
        let there = |at: &Path| fs::symlink_metadata(at).is_ok();
        let folder = fs::symlink_metadata(p.hack(id)).is_ok_and(|m| m.is_dir());
        // no list: repair turns all on. There but not readable: nobody can tell, so off stays off
        let none = !there(&p.list());
        let list = list(p, &mut |_| ()).ok().flatten();
        let listed = list.as_ref().is_some_and(|l| l.iter().any(|i| i == id));
        let linked = service::has_link(p, id);
        let never = || {
            !there(&p.hack(id).join("hack.json"))
                || HackJson::load(&p.hack(id)).is_some_and(|h| h.binary() == Binary::None)
        };
        Before {
            folder,
            on: !folder || linked || listed || none || never(),
            linked,
            listed,
            script: there(&p.script(id)),
            half: is_half(p, id),
        }
    }

    /// No file was replaced: all as it was.
    fn back(&self, p: &Places, id: &str) {
        let quiet: Say = &mut |_| ();
        if !self.folder {
            if !self.script {
                let _ = delete(&p.script(id), quiet);
            }
            let _ = note(p, id, self.listed, quiet);
        }
        if self.linked {
            service::link(p, id);
        }
        let _ = mark_half(p, id, self.half, quiet);
    }
}

/// The body of an archive: counts for the page, and keeps the error of the download. Those who
/// read it put their own words around it.
struct Download<'a> {
    from: Body,
    shared: &'a Shared,
    failed: Option<String>,
}

impl Read for Download<'_> {
    fn read(&mut self, to: &mut [u8]) -> io::Result<usize> {
        let n = self.from.read(to).inspect_err(|e| {
            if e.kind() != ErrorKind::Interrupted {
                self.failed = Some(e.to_string());
            }
        })?;
        self.shared.done.fetch_add(n as u64, Ordering::Relaxed);
        Ok(n)
    }
}

fn work_folder(p: &Places) -> PathBuf {
    p.push_hack.join("catalog-tmp")
}

/// After an install that was cut. The Remote Script goes back now: Live needs one.
pub fn clean(p: &Places, say: Say) -> io::Result<()> {
    payload::mend(p, say);
    clear(&work_folder(p))
}

fn clear(at: &Path) -> io::Result<()> {
    match fs::symlink_metadata(at) {
        Ok(there) if there.is_dir() => fs::remove_dir_all(at),
        Ok(_) => fs::remove_file(at),
        Err(_) => Ok(()),
    }
}

/// A new folder that only root can read and write. Gone when dropped.
pub struct Private {
    at: PathBuf,
    dir: File,
}

impl Private {
    /// One that is left there of a cut install goes first.
    pub fn new(at: &Path) -> io::Result<Private> {
        clear(at)?;
        DirBuilder::new().mode(0o700).create(at)?;
        // user ableton owns the folder above and can put another one there: is it ours?
        let dir = file::open_folder(at)?;
        let is = dir.metadata()?;
        let me = rustix::process::geteuid().as_raw();
        if is.uid() != me || is.mode() & 0o7777 != 0o700 {
            return Err(io::Error::other("somebody else has changed it"));
        }
        let at = at.into();
        Ok(Private { at, dir })
    }

    /// On Linux by the open folder: stays the same one, whatever is at its name.
    pub fn path(&self) -> PathBuf {
        use std::os::fd::AsRawFd;
        if cfg!(target_os = "linux") {
            return format!("/proc/self/fd/{}", self.dir.as_raw_fd()).into();
        }
        self.at.clone()
    }

    pub fn room(&self, reserve: Reserve, more: u64) -> io::Result<()> {
        reserve.allows(&self.dir, more)
    }

    pub fn sync(&self) -> io::Result<()> {
        file::sync_disk(&self.dir)
    }

    /// The data of this file in it, or all.
    pub fn write_out(&self, file: Option<&File>) -> io::Result<()> {
        file.map_or_else(|| self.sync(), File::sync_data)
    }
}

impl Drop for Private {
    fn drop(&mut self) {
        if let Err(e) = clear(&self.at) {
            crate::log::line(&format!("{}: {e}", self.at.display()));
        }
    }
}

/// Of all files below.
fn size(at: &Path) -> io::Result<u64> {
    let is = fs::symlink_metadata(at)?;
    if !is.is_dir() {
        return Ok(if is.is_file() { is.len() } else { 0 });
    }
    let mut all = 0;
    for entry in fs::read_dir(at)? {
        all += size(&entry?.path())?;
    }
    Ok(all)
}

/// Folder with all in it. Links stay links.
pub fn copy(from: &Path, to: &Path, by: &mut Writer) -> io::Result<()> {
    by.one_more()?;
    let is = fs::symlink_metadata(from)?;
    if is.is_symlink() {
        return symlink(fs::read_link(from)?, to);
    }
    if is.is_file() {
        let mut open = OpenOptions::new();
        let file = open.write(true).create_new(true).mode(0o600).open(to)?;
        by.copy(File::open(from)?, &file)?;
        return file.set_permissions(is.permissions());
    }
    fs::create_dir(to)?;
    for entry in fs::read_dir(from)? {
        let name = entry?.file_name();
        copy(&from.join(&name), &to.join(&name), by)?;
    }
    fs::set_permissions(to, is.permissions())
}
