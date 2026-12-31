//! The link to the plugin in Live. Each message: length of the data (u32), type (u8), data. All
//! little-endian. B, E: parameter (u32). P: parameter, value (f64). S: state of the component.
//! K: state of the controller, comes once, after the first S. G asks for both again.
//! W: scale (f32), opens the own window of the plugin in Live. X closes it. The answer is V: window, width,
//! height (u32), class (16 bytes), display (text). Or F: why not (text). Before both comes A, at once: a link
//! that does not know W says nothing.

use std::io::{self, ErrorKind, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::{Duration, Instant};

/// Of one message.
const MOST: usize = 64 << 20;
/// For the first states, and for Live to take what we send.
const WAIT: Duration = Duration::from_secs(8);

#[derive(Clone, Debug, PartialEq)]
pub enum Message {
    Begin(u32),
    Change(u32, f64),
    End(u32),
    State(Vec<u8>),
    Controller(Vec<u8>),
    /// Asks for both states.
    Give,
    Show(f32),
    Hide,
    View(View),
    Failed(String),
    Heard,
}

/// The window of the plugin in Live, on the screen of Live.
#[derive(Clone, Debug, PartialEq)]
pub struct View {
    pub window: u32,
    pub width: u32,
    pub height: u32,
    pub class: [u8; 16],
    pub display: String,
}

impl View {
    fn read(data: &[u8]) -> Option<View> {
        let number = |at: usize| Some(u32::from_le_bytes(data.get(at..at + 4)?.try_into().ok()?));
        Some(View {
            window: number(0)?,
            width: number(4)?,
            height: number(8)?,
            class: data.get(12..28)?.try_into().ok()?,
            display: String::from_utf8(data.get(28..)?.to_vec()).ok()?,
        })
    }
}

impl Message {
    pub fn write(&self) -> Vec<u8> {
        let (kind, data) = match self {
            Message::Begin(id) => (b'B', id.to_le_bytes().to_vec()),
            Message::End(id) => (b'E', id.to_le_bytes().to_vec()),
            Message::Change(id, v) => (b'P', [&id.to_le_bytes()[..], &v.to_le_bytes()].concat()),
            Message::State(state) => (b'S', state.clone()),
            Message::Controller(state) => (b'K', state.clone()),
            Message::Give => (b'G', Vec::new()),
            Message::Show(scale) => (b'W', scale.to_le_bytes().to_vec()),
            Message::Hide => (b'X', Vec::new()),
            // only Live's side sends them
            Message::View(_) | Message::Failed(_) | Message::Heard => (b'?', Vec::new()),
        };
        let mut all = (data.len() as u32).to_le_bytes().to_vec();
        all.push(kind);
        all.extend(data);
        all
    }

    /// None: one that we do not know, or a broken one.
    fn read(kind: u8, data: &[u8]) -> Option<Message> {
        let id = || Some(u32::from_le_bytes(data.get(..4)?.try_into().ok()?));
        match kind {
            b'B' => id().map(Message::Begin),
            b'E' => id().map(Message::End),
            b'P' if data.len() == 12 => {
                let v = f64::from_le_bytes(data[4..].try_into().ok()?);
                (0.0..=1.0)
                    .contains(&v)
                    .then_some(Message::Change(id()?, v))
            }
            b'S' => Some(Message::State(data.into())),
            b'K' => Some(Message::Controller(data.into())),
            b'V' => View::read(data).map(Message::View),
            b'F' => Some(Message::Failed(String::from_utf8_lossy(data).into())),
            b'A' => Some(Message::Heard),
            _ => None,
        }
    }
}

/// Takes the first message out of `from`. None: not all of it is there.
fn cut(from: &mut Vec<u8>) -> io::Result<Option<(u8, Vec<u8>)>> {
    let Some(head) = from.first_chunk::<5>() else {
        return Ok(None);
    };
    let n = u32::from_le_bytes([head[0], head[1], head[2], head[3]]) as usize;
    if n > MOST {
        return Err(io::Error::other("a message from Live is too long"));
    }
    let kind = head[4];
    if from.len() < 5 + n {
        return Ok(None);
    }
    let data = from[5..5 + n].to_vec();
    from.drain(..5 + n);
    Ok(Some((kind, data)))
}

pub struct Link {
    stream: UnixStream,
    got: Vec<u8>,
}

impl Link {
    /// Also gives the two states that Live sends first.
    pub fn open(path: &Path) -> io::Result<(Link, Vec<u8>, Vec<u8>)> {
        let stream = UnixStream::connect(path)?;
        stream.set_write_timeout(Some(WAIT))?;
        let (mut link, end) = (Link::new(stream), Instant::now() + WAIT);
        let mut state = Vec::new();
        loop {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            link.stream.set_read_timeout(Some(left))?;
            link.fill()?;
            while let Some((kind, data)) = cut(&mut link.got)? {
                match Message::read(kind, &data) {
                    Some(Message::State(s)) => state = s,
                    Some(Message::Controller(s)) => {
                        link.stream.set_nonblocking(true)?;
                        return Ok((link, state, s));
                    }
                    _ => {}
                }
            }
        }
        Err(io::Error::other("no answer from the plugin in Live"))
    }

    fn new(stream: UnixStream) -> Link {
        let got = Vec::new();
        Link { stream, got }
    }

    pub fn stream(&self) -> &UnixStream {
        &self.stream
    }

    /// Waits for the next message of this kind, `most` at the longest.
    pub fn wait_for<T>(
        &mut self,
        most: Duration,
        pick: impl Fn(Message) -> Option<T>,
    ) -> io::Result<T> {
        let end = Instant::now() + most;
        self.stream.set_nonblocking(false)?;
        loop {
            while let Some((kind, data)) = cut(&mut self.got)? {
                if let Some(found) = Message::read(kind, &data).and_then(&pick) {
                    self.stream.set_nonblocking(true)?;
                    return Ok(found);
                }
            }
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(io::Error::other("no answer from the plugin in Live"));
            }
            self.stream.set_read_timeout(Some(left))?;
            self.fill()?;
        }
    }

    fn fill(&mut self) -> io::Result<()> {
        let mut piece = [0; 64 << 10];
        match self.stream.read(&mut piece) {
            Ok(0) => Err(io::Error::other("the plugin in Live has closed the link")),
            Ok(n) => {
                self.got.extend(&piece[..n]);
                Ok(())
            }
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => Ok(()),
            Err(e) => Err(e),
        }
    }

    /// What has come. Does not wait. Err: Live's side is gone.
    pub fn receive(&mut self) -> io::Result<Vec<Message>> {
        self.fill()?;
        let mut all = Vec::new();
        while let Some((kind, data)) = cut(&mut self.got)? {
            all.extend(Message::read(kind, &data));
        }
        Ok(all)
    }

    pub fn send(&mut self, message: &Message) -> io::Result<()> {
        self.stream.set_nonblocking(false)?; // the limit is the one of `open`
        let sent = self.stream.write_all(&message.write());
        self.stream.set_nonblocking(true)?;
        sent
    }
}

