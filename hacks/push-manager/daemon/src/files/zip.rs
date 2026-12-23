//! ZIP as it is written: sizes and sums come after the data. Level 1: sound does not get much
//! smaller, and the processor belongs to Live.

use super::place::{
    Folder, Kind, Roots, Seen, Walk, Wanted, changed, fault, is_temporary, missed, shown, walk,
};
use crate::log;
use crate::web::Refused;
use axum::http::StatusCode;
use flate2::{Compress, Compression, Crc, FlushCompress, Status};
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{self, Read};
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;
use std::vec::IntoIter;

const LARGE: u64 = 0xffff_ffff;
/// From here a file gets long numbers. Before LARGE: deflate can make it a little bigger.
const LONG: u64 = 0xf000_0000;
/// Read at once.
const PIECE: usize = 64 << 10;
/// Pieces that go in as they are after one that hardly got smaller: sound is like that.
const PLAIN: u32 = 128;

/// Name in a ZIP, with the folders above it.
const LONGEST: usize = if cfg!(test) { 1000 } else { 0xffff };

/// The format.
pub struct Writer {
    at: u64, // bytes written
    entries: u64,
    list: Vec<u8>, // central directory, comes last
    packer: Compress,
    now: Option<Entry>,
}

struct Entry {
    name: Vec<u8>,
    at: u64,
    flags: u16,
    long: bool,
    sum: Crc,
    size: u64,
    packed: u64,
    plain: u32, // so many pieces are not packed
}

fn put(out: &mut Vec<u8>, short: &[u16], long: &[u32]) {
    short.iter().for_each(|n| out.extend(n.to_le_bytes()));
    long.iter().for_each(|n| out.extend(n.to_le_bytes()));
}

fn too_long(name: &OsStr) -> Refused {
    let text = format!(
        "{}: the folders above it make its name too long for a ZIP.",
        shown(name)
    );
    Refused::new(StatusCode::CONFLICT, text)
}

fn cut(n: u64) -> u32 {
    n.min(LARGE) as u32
}

impl Writer {
    pub fn new() -> Writer {
        Writer {
            at: 0,
            entries: 0,
            list: Vec::new(),
            packer: Compress::new(Compression::fast(), false),
            now: None,
        }
    }

    /// A new file. `size`: about, decides how its numbers are written.
    pub fn file(&mut self, name: Vec<u8>, size: u64, out: &mut Vec<u8>) {
        let begin = out.len();
        // sizes come later (bit 3), name is UTF-8 (bit 11)
        let plain = name.is_ascii() || std::str::from_utf8(&name).is_err();
        let flags = 1 << 3 | if plain { 0 } else { 1 << 11 };
        let long = size >= LONG;
        out.extend(b"PK\x03\x04");
        put(out, &[if long { 45 } else { 20 }, flags, 8, 0, 0x21], &[]);
        let (size, extra) = if long { (LARGE as u32, 20) } else { (0, 0) };
        put(out, &[], &[0, size, size]);
        put(out, &[name.len() as u16, extra], &[]);
        out.extend(&name);
        if long {
            put(out, &[1, 16], &[0, 0, 0, 0]);
        }
        self.packer.reset();
        self.now = Some(Entry {
            name,
            at: self.at,
            flags,
            long,
            sum: Crc::new(),
            size: 0,
            packed: 0,
            plain: 0,
        });
        self.at += (out.len() - begin) as u64;
    }

    pub fn data(&mut self, data: &[u8], out: &mut Vec<u8>) -> io::Result<()> {
        let Some(now) = &mut self.now else {
            return Ok(());
        };
        now.sum.update(data);
        now.size += data.len() as u64;
        if now.plain == 0 {
            let begin = out.len();
            // Sync: all of it is out, and ends with a whole byte
            self.pack(data, FlushCompress::Sync, out)?;
            if out.len() - begin > data.len() - data.len() / 8
                && let Some(now) = &mut self.now
            {
                now.plain = PLAIN;
                self.packer.reset(); // it must not point back over what it does not see
            }
            return Ok(());
        }
        now.plain -= 1;
        let begin = out.len();
        for part in data.chunks(0xffff) {
            let size = part.len() as u16;
            out.push(0); // a block as it is, not the last
            put(out, &[size, !size], &[]);
            out.extend(part);
        }
        let n = (out.len() - begin) as u64;
        now.packed += n;
        self.at += n;
        Ok(())
    }

