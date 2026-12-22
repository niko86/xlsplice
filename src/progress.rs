//! What a run says under `--verbose`, and how far a batch has got, said while
//! it runs (#169).
//!
//! [`Trace`] is where every line goes. A batch runs in three _phases_
//! (CONTEXT.md): opening the package; deciding the batch, which is ADR-0012's
//! first pass, resolving every operation, running every guard and settling
//! the batch, and is all a dry run does; and writing the result, the second
//! pass, which copies each part with its edits applied. Each phase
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
//!
//! It is here, below the verbs and the batch alike, because the package layer
//! says which part it is writing, and the words of every line of progress are
//! here too, so that no layer that writes one need know how it is said.

use std::io::{self, Write};
use std::time::{Duration, Instant};

/// Where a verb says what it is doing, when anyone is listening.
///
/// `--verbose` is the only thing that listens, so the ordinary run and every
/// test pass [`Trace::Off`] and the lines cost nothing. It is a sink rather
/// than a flag because the tracing happens *inside* a verb, a dozen times
/// over: what part was opened, how many were in the package, what a batch is
/// pointed at, what it changed. Moved to the edges those lines would be lost.
pub enum Trace<'a> {
    /// Nobody is listening.
    Off,
    /// Say it to this.
    To(&'a dyn Fn(&str)),
}

impl Trace<'_> {
    /// Say what is happening, if anyone asked to hear it.
    pub fn say(&self, message: &str) {
        if let Trace::To(sink) = self {
            sink(message);
        }
    }

    /// Whether anyone is listening, for a caller that would otherwise work
    /// out what to say for nobody.
    pub fn listening(&self) -> bool {
        matches!(self, Trace::To(_))
    }
}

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

impl<'p> Phase<'p> {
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

    /// `out`, which `part` is being written into, saying which part it is and
    /// how much of it has been written each time some of it is and the
    /// interval has passed: one part can hold most of a package, and take most
    /// of the time spent writing it. What is written into `out` is what would
    /// have been without it, a call for a call.
    pub fn writing<'w, W: Write>(
        &'w mut self,
        part: &'w str,
        out: &'w mut W,
    ) -> Writing<'w, 'p, W> {
        Writing {
            out,
            part,
            written: 0,
            phase: self,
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

/// A part being written, saying how far it has got: [`Phase::writing`].
pub struct Writing<'w, 'p, W> {
    out: &'w mut W,
    part: &'w str,
    /// The bytes of the part written so far, before compression.
    written: u64,
    phase: &'w mut Phase<'p>,
}

impl<W: Write> Write for Writing<'_, '_, W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let (part, written) = (self.part, self.written);
        self.phase
            .reached(|| format!("writing the result: {part}, {} of it so far", size(written)));
        let wrote = self.out.write(bytes)?;
        self.written += wrote as u64;
        Ok(wrote)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.out.flush()
    }
}

/// `bytes` as a trace says a size: in whole kilobytes below a megabyte, and in
/// megabytes to one place above it.
fn size(bytes: u64) -> String {
    match bytes < 1_000_000 {
        true => format!("{} kB", bytes / 1000),
        false => format!("{:.1} MB", bytes as f64 / 1e6),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Nobody is listening by default, and a verb that says something into
    /// [`Trace::Off`] is saying it to nothing at all.
    #[test]
    fn a_trace_nobody_asked_for_says_nothing() {
        let said = std::cell::RefCell::new(Vec::new());
        let sink = |message: &str| said.borrow_mut().push(message.to_owned());

        Trace::Off.say("into the void");
        assert!(said.borrow().is_empty());

        Trace::To(&sink).say("out loud");
        assert_eq!(said.borrow().as_slice(), ["out loud"]);
    }
}
