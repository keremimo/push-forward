//! Web pages that a plugin opens, for example to sign in. The Push has no browser. So the window's program
//! finds a script of ours under the names of browsers, and we show the address in the page of the window.
//! Only our program gets the PATH with the scripts. A plugin that plays in Live has one script of its own,
//! in Wine's bin/ (`Wine::browser_script`): it comes in through a link with a fixed name, which is there
//! only while the window shows a plugin of Live.
//!
//! An address can hold a secret. It is never logged, and only the page of this window gets it.

use crate::run::User;
use crate::winplugins::DOOR;
use rustix::process::geteuid;
use std::ffi::{OsStr, OsString};
use std::fs::{self, DirBuilder, Permissions};
use std::io::{self, Read};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt, chown, symlink};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Path of the socket for `plugin-window --page`. All programs of the window have it, those of Wine too, and
/// no others: its name is random.
const MARK: &str = "PUSH_HACK_PAGES";
/// JUCE and Wine ask for the first one. The others are for plugins that have their own idea.
const NAMES: [&str; 6] = [
    "xdg-open",
    "gio",
    "x-www-browser",
    "sensible-browser",
    "firefox",
    "google-chrome",
];
/// Of an address.
pub const MOST: usize = 8 << 10;
/// Our program has it ready when it connects.
const READ: Duration = Duration::from_millis(200);
/// So long a page counts. Nobody signs in for longer, and Xvnc ends without input then too.
pub const COUNTS: Duration = Duration::from_secs(15 * 60);

/// The folder with the scripts, in run/.
pub fn folder(place: &Path) -> PathBuf {
    place.join("pages")
}

/// The one that the plugin has opened last.
pub struct Page {
    /// For our page: a new one has another number. Never 0.
    pub number: u64,
    pub address: String,
    at: Instant,
}

impl Page {
    pub fn new(number: u64, address: String) -> Page {
        Page {
            number,
            address,
            at: Instant::now(),
        }
    }

    pub fn counts(&self) -> bool {
        self.at.elapsed() < COUNTS
    }
}

/// Hears what one window opens.
pub struct Pages {
    socket: UnixListener,
    path: PathBuf,
    folder: PathBuf,
}

impl Pages {
    /// `place` is still root's alone: nobody can put a link in our way. `program`: plugin-window.
    /// `live`: the window shows a plugin that plays in Live. That plugin is no program of the window, so
    /// it cannot know the random name: it gets a door with a fixed one.
    pub fn new(place: &Path, program: &Path, user: &User, live: bool) -> io::Result<Pages> {
        let name = format!("pages-{}.sock", super::secret());
        let path = place.join(&name);
        let socket = UnixListener::bind(&path)?;
        socket.set_nonblocking(true)?;
        if user.uid != geteuid().as_raw() {
            chown(&path, Some(user.uid), Some(user.gid))?;
        }
        if live {
            symlink(&name, place.join(DOOR))?;
        }
        let folder = folder(place);
        DirBuilder::new().mode(0o755).create(&folder)?;
        let script = folder.join(NAMES[0]);
        let program = program.to_string_lossy().replace('\'', r"'\''");
        // Wine's libraries are not for us
        let text = format!("#!/bin/sh\nunset LD_LIBRARY_PATH\nexec '{program}' --page \"$@\"\n");
        fs::write(&script, text)?;
        fs::set_permissions(&script, Permissions::from_mode(0o755))?;
        for name in &NAMES[1..] {
            symlink(NAMES[0], folder.join(name))?;
        }
        Ok(Pages {
            socket,
            path,
            folder,
        })
    }

    /// For the window's program. `path`: its PATH without us.
    pub fn environment(&self, path: &OsStr) -> [(&'static str, OsString); 3] {
        let mut all = self.folder.clone().into_os_string();
        all.push(":");
        all.push(path);
        [
            ("PATH", all),
            ("BROWSER", self.folder.join(NAMES[0]).into()),
            (MARK, self.path.clone().into()),
        ]
    }

    /// In the environment of each program of the window.
    pub fn mark(&self) -> Vec<u8> {
        let mut mark = format!("{MARK}=").into_bytes();
        mark.extend(self.path.as_os_str().as_bytes());
        mark
    }

    /// The newest address since the last call. Never waits long.
    pub fn next(&self) -> Option<String> {
        let mut last = None;
        for _ in 0..8 {
            let Ok((from, _)) = self.socket.accept() else {
                break;
            };
            let mut text = String::new();
            let read = from
                .set_nonblocking(false)
                .and_then(|()| from.set_read_timeout(Some(READ)))
                .and_then(|()| from.take(MOST as u64 + 1).read_to_string(&mut text));
            if read.is_ok() && is_web(&text) {
                last = Some(text);
            }
        }
        last
    }
}

/// `text` without this at its start, in any case.
pub fn strip<'a>(text: &'a str, start: &str) -> Option<&'a str> {
    let head = text.get(..start.len())?;
    head.eq_ignore_ascii_case(start)
        .then(|| &text[start.len()..])
}

/// Only for a browser: no file, no other program. The page looks once more, as the browser reads it.
fn is_web(address: &str) -> bool {
    let rest = strip(address, "https://").or_else(|| strip(address, "http://"));
    address.len() <= MOST
        && address.bytes().all(|b| b.is_ascii_graphic())
        && rest.is_some_and(|rest| !rest.is_empty() && !rest.starts_with(['/', '\\', '?', '#']))
}

