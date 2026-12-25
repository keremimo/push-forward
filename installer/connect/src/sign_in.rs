//! A plugin on the Push signs in with a page in the browser of this computer. The page ends at
//! `http://localhost:PORT/`, and there the plugin waits, but on the Push. So for as long as it waits, we
//! listen on this port of this computer, and give each connection through SSH to the same port there. The
//! Push says which port: it looks if the plugin's own program has it. Never another one, and only loopback on
//! both ends. Design: plans/2026-12-25-plugin-sign-in.md.

use crate::{Error, Link};
use russh::client::Msg;
use russh::{ChannelStream, Error as Ssh};
use serde_json::Value;
use std::future::poll_fn;
use std::io::ErrorKind;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::Arc;
use std::task::Poll;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt, copy_bidirectional};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinSet;
use tokio::time::{Instant, interval, timeout};

/// Port of the web page on the Push.
pub const MANAGER: u16 = 7701;
const TICK: Duration = Duration::from_secs(1);
/// For one answer of the Push.
const ANSWER: Duration = Duration::from_secs(10);
const LONG: u64 = 64 << 10;
/// So long we listen for one sign-in. The Push ends it then too.
const MOST: Duration = Duration::from_secs(15 * 60);
/// Connections at the same time, and how long one may last.
const MANY: usize = 16;
const ONE: Duration = Duration::from_secs(120);
/// Is somebody there? On Windows a closed port says so only after 2 s.
const KNOCK: Duration = Duration::from_millis(300);
/// The system's, and the ones of our own programs on the Push. It never names one of them.
const LOWEST: u16 = 1024;
const OURS: std::ops::RangeInclusive<u16> = 7701..=7710;

#[derive(Clone, Debug, PartialEq)]
pub enum SignIn {
    /// No plugin waits.
    None,
    /// It can go on in the browser now.
    Open { plugin: String, port: u16 },
    /// Another program of this computer has the port.
    Taken { plugin: String, port: u16 },
}

/// Where the plugin waits on the Push.
#[derive(Clone, Debug, PartialEq)]
struct Wants {
    plugin: String,
    port: u16,
    at: IpAddr,
}

/// Until the connection to the Push ends, or until it is dropped: then nothing listens any more. `manager`:
/// `MANAGER`, another one only for tests. `see` gets each change, and the first state.
pub async fn sign_ins(link: Link, manager: u16, mut see: impl FnMut(SignIn)) -> Result<(), Error> {
    let link = Arc::new(link);
    let mut tick = interval(TICK);
    let mut last: Option<Option<Wants>> = None;
    let mut since = Instant::now();
    let mut doors = Vec::new();
    let mut running = JoinSet::new(); // they end with us
    loop {
        tokio::select! {
            page = next(&doors) => if let Some(Some(wants)) = &last && running.len() < MANY {
                running.spawn(pass(link.clone(), page, wants.clone()));
            },
            Some(_) = running.join_next() => {}
            _ = tick.tick() => {
                let wants = ask(&link, manager).await?;
                if last.as_ref() != Some(&wants) {
                    // an answer that is on its way goes on in `running`
                    doors.clear();
                    since = Instant::now();
                    see(match &wants {
                        None => SignIn::None,
                        Some(Wants { plugin, port, .. }) => {
                            let (plugin, port) = (plugin.clone(), *port);
                            match listen(port).await {
                                Some(new) => {
                                    doors = new;
                                    SignIn::Open { plugin, port }
                                }
                                None => SignIn::Taken { plugin, port },
                            }
                        }
                    });
                    last = Some(wants);
                } else if since.elapsed() > MOST && !doors.is_empty() {
                    doors.clear();
                    see(SignIn::None);
                }
            }
        }
    }
}

/// The next connection of the browser. Without `doors`: never.
async fn next(doors: &[TcpListener]) -> TcpStream {
    poll_fn(|cx| {
        for door in doors {
            if let Poll::Ready(Ok((page, _))) = door.poll_accept(cx) {
                return Poll::Ready(page);
            }
        }
        Poll::Pending // after an error the next tick looks again
    })
    .await
}

/// `localhost` can be both. None: another program has it.
async fn listen(port: u16) -> Option<Vec<TcpListener>> {
    let both: [IpAddr; 2] = [Ipv4Addr::LOCALHOST.into(), Ipv6Addr::LOCALHOST.into()];
    for at in both {
        // a Mac lets us in beside a program that listens on all addresses, and we would take its visitors
        if let Ok(Ok(_)) = timeout(KNOCK, TcpStream::connect((at, port))).await {
            return None;
        }
    }
    let mut doors = Vec::new();
    for at in both {
        match TcpListener::bind((at, port)).await {
            Ok(door) => doors.push(door),
            Err(e) if at.is_ipv6() && e.kind() == ErrorKind::AddrNotAvailable => {} // it has no IPv6
            Err(_) => return None,
        }
    }
    Some(doors)
}

