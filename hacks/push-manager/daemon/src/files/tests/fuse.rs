//! a drive that can hang, as with a frozen driver: a small file system of our own (FUSE). it has
//! `one` (5 bytes) and `big`, and can only be read. needs /dev/fuse and mounts.

use rustix::mount::{MountFlags, UnmountFlags, mount, unmount};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::thread::{sleep, spawn};
use std::time::Duration;

pub const BIG: usize = 5 << 20;

pub struct Drive {
    at: PathBuf,
    frozen: Arc<AtomicBool>,
}

impl Drive {
    pub fn new(at: PathBuf) -> Drive {
        fs::create_dir_all(&at).unwrap();
        let fuse = File::options()
            .read(true)
            .write(true)
            .open("/dev/fuse")
            .unwrap();
        let options = format!(
            "fd={},rootmode=40000,user_id=0,group_id=0,allow_other",
            fuse.as_raw_fd()
        );
        let options = std::ffi::CString::new(options).unwrap();
        mount("none", &at, "fuse", MountFlags::empty(), options.as_c_str()).unwrap();
        let frozen = Arc::new(AtomicBool::new(false));
        let stop = frozen.clone();
        spawn(move || serve(fuse, &stop));
        Drive { at, frozen }
    }

    pub fn freeze(&self, on: bool) {
        self.frozen.store(on, SeqCst);
    }
}

impl Drop for Drive {
    fn drop(&mut self) {
        self.freeze(false);
        let _ = unmount(&self.at, UnmountFlags::DETACH);
    }
}

fn numbers(short: &[u32]) -> Vec<u8> {
    short.iter().flat_map(|n| n.to_le_bytes()).collect()
}

fn long(all: &[u64]) -> Vec<u8> {
    all.iter().flat_map(|n| n.to_le_bytes()).collect()
}

fn size(node: u64) -> u64 {
    [0, 0, 5, BIG as u64][node as usize]
}

/// struct fuse_attr. 1: the folder
fn about(node: u64) -> Vec<u8> {
    let mode = if node == 1 { 0o040_755 } else { 0o100_644 };
    let times = long(&[
        node,
        size(node),
        0,
        1_000_000_000,
        1_000_000_000,
        1_000_000_000,
    ]);
    [times, numbers(&[0, 0, 0, mode, 1, 0, 0, 0, 4096, 0])].concat()
}

fn serve(mut fuse: File, frozen: &AtomicBool) {
    let mut room = vec![0; 1 << 20];
    // Err: unmounted
    while let Ok(n) = fuse.read(&mut room) {
        while frozen.load(SeqCst) {
            sleep(Duration::from_millis(5));
        }
        let word = |at: usize| u64::from_le_bytes(room[at..at + 8].try_into().unwrap());
        let (what, node) = (word(0) >> 32, word(16));
        let answer: Result<Vec<u8>, i32> = match what {
            2 | 36 | 42 => continue, // forget, interrupt
            26 => Ok(numbers(&[7, 22, 0, 0, 0, 64 << 10])),
            1 => match &room[40..n - 1] {
                b"one" => Ok(2),
                b"big" => Ok(3),
                _ => Err(-2),
            }
            .map(|node| [long(&[node, 0, 0, 0, 0]), about(node)].concat()),
            3 => Ok([long(&[0, 0]), about(node)].concat()),
            14 | 27 => Ok(long(&[0, 0])),
            15 => {
                let (at, most) = (word(48), word(56) & 0xffff_ffff);
                let size = size(node).saturating_sub(at).min(most);
                Ok(vec![b'x'; size as usize])
            }
            28 if word(48) == 0 => Ok([(2u64, b"one"), (3, b"big")]
                .iter()
                .flat_map(|(node, name)| {
                    let head = [long(&[*node, node - 1]), numbers(&[3, 8])].concat();
                    [&head[..], &name[..], &[0; 5]].concat()
                })
                .collect()),
            28 => Ok(Vec::new()),
            17 => Ok([
                long(&[100, 100, 100, 9, 9]),
                numbers(&[4096, 255, 4096, 0]),
                vec![0; 24],
            ]
            .concat()),
            18 | 25 | 29 => Ok(Vec::new()),
            _ => Err(-38),
        };
        let (error, data) = answer.map_or_else(|e| (e, Vec::new()), |data| (0, data));
        let head = numbers(&[16 + data.len() as u32, error as u32]);
        let _ = fuse.write(&[&head[..], &room[8..16], &data[..]].concat());
    }
}
