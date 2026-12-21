//! How far a batch has got, said under `--verbose` while it runs (#169).
//!
//! A batch runs in ADR-0012's phases: opening the package, deciding the batch
//! (the first pass, which resolves every operation, runs every guard and
//! settles the batch, and is all a dry run does), and writing the result (the
//! second pass, which copies each part with its edits applied). Each phase
//! ends with one line saying how long it took, and only that line carries a
//! time. While a phase runs it may say how far it has got, but no sooner than
//! [`EVERY`] after the last line it said, so a phase shorter than that says
//! nothing but its end. The lines come by time rather than by count because
//! one operation over a range can cover thousands of cells, and a count that
//! suits a batch of single-cell writes says nothing for minutes on one of
//! those.
//!
//! These are what xlsplice's own phases cost, for a caller or an agent to
//! read. They are not a profiler: `scripts/hot.py` is that.

use std::time::{Duration, Instant};

use crate::verb::Trace;

/// The least time between two lines of one phase's progress.
pub const EVERY: Duration = Duration::from_secs(2);

/// Where a batch says how far it has got, and how often it may.
pub struct Progress<'t> {
    trace: &'t Trace<'t>,
    every: Duration,
}

impl<'t> Progress<'t> {
    /// Nobody is listening: what every caller but `--verbose` passes. It
    /// reads no clock and says nothing.
    pub const OFF: Progress<'static> = Progress {
        trace: &Trace::Off,
        every: EVERY,
    };

    /// Say it to `trace`, a line of progress no more than every [`EVERY`].
    pub fn to(trace: &'t Trace<'t>) -> Self {
        Progress::every(trace, EVERY)
    }

    /// Say it to `trace`, a line of progress no more than every `every`: a
    /// test's way to hear the lines a short batch is too quick to say.
    pub fn every(trace: &'t Trace<'t>, every: Duration) -> Self {
        Progress { trace, every }
    }

    /// Start a phase, now.
    pub fn phase(&self) -> Phase<'_> {
        let now = self.trace.listening().then(Instant::now);
        Phase {
            progress: self,
            started: now,
            said: now,
        }
    }
}

/// One phase of a batch, from when it started.
///
/// Where nobody is listening it holds no time at all, and nothing it is told
/// is worked out.
pub struct Phase<'p> {
    progress: &'p Progress<'p>,
    started: Option<Instant>,
    said: Option<Instant>,
}

impl Phase<'_> {
    /// Say how far the phase has got, if the interval has passed since the
    /// last line it said. `line` is called only then.
    pub fn reached(&mut self, line: impl FnOnce() -> String) {
        let Some(said) = self.said else { return };
        let now = Instant::now();
        if now.duration_since(said) >= self.progress.every {
            self.progress.trace.say(&line());
            self.said = Some(now);
        }
    }

    /// End the phase with the line `line` makes of how long it took, given
    /// as `<seconds> s`, so the line reads `decided … in 0.42 s`.
    pub fn ended(self, line: impl FnOnce(&str) -> String) {
        if let Some(started) = self.started {
            let took = format!("{:.2} s", started.elapsed().as_secs_f64());
            self.progress.trace.say(&line(&took));
        }
    }
}
