//! The window of an installer that the user clicks through. The job waits in `show`. The window's thread
//! gives it a screen as soon as somebody has opened one, and the job runs the installer there, in Live's
//! Wine folder. The installer and its window end together.

use super::{All, SETUP, Session, Windows};
use crate::log;
use crate::plugins::windows::Shows;
use crate::run::Stop;
use crate::winplugins::{self, Brought, Own, Wish};
use std::fs;
use std::path::Path;
use std::sync::mpsc::{Sender, channel};
use std::thread;
use std::time::{Duration, Instant};

/// So long nobody has to open it.
const WAITS: Duration = Duration::from_secs(15 * 60);
const LOOK: Duration = Duration::from_millis(200);

/// The installer that waits for the user, or runs on their screen.
pub struct Setup {
    pub file: String,
    /// See `Own`.
    pub job: String,
    screen: Sender<Own>,
    pub wish: Wish,
    /// It has a screen.
    pub runs: bool,
    /// Its window ended first. Why.
    lost: Option<String>,
}

impl All {
    /// The window is open: the installer can begin.
    pub fn give_screen(&mut self, number: u64, own: Own) {
        let Some(setup) = &mut self.setup else { return };
        let is_ours = |s: &Session| s.number == number;
        if self.session.as_ref().is_some_and(is_ours) {
            setup.runs = setup.screen.send(own).is_ok();
        }
    }

    pub fn setup_lost(&mut self, why: &str) {
        if let Some(setup) = self.setup.as_mut().filter(|s| s.runs) {
            setup.lost = Some(why.into());
        }
    }
}

/// Also after a panic.
struct Ends<'a>(&'a Windows);

impl Drop for Ends<'_> {
    fn drop(&mut self) {
        let mut all = self.0.all();
        all.setup = None;
        if let Some(s) = all.session.as_ref().filter(|s| s.plugin == SETUP) {
            s.stop.stop();
        }
    }
}

impl Windows {
    fn wish(&self, stop: &Stop) -> Wish {
        let all = self.all();
        match &all.setup {
            _ if stop.stopped() => Wish::Cancel,
            Some(setup) if setup.lost.is_none() => setup.wish,
            _ => Wish::Cancel,
        }
    }

    /// The window says why a moment after its installer has gone.
    fn why_lost(&self) -> Option<String> {
        for _ in 0..8 {
            let lost = self.all().setup.as_ref().and_then(|s| s.lost.clone());
            if lost.is_some() {
                return lost;
            }
            thread::sleep(LOOK);
        }
        None
    }

    fn screen_for(&self, file: &str, stop: &Stop) -> Result<Own, String> {
        let (screen, screens) = channel();
        self.all().setup = Some(Setup {
            file: file.into(),
            job: winplugins::new_job(),
            screen,
            wish: Wish::Go,
            runs: false,
            lost: None,
        });
        let mut since = Instant::now();
        loop {
            if let Ok(own) = screens.recv_timeout(LOOK) {
                return Ok(own);
            }
            if stop.stopped() {
                return Err("stopped".into());
            }
            let all = self.all();
            let opens = |s: &Session| s.plugin == SETUP && s.ended.is_none();
            if all.session.as_ref().is_some_and(opens) {
                since = Instant::now();
            }
            if since.elapsed() > WAITS {
                return Err("it needs you, and nobody opened its window for 15 minutes".into());
            }
        }
    }
}

impl Shows for Windows {
    fn show(
        &self,
        wine: &dyn winplugins::Windows,
        exe: &Path,
        out: &Path,
        stop: &Stop,
    ) -> Result<Brought, String> {
        let file = exe.file_name().unwrap_or_default().to_string_lossy();
        let lent = self.owner.lend(stop);
        let done = {
            let _ends = Ends(self);
            let own = self.screen_for(&file, stop);
            let done = own.and_then(|own| wine.show(exe, out, &own, &|| self.wish(stop)));
            // without its screen it ends too, and what it had brought by then counts
            let nothing =
                || fs::read_dir(out.join("vst3")).is_ok_and(|mut all| all.next().is_none());
            let lost = match done.is_err() || nothing() {
                true => self.why_lost(),
                false => None,
            };
            match lost {
                Some(why) => Err(why),
                None => done,
            }
        };
        if let Err(e) = lent.back(stop) {
            log::line(&format!("plugins: {file}: {e}"));
            stop.stop(); // nothing may change without the turn
        }
        done
    }

    fn waits(&self) -> String {
        let all = self.all();
        all.setup
            .as_ref()
            .map(|s| s.file.clone())
            .unwrap_or_default()
    }
}
