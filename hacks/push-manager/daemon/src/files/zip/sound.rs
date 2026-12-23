//! packs without a search for repeats: each byte gets a code by how often it comes, and silence
//! becomes runs (Huffman blocks of deflate, RFC 1951). sound has hardly more in it, and this costs a
//! part of a search.
//!
//! may assume: nothing. any bytes, any number of them.
//! promises: `true`: `out` got whole deflate blocks that unpack to exactly `data`, less bytes than
//! `data` has, and they end with a whole byte. they point at nothing before them. `false`: `out` is as
//! it was, and the caller takes the data as it is. all writes go through `Bits::flush`, which stays in
//! its room. a tree that is not whole is never used.
//! a mistake that still panics breaks the ZIP off: `web::work` makes an error of it.

/// Has codes of its own.
const BLOCK: usize = 128 << 10;
/// Longest code. 4 of them and 7 bits that wait fit in 64.
const LONGEST: usize = 14;
/// So many bytes of 4 times as many are counted. No whole number of samples, so each part of a
/// sample is.
const COUNTED: usize = 61;
/// Zeros that make a run, in words of 8 bytes.
const RUN: usize = 4;
/// Bytes, the end, and runs.
const CODES: usize = 286;
const END: usize = 256;
/// A run of 258, the longest.
const LONG_RUN: usize = 285;
/// The order in which deflate wants the lengths of the lengths.
const ORDER: [usize; 19] = [
    16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
];

pub fn pack(data: &[u8], out: &mut Vec<u8>) -> bool {
    let begin = out.len();
    out.resize(begin + data.len(), 0); // longer is useless
    let done = blocks(data, &mut out[begin..]);
    let good = done.filter(|n| *n < data.len());
    out.truncate(begin + good.unwrap_or(0));
    good.is_some()
}

/// None: no room, or something is wrong.
fn blocks(data: &[u8], out: &mut [u8]) -> Option<usize> {
    let mut to = Bits {
        out,
        at: 0,
        keep: 0,
        n: 0,
    };
    for part in data.chunks(BLOCK) {
        block(part, &mut to)?;
    }
    // an empty block as it is: it begins at a whole byte
    to.number(0, 3)?;
    to.n = to.n.next_multiple_of(8);
    to.flush()?;
    to.number(0, 16)?;
    to.number(0xffff, 16)?;
    Some(to.at)
}

/// A code or a number: its bits, and above bit 16 how many.
type Code = u32;

struct Bits<'a> {
    out: &'a mut [u8],
    at: usize,
    keep: u64,
    n: u32, // bits in `keep`
}

impl Bits<'_> {
    /// At most 56 bits until `flush`.
    #[inline(always)]
    fn put(&mut self, code: Code) {
        self.keep |= u64::from(code & 0xffff).wrapping_shl(self.n);
        self.n += code >> 16;
    }

    /// Whole bytes go out. Writes 8 bytes always, so the last ones of the room are not used.
    #[inline(always)]
    fn flush(&mut self) -> Option<()> {
        let to = self.out.get_mut(self.at..)?.first_chunk_mut()?;
        *to = self.keep.to_le_bytes();
        self.at += (self.n >> 3) as usize;
        self.keep = self.keep.wrapping_shr(self.n & !7);
        self.n &= 7;
        Some(())
    }

    fn number(&mut self, value: u32, bits: u32) -> Option<()> {
        self.put(value | bits << 16);
        self.flush()
    }
}

