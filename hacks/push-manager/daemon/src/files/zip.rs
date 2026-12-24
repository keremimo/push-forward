//! ZIP as it is written: sizes and sums come after the data. The processor belongs to Live: so a look
//! at each block says how it is packed, see `Look`.

mod sound;

use super::drives::{self, Names, Opened};
use super::place::{
    Folder, Kind, LINK_OUT, NOT_PLAIN, Roots, Seen, Walk, Wanted, fault, is_temporary, missed,
    shown, walk,
};
use crate::log;
use crate::web::Refused;
use axum::http::StatusCode;
use flate2::{Compress, Compression, Crc, FlushCompress, Status};
use rustix::io::Errno;
use std::ffi::{OsStr, OsString};
use std::fs::Metadata;
use std::io::{self, Read};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::vec::IntoIter;

const LARGE: u64 = 0xffff_ffff;
/// From here a file gets long numbers. Before LARGE: deflate can make it a little bigger.
const LONG: u64 = 0xf000_0000;
/// Read at once, and packed in one way.
const BLOCK: usize = 256 << 10;
/// `flate2` gets that much room for its answer, at least.
const ROOM: usize = 96 << 10;
/// `miniz_oxide` makes no block longer than this (its OUT_BUF_SIZE). A Sync must find room for one:
/// if it gets full in the middle, the rest of it never comes, and the file misses bytes.
const _: () = assert!(ROOM > (64 << 10) * 13 / 10);
/// Made by Unix: else `unzip` takes the names for DOS ones. Then it wants a mode too: a plain file.
const UNIX: u16 = 3 << 8;
const MODE: u32 = 0o100_644 << 16;
/// Of 8 bits for each byte. More than that: packing saves too little.
const FULL: f32 = 7.6;

/// Name in a ZIP, with the folders above it.
const LONGEST: usize = if cfg!(test) { 1000 } else { 0xffff };

/// The format.
pub struct Writer {
    at: u64, // bytes written
    entries: u64,
    list: Vec<u8>, // central directory, comes last
    packer: Compress,
    /// It has data of this file. Not: the next block can go in another way.
    packs: bool,
    look: Look,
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

/// The log gets it: which file was it?
fn spoiled(name: &OsStr) -> Refused {
    let text = format!("{}: This file was changed while we read it.", shown(name));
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
            packs: false,
            look: Look::new(),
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
        self.look.blocks = 0;
        self.now = Some(Entry {
            name,
            at: self.at,
            flags,
            long,
            sum: Crc::new(),
            size: 0,
            packed: 0,
        });
        self.at += (out.len() - begin) as u64;
    }

    /// The next block of the file, at most `BLOCK` bytes.
    pub fn data(&mut self, data: &[u8], out: &mut Vec<u8>) -> io::Result<()> {
        let Some(now) = &mut self.now else {
            return Ok(());
        };
        now.sum.update(data);
        now.size += data.len() as u64;
        let way = self.look.at(data);
        if way == Way::Search {
            self.packs = true;
            return self.pack(data, FlushCompress::None, out);
        }
        self.pause(out)?;
        let begin = out.len();
        if way == Way::Plain || !sound::pack(data, out) {
            for part in data.chunks(0xffff) {
                let size = part.len() as u16;
                out.push(0); // a block as it is, not the last
                put(out, &[size, !size], &[]);
                out.extend(part);
            }
        }
        self.add(out.len() - begin);
        Ok(())
    }

    /// All that the packer has goes out, and ends with a whole byte. It must not point back over what
    /// it does not see.
    fn pause(&mut self, out: &mut Vec<u8>) -> io::Result<()> {
        if self.packs {
            self.pack(&[], FlushCompress::Sync, out)?;
            if !out.ends_with(&[0, 0, 0xff, 0xff]) {
                return Err(io::Error::other("the packer kept something back"));
            }
            self.packer.reset();
            self.packs = false;
        }
        Ok(())
    }

    fn add(&mut self, bytes: usize) {
        self.at += bytes as u64;
        if let Some(now) = &mut self.now {
            now.packed += bytes as u64;
        }
    }

