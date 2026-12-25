//! SSH with a made-up Push: it runs the commands in a real shell, on this computer.
#![cfg(unix)]
use push_connect::{Error, Keys, Link, Release, Setup, Work, follow};
use russh::keys::ssh_key::private::Ed25519Keypair;
use russh::keys::{PrivateKey, PublicKey};
use russh::server::{Auth, ChannelOpenHandle, Config, Handler, Msg, Session, run_stream};
use russh::{Channel, ChannelId};
use std::io::Write;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use tokio::net::{TcpListener, TcpStream};

struct Push {
    knows: Option<PublicKey>,
    runs: Option<Child>,
}

impl Handler for Push {
    type Error = russh::Error;
    async fn auth_publickey(
        &mut self,
        user: &str,
        key: russh::server::VerifiedPublicKey<'_>,
    ) -> Result<Auth, russh::Error> {
        let ours = self
            .knows
            .as_ref()
            .is_some_and(|ours| ours.key_data() == key.public_key.key_data());
        Ok(if ours && user == "root" {
            Auth::Accept
        } else {
            Auth::reject()
        })
    }
    async fn channel_open_session(
        &mut self,
        _: Channel<Msg>,
        reply: ChannelOpenHandle,
        _: &mut Session,
    ) -> Result<(), russh::Error> {
        reply.accept().await;
        Ok(())
    }
    async fn exec_request(
        &mut self,
        id: ChannelId,
        data: &[u8],
        session: &mut Session,
    ) -> Result<(), russh::Error> {
        let mut sh = Command::new("sh");
        sh.arg("-c").arg(String::from_utf8_lossy(data).as_ref());
        self.runs = Some(
            sh.stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()?,
        );
        session.channel_success(id)
    }
    async fn data(
        &mut self,
        _: ChannelId,
        data: &[u8],
        _: &mut Session,
    ) -> Result<(), russh::Error> {
        Ok(self
            .runs
            .as_mut()
            .unwrap()
            .stdin
            .as_mut()
            .unwrap()
            .write_all(data)?)
    }
    async fn channel_eof(
        &mut self,
        id: ChannelId,
        session: &mut Session,
    ) -> Result<(), russh::Error> {
        let said = self.runs.take().unwrap().wait_with_output()?;
        session.data(id, said.stdout)?;
        session.extended_data(id, 1, said.stderr)?;
        session.exit_status_request(id, said.status.code().unwrap() as u32)?;
        session.eof(id)?;
        session.close(id)
    }
}

struct Bench {
    dir: PathBuf,
    keys: Keys,
}

impl Bench {
    fn new(name: &str) -> Bench {
        let dir = std::env::temp_dir().join(format!("push-connect-{name}-{}", std::process::id()));
        Bench {
            keys: Keys::open(&dir, "us").unwrap(),
            dir,
        }
    }
    /// Gives its port. `host_key`: number of its key. `most`: bytes, then the Wi-Fi goes.
    async fn push(&self, host_key: u8, knows: bool, most: u64) -> u16 {
        let mut config = Config::default();
        config.keys =
            vec![PrivateKey::new(Ed25519Keypair::from_seed(&[host_key; 32]).into(), "").unwrap()];
        config.auth_rejection_time = std::time::Duration::ZERO;
        let knows = knows.then(|| PublicKey::from_openssh(&self.keys.public().unwrap()).unwrap());
        let inner = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let to = inner.local_addr().unwrap();
        tokio::spawn(async move {
            let config = Arc::new(config);
            while let Ok((stream, _)) = inner.accept().await {
                let push = Push {
                    knows: knows.clone(),
                    runs: None,
                };
                if let Ok(session) = run_stream(config.clone(), stream, push).await {
                    tokio::spawn(session);
                }
            }
        });
        let outer = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = outer.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut us, _)) = outer.accept().await {
                tokio::spawn(async move {
                    let mut push = TcpStream::connect(to).await.unwrap();
                    let (from, mut back) = us.split();
                    let (mut answers, mut to) = push.split();
                    let mut from = tokio::io::AsyncReadExt::take(from, most);
                    tokio::select! {
                        _ = tokio::io::copy(&mut from, &mut to) => {}
                        _ = tokio::io::copy(&mut answers, &mut back) => {}
                    }
                });
            }
        });
        port
    }
    async fn open(&self, port: u16) -> Result<Link, Error> {
        Link::open("127.0.0.1", port, &self.keys).await
    }
}