    fn pack(&mut self, mut data: &[u8], flush: FlushCompress, out: &mut Vec<u8>) -> io::Result<()> {
        let begin = out.len();
        loop {
            out.reserve(PIECE);
            let before = self.packer.total_in();
            let status = self.packer.compress_vec(data, out, flush)?;
            data = &data[(self.packer.total_in() - before) as usize..];
            let done = match flush {
                FlushCompress::Finish => status == Status::StreamEnd,
                _ => data.is_empty() && out.len() < out.capacity(), // room left: nothing waits
            };
            if done {
                break;
            }
        }
        let n = (out.len() - begin) as u64;
        self.at += n;
        if let Some(now) = &mut self.now {
            now.packed += n;
        }
        Ok(())
    }

    /// Ends the file.
    pub fn end(&mut self, out: &mut Vec<u8>) -> io::Result<()> {
        self.pack(&[], FlushCompress::Finish, out)?;
        let Some(now) = self.now.take() else {
            return Ok(());
        };
        let (sum, size, packed) = (now.sum.sum(), now.size, now.packed);
        let begin = out.len();
        out.extend(b"PK\x07\x08");
        put(out, &[], &[sum]);
        if now.long {
            out.extend(packed.to_le_bytes());
            out.extend(size.to_le_bytes());
        } else if size.max(packed) >= LARGE {
            return Err(io::Error::other("it got longer"));
        } else {
            put(out, &[], &[packed as u32, size as u32]);
        }
        self.at += (out.len() - begin) as u64;

        let long = now.long || now.at >= LARGE;
        let list = &mut self.list;
        list.extend(b"PK\x01\x02");
        let version = if long { 45 } else { 20 };
        put(list, &[version, version, now.flags, 8, 0, 0x21], &[sum]);
        let sizes = if long {
            [LARGE as u32; 2]
        } else {
            [packed as u32, size as u32]
        };
        put(list, &[], &sizes);
        let extra = if long { 28 } else { 0 };
        put(list, &[now.name.len() as u16, extra, 0, 0, 0], &[0]);
        put(
            list,
            &[],
            &[if long { LARGE as u32 } else { now.at as u32 }],
        );
        list.extend(&now.name);
        if long {
            put(list, &[1, 24], &[]);
            for n in [size, packed, now.at] {
                list.extend(n.to_le_bytes());
            }
        }
        self.entries += 1;
        Ok(())
    }

    /// The list of all files, and the end.
    pub fn finish(&mut self, out: &mut Vec<u8>) {
        let (n, size, at) = (self.entries, self.list.len() as u64, self.at);
        out.append(&mut self.list);
        if n >= 0xffff || size >= LARGE || at >= LARGE {
            out.extend(b"PK\x06\x06");
            out.extend(44u64.to_le_bytes());
            put(out, &[45, 45], &[0, 0]);
            for n in [n, n, size, at] {
                out.extend(n.to_le_bytes());
            }
            out.extend(b"PK\x06\x07");
            put(out, &[], &[0]);
            out.extend((at + size).to_le_bytes());
            put(out, &[], &[1]);
        }
        out.extend(b"PK\x05\x06");
        let few = n.min(0xffff) as u16;
        put(out, &[0, 0, few, few], &[cut(size), cut(at)]);
        put(out, &[0], &[]);
    }
}

/// A folder as ZIP, piece by piece.
pub struct Zip {
    writer: Writer,
    at: Walk,
    open: Vec<Level>,
    file: Option<Reading>,
    ended: bool,
}

struct Level {
    left: IntoIter<(OsString, Kind)>,
    name: Vec<u8>, // in the ZIP, "" or with / at the end
    real: PathBuf, // to follow links
}

struct Reading {
    file: File,
    name: OsString,
    left: u64,
}

