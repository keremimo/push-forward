//! Can the hook in the Push app leave us a part of the pads? Only a newer one can: an older one holds all
//! pads back when it is given a region, and the player would hear nothing.

use crate::whole;
use push_screen::CAN_REGION;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

/// A hook is smaller than 1 MB.
const MOST: u64 = 16 << 20;

/// Has every Push app that runs loaded the hook that is on the disk now, and does that hook know a region
/// of the pads? Any doubt: no.
pub(super) fn knows_regions(proc: &Path) -> bool {
    let Ok(all) = fs::read_dir(proc) else {
        return false;
    };
    let mut found = false;
    for one in all.flatten() {
        let name = one.file_name();
        if name.to_str().is_none_or(|n| n.parse::<u32>().is_err()) {
            continue;
        }
        let read = |file: &str| fs::read(one.path().join(file));
        // as safestart/hook.rs knows it
        let is_push = read("comm").is_ok_and(|name| name.trim_ascii() == b"Push3")
            || read("cmdline").is_ok_and(|line| line.starts_with(b"/opt/push3/Push3"));
        if !is_push {
            continue;
        }
        if !hook_knows(&one.path()) {
            return false;
        }
        found = true;
    }
    found
}

/// The hook in this process is the file that has its name now, and that file knows regions.
fn hook_knows(process: &Path) -> bool {
    let Ok(maps) = fs::read_to_string(process.join("maps")) else {
        return false;
    };
    // address, rights, offset, device, inode, path. A file that was replaced ends in " (deleted)"
    let mut hooks = maps.lines().filter(|line| line.ends_with("/push_hook.so"));
    let Some(line) = hooks.next() else {
        return false;
    };
    let inode = line.split_whitespace().nth(4);
    let Some(inode) = inode.and_then(|n| n.parse::<u64>().ok()) else {
        return false;
    };
    let Some(path) = line.find('/').map(|at| Path::new(&line[at..])) else {
        return false;
    };
    if fs::metadata(path).ok().map(|is| is.ino()) != Some(inode) {
        return false;
    }
    let Ok(file) = whole::read(path, MOST) else {
        return false;
    };
    file.windows(CAN_REGION.len()).any(|w| w == CAN_REGION)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::go::Folder;
    use std::path::PathBuf;

    struct Made {
        proc: PathBuf,
        hooks: PathBuf,
        _folder: Folder,
    }

    fn made() -> Made {
        let folder = Folder::new();
        let top = fs::canonicalize(&folder.0).unwrap();
        let (proc, hooks) = (top.join("proc"), top.join("hooks"));
        fs::create_dir_all(&proc).unwrap();
        fs::create_dir_all(&hooks).unwrap();
        Made {
            proc,
            hooks,
            _folder: folder,
        }
    }

    impl Made {
        /// A hook file. `knows`: it has the words of a hook that knows regions.
        fn hook(&self, name: &str, knows: bool) -> PathBuf {
            let folder = self.hooks.join(name);
            fs::create_dir_all(&folder).unwrap();
            let path = folder.join("push_hook.so");
            let mut bytes = b"\x7fELF and then code ".to_vec();
            if knows {
                bytes.extend_from_slice(CAN_REGION);
            }
            bytes.extend_from_slice(b" and more code");
            fs::write(&path, bytes).unwrap();
            path
        }

        /// A process. `maps`: its lines after the first one.
        fn process(&self, number: u32, comm: &str, maps: &str) {
            let folder = self.proc.join(number.to_string());
            fs::create_dir_all(&folder).unwrap();
            fs::write(folder.join("comm"), format!("{comm}\n")).unwrap();
            fs::write(folder.join("cmdline"), format!("/opt/push3/{comm}\0")).unwrap();
            let first = "55d0c0000000-55d0c0001000 r--p 00000000 fd:00 77 /opt/push3/Push3\n";
            fs::write(folder.join("maps"), format!("{first}{maps}")).unwrap();
        }

        fn knows(&self) -> bool {
            knows_regions(&self.proc)
        }
    }

    /// The line of /proc/<n>/maps for a file that is loaded.
    fn line(path: &Path) -> String {
        let inode = fs::metadata(path).unwrap().ino();
        format!(
            "7f0000000000-7f0000001000 r-xp 00000000 fd:01 {inode} {}\n",
            path.display()
        )
    }

    #[test]
    fn a_push_app_with_the_new_hook_knows_regions() {
        let m = made();
        assert!(!m.knows(), "no Push app runs");
        let hook = m.hook("new", true);
        m.process(900, "Push3", &line(&hook));
        // others do not count, with or without a hook
        m.process(901, "Live", "");
        fs::create_dir_all(m.proc.join("asound")).unwrap();
        assert!(m.knows());
        // known by its command line too: the name of a thread can be another one
        fs::write(m.proc.join("900/comm"), "MainThread\n").unwrap();
        assert!(m.knows());
    }

    #[test]
    fn an_older_hook_does_not() {
        let m = made();
        let hook = m.hook("old", false);
        m.process(900, "Push3", &line(&hook));
        assert!(!m.knows());
    }

    #[test]
    fn a_push_app_without_the_hook_does_not() {
        let m = made();
        m.process(900, "Push3", "");
        assert!(!m.knows());
        // its maps cannot be read
        fs::remove_file(m.proc.join("900/maps")).unwrap();
        assert!(!m.knows());
    }

    #[test]
    fn a_hook_that_was_replaced_on_the_disk_is_not_the_one_that_runs() {
        let m = made();
        // the old one runs, a new one has its name: an install without a restart of Live
        let old = line(&m.hook("now", false));
        let new = m.hook("other", true);
        fs::rename(&new, m.hooks.join("now/push_hook.so")).unwrap();
        m.process(900, "Push3", &old.replace('\n', " (deleted)\n"));
        assert!(!m.knows());
        // the kernel can leave the mark out, the number of the file never lies
        m.process(900, "Push3", &old);
        assert!(!m.knows());
        // the one with the name is the one that runs
        m.process(900, "Push3", &line(&m.hooks.join("now/push_hook.so")));
        assert!(m.knows());
    }

    #[test]
    fn two_push_apps_must_both_know() {
        let m = made();
        let (new, old) = (m.hook("new", true), m.hook("old", false));
        m.process(900, "Push3", &line(&new));
        m.process(950, "Push3", &line(&old));
        assert!(!m.knows());
        m.process(950, "Push3", &line(&new));
        assert!(m.knows());
    }

    #[test]
    fn lines_that_say_nothing_are_a_no() {
        let m = made();
        let hook = m.hook("new", true);
        let good = line(&hook);
        let inode = fs::metadata(&hook).unwrap().ino().to_string();
        for bad in [
            good.replace(&inode, "nothing"),
            good.replace(&inode, ""),
            "/push_hook.so\n".to_owned(),
            format!("7f00-7f01 r-xp 0 fd:01 {inode} push_hook.so\n"),
        ] {
            m.process(900, "Push3", &bad);
            assert!(!m.knows(), "{bad}");
        }
        m.process(900, "Push3", &good);
        assert!(m.knows());
    }

    #[test]
    fn a_pipe_in_place_of_the_hook_does_not_hold_us() {
        let m = made();
        let pipe = m.hooks.join("push_hook.so");
        let made = std::process::Command::new("mkfifo").arg(&pipe).status();
        assert!(made.unwrap().success());
        m.process(900, "Push3", &line(&pipe));
        assert!(!m.knows());
    }
}
