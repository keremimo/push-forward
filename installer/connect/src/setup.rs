//! What the app wants from the Push: send the release, look, start the work, follow it. The work itself is
//! done there, by the program in the release: plans/2026-12-25-installer-app.md, "Interface of -setup".

use crate::{Error, Keys, Link};
use serde_json::Value;
use std::fs;
use std::path::Path;
use std::time::Duration;
use tokio::time::{Instant, sleep};

/// The Push looks for this name before it changes anything.
const FOLDER: &str = "/data/push-hack-setup";
const TICK: Duration = Duration::from_millis(400);
/// So long the Push may be away while it works: a user walks out of the Wi-Fi and comes back.
const AWAY: Duration = Duration::from_secs(600);

/// The release in the app.
pub struct Release {
    pub version: String,
    manifest: Vec<u8>,
    signature: (String, Vec<u8>),
    archive: (String, Vec<u8>),
}

fn folder(e: impl std::fmt::Display) -> Error {
    Error::Folder(e.to_string())
}

impl Release {
    /// `dir` has manifest.json, one .minisig and one .tar.gz. The Push checks them, not we.
    pub fn read(dir: &Path) -> Result<Release, Error> {
        let one = |end: &str| {
            let all = fs::read_dir(dir).map_err(folder)?;
            let mut names = all.filter_map(|file| file.ok()?.file_name().into_string().ok());
            let name = names.find(|name| name.ends_with(end));
            let name = name.ok_or_else(|| folder(format!("no {end} in the app")))?;
            // it goes into a command
            let good = |c: char| c.is_ascii_alphanumeric() || "._-".contains(c);
            if !name.chars().all(good) || name.starts_with(['-', '.']) {
                return Err(folder(format!("{name}: not a good name")));
            }
            let data = fs::read(dir.join(&name)).map_err(folder)?;
            Ok((name, data))
        };
        let manifest = fs::read(dir.join("manifest.json")).map_err(folder)?;
        let said: Value = serde_json::from_slice(&manifest).map_err(folder)?;
        let version = said["version"].as_str().unwrap_or_default().to_owned();
        Ok(Release {
            version,
            manifest,
            signature: one(".minisig")?,
            archive: one(".tar.gz")?,
        })
    }
}

/// On the Push, in its folder there.
pub struct Setup {
    link: Link,
    dir: String,
}

impl Setup {
    pub fn new(link: Link) -> Setup {
        Setup::at(link, FOLDER)
    }

    /// Another folder: only for tests.
    pub fn at(link: Link, dir: &str) -> Setup {
        Setup {
            link,
            dir: dir.into(),
        }
    }

    pub async fn close(self) {
        self.link.close().await;
    }

    async fn sh(&self, command: &str) -> Result<(), Error> {
        let said = self.link.run(command, b"").await?;
        match said.code {
            0 => Ok(()),
            _ => Err(Error::Push(
                String::from_utf8_lossy(&said.err).trim().into(),
            )),
        }
    }

    /// `Null`: none yet. Of the work that runs, or the last one.
    pub async fn state(&self) -> Result<Value, Error> {
        let dir = &self.dir;
        let there = self
            .link
            .run(&format!("test -x '{dir}/setup'"), b"")
            .await?;
        match there.code {
            0 => self.ask("state").await,
            _ => Ok(Value::Null),
        }
    }

    /// Sends the release. Changes nothing of what is installed. Never over work that runs.
    pub async fn put(&self, release: &Release) -> Result<(), Error> {
        let dir = &self.dir;
        // -O: /data is not only root's. Somebody else's folder is not for us
        self.sh(&format!(
            "umask 077; mkdir '{dir}' 2>/dev/null; if [ -L '{dir}' ] || [ ! -O '{dir}' ]; then echo '{dir} is not ours' >&2; exit 1; fi; chmod 700 '{dir}'"
        ))
        .await?;
        let state = self.state().await?;
        if !state.is_null() && state["done"] != true {
            return Err(Error::Busy);
        }
        self.sh(&format!("cd '{dir}' && rm -f ./*.tar.gz ./*.minisig"))
            .await?;
        let (archive, data) = &release.archive;
        self.link.send(&format!("{dir}/{archive}"), data).await?;
        self.link
            .send(&format!("{dir}/manifest.json"), &release.manifest)
            .await?;
        let (name, signature) = &release.signature;
        self.link.send(&format!("{dir}/{name}"), signature).await?;
        let top = archive.trim_end_matches(".tar.gz");
        self.sh(&format!(
            "umask 077; cd '{dir}' && tar -xzOf '{archive}' '{top}/push-manager/push-manager' >setup.new && chmod 700 setup.new && mv setup.new setup"
        ))
        .await
    }

