use super::*;
use crate::tests::go::Folder;

const MAPS: &str = "7f00-7f01 r-xp 00000000 08:01 1 /opt/push3/Push3\n";
const HOOKED: &str = "7f00-7f01 r-xp 00000000 08:01 1 /opt/push3/Push3\n7f02-7f03 r-xp 00000000 08:01 2 /data/push-hack/hacks/push-display/push_hook.so\n";
const ENV: &str = "PYTHONHOME=/opt/x\0";
const ENV_HOOK: &str =
    "PYTHONHOME=/opt/x\0LD_PRELOAD=/data/push-hack/hacks/push-display/push_hook.so\0";
const CANNOT: &str = "cannot be read";

/// comm, cmdline, maps, environ
type Fake = [&'static str; 4];

const fn push3(maps: &'static str, environment: &'static str) -> Fake {
    ["Push3", "/opt/push3/Push3\0--x\0", maps, environment]
}
pub const PLAIN: Fake = push3(MAPS, ENV);
pub const HOOK: Fake = push3(HOOKED, ENV_HOOK);
pub const UNREADABLE: Fake = push3(CANNOT, CANNOT);
pub const LAUNCHER: Fake = ["XPython3Exe", "/opt/push3/XPython3Exe\0", MAPS, ENV];
pub const LAUNCHER_HOOK: Fake = ["XPython3Exe", "/opt/push3/XPython3Exe\0", HOOKED, ENV_HOOK];
const LIVE: Fake = ["MainThread", "/opt/push3/Live\0", HOOKED, ENV_HOOK];

/// A made-up /proc. CANNOT: root reads all but a folder.
pub fn procs(all: &[Fake]) -> Folder {
    let proc = Folder::new();
    for (i, one) in all.iter().enumerate() {
        let process = proc.0.join((70 + i).to_string());
        fs::create_dir(&process).unwrap();
        for (name, text) in ["comm", "cmdline", "maps", "environ"].iter().zip(one) {
            let path = process.join(name);
            match *text == CANNOT {
                true => fs::create_dir(path).unwrap(),
                false => fs::write(path, text).unwrap(),
            }
        }
    }
    proc
}

#[test]
fn the_process_says_if_it_has_the_hook() {
    const REPLACED: &str = "7f02-7f03 r-xp 0 08:01 2 /data/x/push_hook.so (deleted)\n";
    let all: [(&str, &[Fake], Hook); 15] = [
        ("nothing runs", &[], Hook::Gone),
        ("only others have it", &[LIVE, LAUNCHER_HOOK], Hook::Gone),
        (
            "log of Push3 is open",
            &[["tail", "tail\0/opt/push3/Push3.log\0", MAPS, ENV]],
            Hook::Gone,
        ),
        ("no hook", &[LIVE, LAUNCHER_HOOK, PLAIN], Hook::No),
        ("hook", &[HOOK], Hook::Yes),
        ("hook file replaced", &[push3(REPLACED, ENV)], Hook::Yes),
        (
            "by command line",
            &[["MainThread", "/opt/push3/Push3\0", HOOKED, ENV]],
            Hook::Yes,
        ),
        ("maps cannot be read", &[push3(CANNOT, ENV)], Hook::Unknown),
        (
            "environ cannot be read",
            &[push3(MAPS, CANNOT)],
            Hook::Unknown,
        ),
        (
            "just started, not loaded",
            &[push3(MAPS, ENV_HOOK)],
            Hook::Yes,
        ),
        (
            "just started, nothing yet",
            &[push3(MAPS, "")],
            Hook::Unknown,
        ),
        ("ended, not collected", &[push3("", "")], Hook::Unknown),
        (
            "name cannot be read",
            &[PLAIN, [CANNOT, CANNOT, MAPS, ENV]],
            Hook::Unknown,
        ),
        (
            "two, one has it",
            &[PLAIN, UNREADABLE, HOOK, PLAIN],
            Hook::Yes,
        ),
        (
            "two, one cannot be read",
            &[PLAIN, push3(CANNOT, ENV), PLAIN],
            Hook::Unknown,
        ),
    ];
    for (name, list, want) in all {
        assert_eq!(hook_in(&procs(list).0), want, "{name}");
    }
    assert_eq!(hook_in(Path::new("/none")), Hook::Unknown);
}

#[test]
fn the_age_is_that_of_the_youngest_push3() {
    let proc = procs(&[PLAIN, PLAIN, LIVE]);
    let put = |name: &str, text: &str| fs::write(proc.0.join(name), text).unwrap();
    let age = || age(&Proc(proc.0.clone()));
    assert_eq!(age(), None);
    put("uptime", "100.50 1.0\n");
    let stat = |ticks: u32| format!("70 (a b) c) S {} {ticks} 9 9\n", "1 ".repeat(18).trim());
    put("70/stat", &stat(5000));
    put("71/stat", &stat(9000));
    put("72/stat", &stat(10000));
    assert_eq!(age(), Some(Duration::from_millis(10_500)));
    put("71/stat", "71 (Push3) S 1");
    assert_eq!(age(), Some(Duration::from_millis(50_500)));
}
