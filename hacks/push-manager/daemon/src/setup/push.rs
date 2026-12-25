//! The parts of an install that need a real Push: services, Live, the Push app. Tests have their own.

use crate::brand::NAME;
use crate::https::Client;
use crate::safestart::{Hook, hook_in};
use crate::short::output;
use crate::update::finish::{Services, System};
use rustix::fs::statvfs;
use serde_json::Value;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::process::Command;
use std::thread::sleep;
use std::time::{Duration, Instant};

const MANAGER: (&str, u16) = ("127.0.0.1", 7701);
const PLUGINS: &str = "http://127.0.0.1:7701/api/plugins";
/// Of one of our shell pieces. Live's end and start are in it.
const SHELL: Duration = Duration::from_secs(300);
/// Until somebody has answered Live's question.
const ANSWER: Duration = Duration::from_secs(15 * 60);
/// Push Manager has just started.
const READY: Duration = Duration::from_secs(30);
const SECOND: Duration = Duration::from_secs(1);

pub trait Push: Services {
    /// Runs it with these variables. Err: how it ended, and what it said.
    fn sh(&mut self, text: &str, with: &[(&str, &str)]) -> Result<String, (String, String)>;
    /// Is our screen in the Push app that runs now?
    fn hook(&mut self) -> Hook;
    /// Push Manager works on something that we would cut off.
    fn is_busy(&mut self) -> bool;
    /// The Push Manager that runs has `restart`. The original has not.
    fn can_restart(&mut self) -> bool;
    /// Restarts Live and the Push app, after Live's own question about changes. `asks`: it waits for an
    /// answer on the Push. Err: Live runs as before, or does not come back.
    fn restart(&mut self, asks: &mut dyn FnMut(bool)) -> Result<(), String>;
    /// Bytes. None: not known.
    fn free(&self, folder: &Path) -> Option<u64>;
}

impl Push for System {
    fn sh(&mut self, text: &str, with: &[(&str, &str)]) -> Result<String, (String, String)> {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", text]).envs(with.iter().copied());
        output(command, true, SHELL)
    }

    fn hook(&mut self) -> Hook {
        // Three looks: it can start just now
        for _ in 0..2 {
            match hook_in(Path::new("/proc")) {
                Hook::Yes => return Hook::Yes,
                _ => sleep(SECOND),
            }
        }
        hook_in(Path::new("/proc"))
    }

    fn is_busy(&mut self) -> bool {
        plugins().is_some_and(|all| all["restarting"] == true || all["job"]["running"] == true)
    }

    fn can_restart(&mut self) -> bool {
        plugins().is_some_and(|all| all["restarting"].is_boolean())
    }

    fn restart(&mut self, asks: &mut dyn FnMut(bool)) -> Result<(), String> {
        let start = Instant::now();
        while let Err(why) = post("/api/plugins/restart") {
            if start.elapsed() > READY {
                return Err(why);
            }
            sleep(SECOND);
        }
        let start = Instant::now();
        let mut silent = 0;
        while start.elapsed() < ANSWER {
            sleep(SECOND);
            let Some(all) = plugins() else {
                silent += 1;
                if silent > 30 {
                    return Err("Push Manager does not answer".into());
                }
                continue;
            };
            silent = 0;
            asks(all["asks"] == true);
            if all["restarting"] != true {
                return match all["error"].as_str().unwrap_or_default() {
                    "" => Ok(()),
                    why => Err(why.into()),
                };
            }
        }
        Err("Nobody answered on your Push".into())
    }

    fn free(&self, folder: &Path) -> Option<u64> {
        let disk = statvfs(folder).ok()?;
        Some(disk.f_bavail.saturating_mul(disk.f_frsize))
    }
}

fn plugins() -> Option<Value> {
    let client = Client::new("setup".into());
    let answer = client.get(PLUGINS, &[], Duration::from_secs(5)).ok()?;
    serde_json::from_slice(&answer.all(4 << 20).ok()?).ok()
}

/// Our own server on this Push, no body.
fn post(path: &str) -> Result<(), String> {
    let ask = || {
        let mut stream = TcpStream::connect(MANAGER)?;
        stream.set_read_timeout(Some(Duration::from_secs(10)))?;
        let head = "Host: localhost:7701\r\nContent-Length: 0\r\nConnection: close";
        write!(stream, "POST {path} HTTP/1.1\r\n{head}\r\n\r\n")?;
        let mut said = String::new();
        stream.take(1 << 20).read_to_string(&mut said)?;
        Ok(said)
    };
    let said = ask().map_err(|e: std::io::Error| format!("{NAME} does not answer: {e}"))?;
    let (head, body) = said.split_once("\r\n\r\n").unwrap_or_default();
    match head.split(' ').nth(1) {
        Some("200") => Ok(()),
        _ => Err(body.trim().into()),
    }
}
