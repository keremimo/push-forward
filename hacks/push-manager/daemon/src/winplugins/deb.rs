//! Unpacks the packages: a .deb (ar, with data.tar.zst or data.tar.xz in it) and a .tar.gz. Only wanted
//! parts.

use crate::files::place::{Folder, Owner};
use crate::files::steps::{Batch, Steps};
use crate::plugins::disk::fault;
use crate::plugins::window::screen::loader;
use crate::run::Stop;
use flate2::read::GzDecoder;
use rustix::fs::symlinkat;
use rustix::io::Errno;
use ruzstd::decoding::StreamingDecoder;
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{self, BufReader, ErrorKind, Read, Seek, SeekFrom, Write};
use std::path::{Component, Path};
use tar::EntryType;

const BUFFER: usize = 256 << 10;
/// Of a package with xz, unpacked. It is held in memory: only small old packages have xz.
const XZ_MOST: usize = 64 << 20;

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Deb,
    TarGz,
}

/// A file or a folder in the package, and its place with us.
pub type Take = (&'static str, &'static str);

/// Writes into `to`, all of it root's.
pub struct Unpack<'a> {
    pub steps: &'a Steps,
    pub batch: &'a Batch,
    pub to: &'a Folder,
    pub owner: Owner,
    pub stop: &'a Stop,
}

impl Unpack<'_> {
    /// Each of `takes` must be there.
    pub fn package(&self, from: File, kind: Kind, takes: &[Take]) -> Result<(), String> {
        let text = |e: io::Error| e.to_string();
        match kind {
            Kind::TarGz => self.tar(GzDecoder::new(BufReader::new(from)), takes),
            Kind::Deb => {
                let (packed, data) = data(from).map_err(text)?;
                let mut data = BufReader::with_capacity(BUFFER, data);
                match packed {
                    Packed::Zstd => {
                        let data = StreamingDecoder::new(data);
                        self.tar(data.map_err(|e| e.to_string())?, takes)
                    }
                    Packed::Xz => {
                        let mut all = Most(Vec::new());
                        let done = lzma_rs::xz_decompress(&mut data, &mut all);
                        done.map_err(|e| format!("not a package: {e}"))?;
                        self.tar(&all.0[..], takes)
                    }
                }
            }
        }
    }

    fn tar(&self, from: impl Read, takes: &[Take]) -> Result<(), String> {
        let mut archive = tar::Archive::new(from);
        let mut found = vec![false; takes.len()];
        for entry in archive.entries().map_err(|e| e.to_string())? {
            let mut entry = entry.map_err(|e| e.to_string())?;
            if self.stop.stopped() {
                return Err("stopped".into());
            }
            let path = entry.path().map_err(|e| e.to_string())?.into_owned();
            let names = names(&path)?;
            let place = takes.iter().enumerate().find_map(|(i, (from, to))| {
                let from: Vec<_> = from.split('/').map(OsString::from).collect();
                let rest = names.strip_prefix(&from[..])?;
                let to = to.split('/').filter(|name| !name.is_empty());
                let to: Vec<_> = to.map(OsString::from).chain(rest.to_vec()).collect();
                Some((i, to))
            });
            let Some((i, place)) = place else { continue };
            found[i] = true;
            let kind = entry.header().entry_type();
            let Some((name, parents)) = place.split_last().filter(|_| kind != EntryType::Directory)
            else {
                self.folder(&place)?;
                continue;
            };
            let folder = self.folder(parents)?;
            let own = |e| String::from(fault(name, e));
            match kind {
                EntryType::Regular => {
                    let runs = entry.header().mode().is_ok_and(|m| m & 0o100 != 0);
                    self.file(&folder, name, &mut entry, runs)?;
                }
                EntryType::Symlink => {
                    let target = entry.link_name().map_err(|e| e.to_string())?;
                    let target = target.ok_or("a link without a target")?;
                    if !stays(&target, parents.len()) {
                        return Err(format!("the link {} leads out", path.display()));
                    }
                    symlinkat(&*target, &folder, name).map_err(own)?;
                }
                _ => return Err(format!("{} is no plain file", path.display())),
            }
        }
        match found.iter().position(|found| !found) {
            Some(i) => Err(format!("{} is not in the package", takes[i].0)),
            None => Ok(()),
        }
    }

    /// Made where it is not there. Through no link.
    fn folder(&self, path: &[OsString]) -> Result<Folder, String> {
        let mut at = self.to.again().map_err(|e| e.to_string())?;
        for name in path {
            let next = match at.make_hidden(name, 0o755, self.owner) {
                Err(Errno::EXIST) => at.open(name),
                made => made,
            };
            at = next.map_err(|e| String::from(fault(name, e)))?;
        }
        Ok(at)
    }

    /// Nothing waits for its sync here: `settle` in host.rs does all of them.
    pub fn file(
        &self,
        folder: &Folder,
        name: &OsStr,
        from: &mut impl Read,
        runs: bool,
    ) -> Result<(), String> {
        let own = |e| String::from(fault(name, e));
        let file = folder.new_file(name).map_err(own)?;
        self.steps.one_more(name, &file).map_err(|e| e.text)?;
        let mut buffer = vec![0; BUFFER];
        let mut first = true;
        loop {
            let n = fill(from, &mut buffer).map_err(|e| format!("{}: {e}", name.display()))?;
            if n == 0 {
                break;
            }
            let piece = &mut buffer[..n];
            if std::mem::take(&mut first) && piece.starts_with(b"\x7fELF") {
                loader(piece);
            }
            let written = self.steps.write(self.batch, name, &file, piece);
            written.map_err(|e| e.text)?;
            if self.stop.stopped() {
                return Err("stopped".into());
            }
        }
        let whole = self.steps.whole(self.batch, name, &file);
        whole.map_err(|e| e.text)?;
        self.owner.give(&file, if runs { 0o755 } else { 0o644 });
        Ok(())
    }
}