/// What a program has said, for the log and the user. `cut`: its start is missing.
pub fn without_addresses(text: &str, cut: bool) -> String {
    let lines = text.lines().skip(usize::from(cut)); // half an address has no start to know it by
    let word = |word: &str| match word.contains("://") {
        true => "(address)".to_owned(),
        false => word.to_owned(),
    };
    let line = |line: &str| line.split(' ').map(word).collect::<Vec<_>>().join(" ");
    lines.map(line).collect::<Vec<_>>().join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::os::unix::net::UnixStream;
    use std::process::Command;

    #[test]
    fn only_addresses_for_a_browser() {
        for good in [
            "https://maker.example/login?x=%20&redirect_uri=http%3A%2F%2F127.0.0.1%3A8080",
            "HTTP://maker.example",
        ] {
            assert!(is_web(good), "{good}");
        }
        let long = format!("https://maker.example/{}", "a".repeat(MOST));
        for bad in [
            "",
            "https://",
            "https:///x",
            "http://\\x",
            "file:///etc/passwd",
            "javascript:alert(1)//https://x",
            "maker://token",
            "mailto:a@b.example",
            " https://maker.example",
            "https://maker.example/a b",
            "https://maker.example/\n",
            "https://mäker.example/",
            &long,
        ] {
            assert!(!is_web(bad), "{bad}");
        }
    }

    #[test]
    fn hears_what_the_browser_script_gets() {
        let place = std::env::temp_dir().join(format!("window-pages-{}", std::process::id()));
        fs::create_dir_all(&place).unwrap();
        let me = User {
            uid: geteuid().as_raw(),
            ..User::find("root").unwrap()
        };
        // stands for plugin-window: says its arguments
        let program = place.join("it's");
        fs::write(&program, "#!/bin/sh\necho \"$#-$1-$2-$LD_LIBRARY_PATH\"\n").unwrap();
        fs::set_permissions(&program, Permissions::from_mode(0o755)).unwrap();
        let pages = Pages::new(&place, &program, &me, false).unwrap();
        assert!(!place.join(DOOR).exists());
        let environment = pages.environment("/usr/bin:/bin".as_ref());
        // as JUCE does it
        let said = Command::new("/bin/sh")
            .args(["-c", "xdg-open \"https://a.example/?b=1&c=2\" || exit 9"])
            .env_clear()
            .env("LD_LIBRARY_PATH", "/wine")
            .envs(environment.clone())
            .output()
            .unwrap();
        assert_eq!(said.stdout, b"2---page-https://a.example/?b=1&c=2-\n");
        assert!(folder(&place).join("firefox").exists());

        assert_eq!(pages.next(), None);
        let send = |text: &str| {
            let mut to = UnixStream::connect(&environment[2].1).unwrap();
            to.write_all(text.as_bytes()).unwrap();
        };
        send("https://one.example/");
        send("https://two.example/");
        send("file:///x");
        assert_eq!(pages.next().unwrap(), "https://two.example/");
        let silent = UnixStream::connect(&environment[2].1).unwrap();
        assert_eq!(pages.next(), None); // comes back
        drop(silent);

        // a plugin that plays in Live: the script in Wine's bin/, which knows only the fixed name
        let home = place.join("home");
        let run = home.join("run");
        fs::create_dir_all(&run).unwrap();
        let live = Pages::new(&run, &program, &me, true).unwrap();
        // stands for plugin-window: says what it got, and where the door is
        let ours = "#!/bin/sh\necho \"$1 $2 $LD_LIBRARY_PATH\"\necho \"$PUSH_HACK_PAGES\"\n";
        fs::write(home.join("plugin-window"), ours).unwrap();
        let runs = Permissions::from_mode(0o755);
        fs::set_permissions(home.join("plugin-window"), runs.clone()).unwrap();
        let script = place.join("xdg-open");
        fs::write(&script, crate::winplugins::Wine::browser_script(&home)).unwrap();
        fs::set_permissions(&script, runs).unwrap();
        let ask = |job: Option<&str>| {
            let mut command = Command::new(&script);
            command.arg("https://live.example/").env_clear();
            command.env("PATH", "/usr/bin:/bin").env("LD_LIBRARY_PATH", "/wine");
            command.envs(job.map(|job| ("PUSH_HACK_JOB", job)));
            let said = command.output().unwrap();
            (said.status.success(), String::from_utf8(said.stdout).unwrap())
        };
        assert_eq!(ask(Some("7")), (false, String::new())); // an installer of ours
        let (went, said) = ask(None);
        let door = run.join(DOOR);
        let wanted = format!("--page https://live.example/ \n{}\n", door.display());
        assert_eq!((went, said), (true, wanted));
        assert_eq!(live.next(), None);
        let mut to = UnixStream::connect(&door).unwrap();
        to.write_all(b"https://live.example/").unwrap();
        drop(to);
        assert_eq!(live.next().unwrap(), "https://live.example/");
        // a window with a second copy has no door
        drop(live);
        fs::remove_dir_all(&run).unwrap();
        fs::create_dir_all(&run).unwrap();
        let _own = Pages::new(&run, &program, &me, false).unwrap();
        assert!(UnixStream::connect(&door).is_err());
        fs::remove_dir_all(place).unwrap();
    }

    #[test]
    fn no_address_in_the_log() {
        let said = "/x?code=secret\nopen https://a.example/?code=secret now\nplain  text";
        let plain = "open (address) now\nplain  text";
        assert_eq!(without_addresses(said, true), plain);
        assert!(without_addresses(plain, false).starts_with("open (address)"));
    }
}
