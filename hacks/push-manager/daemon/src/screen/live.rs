//! Our Remote Script in Live, on a port of this Push. A line of JSON each way.

use serde_json::{Value, json};
use std::io::{self, BufRead, BufReader, ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

const CONNECT: Duration = Duration::from_secs(2);
/// Of a line.
const MOST: u64 = 4 << 20;

/// One question. It runs on the engine thread of Live: ask rarely, and nothing large.
pub fn call(
    at: SocketAddr,
    ns: &str,
    cmd: &str,
    args: Value,
    limit: Duration,
) -> io::Result<Value> {
    let mut ask = json!({"id": 1, "ns": ns, "cmd": cmd});
    if let (Some(ask), Value::Object(args)) = (ask.as_object_mut(), args) {
        ask.extend(args);
    }
    let mut stream = TcpStream::connect_timeout(&at, CONNECT)?;
    stream.set_read_timeout(Some(limit))?;
    stream.set_write_timeout(Some(limit))?;
    stream.write_all(format!("{ask}\n").as_bytes())?;
    let mut line = Vec::new();
    BufReader::new(stream)
        .take(MOST)
        .read_until(b'\n', &mut line)?;
    let old = || io::Error::new(ErrorKind::InvalidData, "the Remote Script is too old");
    let mut answer: Value = serde_json::from_slice(&line).map_err(|_| old())?;
    match answer["ok"].as_bool() {
        Some(true) => Ok(answer["data"].take()),
        Some(false) => Err(io::Error::other(answer["error"].to_string())),
        None => Err(old()),
    }
}

/// Events of one topic, each as it happens. Comes back when Live has gone.
pub fn follow(at: SocketAddr, topic: &str, mut each: impl FnMut(Value)) -> io::Result<()> {
    let mut stream = TcpStream::connect_timeout(&at, CONNECT)?;
    let ask = json!({"id": 1, "cmd": "subscribe", "topics": [topic]});
    stream.write_all(format!("{ask}\n").as_bytes())?;
    let mut from = BufReader::new(stream);
    let mut line = Vec::new();
    loop {
        line.clear();
        from.by_ref().take(MOST).read_until(b'\n', &mut line)?;
        if line.last() != Some(&b'\n') {
            return Ok(());
        }
        let Ok(mut event) = serde_json::from_slice::<Value>(&line) else {
            continue;
        };
        if event["t"] == "event" && event["topic"] == topic {
            each(event["data"].take());
        }
    }
}