fn block(data: &[u8], to: &mut Bits) -> Option<()> {
    let mut parts = Vec::new();
    let mut rest = data;
    while !rest.is_empty() {
        let (bytes, more) = rest.split_at_checked(until_run(rest))?;
        let zeros = more.iter().take_while(|b| **b == 0).count();
        parts.push((bytes, zeros));
        rest = more.get(zeros..)?;
    }

    // only a part is counted, but each byte needs a code
    let mut count = [0; CODES];
    count[..END].fill(1);
    count[END] = 1;
    for (bytes, zeros) in &parts {
        for some in bytes.chunks(COUNTED * 4) {
            let some = some.iter().take(COUNTED);
            some.for_each(|b| count[usize::from(*b)] += 4);
        }
        if *zeros > 0 {
            count[0] += 1 + (*zeros as u32 - 1) % 258;
            count[LONG_RUN] += (*zeros as u32 - 1) / 258;
        }
    }
    let mut len = [0; CODES + 2];
    let (codes_len, distances) = len.split_at_mut(CODES);
    lengths(&count, LONGEST, codes_len)?;
    distances.fill(1); // 1 and 2: a tree needs two
    let mut code = [0; CODES];
    codes(codes_len, &mut code)?;

    let mut count = [0; 19];
    len.iter().for_each(|l| count[usize::from(*l)] += 1);
    let (mut small_len, mut small) = ([0; 19], [0; 19]);
    lengths(&count, 7, &mut small_len)?;
    codes(&small_len, &mut small)?;

    to.number(0b100, 3)?;
    to.number(CODES as u32 - 257, 5)?;
    to.number(2 - 1, 5)?;
    to.number(19 - 4, 4)?;
    for i in ORDER {
        to.number(small_len[i].into(), 3)?;
    }
    for l in len {
        to.put(small[usize::from(l)]);
        to.flush()?;
    }

    let byte: [Code; 256] = std::array::from_fn(|b| code[b]);
    for (bytes, zeros) in parts {
        let (fours, rest) = bytes.as_chunks::<4>();
        for four in fours {
            four.iter().for_each(|b| to.put(byte[usize::from(*b)]));
            to.flush()?;
        }
        for b in rest {
            to.put(byte[usize::from(*b)]);
            to.flush()?;
        }
        if zeros > 0 {
            to.put(byte[0]);
            to.flush()?;
            for _ in 0..(zeros - 1) / 258 {
                to.put(code[LONG_RUN]);
                to.put(1 << 16); // distance 1 has the code 0
                to.flush()?;
            }
            for _ in 0..(zeros - 1) % 258 {
                to.put(byte[0]);
                to.flush()?;
            }
        }
    }
    to.put(code[END]);
    to.flush()
}

/// Bytes before the next run of zeros.
fn until_run(data: &[u8]) -> usize {
    let mut zeros = 0;
    for (i, word) in data.as_chunks::<8>().0.iter().enumerate() {
        zeros = if *word == [0; 8] { zeros + 1 } else { 0 };
        if zeros == RUN {
            return (i + 1 - RUN) * 8;
        }
    }
    data.len()
}

/// Length of each code, none over `most`: Huffman, then the too long ones are repaired. What does not
/// come has 0.
fn lengths(count: &[u32], most: usize, out: &mut [u8]) -> Option<()> {
    let mut leaf: Vec<(u32, usize)> = count.iter().copied().zip(0..).collect();
    leaf.retain(|l| l.0 > 0);
    leaf.sort_unstable();
    if leaf.len() < 3 {
        // a tree needs two
        let one = leaf.first().map_or(0, |l| l.1);
        let two = leaf.get(1).map_or(usize::from(one == 0), |l| l.1);
        *out.get_mut(one)? = 1;
        *out.get_mut(two)? = 1;
        return Some(());
    }
    // the two lightest, again and again. `node`: weight, and the node above it
    let mut node: Vec<(u32, usize)> = Vec::with_capacity(leaf.len());
    let mut above = Vec::with_capacity(leaf.len()); // of each leaf
    let mut taken = 0;
    for made in 0..leaf.len() - 1 {
        let mut weight = 0;
        for _ in 0..2 {
            let next = leaf.get(above.len());
            match node.get_mut(taken) {
                Some(node) if next.is_none_or(|l| l.0 > node.0) => {
                    weight += node.0;
                    node.1 = made;
                    taken += 1;
                }
                _ => {
                    weight += next?.0;
                    above.push(made);
                }
            }
        }
        node.push((weight, 0));
    }
    // the last node is the top, and each one is below a later one
    let mut depth = vec![0; node.len()];
    for i in (0..node.len() - 1).rev() {
        depth[i] = depth.get(node[i].1)? + 1;
    }
    let mut many = vec![0u32; most + 1]; // codes of each length
    for a in &above {
        many[(depth.get(*a)? + 1).min(most)] += 1;
    }
    let full = 1u32 << most;
    let mut sum: u32 = (1..=most).map(|l| many[l] << (most - l)).sum();
    while sum > full {
        // a short code gets longer, and one of the longest goes beside it
        let l = (1..most).rev().find(|l| many[*l] > 0)?;
        many[l] -= 1;
        many[l + 1] += 2;
        many[most] = many[most].checked_sub(1)?;
        sum -= 1;
    }
    let mut rare = leaf.iter();
    for l in (1..=most).rev() {
        for (_, i) in rare.by_ref().take(many[l] as usize) {
            *out.get_mut(*i)? = l as u8;
        }
    }
    Some(())
}

/// The codes for these lengths, first bit lowest. None: they make no whole tree.
fn codes(len: &[u8], out: &mut [Code]) -> Option<()> {
    let mut next = 0u32;
    for size in 1..=15u8 {
        next <<= 1;
        for (_, code) in len.iter().zip(&mut *out).filter(|l| *l.0 == size) {
            *code = next.reverse_bits() >> (32 - u32::from(size)) | u32::from(size) << 16;
            next += 1;
        }
    }
    (next == 1 << 15).then_some(())
}

#[cfg(test)]
pub mod tests;
