//! The process end of the machine contract: the two streams, and the exit.
//!
//! What goes on each stream and what the process exits with are the library's
//! to decide, in [`xlsplice::render`]. What is left here is what only a
//! process can do: ask whether stdout is a terminal, write the bytes, exit
//! with the code, and keep the diagnostic channel at the volume the caller
//! asked for. Neither stream is ever coloured.
//!
//! The panic hook was here too until #44. It is the same kind of thing and
//! would sit happily beside these, but it has to be reachable from outside
//! this binary to be watched working, so it lives in [`xlsplice::crash`].

use std::io::{self, ErrorKind, IsTerminal, Write};
use std::process::ExitCode;

use xlsplice::answer::Answer;
use xlsplice::render::{OutputMode, exit_code, render_to};

/// The output mode for this run, given whether `--json` was asked for.
/// Whether stdout is a terminal is asked here, once, and not rediscovered at
/// each write.
pub fn mode(json: bool) -> OutputMode {
    OutputMode::new(json, std::io::stdout().is_terminal())
}

/// How much of the diagnostic channel a caller asked for. It moves stderr
/// only; stdout carries the same bytes at either volume. Errors ignore it: a
/// failure stays visible even under `--quiet`.
///
/// Two volumes rather than three, because there are two: a run that was not
/// asked to be loud says nothing on stderr, so there is nothing `--quiet`
/// could take away. A third value between them would be a level the code
/// never reads and a promise the output does not keep. The flag itself stays
/// on the published surface and says in its help that it changes nothing;
/// giving the default something to suppress is what would earn it back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verbosity {
    /// Nothing on stderr but errors: the default, and what `--quiet` asks
    /// for.
    Quiet,
    /// `--verbose`: traces of what the command is doing.
    Verbose,
}

impl Verbosity {
    /// The volume `--verbose` asks for.
    ///
    /// It is the only flag that moves this. `--quiet` asks for the default,
    /// so nothing here reads it — which is the point of the flag doing
    /// nothing, said in code rather than only in the help. That the two
    /// cannot be asked for at once is clap's, and
    /// `quiet_and_verbose_cannot_both_be_asked_for` holds the real binary to
    /// it.
    pub fn asked_for(verbose: bool) -> Self {
        match verbose {
            true => Verbosity::Verbose,
            false => Verbosity::Quiet,
        }
    }
}

/// Where a command's answer goes, and how loud the running commentary is.
pub struct Out {
    mode: OutputMode,
    verbosity: Verbosity,
}

impl Out {
    /// Build the output channel for this run.
    pub fn new(mode: OutputMode, verbosity: Verbosity) -> Self {
        Out { mode, verbosity }
    }

    /// Write what a verb came back with, and give back the code to exit with.
    ///
    /// Every verb goes through here, `diff --exit-code` included: the code a
    /// success exits with is the answer's, and `render` reads it, so nothing
    /// in this process decides one.
    pub fn emit(&self, outcome: xlsplice::Result<Answer>) -> ExitCode {
        write(outcome, self.mode)
    }

    /// Whether `--verbose` asked for the trace.
    pub fn verbose(&self) -> bool {
        self.verbosity == Verbosity::Verbose
    }

    /// A trace of what the command is doing, on stderr, only when asked.
    pub fn trace(&self, message: &str) {
        if self.verbose() {
            eprintln!("{message}");
        }
    }
}

/// Put the two streams where they go and give back the exit code.
///
/// The answer is written straight to stdout as it is rendered rather than
/// rendered whole first, so a large answer is never held twice (#77); it is
/// already complete, so nothing written is a part of an answer that failed.
///
/// A broken pipe on stdout is its reader stopping, as `head` does, and not a
/// failure of the run (#171). The outcome was decided before its answer was
/// written, and a write verb's package has landed, so the run exits with the
/// code it came to and says nothing: only the rest of the answer is lost, and
/// the reader chose that. It is the broken pipe of stdout's own writes that
/// counts, not one from stderr: a closed stderr is not the reader of the answer
/// stopping, and is reported as any other failure is. Any other failure to
/// write panics with the words `print!` panicked with when this was `print!`,
/// though from here rather than from inside the standard library, and the
/// panic hook takes it from there.
fn write(outcome: xlsplice::Result<Answer>, mode: OutputMode) -> ExitCode {
    let came_to = exit_code(&outcome);
    let mut stdout = Watched {
        stream: std::io::BufWriter::new(std::io::stdout().lock()),
        reader_stopped: false,
    };
    let mut stderr = std::io::stderr().lock();
    let exit = render_to(outcome, mode, &mut stdout, &mut stderr)
        .and_then(|exit| stdout.flush().map(|()| exit))
        .or_else(|err| match stdout.reader_stopped {
            true => Ok(came_to),
            false => Err(err),
        })
        .unwrap_or_else(|err| panic!("failed printing to stdout: {err}"));
    ExitCode::from(exit)
}

/// Stdout, noting whether one of its own writes met a broken pipe, which is
/// how [`write`] tells the reader of the answer stopping from a failure on
/// stderr that has the same kind.
struct Watched<W> {
    stream: W,
    reader_stopped: bool,
}

impl<W> Watched<W> {
    fn note<T>(&mut self, written: io::Result<T>) -> io::Result<T> {
        if let Err(err) = &written {
            self.reader_stopped |= err.kind() == ErrorKind::BrokenPipe;
        }
        written
    }
}

impl<W: Write> Write for Watched<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let written = self.stream.write(bytes);
        self.note(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        let flushed = self.stream.flush();
        self.note(flushed)
    }
}
