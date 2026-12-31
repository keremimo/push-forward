//! System calls. The only file with `unsafe`: one `ioctl`.
#![allow(unsafe_code)]

use crate::Settled;
use crate::kernel::{Kernel, Request, Woken};
use crate::ports::read_list;
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::fs::{Mode, OFlags, fcntl_getfl, fcntl_setfl};
use rustix::io::Errno;
use rustix::ioctl::{Ioctl, IoctlOutput, Opcode, ioctl};
use std::ffi::c_void;
use std::io;
use std::os::fd::OwnedFd;
use std::time::{Duration, Instant};

const FLAGS: OFlags = OFlags::RDWR.union(OFlags::CLOEXEC);

/// The kernel of this computer.
#[derive(Clone, Copy)]
pub struct Linux {
    start: Instant,
}

impl Linux {
    pub(crate) fn new(_: &Settled) -> Self {
        Self {
            start: Instant::now(),
        }
    }
}

/// `bytes` has at least `request.size()` bytes: [`Kernel::ioctl`] checks.
struct Call<'a> {
    request: Request,
    bytes: &'a mut [u8],
}

// SAFETY: the kernel reads and writes `request.size()` bytes at the pointer: the size stands in the
// number. `bytes` has so many, and is borrowed for the call. None of the six requests keeps the
// pointer, or follows one in the bytes (port info has one, only for clients inside the kernel). The
// one for an input device (`Hold`) reads nothing there: it only looks if the pointer is null.
unsafe impl Ioctl for Call<'_> {
    type Output = ();
    const IS_MUTATING: bool = true;

    fn opcode(&self) -> Opcode {
        self.request.number() as Opcode
    }
    fn as_ptr(&mut self) -> *mut c_void {
        self.bytes.as_mut_ptr().cast()
    }
    unsafe fn output_from_ptr(_: IoctlOutput, _: *mut c_void) -> rustix::io::Result<()> {
        Ok(())
    }
}

impl Kernel for Linux {
    type File = OwnedFd;

    fn open(&self, path: &str) -> io::Result<OwnedFd> {
        Ok(rustix::fs::open(path, FLAGS, Mode::empty())?)
    }

    fn ioctl(&self, file: &OwnedFd, request: Request, bytes: &mut [u8]) -> io::Result<()> {
        if bytes.len() < request.size() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        // SAFETY: `Call` is right for these requests of the sequencer and of an input device, and
        // long enough, see above. Another kind of file does not know the numbers and gives ENOTTY.
        Ok(unsafe { ioctl(file, Call { request, bytes }) }?)
    }

    fn no_block(&self, file: &OwnedFd) -> io::Result<()> {
        Ok(fcntl_setfl(file, fcntl_getfl(file)? | OFlags::NONBLOCK)?)
    }

    fn read(&self, file: &OwnedFd, buf: &mut [u8]) -> io::Result<usize> {
        Ok(rustix::io::read(file, buf)?)
    }

    fn write(&self, file: &OwnedFd, bytes: &[u8]) -> io::Result<()> {
        rustix::io::write(file, bytes)?;
        Ok(())
    }

    fn wait(&self, file: Option<&OwnedFd>, stop: &Stop, time: Duration) -> Woken {
        let stop = PollFd::new(&stop.wait, PollFlags::IN);
        let time = Timespec::try_from(time).ok(); // too long for the kernel: for ever
        let (stopped, data, answer) = match file {
            Some(f) => {
                let mut fds = [stop, PollFd::new(f, PollFlags::IN)];
                let answer = poll(&mut fds, time.as_ref());
                let [stop, file] = &fds;
                (stop.revents(), file.revents(), answer)
            }
            None => {
                let mut fds = [stop];
                let answer = poll(&mut fds, time.as_ref());
                let [stop] = &fds;
                (stop.revents(), PollFlags::empty(), answer)
            }
        };
        match answer {
            Ok(_) if !stopped.is_empty() => Woken::Stop,
            Ok(_) if !data.is_empty() => Woken::Data, // also an error of the file: read says which
            Ok(_) | Err(Errno::INTR) => Woken::Time,
            Err(_) => {
                std::thread::sleep(Duration::from_millis(100)); // no memory: do not spin
                Woken::Time
            }
        }
    }