    /// Runs the program of the release there.
    async fn ask(&self, words: &str) -> Result<Value, Error> {
        let said = self
            .link
            .run(&format!("'{}/setup' -setup {words}", self.dir), b"")
            .await?;
        let answer: Value = serde_json::from_slice(&said.out).unwrap_or_default();
        match (said.code, answer["error"].as_str()) {
            (0, _) => Ok(answer),
            (_, Some(why)) => Err(Error::Push(why.into())),
            (code, None) => {
                let why = String::from_utf8_lossy(&said.err);
                Err(Error::Push(format!("{} (exit {code})", why.trim())))
            }
        }
    }

    /// Changes nothing.
    pub async fn look(&self) -> Result<Value, Error> {
        self.ask("look").await
    }

    /// The Push goes on alone after it.
    pub async fn start(&self, work: Work) -> Result<(), Error> {
        let words = match work {
            Work::Install => "install",
            Work::Repair => "repair",
            Work::Uninstall { purge: false } => "uninstall",
            Work::Uninstall { purge: true } => "uninstall -purge",
        };
        self.ask(words).await.map(drop)
    }

    pub async fn report(&self) -> Result<String, Error> {
        let said = self.ask("report").await?;
        Ok(said["text"].as_str().unwrap_or_default().into())
    }

    /// Takes the folder away. Not after work that did not end well: what was there before can be in it.
    pub async fn clean(&self) -> Result<(), Error> {
        let state = self.state().await?;
        if !state.is_null() && state["ok"] != true && state["verb"].is_string() {
            return Ok(());
        }
        let dir = &self.dir;
        let there = self
            .link
            .run(&format!("test -x '{dir}/setup'"), b"")
            .await?;
        match there.code {
            0 => self.ask("clean").await.map(drop),
            _ => Ok(()),
        }
    }

    /// Takes our key off the Push. The next time it asks for a code again.
    pub async fn forget(&self, keys: &Keys) -> Result<(), Error> {
        let public = keys.public()?;
        let key = public.split(' ').nth(1).unwrap_or_default();
        const FILE: &str = "/data/settings/ssh/authorized_keys";
        // in its place: owner and mode stay. grep says 1 if no line is left: fine
        self.sh(&format!(
            "F={FILE}; grep -vF '{key}' $F >$F.new; [ $? -le 1 ] && cat $F.new >$F && rm $F.new && ! grep -qF '{key}' $F"
        ))
        .await
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Work {
    Install,
    Repair,
    Uninstall { purge: bool },
}

/// Until the work ends. `see` gets each new state, and None while the Push is not to be reached: it works on.
pub async fn follow(
    open: impl AsyncFn() -> Result<Setup, Error>,
    mut see: impl FnMut(Option<&Value>),
) -> Result<Value, Error> {
    let mut last = Value::Null;
    let mut gone: Option<Instant> = None;
    let mut setup: Option<Setup> = None;
    loop {
        let state = match &setup {
            Some(setup) => setup.state().await,
            None => match open().await {
                Ok(new) => {
                    let state = new.state().await;
                    setup = Some(new);
                    state
                }
                Err(e) => Err(e),
            },
        };
        match state {
            Ok(state) => {
                if gone.take().is_some() || state != last {
                    see(Some(&state));
                }
                if state.is_null() || state["done"] == true {
                    return Ok(state);
                }
                last = state;
            }
            Err(e @ (Error::Cut(_) | Error::NotFound)) => {
                setup = None;
                match gone {
                    None => {
                        gone = Some(Instant::now());
                        see(None);
                    }
                    Some(since) if since.elapsed() > AWAY => return Err(e),
                    _ => {}
                }
            }
            Err(e) => return Err(e),
        }
        sleep(TICK).await;
    }
}