impl Drop for Bench {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn new_key(got: Result<Link, Error>) -> (String, bool) {
    match got {
        Err(Error::NewKey { seen, first }) => (seen, first),
        Err(other) => panic!("{other}"),
        Ok(_) => panic!("it went on"),
    }
}

#[tokio::test]
async fn asks_about_a_new_key() {
    let b = Bench::new("new");
    let port = b.push(1, true, u64::MAX).await;
    let (seen, first) = new_key(b.open(port).await);
    assert!(first && seen.starts_with("ssh-ed25519 "));
    b.keys.trust(&seen).unwrap();
    b.open(port).await.unwrap().close().await;
    // an AbletonOS update, or another device
    let port = b.push(2, true, u64::MAX).await;
    let (other, first) = new_key(b.open(port).await);
    assert!(!first && other != seen);
    assert!(!new_key(b.open(port).await).1); // looking is not trusting
    // it lost our key
    b.keys.trust(&other).unwrap();
    let port = b.push(2, false, u64::MAX).await;
    assert_eq!(b.open(port).await.err(), Some(Error::NotPaired));
    assert_eq!(b.open(1).await.err(), Some(Error::NotFound));
}

#[tokio::test]
async fn runs_and_sends() {
    let b = Bench::new("run");
    let port = b.push(1, true, u64::MAX).await;
    b.keys.trust(&new_key(b.open(port).await).0).unwrap();
    let link = b.open(port).await.unwrap();
    let said = link
        .run("cat; echo no >&2; exit 3", b"hello")
        .await
        .unwrap();
    assert_eq!(
        (said.code, &said.out[..], &said.err[..]),
        (3, &b"hello"[..], &b"no\n"[..])
    );
    let file = b.dir.join("sent");
    let data: Vec<u8> = (0..3_000_000u32).map(|n| ((n * 7) >> 3) as u8).collect();
    link.send(file.to_str().unwrap(), &data).await.unwrap();
    assert!(std::fs::read(&file).unwrap() == data);
    assert!(matches!(
        link.send("/no/such/folder", b"x").await,
        Err(Error::Cut(_))
    ));
}

/// The Wi-Fi goes while a file is sent: an error, soon, and no half file under its name.
#[tokio::test]
async fn cut_while_sending() {
    let b = Bench::new("cut");
    let port = b.push(1, true, 1_000_000).await;
    b.keys.trust(&new_key(b.open(port).await).0).unwrap();
    let link = b.open(port).await.unwrap();
    let file = b.dir.join("sent");
    let sent = tokio::time::timeout(
        std::time::Duration::from_secs(20),
        link.send(file.to_str().unwrap(), &[7; 3_000_000]),
    );
    assert!(matches!(sent.await.unwrap(), Err(Error::Cut(_))));
    assert!(!file.exists());
}

/// A release whose program is a script. It writes down what it is asked, and works for two seconds.
fn release(dir: &std::path::Path) -> Release {
    const PROGRAM: &str = r#"#!/bin/sh
D=$(dirname "$0"); shift; echo "$*" >>"$D/asked"
case $1 in
look) echo '{"found":"none"}' ;;
state) [ -f "$D/state.json" ] && cat "$D/state.json" || echo null ;;
clean) rm -r "$D"; echo '{"ok":true}' ;;
repair) echo '{"error":"No space."}'; exit 1 ;;
*) echo '{"verb":"install","step":"files","done":false}' >"$D/state.json"
   (sleep 2; echo '{"verb":"install","step":"screen","done":true,"ok":true}' >"$D/state.new"; mv "$D/state.new" "$D/state.json") >/dev/null 2>&1 </dev/null &
   echo '{"ok":true}' ;;