async fn pass(link: Arc<Link>, mut page: TcpStream, wants: Wants) {
    let there = open(&link, wants.at, wants.port);
    if let Ok(Ok(mut plugin)) = timeout(ANSWER, there).await {
        let _ = timeout(ONE, copy_bidirectional(&mut page, &mut plugin)).await;
    }
}

/// A connection that begins on the Push, to one of its own ports.
async fn open(link: &Link, at: IpAddr, port: u16) -> Result<ChannelStream<Msg>, Ssh> {
    let from = Ipv4Addr::LOCALHOST.to_string();
    let channel = link
        .ssh
        .channel_open_direct_tcpip(at.to_string(), port.into(), from, 0);
    Ok(channel.await?.into_stream())
}

/// Which plugin waits, if one does?
async fn ask(link: &Link, manager: u16) -> Result<Option<Wants>, Error> {
    let cut = |e: String| Error::Cut(e);
    let asked = async {
        let mut push = match open(link, Ipv4Addr::LOCALHOST.into(), manager).await {
            Ok(push) => push,
            Err(Ssh::ChannelOpenFailure(_)) => {
                let why = "Its web page does not answer. Restart your Push and try again.";
                return Err(Error::Push(why.into()));
            }
            Err(e) => return Err(cut(e.to_string())),
        };
        let asks = format!(
            "GET /api/plugins/window/sign-in HTTP/1.1\r\nHost: 127.0.0.1:{manager}\r\nConnection: close\r\n\r\n"
        );
        let sent = push.write_all(asks.as_bytes()).await;
        sent.map_err(|e| cut(e.to_string()))?;
        let mut said = Vec::new();
        let read = push.take(LONG).read_to_end(&mut said).await;
        read.map_err(|e| cut(e.to_string()))?;
        read_answer(&String::from_utf8_lossy(&said))
    };
    let asked = timeout(ANSWER, asked).await;
    asked.map_err(|_| cut("no answer".into()))?
}

fn read_answer(said: &str) -> Result<Option<Wants>, Error> {
    let status = said.split(' ').nth(1).unwrap_or_default();
    let body = said.split_once("\r\n\r\n").map(|(_, body)| body);
    let answer: Option<Value> = body.and_then(|body| serde_json::from_str(body).ok());
    let answer = match (status, answer) {
        ("200", Some(answer)) if answer.get("port").is_some() => answer,
        ("", _) => return Err(Error::Cut("no answer".into())),
        ("200" | "404", _) => {
            let why = "The version on your Push cannot do this yet. Update it first.";
            return Err(Error::Push(why.into()));
        }
        (status, _) => {
            return Err(Error::Push(format!(
                "Its web page has an error ({status})."
            )));
        }
    };
    let port = answer["port"].as_u64().and_then(|n| u16::try_from(n).ok());
    let at = answer["at"].as_str().and_then(|at| at.parse().ok());
    let plugin = answer["plugin"].as_str().unwrap_or("A plugin").to_owned();
    let (Some(port), Some(at)) = (port, at) else {
        return Ok(None);
    };
    let is_fine = |at: IpAddr| at == Ipv4Addr::LOCALHOST || at == Ipv6Addr::LOCALHOST;
    let good = is_fine(at) && port >= LOWEST && !OURS.contains(&port);
    Ok(good.then_some(Wants { plugin, port, at }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_port_of_a_plugin() {
        let read = |body: &str| read_answer(&format!("HTTP/1.1 200 OK\r\na: b\r\n\r\n{body}"));
        let port = |port: u32, at: &str| {
            let said = read(&format!(r#"{{"plugin":"A","port":{port},"at":"{at}"}}"#));
            said.unwrap().map(|wants| wants.port)
        };
        assert_eq!(port(8080, "127.0.0.1"), Some(8080));
        assert_eq!(port(8080, "::1"), Some(8080));
        for bad in [
            (22, "127.0.0.1"),
            (7701, "127.0.0.1"),
            (7704, "::1"),
            (70000, "127.0.0.1"),
            (8080, "192.168.1.5"),
            (8080, "0.0.0.0"),
            (8080, "push.local"),
        ] {
            assert_eq!(port(bad.0, bad.1), None, "{bad:?}");
        }
        assert_eq!(read(r#"{"plugin":null,"port":null,"at":null}"#), Ok(None));
        let old = read_answer("HTTP/1.1 404 Not Found\r\n\r\n404 page not found");
        assert!(matches!(old, Err(Error::Push(why)) if why.contains("Update")));
        assert!(matches!(read_answer(""), Err(Error::Cut(_))));
    }
}
