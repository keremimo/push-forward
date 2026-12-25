//! The windows of Live. Push runs Live on a display (X11) that nobody sees. Live asks there before it
//! quits, and Push shows the question. Only standard requests to the display and its window manager.

use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;
use std::time::Duration;

const DISPLAY: &str = "/tmp/.X11-unix/X0";
const WAIT: Duration = Duration::from_secs(1);
/// Of one answer.
const MOST: usize = 1 << 16;

#[derive(Clone, Debug, PartialEq)]
pub struct Window {
    pub id: u32,
    pub title: String,
}

/// All windows of this process.
pub fn of(process: u32) -> io::Result<Vec<Window>> {
    connect()?.of(process)
}

/// As a click on its x.
pub fn close(window: u32) -> io::Result<()> {
    connect()?.close(window)
}

fn connect() -> io::Result<Display<UnixStream>> {
    let to = UnixStream::connect(DISPLAY)?;
    to.set_read_timeout(Some(WAIT))?;
    to.set_write_timeout(Some(WAIT))?;
    Display::new(to)
}

struct Display<S> {
    to: S,
    root: u32,
}

fn bad() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "no good answer of the display")
}

fn word(all: &[u8], at: usize) -> io::Result<u32> {
    let four = all.get(at..at + 4).ok_or_else(bad)?;
    Ok(u32::from_le_bytes(four.try_into().map_err(|_| bad())?))
}

fn words(all: &[u8]) -> Vec<u32> {
    let one = |c: &[u8]| u32::from_le_bytes([c[0], c[1], c[2], c[3]]);
    all.chunks_exact(4).map(one).collect()
}

/// Number, one byte, and what follows. Its length is in units of 4 bytes.
fn request(number: u8, small: u8, words: &[u32], text: &[u8]) -> Vec<u8> {
    let length = 1 + words.len() + text.len().div_ceil(4);
    let mut all = vec![number, small];
    all.extend((length as u16).to_le_bytes());
    words.iter().for_each(|w| all.extend(w.to_le_bytes()));
    all.extend(text);
    all.resize(length * 4, 0);
    all
}

impl<S: Read + Write> Display<S> {
    fn new(mut to: S) -> io::Result<Display<S>> {
        to.write_all(&[b'l', 0, 11, 0, 0, 0, 0, 0, 0, 0, 0, 0])?;
        let mut head = [0; 8];
        to.read_exact(&mut head)?;
        let mut all = vec![0; usize::from(u16::from_le_bytes([head[6], head[7]])) * 4];
        to.read_exact(&mut all)?;
        if head[0] != 1 || all.len() < 32 {
            return Err(bad());
        }
        let maker = usize::from(u16::from_le_bytes([all[16], all[17]]));
        let formats = usize::from(all[21]);
        let root = word(&all, 32 + maker.next_multiple_of(4) + formats * 8)?;
        Ok(Display { to, root })
    }

    /// Its answer. None: the display says no, like for a window that is gone.
    fn ask(&mut self, request: &[u8]) -> io::Result<Option<Vec<u8>>> {
        self.to.write_all(request)?;
        loop {
            let mut all = vec![0; 32];
            self.to.read_exact(&mut all)?;
            match all[0] {
                0 => return Ok(None),
                1 => {
                    let more = word(&all, 4)? as usize * 4;
                    if more > MOST {
                        return Err(bad());
                    }
                    all.resize(32 + more, 0);
                    self.to.read_exact(&mut all[32..])?;
                    return Ok(Some(all));
                }
                _ => {} // an event
            }
        }
    }

    fn name(&mut self, name: &str) -> io::Result<u32> {
        let ask = request(16, 0, &[name.len() as u32], name.as_bytes());
        word(&self.ask(&ask)?.ok_or_else(bad)?, 8)
    }

    /// Empty: not there.
    fn property(&mut self, window: u32, name: u32) -> io::Result<Vec<u8>> {
        let ask = request(20, 0, &[window, name, 0, 0, 1024], &[]);
        let Some(all) = self.ask(&ask)? else {
            return Ok(Vec::new());
        };
        let length = word(&all, 16)? as usize * usize::from(all[1] / 8);
        Ok(all.get(32..32 + length).ok_or_else(bad)?.to_vec())
    }

    fn of(&mut self, process: u32) -> io::Result<Vec<Window>> {
        let (list, title) = (self.name("_NET_CLIENT_LIST")?, self.name("_NET_WM_NAME")?);
        let number = self.name("_NET_WM_PID")?;
        let mut all = Vec::new();
        for id in words(&self.property(self.root, list)?) {
            if words(&self.property(id, number)?) == [process] {
                let title = self.property(id, title)?;
                let title = String::from_utf8_lossy(&title).into_owned();
                all.push(Window { id, title });
            }
        }
        Ok(all)
    }

