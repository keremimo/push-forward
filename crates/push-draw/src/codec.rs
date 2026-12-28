//! Canvas to the bytes in the shared file `framebuf`, and back. Same bytes as the Go code of before.

use crate::{Canvas, Rgba};

/// The screen.
pub const FRAME_W: usize = 960;
pub const FRAME_H: usize = 160;
/// Bytes from one row to the next: 1024 pixels, the last 64 are never seen.
const ROW: usize = 1024 * 2;

/// BGR565, little-endian, 1024 pixels a row. Push 3 wants it twice: push-screen does that.
pub type Frame = [u8; push_shm::FRAME_BYTES];

const _: () = assert!(ROW * FRAME_H == push_shm::FRAME_BYTES);

/// Black. 320 KB: made on the heap, never on the stack.
pub fn new_frame() -> Box<Frame> {
    match vec![0; push_shm::FRAME_BYTES].try_into() {
        Ok(f) => f,
        Err(_) => unreachable!("length is FRAME_BYTES"),
    }
}

/// A picture of 960x160 for the screen. Alpha does not count. Another size: as `encode_fit`.
pub fn encode(c: &Canvas, out: &mut Frame) {
    if (c.width(), c.height()) != (FRAME_W, FRAME_H) {
        return stretch(c, out);
    }
    for (row, line) in c
        .pixels()
        .chunks_exact(FRAME_W)
        .zip(out.chunks_exact_mut(ROW))
    {
        let (seen, rest) = line.split_at_mut(FRAME_W * 2);
        for (p, o) in row.iter().zip(seen.as_chunks_mut().0) {
            *o = pack(p.r.into(), p.g.into(), p.b.into());
        }
        rest.fill(0);
    }
}

/// ToBGR565 of Go: a picture of any size, nearest pixel. If it is not 960x160, see-through pixels
/// get darker.
pub fn encode_fit(c: &Canvas, out: &mut Frame) {
    encode(c, out);
}

fn stretch(c: &Canvas, out: &mut Frame) {
    out.fill(0);
    let (w, h) = (c.width(), c.height());
    if w == 0 || h == 0 {
        return;
    }
    for (y, line) in out.chunks_exact_mut(ROW).enumerate() {
        let row = &c.pixels()[y * h / FRAME_H * w..][..w];
        for (x, o) in line.as_chunks_mut().0[..FRAME_W].iter_mut().enumerate() {
            let [r, g, b, _] = row[x * w / FRAME_W].wide().map(|c| (c >> 8) as u16);
            *o = pack(r, g, b);
        }
    }
}

fn pack(r: u16, g: u16, b: u16) -> [u8; 2] {
    ((b >> 3) << 11 | (g >> 2) << 5 | r >> 3).to_le_bytes()
}

/// Frame to picture, alpha 255. `out` should be 960x160: a smaller one gets what fits.
pub fn decode(frame: &Frame, out: &mut Canvas) {
    let w = out.width().max(1);
    for (line, row) in frame
        .chunks_exact(ROW)
        .zip(out.pixels_mut().chunks_exact_mut(w))
    {
        for (o, p) in line.as_chunks().0[..FRAME_W].iter().zip(row) {
            let v = u16::from_le_bytes(*o);
            let (r, g, b) = (v & 0x1f, v >> 5 & 0x3f, v >> 11);
            *p = Rgba {
                r: (r << 3 | r >> 2) as u8,
                g: (g << 2 | g >> 4) as u8,
                b: (b << 3 | b >> 2) as u8,
                a: 255,
            };
        }
    }
}

/// The bytes as they go over USB: the hook does the same. Without a hook, push-screen does it.
pub fn to_wire(frame: &Frame, out: &mut Frame) {
    for (o, p) in out.as_chunks_mut().0.iter_mut().zip(frame.as_chunks().0) {
        *o = (u32::from_le_bytes(*p) ^ 0xffe7_f3e7).to_le_bytes();
    }
}