/// The answer to `keep FILE`: this state in the file, that Push Manager made for us. A line for its output.
pub fn keep(file: &str, state: &[u8]) -> &'static str {
    let file = std::fs::OpenOptions::new()
        .write(true)
        .truncate(true)
        .open(file);
    let done = file.and_then(|mut file| file.write_all(state));
    match done.is_ok() && !state.is_empty() {
        true => "kept",
        false => "kept no",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;

    // the bytes of link.py: struct.pack("<I", len(d)) + t + d, "<Id" for P
    #[test]
    fn frames_are_those_of_the_other_side() {
        let change = Message::Change(0x01020304, 0.5).write();
        assert_eq!(change, b"\x0c\0\0\0P\x04\x03\x02\x01\0\0\0\0\0\0\xe0\x3f");
        assert_eq!(Message::Begin(7).write(), b"\x04\0\0\0B\x07\0\0\0");
        assert_eq!(Message::End(7).write(), b"\x04\0\0\0E\x07\0\0\0");
        assert_eq!(Message::State(b"abc".into()).write(), b"\x03\0\0\0Sabc");
        assert_eq!(Message::Show(2.0).write(), b"\x04\0\0\0W\0\0\0\x40");
        assert_eq!(Message::Hide.write(), b"\0\0\0\0X");
        assert_eq!(Message::Give.write(), b"\0\0\0\0G");
        let mut view = vec![5, 0, 0, 0, 0x20, 3, 0, 0, 0x58, 2, 0, 0];
        view.extend([9; 16]);
        view.extend(b":0");
        let read = Message::read(b'V', &view);
        let want = View {
            window: 5,
            width: 800,
            height: 600,
            class: [9; 16],
            display: ":0".into(),
        };
        assert_eq!(read, Some(Message::View(want)));
        assert_eq!(Message::read(b'V', &view[..20]), None);
    }

    #[test]
    fn opens_with_both_states_and_reads_cut_messages() {
        let path = std::env::temp_dir().join(format!("plugin-window-{}", std::process::id()));
        let live = UnixListener::bind(&path).unwrap();
        let other = std::thread::spawn(move || {
            let (mut to, _) = live.accept().unwrap();
            let all = [
                Message::State(vec![1; 100_000]).write(),
                Message::Controller(Vec::new()).write(),
                Message::Change(3, 0.25).write(),
            ]
            .concat();
            for piece in all.chunks(70_001) {
                to.write_all(piece).unwrap();
                std::thread::sleep(Duration::from_millis(20));
            }
            let mut said = [0; 9];
            to.read_exact(&mut said).unwrap();
            assert_eq!(said[..], Message::Begin(3).write());
        });
        let (mut link, state, controller) = Link::open(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert_eq!((state.len(), controller.len()), (100_000, 0));
        let mut all = Vec::new();
        while all.is_empty() {
            all = link.receive().unwrap();
        }
        assert_eq!(all, [Message::Change(3, 0.25)]);
        link.send(&Message::Begin(3)).unwrap();
        other.join().unwrap();
        while link.receive().is_ok() {} // it has gone, and we see it
    }

    #[test]
    fn a_state_is_kept_only_in_a_file_that_is_there() {
        let path = std::env::temp_dir().join(format!("plugin-window-keep-{}", std::process::id()));
        let file = path.to_str().unwrap();
        assert_eq!(keep(file, b"sound"), "kept no");
        std::fs::write(&path, "older and longer").unwrap();
        assert_eq!(keep(file, b"sound"), "kept");
        assert_eq!(std::fs::read(&path).unwrap(), b"sound");
        assert_eq!(keep(file, b""), "kept no");
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn bad_ones_are_left_out() {
        for (kind, data) in [
            (b'P', vec![0; 11]),
            (b'P', Message::Change(1, 1.5).write()[5..].to_vec()),
            (b'B', vec![0; 3]),
            (b'x', vec![]),
        ] {
            assert_eq!(Message::read(kind, &data), None);
        }
        assert!(cut(&mut vec![255, 255, 255, 255, b'S']).is_err());
    }
}