    fn close(&mut self, window: u32) -> io::Result<()> {
        let name = self.name("_NET_CLOSE_WINDOW")?;
        // a message for the window manager, from "a tool" (2)
        let mut event = vec![33, 32, 0, 0];
        [window, name, 0, 2, 0, 0, 0]
            .iter()
            .for_each(|w: &u32| event.extend(w.to_le_bytes()));
        let for_manager = 0x18_0000;
        let send = request(25, 0, &[self.root, for_manager], &event);
        self.to.write_all(&send)?;
        self.name("_NET_CLOSE_WINDOW").map(drop) // an answer: it was read before we leave
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use std::thread;

    /// A display with a main window and a question of 7, and a window of 8. Gives all that was sent to it.
    fn display(mut to: UnixStream) -> io::Result<Vec<u8>> {
        let answer = |small: u8, eight: u32, length: u32, data: &[u8]| {
            let mut all = vec![1, small, 0, 0];
            all.extend((data.len().div_ceil(4) as u32).to_le_bytes());
            all.extend(eight.to_le_bytes());
            all.extend([0; 4]);
            all.extend(length.to_le_bytes());
            all.resize(32, 0);
            all.extend(data);
            all.resize(all.len().next_multiple_of(4), 0);
            all
        };
        to.read_exact(&mut [0; 12])?;
        let mut hello = vec![0; 32];
        (hello[16], hello[21]) = (5, 1); // 5 letters, one format
        hello.extend([b'x'; 8 + 8]);
        hello.extend(99_u32.to_le_bytes());
        to.write_all(&[1, 0, 11, 0, 0, 0, hello.len() as u8 / 4, 0])?;
        to.write_all(&hello)?;
        let (mut names, mut sent) = (Vec::new(), Vec::new());
        loop {
            let mut head = [0; 4];
            if to.read_exact(&mut head).is_err() {
                return Ok(sent);
            }
            let mut rest = vec![0; usize::from(head[2]) * 4 - 4];
            to.read_exact(&mut rest)?;
            let two = words(&rest);
            match head[0] {
                16 => {
                    names
                        .push(String::from_utf8_lossy(&rest[4..4 + rest[0] as usize]).into_owned());
                    to.write_all(&[33; 32])?; // an event comes first
                    to.write_all(&answer(0, names.len() as u32, 0, &[]))?;
                }
                20 => {
                    let text = match (two[0], &*names[two[1] as usize - 1]) {
                        (99, "_NET_CLIENT_LIST") => {
                            let list = [10_u32, 11, 12, 13].map(u32::to_le_bytes).concat();
                            to.write_all(&answer(32, 0, 4, &list))?;
                            continue;
                        }
                        (id @ 10..=12, "_NET_WM_PID") => {
                            let of: u32 = if id == 11 { 8 } else { 7 };
                            to.write_all(&answer(32, 0, 1, &of.to_le_bytes()))?;
                            continue;
                        }
                        (10, "_NET_WM_NAME") => "Untitled* - Ableton Live",
                        (12, "_NET_WM_NAME") => "Live",
                        _ => {
                            to.write_all(&[0; 32])?; // 13 is gone
                            continue;
                        }
                    };
                    to.write_all(&answer(8, 0, text.len() as u32, text.as_bytes()))?;
                }
                _ => sent.extend([head.to_vec(), rest].concat()),
            }
        }
    }

    #[test]
    fn windows_of_one_process() {
        let sent = Arc::new(Mutex::new(Vec::new()));
        let (we, it) = UnixStream::pair().unwrap();
        let to = sent.clone();
        let thread = thread::spawn(move || *to.lock().unwrap() = display(it).unwrap());
        let mut d = Display::new(we).unwrap();
        let window = |id, title: &str| Window {
            id,
            title: title.into(),
        };
        let want = [window(10, "Untitled* - Ableton Live"), window(12, "Live")];
        assert_eq!(d.of(7).unwrap(), want);
        d.close(12).unwrap();
        drop(d);
        thread.join().unwrap();
        let sent = sent.lock().unwrap();
        assert_eq!((sent[0], sent[2], sent.len()), (25, 11, 44));
        assert_eq!(words(&sent[4..12]), [99, 0x18_0000]);
        assert_eq!((sent[12], sent[13], words(&sent[16..20])[0]), (33, 32, 12));
    }

    #[test]
    fn not_a_display() {
        let (we, mut it) = UnixStream::pair().unwrap();
        it.write_all(&[0; 8]).unwrap();
        assert!(Display::new(we).is_err());
    }
}