impl Level {
    fn new(folder: &Folder, name: Vec<u8>, real: PathBuf) -> Result<Level, Refused> {
        let left = folder.names().map_err(|e| fault(real.as_os_str(), e))?;
        Ok(Level {
            left: left.into_iter(),
            name,
            real,
        })
    }
}

impl Zip {
    /// Looks at all names first: later we can only break off.
    pub fn new(folder: Folder, real: PathBuf) -> Result<Zip, Refused> {
        let own = |e| fault(real.as_os_str(), e);
        let mut long = vec![0];
        walk(folder.again().map_err(own)?, Wanted::Users, |seen| {
            let above = *long.last().unwrap_or(&0);
            match seen {
                Seen::Into(name, _) => long.push(above + name.len() + 1),
                Seen::Entry(_, name, _) if above + name.len() > LONGEST => {
                    return Err(too_long(name));
                }
                Seen::Entry(..) => {}
                Seen::Out => _ = long.pop(),
            }
            Ok(())
        })?;
        Ok(Zip {
            writer: Writer::new(),
            open: vec![Level::new(&folder, Vec::new(), real)?],
            at: Walk::new(folder),
            file: None,
            ended: false,
        })
    }

    /// The next piece, about `most` bytes. Empty: that was all. Err: what came is not whole.
    pub fn next(&mut self, roots: &Roots, most: usize) -> Result<Vec<u8>, Refused> {
        let mut out = Vec::with_capacity(most + PIECE);
        let mut space = vec![0; PIECE];
        while out.len() < most && !self.ended {
            if let Some(now) = &mut self.file {
                let own = |e: io::Error| {
                    let e = rustix::io::Errno::from_io_error(&e);
                    fault(&now.name, e.unwrap_or(rustix::io::Errno::IO))
                };
                let part = now.left.min(PIECE as u64) as usize;
                if part == 0 {
                    self.writer.end(&mut out).map_err(own)?;
                    self.file = None;
                    continue;
                }
                let n = now.file.read(&mut space[..part]).map_err(own)?;
                if n == 0 {
                    return Err(changed()); // got shorter
                }
                now.left -= n as u64;
                self.writer.data(&space[..n], &mut out).map_err(own)?;
                continue;
            }
            let Some(level) = self.open.last_mut() else {
                self.writer.finish(&mut out);
                self.ended = true;
                break;
            };
            let Some((name, kind)) = level.left.next() else {
                self.open.pop();
                if !self.open.is_empty() {
                    let left = self.at.leave();
                    left.map_err(|e| missed(OsStr::new("folder"), e))?;
                }
                continue;
            };
            if is_temporary(&name) {
                continue; // half a file, of an upload that runs
            }
            let folder = self.at.folder();
            let real = level.real.join(&name);
            let in_zip = [&level.name, name.as_bytes()].concat();
            if in_zip.len() > LONGEST {
                return Err(too_long(&name));
            }
            let file = match kind {
                Kind::Folder => {
                    let own = |e| missed(&name, e);
                    let next = folder.open(&name).map_err(own)?;
                    let level = Level::new(&next, [&in_zip, &b"/"[..]].concat(), real)?;
                    self.at.enter(next).map_err(own)?;
                    self.open.push(level);
                    continue;
                }
                Kind::File => folder.plain(&name)?, // another kind now: an error too
                Kind::Link => match roots.follow(&real) {
                    Ok(file) => file,
                    Err(why) => {
                        left_out(&name, &why.text);
                        continue;
                    }
                },
                Kind::Else => {
                    left_out(&name, super::place::NOT_PLAIN);
                    continue;
                }
            };
            // what a recording adds from now on is not in it
            let size = file.metadata().map_or(0, |m| m.len());
            self.writer.file(in_zip, size, &mut out);
            self.file = Some(Reading {
                file,
                name,
                left: size,
            });
        }
        Ok(out)
    }
}

fn left_out(name: &OsStr, why: &str) {
    log::line(&format!("ZIP: left out {}: {why}", shown(name)));
}

#[cfg(test)]
mod tests;
