use super::*;
use flate2::{Decompress, FlushDecompress, Status};
use std::time::{Duration, Instant};

/// Always the same numbers for the same start.
pub struct Random(pub u64);

impl Random {
    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn up_to(&mut self, most: usize) -> usize {
        (self.next() % (most as u64 + 1)) as usize
    }

    fn bytes(&mut self, n: usize) -> Vec<u8> {
        (0..n).map(|_| (self.next() >> 20) as u8).collect()
    }
}

/// Packs it, unpacks it with flate2, and gives how long it was. None: it goes in as it is.
#[track_caller]
fn check(data: &[u8]) -> Option<usize> {
    let mut out = b"before".to_vec();
    let good = pack(data, &mut out);
    assert!(out.starts_with(b"before"));
    let size = out.len() - 6;
    if !good {
        assert_eq!(size, 0);
        return None;
    }
    assert!(size < data.len());
    out.extend([3, 0]); // the last block, empty
    let mut back = Vec::with_capacity(data.len() + 1);
    let mut from = Decompress::new(false);
    let end = from.decompress_vec(&out[6..], &mut back, FlushDecompress::Finish);
    assert_eq!(end.unwrap(), Status::StreamEnd);
    assert_eq!(from.total_in() as usize, size + 2);
    assert!(back == data, "other data, {} bytes", data.len());
    Some(size)
}

#[test]
fn edges() {
    let mut r = Random(1);
    for data in [&b""[..], b"x", b"\0", &r.bytes(1000), &[0; 7]] {
        assert_eq!(check(data), None); // it would not get shorter
    }
    let around = [
        BLOCK - 1,
        BLOCK,
        BLOCK + 1,
        2 * BLOCK - 1,
        2 * BLOCK,
        2 * BLOCK + 1,
    ];
    for n in [31, 32, 33, 257, 258, 259, 260, 5000]
        .into_iter()
        .chain(around)
    {
        check(&vec![0; n]);
        check(&vec![255; n]);
        let mut most_zero = vec![0; n];
        most_zero[n - 1] = 1;
        check(&most_zero);
        let half: Vec<_> = r.bytes(n).iter().map(|b| b & 15).collect();
        check(&half);
    }
    assert!(check(&vec![0; BLOCK]).unwrap() < 700);
    assert!(check(&vec![9; BLOCK]).unwrap() < BLOCK / 7);
    // all values, the same number of each: nothing to win
    let even: Vec<_> = (0..BLOCK).map(|n| n as u8).collect();
    assert_eq!(check(&even), None);
    assert_eq!(check(&r.bytes(2 * BLOCK)), None);
}

/// Each length of a run, at each place in a word.
#[test]
fn runs() {
    for zeros in (0..70).chain(250..265).chain(510..525) {
        let mut data = Vec::new();
        for before in 0..9 {
            data.extend(vec![7; before]);
            data.extend(vec![0; zeros]);
        }
        data.extend([7; 2000]);
        assert!(check(&data).is_some());
    }
}

/// Fibonacci numbers make the deepest tree. Without the repair the codes have more than 14 bits.
#[test]
fn codes_that_would_be_too_long() {
    let mut count = [0; CODES];
    let (mut a, mut b) = (1, 1);
    for c in &mut count[..28] {
        *c = a;
        (a, b) = (b, a + b);
    }
    for most in [7, LONGEST, 15] {
        let mut len = [0; CODES];
        lengths(&count, most, &mut len).unwrap();
        assert_eq!(usize::from(*len.iter().max().unwrap()), most);
        assert_eq!(len.iter().filter(|l| **l > 0).count(), 28);
        codes(&len, &mut [0; CODES]).unwrap();
    }
    // and in data
    let mut data = Vec::new();
    (a, b) = (1, 1);
    for value in 0..24 {
        data.extend(vec![value + 1; a as usize]);
        (a, b) = (b, a + b);
    }
    let mut r = Random(2);
    for i in (1..data.len()).rev() {
        data.swap(i, r.up_to(i));
    }
    assert!(check(&data[..BLOCK / 2]).unwrap() < BLOCK / 4);
    assert!(check(&data).is_some());
}

/// One value or two, or none: still a tree.
#[test]
fn small_trees() {
    for few in [&[][..], &[0], &[1], &[5], &[0, 1], &[3, 9]] {
        let mut count = [0; 19];
        few.iter().for_each(|i| count[*i] = 3);
        let mut len = [0; 19];
        lengths(&count, 7, &mut len).unwrap();
        assert_eq!(len.iter().sum::<u8>(), 2, "{few:?}");
        assert!(few.iter().all(|i| len[*i] == 1));
        codes(&len, &mut [0; 19]).unwrap();
    }
    assert!(codes(&[1, 2], &mut [0; 2]).is_none()); // not whole
}

/// The count sees only 61 of 244 bytes. What it does not see has the longest codes.
#[test]
fn bytes_that_are_not_counted() {
    let mut r = Random(3);
    let mut data = |hidden: usize| -> Vec<u8> {
        let mut byte = |i: usize| match i % (4 * COUNTED) >= COUNTED && i.is_multiple_of(hidden) {
            true => 100 + (r.next() >> 20) as u8 % 156,
            false => 1 + r.next().trailing_zeros() as u8,
        };
        (0..3 * BLOCK).map(&mut byte).collect()
    };
    assert!(check(&data(50)).is_some());
    // most of it: longer than the data, so it is not taken
    assert_eq!(check(&data(1)), None);
}

/// Pieces of all kinds, as they come beside each other in files.
fn made_up(r: &mut Random) -> Vec<u8> {
    let most = [70, 5000, 300_000, 600_000][r.up_to(3)];
    let size = r.up_to(most);
    let mut data = Vec::with_capacity(size + 9000);
    while data.len() < size {
        let longest = if r.up_to(7) == 0 { 8000 } else { 400 };
        let n = r.up_to(longest);
        match r.up_to(6) {
            0 | 1 => data.resize(data.len() + n, 0),
            2 => data.extend(r.bytes(n)),
            3 => data.extend((0..n).map(|_| (r.next().trailing_zeros() * 3) as u8)), // very unequal
            4 => data.resize(data.len() + n, r.next() as u8),
            5 => {
                let mut wave = r.up_to(999) as i32;
                data.extend((0..n).flat_map(|_| {
                    wave += r.up_to(200) as i32 - 100;
                    (wave as i16).to_le_bytes()
                }));
            }
            _ => data.extend((0..n).map(|i| if i % 244 < 61 { 7 } else { r.next() as u8 })),
        }
    }
    data.truncate(size);
    data
}

fn many(start: u64, inputs: usize) -> usize {
    let mut r = Random(start);
    (0..inputs)
        .filter(|_| check(&made_up(&mut r)).is_some())
        .count()
}

#[test]
fn made_up_data() {
    let begin = Instant::now();
    let packed = many(20_261_223, 400);
    assert!(packed > 200, "{packed}");
    assert!(begin.elapsed() < Duration::from_secs(20));
}

#[test]
#[ignore = "minutes: 100,000 inputs"]
fn very_much_made_up_data() {
    std::thread::scope(|s| {
        for n in 1..=8 {
            s.spawn(move || many(n * 7919, 12_500));
        }
    });
}
