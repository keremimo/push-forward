//! Install. All that can go wrong comes before the old version is touched.

use super::*;
use crate::archive::{self, Limits, Unpacked};
use crate::catalog::{self, Release};
use crate::fetch::{Body, Client, one_line};
use serde_json::json;
use std::fs::{DirBuilder, File};
use std::io::{self, Read};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt, symlink};
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

const LIMITS: Limits = Limits {
    bytes: 4 << 30,
    entries: 50_000,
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
    /// Held while new files go over old ones. TERM waits for it.
    pub placing: Mutex<()>,
}

impl Shared {
    pub fn new(registry: String) -> Shared {
        Shared {
            registry,
            limits: LIMITS,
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
            return fail(say, &format!("no such hack: {id}"));
        };
        let there = installed(self.p);
        chain.push(id.into());
        for dep in entry["requires"].as_array().into_iter().flatten() {
            let dep = dep.as_str().map_or_else(|| dep.to_string(), String::from);
            if there.iter().any(|(id, _)| *id == dep) {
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
        let work = Work::new(p).map_err(|e| format!("{}: {e}", work_folder(p).display()));
        let work = or_say(work, say)?;
        let (new, bytes) = self.unpack(id, &release, &work, say)?;
        let (hack, payload) = or_say(self.ready(id, &new, bytes, &work, say), say)?;
        self.place(id, &new, &work, say)?;

        if let Binary::Is(binary) = hack.binary() {
            if service::make(p, id, binary).is_err() {
                say(&format!(">> {id}: could not make its service"));
                return Err(());
            }
            let _ = note(p, id, true, &mut |_| ()); // record says what is wrong
            if start(p, id, Group::Own, say) {
                self.started.push((id.into(), Instant::now()));
            } else {
                say(&format!(">> {id}: did not start")); // installed all the same
            }
        } else {
            say(">> no binary — nothing to run");
        }
        record(p, id, say)?;
        if let Some(name) = payload {
            let to = p.remote_scripts.join(name);
            let made = fs::create_dir_all(&p.remote_scripts);
            or_say(made.map_err(|e| format!("{}: {e}", to.display())), say)?;
            delete(&to, say)?;
            let moved = fs::rename(work.path().join("payload"), &to);
            let moved = moved.and_then(|()| file::sync_folder(&p.remote_scripts));
            or_say(moved.map_err(|e| format!("{}: {e}", to.display())), say)?;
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
        work: &Work,
        say: Say,
    ) -> Result<(PathBuf, u64), ()> {
        let (length, body) = or_say(self.client.open(&release.archive), say)?;
        self.shared.starts(length.unwrap_or(0));
        let mut body = Download {
            from: body,
            shared: self.shared,
            failed: None,
        };
        let into = work.path().join("new");
        let made = fs::create_dir(&into).map_err(|e| e.to_string());
        let done = made.and_then(|()| archive::unpack(&mut body, id, &into, self.shared.limits));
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

    /// Looks at the new version and makes it complete. Gives the name of its Remote Script too.
    fn ready(
        &self,
        id: &str,
        new: &Path,
        bytes: u64, // in it
        work: &Work,
        say: Say,
    ) -> Result<(HackJson, Option<String>), String> {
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
                    "its install_path is not a folder of a hack in Remote Scripts: {path}"
                )));
            };
            let (from, to) = (new.join("remote-script"), work.path().join("payload"));
            if !fs::symlink_metadata(&from).is_ok_and(|m| m.is_dir()) {
                return Err(format!(
                    "hack '{id}' declares install_path but has no remote-script/ payload"
                ));
            }
            // a file with many names is there once, its copy many times
            let mut left = self.shared.limits.bytes - bytes;
            copy(&from, &to, &mut left).map_err(io)?;
            archive::give(&to, owner.uid(), owner.gid()).map_err(io)?;
            payload = Some(name.into());
        }
        if hack.needs_port() {
            let port = self.port(id);
            let mode = fs::metadata(&json).map_err(io)?.permissions().mode() & 0o777;
            service::replace(&json, &load()?.with_port(port), mode).map_err(io)?;
            say(&format!(">> assigned port {port} to {id}"));
        }
        archive::give(new, owner.uid(), owner.gid()).map_err(io)?;
        file::sync_disk(&work.dir).map_err(io)?;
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

    /// From here on the new version counts.
    fn place(&self, id: &str, new: &Path, work: &Work, say: Say) -> Done {
        let (p, to) = (self.p, self.p.hack(id));
        {
            let _placing = self
                .shared
                .placing
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let placed = archive::place(new, &to);
            or_say(
                placed.map_err(|why| format!("{id} was not installed: {why}")),
                say,
            )?;
        }
        let synced = file::sync_disk(&work.dir);
        // what was there before too, as always
        let given = fs::metadata(p.hacks()).and_then(|m| archive::give(&to, m.uid(), m.gid()));
        for e in [synced, given].into_iter().filter_map(Result::err) {
            say(&format!(">> {id}: {e}")); // it is there and can run
        }
        Ok(())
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

/// Of an install that was cut.
pub fn clean(p: &Places) -> io::Result<()> {
    let work = work_folder(p);
    match fs::symlink_metadata(&work) {
        Ok(there) if there.is_dir() => fs::remove_dir_all(&work),
        Ok(_) => fs::remove_file(&work),
        Err(_) => Ok(()),
    }
}

/// A new folder that only root can read and write. Gone when dropped.
struct Work<'a> {
    p: &'a Places,
    dir: File,
}

impl Work<'_> {
    fn new(p: &Places) -> io::Result<Work<'_>> {
        clean(p)?;
        let path = work_folder(p);
        DirBuilder::new().mode(0o700).create(&path)?;
        // user ableton owns the folder above and can put another one there: is it ours?
        let dir = file::open_folder(&path)?;
        let is = dir.metadata()?;
        let me = rustix::process::geteuid().as_raw();
        if is.uid() != me || is.mode() & 0o7777 != 0o700 {
            return Err(io::Error::other("somebody else has changed it"));
        }
        Ok(Work { p, dir })
    }

    /// On Linux by the open folder: stays the same one, whatever is at its name.
    fn path(&self) -> PathBuf {
        use std::os::fd::AsRawFd;
        if cfg!(target_os = "linux") {
            return format!("/proc/self/fd/{}", self.dir.as_raw_fd()).into();
        }
        work_folder(self.p)
    }
}

impl Drop for Work<'_> {
    fn drop(&mut self) {
        if let Err(e) = clean(self.p) {
            crate::log::line(&format!("{}: {e}", work_folder(self.p).display()));
        }
    }
}

/// Folder with all in it. Links stay links. left: bytes that it may still have.
fn copy(from: &Path, to: &Path, left: &mut u64) -> io::Result<()> {
    let is = fs::symlink_metadata(from)?;
    if is.is_symlink() {
        return symlink(fs::read_link(from)?, to);
    }
    if is.is_file() {
        let less = left.checked_sub(is.len());
        *left = less.ok_or_else(|| io::Error::other("its remote-script/ is too big"))?;
        return fs::copy(from, to).map(|_| ());
    }
    fs::create_dir(to)?;
    for entry in fs::read_dir(from)? {
        let name = entry?.file_name();
        copy(&from.join(&name), &to.join(&name), left)?;
    }
    fs::set_permissions(to, is.permissions())
}
