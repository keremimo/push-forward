//! Small files of ours, as whole ones: after a power cut there is all of the old or all of the new.

use rustix::fs::OFlags;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

/// Makes the folder too. A link in the way of the temporary file is removed, not followed.
pub fn write(path: &Path, data: &[u8]) -> io::Result<()> {
    let folder = path.parent().unwrap_or(Path::new("/"));
    fs::create_dir_all(folder)?;
    let mut new = path.as_os_str().to_owned();
    new.push(".tmp");
    let new = Path::new(&new);
    let _ = fs::remove_file(new);
    let written = || {
        let mut file = File::create_new(new)?;
        file.write_all(data)?;
        file.sync_all()?;
        fs::rename(new, path)
    };
    written().inspect_err(|_| _ = fs::remove_file(new))
}

/// What was made, renamed or removed in it is on disk.
pub fn sync_folder(path: &Path) -> io::Result<()> {
    File::open(path)?.sync_all()
}

/// A plain file only: user ableton can put a pipe there. Err too: more than `most`.
pub fn read(path: &Path, most: u64) -> io::Result<Vec<u8>> {
    let mut options = OpenOptions::new();
    options
        .read(true)
        .custom_flags(OFlags::NONBLOCK.bits() as i32);
    if !fs::metadata(path)?.is_file() {
        return Err(io::Error::other("no plain file"));
    }
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("no plain file"));
    }
    let mut data = Vec::new();
    file.take(most + 1).read_to_end(&mut data)?;
    if data.len() as u64 > most {
        return Err(io::Error::other("too big"));
    }
    Ok(data)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::go::Folder;
    use std::os::unix::fs::symlink;

    #[test]
    fn a_link_is_not_followed_and_a_pipe_is_not_read() {
        let t = Folder::new();
        let (file, other) = (t.0.join("a/file"), t.0.join("other"));
        fs::write(&other, "stays").unwrap();
        fs::create_dir(t.0.join("a")).unwrap();
        symlink(&other, t.0.join("a/file.tmp")).unwrap();
        write(&file, b"one").unwrap();
        write(&file, b"two").unwrap();
        assert_eq!(read(&file, 3).unwrap(), b"two");
        assert_eq!(read(&file, 2).unwrap_err().to_string(), "too big");
        assert_eq!(fs::read(&other).unwrap(), b"stays");
        assert!(read(&t.0, 9).is_err() && !t.0.join("a/file.tmp").exists());
    }
}
