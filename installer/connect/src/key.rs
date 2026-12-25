//! Our own key, and the key of the Push that we know. Both in the app's folder. Never in ~/.ssh.

use crate::Error;
use rand::SeedableRng;
use russh::keys::ssh_key::private::RsaKeypair;
use russh::keys::ssh_key::{LineEnding, PrivateKey};
use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

/// The page of the Push takes only RSA ("Unrecognised key format", AbletonOS 3.23).
const BITS: usize = 3072;
const OURS: &str = "key";
const PUSH: &str = "push-key";

pub struct Keys {
    dir: PathBuf,
    pub(crate) ours: PrivateKey,
}

fn text(e: impl std::fmt::Display) -> Error {
    Error::Folder(e.to_string())
}

impl Keys {
    /// Makes our key the first time. `name`: for the list on the Push.
    pub fn open(dir: &Path, name: &str) -> Result<Keys, Error> {
        fs::create_dir_all(dir).map_err(text)?;
        let file = dir.join(OURS);
        let ours = match fs::read(&file) {
            Ok(old) => PrivateKey::from_openssh(old).map_err(text)?,
            Err(e) if e.kind() == ErrorKind::NotFound => {
                let mut random =
                    rand::rngs::StdRng::try_from_rng(&mut rand::rngs::SysRng).map_err(text)?;
                let new = RsaKeypair::random(&mut random, BITS).map_err(text)?;
                let new = PrivateKey::new(new.into(), name).map_err(text)?;
                let lines = new.to_openssh(LineEnding::LF).map_err(text)?;
                write(&file, lines.as_bytes()).map_err(text)?;
                new
            }
            Err(e) => return Err(text(e)),
        };
        Ok(Keys {
            dir: dir.into(),
            ours,
        })
    }

    /// One line, as the Push wants it.
    pub fn public(&self) -> Result<String, Error> {
        self.ours.public_key().to_openssh().map_err(text)
    }

    /// Of the Push. None: never seen one.
    pub(crate) fn push(&self) -> Result<Option<String>, Error> {
        match fs::read_to_string(self.dir.join(PUSH)) {
            Ok(known) => Ok(Some(known.trim().into())),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
            Err(e) => Err(text(e)),
        }
    }

    /// The user said yes to `NewKey { seen }`, or has just paired.
    pub fn trust(&self, seen: &str) -> Result<(), Error> {
        write(&self.dir.join(PUSH), format!("{seen}\n").as_bytes()).map_err(text)
    }
}

/// Whole or not at all, and only this user can read it. Windows: the folder of the user has that right already.
fn write(to: &Path, data: &[u8]) -> std::io::Result<()> {
    let new = to.with_extension("new");
    let _ = fs::remove_file(&new);
    let mut options = fs::File::options();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(&new)?;
    file.write_all(data)?;
    file.sync_all()?;
    fs::rename(new, to)
}
