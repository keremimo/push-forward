//! How well the thread that draws keeps its time: counted, and said once when the layout ends.
//!
//! On a Push the processor is shared with Live and the plugins, and Push Manager is the last to get
//! it. No test sees a pointer that jerks there. These numbers say what the Push did, from real use.

use std::fmt;
use std::time::Duration;

/// A round that woke so long after its time woke late.
const LATE: Duration = Duration::from_millis(4);

#[derive(Default)]
pub(super) struct Pace {
    rounds: u32,
    pictures: u32,
    late: u32,
    long: u32,
    /// The longest work of one round.
    worst: Duration,
}

impl Pace {
    /// One round of `every`: it woke `late` after its time, its work took `took`, and a picture went
    /// to the screen or not.
    pub(super) fn round(&mut self, every: Duration, late: Duration, took: Duration, wrote: bool) {
        self.rounds = self.rounds.saturating_add(1);
        self.pictures = self.pictures.saturating_add(u32::from(wrote));
        self.late = self.late.saturating_add(u32::from(late > LATE));
        // the next round has no time of its own left
        self.long = self.long.saturating_add(u32::from(took > every));
        self.worst = self.worst.max(took);
    }
}

impl fmt::Display for Pace {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(
            f,
            "{} pictures in {} rounds, {} woke late, {} took long, the longest {} ms",
            self.pictures,
            self.rounds,
            self.late,
            self.long,
            self.worst.as_millis()
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_counts_the_rounds_that_did_not_keep_their_time() {
        let ms = Duration::from_millis;
        let mut pace = Pace::default();
        assert_eq!(
            pace.to_string(),
            "0 pictures in 0 rounds, 0 woke late, 0 took long, the longest 0 ms"
        );
        // in time, and nothing new on the screen
        pace.round(ms(16), ms(0), ms(1), false);
        // a picture, in time
        pace.round(ms(16), ms(4), ms(16), true);
        // the processor was another's: it woke late
        pace.round(ms(16), ms(5), ms(2), true);
        // and a picture that took longer than one round
        pace.round(ms(16), ms(0), ms(23), true);
        assert_eq!(
            pace.to_string(),
            "3 pictures in 4 rounds, 1 woke late, 1 took long, the longest 23 ms"
        );
    }
}
