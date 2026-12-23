//! splash.bin = one half of the picture in splash_data.h (C hook).

const HEADER: &str = include_str!("../../src/splash_data.h");
const BIN: &[u8] = include_bytes!("../../src/splash.bin");

#[test]
#[cfg_attr(miri, ignore = "3 MB of text: too slow")]
fn splash_is_the_c_picture() {
    let (_, body) = HEADER.split_once("= {").expect("array");
    let all: Vec<u8> = body
        .split(',')
        .filter_map(|w| w.trim().strip_prefix("0x"))
        .map(|w| u8::from_str_radix(w, 16).expect("byte"))
        .collect();
    assert_eq!(all.len(), push_shm::TOTAL_BYTES);
    let (a, b) = all.split_at(push_shm::FRAME_BYTES);
    assert!(a == b, "halves differ");
    assert!(BIN == a, "splash.bin is not the picture of splash_data.h");
}