    fn pack(&mut self, mut data: &[u8], flush: FlushCompress, out: &mut Vec<u8>) -> io::Result<()> {
        let begin = out.len();
        loop {
            out.reserve(ROOM);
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
        self.add(out.len() - begin);
        Ok(())
    }

    /// Ends the file.
    pub fn end(&mut self, out: &mut Vec<u8>) -> io::Result<()> {
        self.pause(out)?;
        out.extend([3, 0]); // an empty block, the last
        self.add(2);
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
        put(
            list,
            &[UNIX | version, version, now.flags, 8, 0, 0x21],
            &[sum],
        );
        let sizes = if long {
            [LARGE as u32; 2]
        } else {
            [packed as u32, size as u32]
        };
        put(list, &[], &sizes);
        let extra = if long { 28 } else { 0 };
        put(list, &[now.name.len() as u16, extra, 0, 0, 0], &[MODE]);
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

#[derive(Clone, Copy, PartialEq, Debug)]
enum Way {
    /// As it is: noise, or packed already.
    Plain,
    /// Sound: some bytes come more often than others, and that is all.
    Sound,
    /// Text and more: things come again.
    Search,
}

/// Looks at a few bytes of a block: what is it worth to do with it? A wrong word costs time or space,
/// never data.
struct Look {
    packer: Compress,
    room: Vec<u8>,
    blocks: u32, // of this file, that can get smaller
    last: Way,
}

/// So many bits have these bytes at least, when each has its own code. And how many are zero.
fn bits<'a>(bytes: impl Iterator<Item = &'a u8>) -> (f32, u32) {
    let mut count = [0u32; 256];
    bytes.for_each(|b| count[usize::from(*b)] += 1);
    let all = count.iter().sum::<u32>() as f32;
    let some = count.iter().filter(|n| **n > 0).map(|n| *n as f32);
    (some.map(|n| n * (all / n).log2()).sum(), count[0])
}

impl Look {
    /// Shorter ones are always packed: we would see too little of them.
    const SHORT: usize = 32 << 10;
    /// So much of a block is packed to see what it brings.
    const TRIAL: usize = 8 << 10;

    fn new() -> Look {
        Look {
            packer: Compress::new(Compression::fast(), false),
            room: vec![0; 2 * Look::TRIAL],
            blocks: 0,
            last: Way::Search,
        }
    }

    fn at(&mut self, block: &[u8]) -> Way {
        if block.len() < Look::SHORT {
            return Way::Search;
        }
        // silence, also where the rest does not look: 16 bytes of each KB
        let begins = block.chunks(1024).map(|c| &c[..c.len().min(16)]);
        let quiet = begins.filter(|c| c.iter().all(|b| *b == 0)).count();
        let part = block.len() / 8;
        let some = || block.chunks(part).flat_map(|c| c.iter().take(4096));
        if quiet * 50 <= block.len() / 1024 && bits(some()).0 > some().count() as f32 * FULL {
            return Way::Plain;
        }
        // a file is of one kind mostly: a trial for each fourth block
        self.blocks += 1;
        if self.blocks % 4 == 1 {
            let part = block.iter().skip(block.len() / 2).take(Look::TRIAL);
            let (own, zeros) = bits(part);
            let part = &block[block.len() / 2..][..Look::TRIAL];
            self.packer.reset();
            let done = self
                .packer
                .compress(part, &mut self.room, FlushCompress::Finish);
            let found = done.is_ok() && own * 0.9 > (self.packer.total_out() * 8) as f32;
            // silence always gets short, that says nothing
            let quiet = zeros as usize > Look::TRIAL / 2;
            self.last = if found && !quiet {
                Way::Search
            } else {
                Way::Sound
            };
        }
        self.last
    }
}

/// Buffers that the network has sent. The next pieces use them again: new ones cost time.
#[derive(Clone, Default)]
struct Used(Arc<Mutex<Vec<Vec<u8>>>>);

/// Made, and on its way.
pub struct Piece {
    data: Vec<u8>,
    used: Used,
}

impl AsRef<[u8]> for Piece {
    fn as_ref(&self) -> &[u8] {
        &self.data
    }
}

impl Drop for Piece {
    fn drop(&mut self) {
        if let Ok(mut used) = self.used.0.lock()
            && used.len() < 2
        {
            used.push(std::mem::take(&mut self.data));
        }
    }
}

/// A folder as ZIP, piece by piece.
pub struct Zip {
    writer: Writer,
    at: Walk,
    open: Vec<Level>,
    file: Option<Reading>,
    ended: bool,
    /// On the way to the folder. Of the caller.
    pub drives: Names,
    /// On the way to the file that is read now, or next.
    more: Names,
    /// A link that leads to one more drive: again, when there is a place on that too.
    waits: Option<(OsString, Kind)>,
    space: Vec<u8>, // for one block
    used: Used,
}

struct Level {
    left: IntoIter<(OsString, Kind)>,
    name: Vec<u8>, // in the ZIP, "" or with / at the end
    real: PathBuf, // to follow links
}

struct Reading {
    file: Opened,
    name: OsString,
    left: u64,
    was: Metadata,
}

impl Reading {
    /// Something wrote to it since we began. Longer now: a recording that goes on, what we have is
    /// its beginning. A file that is written over with a longer one looks the same: accepted. Not
    /// ctime: a new name, a new mode or a delete leaves what we read as it is.
    fn is_spoiled(&self) -> io::Result<bool> {
        let (was, is) = (&self.was, self.file.metadata()?);
        let times = |m: &Metadata| (m.mtime(), m.mtime_nsec());
        Ok(is.len() < was.len() || is.len() == was.len() && times(&is) != times(was))
    }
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
            drives: Names::default(),
            more: Names::default(),
            waits: None,
            space: vec![0; BLOCK],
            used: Used::default(),
        })
    }

    /// Drives that the next piece touches.
    pub fn reads(&self) -> Names {
        self.drives.and(&self.more)
    }

    /// Empty, and not the end: it needs a place on one more drive.
    pub fn waits(&self) -> bool {
        self.waits.is_some()
    }

    /// The next piece, about `most` bytes. Empty and not `waits`: that was all. Err: what came is not whole.
    pub fn next(&mut self, roots: &Roots, most: usize) -> Result<Piece, Refused> {
        let used = self.used.0.lock().ok().and_then(|mut u| u.pop());
        let mut out = used.unwrap_or_default();
        out.clear();
        out.reserve(most + 2 * BLOCK);
        self.fill(roots, most, &mut out)?;
        Ok(Piece {
            data: out,
            used: self.used.clone(),
        })
    }

    fn fill(&mut self, roots: &Roots, most: usize, out: &mut Vec<u8>) -> Result<(), Refused> {
        while out.len() < most && !self.ended {
            if let Some(now) = &mut self.file {
                let own = |e: io::Error| {
                    let e = Errno::from_io_error(&e);
                    fault(&now.name, e.unwrap_or(Errno::IO))
                };
                let part = now.left.min(BLOCK as u64) as usize;
                if part == 0 {
                    if now.is_spoiled().map_err(own)? {
                        return Err(spoiled(&now.name));
                    }
                    self.writer.end(out).map_err(own)?;
                    self.file = None;
                    self.more = Names::default();
                    continue;
                }
                let block = &mut self.space[..part];
                (&*now.file).read_exact(block).map_err(|e| match e.kind() {
                    io::ErrorKind::UnexpectedEof => spoiled(&now.name), // got shorter
                    _ => own(e),
                })?;
                now.left -= part as u64;
                self.writer.data(block, out).map_err(own)?;
                continue;
            }
            let Some(level) = self.open.last_mut() else {
                self.writer.finish(out);
                self.ended = true;
                break;
            };
            let Some((name, kind)) = self.waits.take().or_else(|| level.left.next()) else {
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
                        if let Some(drive) = drives::missed() {
                            self.more.add(drive);
                            self.waits = Some((name, kind));
                            break;
                        }
                        self.more = Names::default();
                        if !means_nothing(&name, &why) {
                            return Err(why); // it can be good: a ZIP without it would look whole
                        }
                        left_out(&name, &why.text);
                        continue;
                    }
                },
                Kind::Else => {
                    left_out(&name, NOT_PLAIN);
                    continue;
                }
            };
            // what a recording adds from now on is not in it
            let was = file.metadata().map_err(|e| {
                let e = Errno::from_io_error(&e);
                fault(&name, e.unwrap_or(Errno::IO))
            })?;
            let size = was.len();
            self.writer.file(in_zip, size, out);
            self.file = Some(Reading {
                file: file.into(),
                name,
                left: size,
                was,
            });
        }
        Ok(())
    }
}

/// A link that leads nowhere, out of the roots, or to no plain file.
fn means_nothing(link: &OsStr, why: &Refused) -> bool {
    let nowhere = [Errno::NOENT, Errno::NOTDIR, Errno::LOOP, Errno::NAMETOOLONG];
    let is = |e| {
        let one = fault(link, e);
        one.status == why.status && one.text == why.text
    };
    why.text == LINK_OUT || why.text == NOT_PLAIN || nowhere.into_iter().any(is)
}

fn left_out(name: &OsStr, why: &str) {
    log::line(&format!("ZIP: left out {}: {why}", shown(name)));
}

#[cfg(test)]
mod tests;
