//! SSH to the Push, as root with our key.

use crate::{Error, Keys};
use russh::client::{self, Handle};
use russh::keys::{HashAlg, PrivateKeyWithHashAlg, PublicKey, PublicKeyOrCertificate};
use russh::{ChannelMsg, Disconnect};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::time::timeout;

const CONNECT: Duration = Duration::from_secs(10);
/// So long nothing at all: the Wi-Fi is gone.
const SILENCE: Duration = Duration::from_secs(30);
/// Of one answer. We ask for short JSON and a report.
const MOST: usize = 16 << 20;

pub struct Link {
    pub(crate) ssh: Handle<Eyes>,
}

/// What a command said.
#[derive(Debug, PartialEq)]
pub struct Said {
    pub code: u32,
    pub out: Vec<u8>,
    pub err: Vec<u8>,
}

/// Looks at the key of the Push before anything is said.
pub(crate) struct Eyes {
    known: Option<String>,
    seen: Arc<Mutex<Option<String>>>,
}

impl client::Handler for Eyes {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        key: &PublicKeyOrCertificate,
    ) -> Result<bool, russh::Error> {
        let PublicKeyOrCertificate::PublicKey { key, .. } = key else {
            return Ok(false); // a Push has no certificate
        };
        let key = PublicKey::from(key.key_data().clone()).to_openssh()?; // no comment in it
        let same = self.known.as_ref() == Some(&key);
        *self.seen.lock().unwrap() = Some(key);
        Ok(same)
    }
}

fn cut(e: impl std::fmt::Display) -> Error {
    Error::Cut(e.to_string())
}

impl Link {
    pub async fn open(host: &str, port: u16, keys: &Keys) -> Result<Link, Error> {
        let known = keys.push()?;
        let first = known.is_none();
        let seen = Arc::new(Mutex::new(None));
        let mut config = client::Config::default();
        config.inactivity_timeout = Some(SILENCE);
        config.keepalive_interval = Some(SILENCE / 6);
        let to = timeout(CONNECT, tokio::net::TcpStream::connect((host, port))).await;
        let to = to
            .map_err(|_| Error::NotFound)?
            .map_err(|_| Error::NotFound)?;
        let eyes = Eyes {
            known: known.clone(),
            seen: seen.clone(),
        };
        let ssh = timeout(CONNECT, client::connect_stream(Arc::new(config), to, eyes))
            .await
            .map_err(cut)?;
        let mut ssh = match (ssh, seen.lock().unwrap().take()) {
            (Ok(ssh), _) => ssh,
            (Err(_), Some(seen)) if known.as_ref() != Some(&seen) => {
                return Err(Error::NewKey { seen, first });
            }
            (Err(e), _) => return Err(cut(e)),
        };
        let ours = PrivateKeyWithHashAlg::new(Arc::new(keys.ours.clone()), Some(HashAlg::Sha512));
        let said = timeout(CONNECT, ssh.authenticate_publickey("root", ours))
            .await
            .map_err(cut)?;
        match said.map_err(cut)?.success() {
            true => Ok(Link { ssh }),
            false => Err(Error::NotPaired),
        }
    }

    /// `input` goes to its stdin.
    pub async fn run(&self, command: &str, input: &[u8]) -> Result<Said, Error> {
        let mut channel = self.ssh.channel_open_session().await.map_err(cut)?;
        channel.exec(true, command).await.map_err(cut)?;
        // both ways at once: a command that says much while it reads must not hang us
        let to = channel.make_writer();
        let send = async move {
            use tokio::io::AsyncWriteExt;
            let mut to = to;
            let _ = to.write_all(input).await; // it ended early: its exit code says why
            let _ = to.shutdown().await;
        };
        let hear = async {
            let (mut code, mut out, mut err) = (None, Vec::new(), Vec::new());
            while let Some(heard) = channel.wait().await {
                match heard {
                    ChannelMsg::Data { data } => out.extend_from_slice(&data),
                    ChannelMsg::ExtendedData { data, .. } => err.extend_from_slice(&data),
                    ChannelMsg::ExitStatus { exit_status } => code = Some(exit_status),
                    _ => {}
                }
                if out.len() + err.len() > MOST {
                    return Err(cut("too long an answer"));
                }
            }
            // no exit code: the Push went away, or the command was killed
            code.map(|code| Said { code, out, err })
                .ok_or_else(|| cut("no end of the command"))
        };
        // the answer decides: after a cut the sending side can wait for room forever
        tokio::pin!(hear);
        tokio::select! {
            said = &mut hear => said,
            () = send => hear.await,
        }
    }

    /// A whole file, only for root. `path` is one of ours, without a quote in it.
    pub async fn send(&self, path: &str, data: &[u8]) -> Result<(), Error> {
        assert!(!path.contains('\''));
        // the size: a cut connection looks like the end of the file to cat
        let command = format!(
            "umask 077 && cat >'{path}.new' && [ \"$(wc -c <'{path}.new')\" -eq {} ] && mv '{path}.new' '{path}'",
            data.len()
        );
        let said = self.run(&command, data).await?;
        match said.code {
            0 => Ok(()),
            _ => Err(cut(String::from_utf8_lossy(&said.err).trim())),
        }
    }

    pub async fn close(self) {
        let _ = self.ssh.disconnect(Disconnect::ByApplication, "", "").await;
    }
}
