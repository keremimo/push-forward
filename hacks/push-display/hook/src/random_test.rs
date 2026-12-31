//! random buffers, fixed seed, through every entry that eats outside data. no panic, no stray write.

use crate::{frame, midi, plugins};
use push_shm::{FRAME_BYTES, TOTAL_BYTES};

const PAD: usize = 64;

struct Rng(u64);

impl Rng {
    // xorshift64
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
    fn pick<T: Copy>(&mut self, of: &[T]) -> T {
        of[self.below(of.len())]
    }
    fn fill(&mut self, b: &mut [u8]) {
        for x in b {
            *x = self.next() as u8;
        }
    }
    // offset near the places that matter
    fn offset(&mut self) -> usize {
        let base = self.pick(&[
            0,
            40960,
            FRAME_BYTES,
            TOTAL_BYTES,
            usize::MAX,
            1 << 31,
            1 << 32,
        ]);
        base.wrapping_add(self.below(128)).wrapping_sub(64)
    }
}

// random bytes, shaped so that the walk goes deep
fn events(r: &mut Rng, b: &mut [u8]) {
    r.fill(b);
    let mut at = 0;
    while at + 28 <= b.len() {
        b[at] = r.pick(&[0, 6, 7, 8, 9, 10, 11, 12, 13, 130, 255]);
        if r.below(3) > 0 {
            let len = r.pick(&[
                0,
                1,
                6,
                28,
                100,
                0x7FFF_FFFF,
                0xFFFF_FFE3,
                0xFFFF_FFE4,
                0xFFFF_FFE5,
                u32::MAX,
            ]);
            b[at + 16..at + 20].copy_from_slice(&len.to_ne_bytes());
        }
        if r.below(2) > 0 {
            b[at + 20..at + 24].copy_from_slice(&(r.below(140) as u32).to_ne_bytes());
        }
        at += 28 + r.pick(&[0, 1, 6]);
    }
}

#[test]
fn random_buffers() {
    let mut r = Rng(0x9E37_79B9_7F4A_7C15);
    let mut pixels = vec![0u8; TOTAL_BYTES];
    r.fill(&mut pixels);
    let mut stream = frame::Frame::new();
    let mut down = midi::Held::default();
    // miri: 100 x slower
    for _ in 0..if cfg!(miri) { 300 } else { 20_000 } {
        let len = r.below(600);
        let mut all = vec![0u8; len + 2 * PAD];
        r.fill(&mut all);
        events(&mut r, &mut all[PAD..PAD + len]);
        if r.below(8) == 0 && len >= 4 {
            all[PAD..PAD + 4].copy_from_slice(&[0xFF, 0xCC, 0xAA, 0x88]);
        }
        let before = all.clone();
        let inside = PAD..PAD + len;
        let outside_same = |after: &[u8]| {
            after[..PAD] == before[..PAD] && after[PAD + len..] == before[PAD + len..]
        };

        let mut p = midi::Pass {
            cc: [0; 11],
            hi: [0; 5],
            pads: r.below(2) == 1,
            region: None,
        };
        r.fill(&mut p.cc);
        r.fill(&mut p.hi);
        // bytes of midipass as they come: mostly no region, sometimes one
        let mut spare = [0u8; 5];
        r.fill(&mut spare);
        if r.below(4) == 0 {
            spare = [
                0xA5,
                r.below(9) as u8,
                r.below(9) as u8,
                r.below(9) as u8,
                r.below(9) as u8,
            ];
        }
        let region = push_shm::Region::read(spare);
        let mut b = all.clone();
        midi::each_light(&b[inside.clone()], |place, channel, value| {
            assert!(place < push_shm::LIGHT_COUNT && channel < 16 && value < 128)
        });
        let held = midi::filter_write(&p, &mut b[inside.clone()]);
        let changed: Vec<_> = b.iter().zip(&before).filter(|(a, z)| a != z).collect();
        assert_eq!(changed.len(), held);
        assert!(changed.iter().all(|&(&a, _)| a == 0));
        assert!(outside_same(&b));

        let off = r.offset();
        let mut b = all.clone();
        let n = frame::takeover_len(off, len);
        assert!(n <= len && (n == 0 || off + n <= TOTAL_BYTES));
        if n > 0 {
            b[inside.clone()][..n].copy_from_slice(&pixels[off..off + n]);
        }
        frame::shape(&mut b[PAD..PAD + n], off);
        assert!(outside_same(&b));
        let mut b = all.clone();
        frame::shape(&mut b[inside.clone()], off);
        assert!(outside_same(&b));
        let mut b = all.clone();
        frame::overlay_bar(&mut b[inside.clone()], off);
        assert!(outside_same(&b));

        let data = &all[inside.clone()];
        frame::is_header(data);
        let chunk = stream.next(data);
        frame::mirror_seq(r.next() as u32, chunk);
        if let frame::Chunk::Pixels { offset, mirror, .. } = chunk {
            assert!(mirror <= data.len());
            assert!(mirror == 0 || offset + mirror <= FRAME_BYTES);
        }
        plugins::is_logging_file(data);
        plugins::is_browser_file(data);
        assert_eq!(plugins::with_script(data).is_none(), data.is_empty());

        if let Some(e) = data.first_chunk::<28>() {
            // no region: as the hook before regions, but for what belongs to a pad that is down
            let was = down;
            let got = midi::input(Some(&p), &mut down, e);
            let want = midi::of_a_held_pad(&was, e).unwrap_or_else(|| midi::before_regions(&p, e));
            assert_eq!(got, want);
            assert_eq!(down.live & down.ours, 0);
            assert!(down.ours != 0 || down.chans == 0);
            // filter off: all passes
            down = was;
            assert!(midi::input(None, &mut down, e));
            // with a region: no panic, and a pad is never both Live's and ours
            p.region = region;
            down = was;
            midi::input(Some(&p), &mut down, e);
            assert_eq!(down.live & down.ours, 0);
            assert!(down.ours != 0 || down.chans == 0);
            let mut b = all.clone();
            let n = midi::filter_write(&p, &mut b[inside.clone()]);
            assert_eq!(b.iter().zip(&before).filter(|(a, z)| a != z).count(), n);
            assert!(outside_same(&b));
        }
        midi::cc_passes(&p, r.next() as u32);
    }
}
