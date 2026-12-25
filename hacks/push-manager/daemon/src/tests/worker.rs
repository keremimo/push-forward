//! A worker of its own for tests of routes: this test program starts itself again, with the front, the
//! limits and the end of the real one. Only its settings and its port come another way.

use super::go::{get_on, until};
use crate::front::Front;
use crate::link::Hello;
use crate::web::{self, App};
use axum::Router;
use rustix::process::{Pid, Signal, kill_process};
use serde_json::Value;
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::thread;
use std::time::Duration;

const DOOR: &str = "door: ";

/// The other side: what the program that `Worker::start` starts does.
pub fn begin(routes: impl FnOnce(Arc<App>) -> Router) -> ! {
    let mut lines = BufReader::new(io::stdin()).lines();
    let hello: Value = serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap();
    let hello = Hello::read(&hello["hello"]).unwrap();
    let door = TcpListener::bind("127.0.0.1:0").unwrap();
    door.set_nonblocking(true).unwrap();
    let front = Front {
        version: "1".into(),
        port: door.local_addr().unwrap().port(),
    };
    eprintln!("{DOOR}{}", front.port);
    web::exit(web::alone(hello, front, door, move |app| {
        let loud = app.clone();
        thread::spawn(move || {
            for _ in lines {
                loud.set_quiet(false);
            }
        });
        routes(app)
    }))
}

pub struct Worker {
    pub child: Child,
    log: PathBuf,
    say: ChildStdin,
    port: u16,
}

impl Worker {
    /// `hello`: {"hello": ...}. Its log is in `dir`.
    #[track_caller]
    pub fn start(command: Command, dir: &Path, hello: &str) -> Worker {
        let mut worker = Worker::spawn(command, dir, hello);
        worker.want_ready();
        worker
    }

    /// The same without waiting.
    pub fn spawn(mut command: Command, dir: &Path, hello: &str) -> Worker {
        static N: AtomicU32 = AtomicU32::new(0);
        let log = dir.join(format!("log{}", N.fetch_add(1, Ordering::Relaxed)));
        let mut child = command
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("TMPDIR", dir)
            .current_dir("/")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(File::create(&log).unwrap())
            .spawn()
            .unwrap();
        let mut say = child.stdin.take().unwrap();
        writeln!(say, "{hello}").unwrap();
        Worker {
            child,
            log,
            say,
            port: 0,
        }
    }

    #[track_caller]
    pub fn want_ready(&mut self) {
        until("a worker", || self.log().contains("ready for "));
        let log = self.log();
        let port = log.lines().find_map(|l| l.strip_prefix(DOOR)?.parse().ok());
        self.port = port.unwrap();
    }

    /// The end of a quiet start.
    pub fn loud(&self) {
        writeln!(&self.say, "loud").unwrap();
    }

    /// A new connection.
    #[track_caller]
    pub fn connect(&self) -> TcpStream {
        let to = TcpStream::connect(("127.0.0.1", self.port)).unwrap();
        to.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        to.set_nodelay(true).unwrap();
        to
    }

    /// One GET on a connection of its own: status and body.
    #[track_caller]
    pub fn get(&self, path: &str) -> (u16, String) {
        get_on(&mut self.connect(), path)
    }

    pub fn log(&self) -> String {
        fs::read_to_string(&self.log).unwrap()
    }

    /// As the watcher asks for it.
    pub fn end(&self) {
        let number = Pid::from_raw(self.child.id() as i32).unwrap();
        kill_process(number, Signal::TERM).unwrap();
    }

    /// Until it has ended.
    #[track_caller]
    pub fn want_end(&mut self, limit: Duration) -> ExitStatus {
        let start = std::time::Instant::now();
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                return status;
            }
            let log = self.log();
            assert!(start.elapsed() < limit, "still there, log: {log}");
            thread::sleep(Duration::from_millis(5));
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
