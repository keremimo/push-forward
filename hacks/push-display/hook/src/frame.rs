//! display frames: header, pieces, bar, takeover. pixels on wire = BGR565 XOR shape.
#![forbid(unsafe_code)]

use push_shm::{FRAME_BYTES, MODE_BAR, MODE_SPLASH, MODE_TAKEOVER, TOTAL_BYTES};

// XOR shape, follows byte position in frame
const XOR: [u8; 4] = [0xE7, 0xF3, 0xE7, 0xFF];
// bar = rows 0..20. orange #FF5500 as BGR565 = 0x02BF
const BAR_END: usize = 20 * 2048;
const BAR: [u8; 2] = [0xBF, 0x02];

/// 16 bytes FF CC AA 88 ... = new frame.
pub fn is_header(data: &[u8]) -> bool {
    data.len() == 16 && data.starts_with(&[0xFF, 0xCC, 0xAA, 0x88])
}

#[derive(Debug, PartialEq, Eq)]
pub enum Paint {
    Nothing,
    Bar,
    Picture,
}

/// hands off the screen this many seconds after load: Push3 still brings up its USB then.
/// taking the screen at once was seen with a dead USB-A port. only the splash may come before.
const BOOT_GRACE_SECS: i64 = 8;
/// splash only this long after load, so it ends even when push-manager hangs.
const SPLASH_SECS: i64 = 12;

/// age: whole seconds since load.
pub fn paint(mode: Option<u32>, age: i64) -> Paint {
    match mode {
        Some(MODE_BAR) if age >= BOOT_GRACE_SECS => Paint::Bar,
        Some(MODE_TAKEOVER) if age >= BOOT_GRACE_SECS => Paint::Picture,
        Some(MODE_SPLASH) if age < SPLASH_SECS => Paint::Picture,
        _ => Paint::Nothing,
    }
}

/// paint bar into piece that starts at `offset` of the frame.
pub fn overlay_bar(buf: &mut [u8], offset: usize) {
    let n = buf.len().min(BAR_END.saturating_sub(offset));
    for (i, px) in buf[..n].chunks_exact_mut(2).enumerate() {
        let at = offset + 2 * i; // < BAR_END
        px[0] = BAR[0] ^ XOR[at & 3];
        px[1] = BAR[1] ^ XOR[(at + 1) & 3];
    }
}

/// bytes of a piece at `offset` that come from the shared picture. past end: 0, piece untouched.
pub fn takeover_len(offset: usize, len: usize) -> usize {
    len.min(TOTAL_BYTES.saturating_sub(offset))
}

/// XOR shape in place, for bytes that sit at `offset` of the frame.
pub fn shape(buf: &mut [u8], offset: usize) {
    // pattern turned to start at offset: any offset, 4 bytes at once
    let key: [u8; 4] = std::array::from_fn(|i| XOR[(offset % 4 + i) % 4]);
    let word = u32::from_ne_bytes(key);
    let mut quads = buf.chunks_exact_mut(4);
    for q in &mut quads {
        let v = u32::from_ne_bytes([q[0], q[1], q[2], q[3]]) ^ word;
        q.copy_from_slice(&v.to_ne_bytes());
    }
    for (b, k) in quads.into_remainder().iter_mut().zip(key) {
        *b ^= k;
    }
}

/// what one piece sent to the screen is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Chunk {
    /// new frame. mirror: seq to odd.
    Header,
    /// pixels at `offset`. first `mirror` bytes go to mirror at `offset`. `done`: mirror whole, seq to even.
    Pixels {
        offset: usize,
        mirror: usize,
        done: bool,
    },
    /// not ours. frame over.
    Other,
}

/// new mirror seq after this piece, None = leave it. odd = frame half written, even = whole.
pub fn mirror_seq(seq: u32, chunk: Chunk) -> Option<u32> {
    match chunk {
        Chunk::Header if seq & 1 == 0 => Some(seq.wrapping_add(1)),
        Chunk::Pixels { done: true, .. } => Some(seq.wrapping_add(1)),
        _ => None,
    }
}

/// where we are in the frame.
#[derive(Debug, Default)]
pub struct Frame {
    offset: usize,
    open: bool,
}

impl Frame {
    pub const fn new() -> Self {
        Self {
            offset: 0,
            open: false,
        }
    }

    /// bytes seen since last header (log line shows it).
    pub fn offset(&self) -> usize {
        self.offset
    }

