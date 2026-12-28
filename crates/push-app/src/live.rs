//! The line to the PushHack Remote Script in Live: JSON, one object in a line.

use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::Duration;

#[derive(Clone, Debug, PartialEq)]
pub enum LiveMsg {
    /// Connected, and this is the version of the script.
    Up(String),
    /// An answer, or a topic.
    Line(Value),
    Lost,
}

/// Live can be busy for a while, but its end of the line must not fill up.
const LIMIT: Duration = Duration::from_secs(2);

/// Sends to the Live that is there now, if any.
#[derive(Clone, Default)]
pub struct Sender(Arc<Mutex<Option<TcpStream>>>);

impl Sender {
    fn set(&self, s: Option<TcpStream>) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = s;
    }

    /// Ends the line. `run` sees that, and connects again.
    pub fn hang_up(&self) {
        if let Some(s) = self.0.lock().unwrap_or_else(PoisonError::into_inner).take() {
            let _ = s.shutdown(std::net::Shutdown::Both);
        }
    }

    pub fn send(&self, v: &Value) {
        let mut to = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(s) = to.as_mut()
            && s.write_all(format!("{v}\n").as_bytes()).is_err()
        {
            // half a line may be out: end it, `run` sees that and connects again
            let _ = s.shutdown(std::net::Shutdown::Both);
            *to = None;
        }
    }
}

/// Connects, says hello, passes on each line. Again after `pause` when it ends. Ends when `on` says false.
pub fn run(
    addr: SocketAddr,
    sender: &Sender,
    pause: Duration,
    mut on: impl FnMut(LiveMsg) -> bool,
) {
    loop {
        let up = talk(addr, sender, &mut on);
        sender.set(None);
        match up {
            None => return,
            Some(true) if !on(LiveMsg::Lost) => return,
            Some(_) => thread::sleep(pause),
        }
    }
}

/// None: we shall end. Else: was it up?
fn talk(addr: SocketAddr, sender: &Sender, on: &mut impl FnMut(LiveMsg) -> bool) -> Option<bool> {
    let connect = || {
        let s = TcpStream::connect_timeout(&addr, LIMIT)?;
        s.set_write_timeout(Some(LIMIT))?;
        s.set_nodelay(true)?;
        Ok::<_, std::io::Error>((s.try_clone()?, s))
    };
    let Ok((read, write)) = connect() else {
        return Some(false);
    };
    sender.set(Some(write));
    sender.send(&json!({"cmd": "hello", "id": 0}));
    let (mut r, mut line, mut up) = (BufReader::new(read), vec![], false);
    loop {
        line.clear();
        if !matches!(r.read_until(b'\n', &mut line), Ok(1..)) {
            return Some(up);
        }
        let Ok(v) = serde_json::from_slice::<Value>(&line) else {
            continue;
        };
        let m = if up {
            LiveMsg::Line(v)
        } else if v["id"] == 0 {
            up = true;
            LiveMsg::Up(v["data"]["script_version"].as_str().unwrap_or("?").into())
        } else {
            continue;
        };
        if !on(m) {
            return None;
        }
    }
}