esac
"#;
    let from = dir.join("made");
    std::fs::create_dir_all(from.join("x-1/push-manager")).unwrap();
    std::fs::write(from.join("x-1/push-manager/push-manager"), PROGRAM).unwrap();
    std::fs::write(from.join("manifest.json"), r#"{"version":"1"}"#).unwrap();
    std::fs::write(from.join("manifest.json.AB.minisig"), "signed").unwrap();
    let mut tar = Command::new("tar");
    tar.args(["-czf", "x-1.tar.gz", "x-1"]).current_dir(&from);
    assert!(tar.status().unwrap().success());
    Release::read(&from).unwrap()
}

/// Sent, started, the Wi-Fi goes, and the app finds the work again. A second one must wait.
#[tokio::test]
async fn follows_the_work() {
    let b = Bench::new("work");
    let release = release(&b.dir);
    assert_eq!(release.version, "1");
    let port = b.push(1, true, u64::MAX).await;
    b.keys.trust(&new_key(b.open(port).await).0).unwrap();
    let dir = b.dir.join("setup");
    let dir = dir.to_str().unwrap();
    let setup = Setup::at(b.open(port).await.unwrap(), dir);
    assert!(setup.state().await.unwrap().is_null());
    setup.clean().await.unwrap(); // nothing there
    setup.put(&release).await.unwrap();
    assert_eq!(setup.look().await.unwrap()["found"], "none");
    assert_eq!(
        setup.start(Work::Repair).await,
        Err(Error::Push("No space.".into()))
    );
    setup.start(Work::Uninstall { purge: true }).await.unwrap();
    assert_eq!(setup.put(&release).await, Err(Error::Busy));
    let tries = std::cell::Cell::new(0);
    let short = b.push(1, true, 9_000).await; // enough for some looks, then it is cut
    let open = async || {
        tries.set(tries.get() + 1);
        let port = if tries.get() == 1 { short } else { port };
        Ok(Setup::at(b.open(port).await?, dir))
    };
    let mut seen = Vec::new();
    let end = follow(open, |state| {
        seen.push(state.map_or("away".into(), |s| s["step"].to_string()))
    });
    assert_eq!(end.await.unwrap()["ok"], true);
    assert_eq!(seen.first().unwrap(), "\"files\"");
    assert_eq!(seen.last().unwrap(), "\"screen\"");
    let asked = std::fs::read_to_string(b.dir.join("setup/asked")).unwrap();
    assert!(asked.contains("\nuninstall -purge\n"), "{asked}");
    setup.put(&release).await.unwrap(); // again, over the old one
    setup.clean().await.unwrap();
    assert!(!b.dir.join("setup").exists());
}

/// The way back of a failed one lies in the folder: it stays.
#[tokio::test]
async fn keeps_the_way_back() {
    let b = Bench::new("back");
    let release = release(&b.dir);
    let port = b.push(1, true, u64::MAX).await;
    b.keys.trust(&new_key(b.open(port).await).0).unwrap();
    let dir = b.dir.join("setup");
    let setup = Setup::at(b.open(port).await.unwrap(), dir.to_str().unwrap());
    setup.put(&release).await.unwrap();
    std::fs::write(
        dir.join("state.json"),
        r#"{"verb":"install","done":true,"ok":false}"#,
    )
    .unwrap();
    setup.clean().await.unwrap();
    assert!(dir.join("setup").exists());
    // a link in its place, to somewhere else
    std::fs::remove_dir_all(&dir).unwrap();
    std::os::unix::fs::symlink(&b.dir, &dir).unwrap();
    assert!(matches!(setup.put(&release).await, Err(Error::Push(_))));
}