    /// caller skips empty pieces, as C.
    pub fn next(&mut self, data: &[u8]) -> Chunk {
        if is_header(data) {
            self.offset = 0;
            self.open = true;
            Chunk::Header
        } else if self.open && data.len() > 16 {
            let offset = self.offset;
            let mirror = data.len().min(FRAME_BYTES.saturating_sub(offset));
            let done = mirror > 0 && offset + mirror == FRAME_BYTES;
            self.offset = offset.saturating_add(data.len());
            Chunk::Pixels {
                offset,
                mirror,
                done,
            }
        } else {
            self.open = false;
            Chunk::Other
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HDR: [u8; 16] = [0xFF, 0xCC, 0xAA, 0x88, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];

    #[test]
    fn who_paints_when() {
        use Paint::*;
        let all = |age| [None, Some(0), Some(1), Some(2), Some(3), Some(4)].map(|m| paint(m, age));
        let early = [Nothing, Nothing, Nothing, Nothing, Picture, Nothing];
        let late = [Nothing, Nothing, Bar, Picture, Nothing, Nothing];
        assert_eq!((all(0), all(7)), (early, all(0)));
        assert_eq!(all(8), [Nothing, Nothing, Bar, Picture, Picture, Nothing]);
        assert_eq!(all(11), all(8));
        assert_eq!((all(12), all(9999)), (late, all(12)));
    }

    #[test]
    fn header() {
        assert!(is_header(&HDR));
        assert!(!is_header(&HDR[..15]));
        assert!(!is_header(&[0xFF; 16]));
        assert!(!is_header(&[
            0xFF, 0xCC, 0xAA, 0x88, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0
        ]));
        assert!(!is_header(&[]));
    }

    // what the caller does with a Chunk
    fn feed(frame: &mut Frame, data: &[u8], pixels: &mut [u8], seq: &mut u32) {
        let chunk = frame.next(data);
        if let Chunk::Pixels { offset, mirror, .. } = chunk
            && mirror > 0
        {
            pixels[offset..offset + mirror].copy_from_slice(&data[..mirror]);
        }
        if let Some(new) = mirror_seq(*seq, chunk) {
            *seq = new;
        }
    }

    // 2 frames in 4 pieces, mirror = first half, seq ends even
    #[test]
    fn mirror() {
        let wire: Vec<u8> = (0..TOTAL_BYTES).map(|i| (i * 31 + 5) as u8).collect();
        let mut pixels = vec![0u8; FRAME_BYTES];
        let mut seq = 0;
        let mut frame = Frame::new();
        for f in 0..2 {
            feed(&mut frame, &HDR, &mut pixels, &mut seq);
            assert_eq!(seq & 1, 1, "seq not odd mid-frame");
            for piece in wire.chunks(TOTAL_BYTES / 4) {
                feed(&mut frame, piece, &mut pixels, &mut seq);
            }
            assert_eq!(seq, 2 * (f + 1), "seq after frame {f}");
        }
        assert!(pixels == wire[..FRAME_BYTES], "mirror pixels differ");
    }

    #[test]
    fn pieces() {
        let mut f = Frame::new();
        // no header yet
        assert_eq!(f.next(&[0; 17]), Chunk::Other);
        assert_eq!(f.next(&HDR), Chunk::Header);
        assert_eq!(
            f.next(&[0; 17]),
            Chunk::Pixels {
                offset: 0,
                mirror: 17,
                done: false
            }
        );
        let big = vec![0; FRAME_BYTES];
        assert_eq!(
            f.next(&big),
            Chunk::Pixels {
                offset: 17,
                mirror: FRAME_BYTES - 17,
                done: true
            }
        );
        // past first half: nothing for mirror, never done again
        assert_eq!(
            f.next(&big),
            Chunk::Pixels {
                offset: FRAME_BYTES + 17,
                mirror: 0,
                done: false
            }
        );
        // short piece ends the frame
        assert_eq!(f.next(&[0; 16]), Chunk::Other);
        assert_eq!(f.next(&[0; 17]), Chunk::Other);
    }

    // C: int offset goes negative after 2 GiB, then a write before mirror
    #[test]
    fn no_header_for_ever() {
        for start in [FRAME_BYTES, (1 << 31) - 1, usize::MAX - 1] {
            let mut f = Frame {
                offset: start,
                open: true,
            };
            for _ in 0..3 {
                let Chunk::Pixels {
                    offset,
                    mirror: 0,
                    done: false,
                } = f.next(&[0; 40])
                else {
                    panic!("start {start}: mirror written");
                };
                assert!(offset >= start && f.offset() >= offset);
            }
        }
    }

    #[test]
    fn bar() {
        let mut b = vec![0u8; 8];
        overlay_bar(&mut b, 0);
        assert_eq!(
            b,
            [
                0xBF ^ 0xE7,
                0x02 ^ 0xF3,
                0xBF ^ 0xE7,
                0x02 ^ 0xFF,
                0xBF ^ 0xE7,
                0x02 ^ 0xF3,
                0xBF ^ 0xE7,
                0x02 ^ 0xFF
            ]
        );
        // ends at row 20; odd tail stays
        let mut b = vec![0u8; 8];
        overlay_bar(&mut b, 40960 - 5);
        assert!(b[..4].iter().all(|&x| x != 0));
        assert_eq!(b[4..], [0; 4]);
        // odd offset: pairs start at offset, XOR follows position, as C
        let mut b = vec![0u8; 3];
        overlay_bar(&mut b, 1);
        assert_eq!(b, [0xBF ^ 0xF3, 0x02 ^ 0xE7, 0]);
        for off in [40959, 40960, TOTAL_BYTES, usize::MAX] {
            let mut b = vec![0u8; 8];
            overlay_bar(&mut b, off);
            assert_eq!(b, [0; 8], "offset {off}");
        }
    }

    // as shm.rs does it: copy, then shape
    fn takeover(buf: &mut [u8], pixels: &[u8], offset: usize) {
        let n = takeover_len(offset, buf.len());
        if n > 0 {
            buf[..n].copy_from_slice(&pixels[offset..offset + n]);
            shape(&mut buf[..n], offset);
        }
    }

    #[test]
    fn takeover_lengths() {
        assert_eq!(takeover_len(0, 4), 4);
        assert_eq!(takeover_len(0, usize::MAX), TOTAL_BYTES);
        assert_eq!(takeover_len(655359, 4), 1);
        assert_eq!(takeover_len(655360, 4), 0);
        assert_eq!(takeover_len(usize::MAX, 4), 0);
        assert_eq!(takeover_len(0, 0), 0);
    }

    // every offset and length against the byte rule: XOR follows position in frame
    #[test]
    fn shaping() {
        let base = [0, 1, 2, 3, 655359, 655360, usize::MAX - 3, usize::MAX];
        for offset in base {
            for len in 0..24 {
                let mut b: Vec<u8> = (0..len as u8).collect();
                shape(&mut b, offset);
                for (i, &x) in b.iter().enumerate() {
                    assert_eq!(
                        x,
                        i as u8 ^ XOR[(offset % 4 + i) % 4],
                        "offset {offset} len {len} at {i}"
                    );
                }
            }
        }
    }

    #[test]
    fn takeover_edges() {
        let src: Vec<u8> = (0..TOTAL_BYTES).map(|i| (i % 251) as u8).collect();
        let mut b = [0x11u8; 4];
        takeover(&mut b, &src, 655359);
        assert_eq!(b, [src[655359] ^ 0xFF, 0x11, 0x11, 0x11]);
        for off in [655360, usize::MAX] {
            let mut b = [0x11u8; 4];
            takeover(&mut b, &src, off);
            assert_eq!(b, [0x11; 4], "offset {off}");
        }
        let mut b = [0u8; 6];
        takeover(&mut b, &src, 2);
        assert_eq!(
            b,
            [2 ^ 0xE7, 3 ^ 0xFF, 4 ^ 0xE7, 5 ^ 0xF3, 6 ^ 0xE7, 7 ^ 0xFF]
        );
    }

    #[test]
    fn seq_steps() {
        let pixels = |done| Chunk::Pixels {
            offset: 0,
            mirror: 1,
            done,
        };
        // header: to odd, odd stays
        assert_eq!(mirror_seq(0, Chunk::Header), Some(1));
        assert_eq!(mirror_seq(1, Chunk::Header), None);
        assert_eq!(mirror_seq(u32::MAX - 1, Chunk::Header), Some(u32::MAX));
        // whole: one step, wraps
        assert_eq!(mirror_seq(1, pixels(true)), Some(2));
        assert_eq!(mirror_seq(u32::MAX, pixels(true)), Some(0));
        assert_eq!(mirror_seq(2, pixels(true)), Some(3)); // mirror mapped mid-frame: as C
        assert_eq!(mirror_seq(1, pixels(false)), None);
        assert_eq!(mirror_seq(1, Chunk::Other), None);
    }
}