/// As much as fits. Less: that was the end.
fn fill(from: &mut impl Read, buffer: &mut [u8]) -> io::Result<usize> {
    let mut n = 0;
    while n < buffer.len() {
        match from.read(&mut buffer[n..]) {
            Ok(0) => break,
            Ok(more) => n += more,
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(n)
}

fn names(path: &Path) -> Result<Vec<OsString>, String> {
    let parts = path.components().filter(|part| *part != Component::CurDir);
    let parts = parts.map(|part| match part {
        Component::Normal(name) => Some(name.to_owned()),
        _ => None,
    });
    let parts: Option<Vec<_>> = parts.collect();
    parts.ok_or_else(|| format!("{} leads out of the package", path.display()))
}

/// From a folder `deep` levels down, this target is not above the top.
fn stays(target: &Path, deep: usize) -> bool {
    let mut at = deep;
    target.components().all(|part| match part {
        Component::Normal(_) => {
            at += 1;
            true
        }
        Component::CurDir => true,
        Component::ParentDir => {
            at = at.wrapping_sub(1);
            at != usize::MAX
        }
        _ => false,
    })
}

/// How the files of a .deb are packed. Packages from before 2021 have xz.
enum Packed {
    Zstd,
    Xz,
}

/// Takes XZ_MOST bytes and no more.
struct Most(Vec<u8>);

impl Write for Most {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if self.0.len() + data.len() > XZ_MOST {
            return Err(io::Error::other("too large"));
        }
        self.0.extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// data.tar.zst or data.tar.xz of a .deb. ar: 8 bytes, then for each file 60 bytes and its data, to an
/// even length.
fn data(mut from: File) -> io::Result<(Packed, impl Read)> {
    let bad = |why: &str| io::Error::other(format!("not a package: {why}"));
    let mut magic = [0; 8];
    from.read_exact(&mut magic)?;
    if &magic != b"!<arch>\n" {
        return Err(bad("no ar archive"));
    }
    loop {
        let mut head = [0; 60];
        if let Err(e) = from.read_exact(&mut head) {
            return Err(match e.kind() {
                ErrorKind::UnexpectedEof => bad("no data.tar.zst and no data.tar.xz"),
                _ => e,
            });
        }
        let text = |part: &[u8]| String::from_utf8_lossy(part).trim().to_owned();
        let size = text(&head[48..58]).parse::<u64>();
        let size = size.map_err(|_| bad("a size is no number"))?;
        let packed = match text(&head[..16]).trim_end_matches('/') {
            "data.tar.zst" => Some(Packed::Zstd),
            "data.tar.xz" => Some(Packed::Xz),
            _ => None,
        };
        if let Some(packed) = packed {
            return Ok((packed, from.take(size)));
        }
        let next = i64::try_from(size + size % 2).map_err(|_| bad("a size is too big"))?;
        from.seek(SeekFrom::Current(next))?;
    }
}