    fn list(&self) -> String {
        read_list().unwrap_or_default()
    }

    fn inputs(&self) -> String {
        std::fs::read_to_string("/proc/bus/input/devices").unwrap_or_default()
    }

    fn now(&self) -> Duration {
        self.start.elapsed()
    }
}

/// Ends a [`crate::listen`] from another thread. Go closes the file under a waiting read: its number
/// can then belong to another file.
pub struct Stop {
    wait: OwnedFd,
    #[cfg(not(target_os = "linux"))]
    wake: OwnedFd,
}

impl Stop {
    #[cfg(target_os = "linux")]
    pub fn new() -> io::Result<Self> {
        use rustix::event::{EventfdFlags, eventfd};
        let wait = eventfd(0, EventfdFlags::CLOEXEC | EventfdFlags::NONBLOCK)?;
        Ok(Self { wait })
    }

    /// No eventfd: only for tests on a Mac.
    #[cfg(not(target_os = "linux"))]
    pub fn new() -> io::Result<Self> {
        let (wait, wake) = std::os::unix::net::UnixStream::pair()?;
        wake.set_nonblocking(true)?;
        Ok(Self {
            wait: wait.into(),
            wake: wake.into(),
        })
    }

    /// For good: nobody reads it, so each later wait ends at once too.
    pub fn stop(&self) {
        #[cfg(target_os = "linux")]
        let wake = &self.wait;
        #[cfg(not(target_os = "linux"))]
        let wake = &self.wake;
        // fails only when full: then it is stopped already
        let _ = rustix::io::write(wake, &1_u64.to_ne_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::os::unix::net::UnixStream;

    fn kernel() -> Linux {
        Linux {
            start: Instant::now(),
        }
    }

    #[test]
    fn stop_ends_a_wait() {
        let (k, stop) = (kernel(), Stop::new().unwrap());
        assert_eq!(k.wait(None, &stop, Duration::ZERO), Woken::Time);
        std::thread::scope(|s| {
            let waits = s.spawn(|| k.wait(None, &stop, Duration::from_secs(60)));
            std::thread::sleep(Duration::from_millis(20));
            stop.stop();
            assert_eq!(waits.join().unwrap(), Woken::Stop);
        });
        stop.stop();
        assert_eq!(k.wait(None, &stop, Duration::from_secs(60)), Woken::Stop);
        assert!(k.now() < Duration::from_secs(30));
    }

    #[test]
    fn data_and_stop() {
        let (k, stop) = (kernel(), Stop::new().unwrap());
        let (file, mut other) = UnixStream::pair().unwrap();
        let file = OwnedFd::from(file);
        let minute = Duration::from_secs(60);
        assert_eq!(k.wait(Some(&file), &stop, Duration::ZERO), Woken::Time);
        other.write_all(b"abc").unwrap();
        assert_eq!(k.wait(Some(&file), &stop, minute), Woken::Data);
        assert_eq!(k.read(&file, &mut [0; 8]).unwrap(), 3);
        k.no_block(&file).unwrap();
        let e = k.read(&file, &mut [0; 8]).unwrap_err();
        assert_eq!(Errno::from_io_error(&e), Some(Errno::AGAIN));
        k.write(&file, b"d").unwrap();
        stop.stop();
        other.write_all(b"e").unwrap();
        assert_eq!(k.wait(Some(&file), &stop, minute), Woken::Stop);
    }

    #[test]
    fn errors_keep_their_number() {
        let k = kernel();
        let e = k.open("/dev/snd/not there").err().unwrap();
        assert_eq!(e.raw_os_error(), Some(2));
        let (file, _other) = UnixStream::pair().unwrap();
        let file = OwnedFd::from(file);
        let short = k.ioctl(&file, Request::CreatePort, &mut [0; 167]);
        assert_eq!(short.unwrap_err().kind(), io::ErrorKind::InvalidInput);
        // not a sequencer
        assert!(k.ioctl(&file, Request::CreatePort, &mut [0; 168]).is_err());
    }

    /// The number in the recordings.
    #[cfg(target_os = "linux")]
    #[test]
    fn open_flags() {
        assert_eq!(FLAGS.bits(), 0o2_000_002);
    }
}
