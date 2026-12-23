//! The screen's USB interface, through the kernel's usbfs. The system calls only.
#![allow(unsafe_code)]

use rustix::ioctl::{Ioctl, IoctlOutput, Opcode, Setter, ioctl, opcode};
use std::ffi::c_void;
use std::fs::{File, OpenOptions};
use std::io;
use std::marker::PhantomData;
use std::path::Path;

/// The screen.
const INTERFACE: u32 = 0;
const ENDPOINT: u32 = 1;
const TIMEOUT_MS: u32 = 1000;

const CLAIM: Opcode = opcode::read::<u32>(b'U', 15); // USBDEVFS_CLAIMINTERFACE
const RELEASE: Opcode = opcode::read::<u32>(b'U', 16); // USBDEVFS_RELEASEINTERFACE
const BULK: Opcode = opcode::read_write::<Transfer>(b'U', 2); // USBDEVFS_BULK

/// `struct usbdevfs_bulktransfer`, and how long `data` lives.
#[repr(C)]
struct Transfer<'a> {
    endpoint: u32,
    len: u32,
    timeout: u32,
    data: *const u8,
    lives: PhantomData<&'a [u8]>,
}

// SAFETY: BULK wants a pointer to this struct. The result is the return value alone. An endpoint
// without the bit 0x80 sends: the kernel reads len bytes of data and writes nothing.
unsafe impl Ioctl for Transfer<'_> {
    type Output = usize;
    const IS_MUTATING: bool = true;

    fn opcode(&self) -> Opcode {
        BULK
    }
    fn as_ptr(&mut self) -> *mut c_void {
        (&raw mut *self).cast()
    }
    unsafe fn output_from_ptr(out: IoctlOutput, _: *mut c_void) -> rustix::io::Result<usize> {
        Ok(out.try_into().unwrap_or(0))
    }
}

/// The claimed interface. Released on drop.
pub struct Interface(File);

impl Interface {
    /// EBUSY while Push3 has it.
    pub fn claim(device: &Path) -> io::Result<Self> {
        let file = OpenOptions::new().read(true).write(true).open(device)?;
        // SAFETY: CLAIM wants a pointer to the number of the interface, a u32.
        unsafe { ioctl(&file, Setter::<CLAIM, u32>::new(INTERFACE)) }?;
        Ok(Interface(file))
    }

    pub fn send(&self, data: &[u8]) -> io::Result<()> {
        let transfer = Transfer {
            endpoint: ENDPOINT,
            len: u32::try_from(data.len()).map_err(io::Error::other)?,
            timeout: TIMEOUT_MS,
            data: data.as_ptr(),
            lives: PhantomData,
        };
        // SAFETY: the struct is what BULK wants, data has len bytes and lives until the call is over.
        let n = unsafe { ioctl(&self.0, transfer) }?;
        if n != data.len() {
            return Err(io::Error::other(format!("short write {n}/{}", data.len())));
        }
        Ok(())
    }
}

impl Drop for Interface {
    fn drop(&mut self) {
        // SAFETY: RELEASE wants a pointer to the number of the interface, a u32.
        let _ = unsafe { ioctl(&self.0, Setter::<RELEASE, u32>::new(INTERFACE)) };
    }
}

#[cfg(test)]
#[test]
fn numbers_of_the_kernel() {
    // linux/usbdevice_fs.h, 64 bit
    assert_eq!(
        [CLAIM, RELEASE, BULK],
        [0x8004_550F, 0x8004_5510, 0xC018_5502u32 as Opcode]
    );
    assert_eq!(std::mem::offset_of!(Transfer, data), 16);
}
