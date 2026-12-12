//! Putting bytes at a path so that nothing ever sees half of them.
//!
//! Nothing here knows what a package is, or a part: this is the disk, and the
//! one promise made about it. The bytes go to a temporary file beside the
//! destination and are then renamed onto it, which is atomic on one
//! filesystem, so a crash or a kill leaves either the file that was there or
//! the file that was asked for. That is what lets every non-zero exit promise
//! nothing was written.
//!
//! A rename publishes a new file, so the file's mode is this module's to
//! carry as well: on unix the published file has the permission bits the
//! destination had, or those of the file it was made from, and the temporary
//! file is never open to anyone the published one is not (#95).
//!
//! Beside the destination rather than in a system temporary directory,
//! because a rename across filesystems is a copy and a copy is not atomic.
//!
//! Failures here are [`internal`](crate::error::ErrorCode::Internal): the
//! frozen exit-code table has no code for the disk, and the spec calls a
//! destination that cannot be replaced an unexpected failure.

use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use crate::error::{Error, Result};

/// Enough to keep two writes in one process out of each other's way.
static NEXT: AtomicU32 = AtomicU32::new(0);

/// How many names to try before giving up on finding a free one. A name is
/// only ever taken by what a dead process with this one's id left behind, so
/// the second try all but always finds one.
const ATTEMPTS: u32 = 16;

/// A file that removes itself unless it became the destination.
struct Temporary {
    path: PathBuf,
    /// Whether the file is this one's to remove: from the moment it creates
    /// it until a rename takes it. A name alone owns nothing, so a file that
    /// was already there when the name was chosen is never removed.
    ours: bool,
}

impl Temporary {
    /// Beside `destination`, so that the rename that follows stays on one
    /// filesystem. The name carries the destination's, the process id and an
    /// ordinal, so two writes at once do not meet, and ends in `.tmp`, so a
    /// file a crash leaves behind says what it is.
    ///
    /// The name must not start with a dot. Some SMB servers report a
    /// dot-named file as Hidden, and the Linux CIFS client keeps the
    /// attributes it last saw for a second after the rename. A `chmod` from
    /// the caller inside that window sends the cached Hidden bit back with
    /// the new mode, and the destination stays hidden for good (#48).
    fn beside(destination: &Path) -> Self {
        let name = destination
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let ordinal = NEXT.fetch_add(1, Ordering::Relaxed);
        Temporary {
            path: destination.with_file_name(format!(
                "{name}.xlsplice-{}-{ordinal}.tmp",
                std::process::id()
            )),
            ours: false,
        }
    }

    /// Make the file the destination. A rename that fails gives nothing away,
    /// so the file is still this one's to remove.
    fn rename_to(mut self, destination: &Path) -> std::io::Result<()> {
        fs::rename(&self.path, destination)?;
        self.ours = false;
        Ok(())
    }
}

impl Drop for Temporary {
    fn drop(&mut self) {
        if self.ours {
            let _ = fs::remove_file(&self.path);
        }
    }
}

/// The permission bits of the file at `path`, or `None` where there is no
/// such file. Only the nine ordinary bits: setuid, setgid and sticky are not a
/// write's to hand on.
#[cfg(unix)]
fn mode_of(path: &Path) -> std::io::Result<Option<u32>> {
    use std::os::unix::fs::PermissionsExt;

    match fs::metadata(path) {
        Ok(metadata) => Ok(Some(metadata.permissions().mode() & 0o777)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err),
    }
}

/// The mode the file published at `destination` is to have: the one the file
/// there has now, or that of `mode_from` where there is none. One of the two
/// must be readable for its mode, or there is nothing to say how wide the new
/// file may be, and the write fails rather than guess.
#[cfg(unix)]
fn mode_to_give(destination: &Path, mode_from: &Path) -> Result<u32> {
    let cannot_read = |path: &Path, reason: String| {
        Error::internal(format!(
            "cannot read the mode of {}: {reason}. Nothing was written.",
            path.display()
        ))
    };
    if let Some(mode) =
        mode_of(destination).map_err(|err| cannot_read(destination, err.to_string()))?
    {
        return Ok(mode);
    }
    mode_of(mode_from)
        .map_err(|err| cannot_read(mode_from, err.to_string()))?
        .ok_or_else(|| cannot_read(mode_from, "there is no such file".to_owned()))
}

impl Temporary {
    /// Create the file, for its owner alone.
    ///
    /// Whatever mode it is to end with, it starts as narrow as a file gets:
    /// the bytes are in it before the rename, and nobody the destination
    /// keeps out may read them there first (#95).
    ///
    /// And it must be new. A file already at the name keeps the mode it has,
    /// and a link there is followed, so opening either would put the bytes
    /// somewhere this did not choose: the name being taken is an error.
    fn create(&mut self) -> std::io::Result<File> {
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let file = options.open(&self.path)?;
        self.ours = true;
        Ok(file)
    }

    /// A new file beside `destination`, under the first name that is free.
    fn created_beside(destination: &Path) -> std::io::Result<(Self, File)> {
        let mut attempt = 1;
        loop {
            let mut temporary = Temporary::beside(destination);
            match temporary.create() {
                Err(err)
                    if err.kind() == std::io::ErrorKind::AlreadyExists && attempt < ATTEMPTS =>
                {
                    attempt += 1;
                }
                created => return created.map(|file| (temporary, file)),
            }
        }
    }
}

/// Put `bytes` at `destination`, replacing whatever was there.
///
/// On unix the file keeps the permission bits `destination` had, and where
/// there was no file there it takes those of `mode_from`: the file these
/// bytes were made from, which is the destination itself for a write in
/// place. A rename
/// publishes a new file, and a new file left to the umask would be readable
/// by everyone where the old one, or the one it was made from, was not (#95).
/// Elsewhere `mode_from` is not consulted.
///
/// A failure anywhere leaves the destination as it was and takes the
/// temporary file with it.
pub fn replace(destination: &Path, bytes: &[u8], mode_from: &Path) -> Result<()> {
    #[cfg(unix)]
    let mode = mode_to_give(destination, mode_from)?;
    #[cfg(not(unix))]
    let _ = mode_from;
    let cannot_write = |err: std::io::Error| {
        Error::internal(format!(
            "cannot write beside {}: {err}. Nothing was written.",
            destination.display()
        ))
    };
    let (temporary, mut file) = Temporary::created_beside(destination).map_err(cannot_write)?;
    let written = (|| {
        // The mode goes on before the bytes go in, and on the handle rather
        // than the name, so the file is never wider than it will end up. A
        // mode that cannot be set fails the write: a wider file is not
        // published in its place.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(fs::Permissions::from_mode(mode))?;
        }
        file.write_all(bytes)?;
        // Flushed before the rename, so that the file the rename publishes is
        // the whole of it.
        file.sync_all()
    })();
    written.map_err(cannot_write)?;
    temporary.rename_to(destination).map_err(|err| {
        Error::internal(format!(
            "cannot replace {}: {err}. Nothing was written.",
            destination.display()
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::ErrorCode;

    /// A directory of one test's files, removed when the test ends.
    struct Dir(PathBuf);

    impl Dir {
        fn new(label: &str) -> Self {
            let path = std::env::temp_dir()
                .join(format!("xlsplice-atomic-{}-{label}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).expect("a test must be able to write a directory");
            Dir(path)
        }

        /// A file for a destination that is not there yet to take its mode from.
        fn source(&self) -> PathBuf {
            let path = self.0.join("source.xlsx");
            fs::write(&path, b"what the bytes were made from").expect("a source file");
            path
        }

        /// What is in the directory, sorted.
        fn listing(&self) -> Vec<String> {
            let mut names: Vec<String> = fs::read_dir(&self.0)
                .expect("the directory must be readable")
                .map(|entry| {
                    entry
                        .expect("an entry")
                        .file_name()
                        .to_string_lossy()
                        .into_owned()
                })
                .collect();
            names.sort();
            names
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn the_bytes_arrive_and_nothing_else_is_left_lying_about() {
        let dir = Dir::new("arrive");
        let destination = dir.0.join("book.xlsx");
        let source = dir.source();

        replace(&destination, b"one", &source).expect("the bytes must land");

        assert_eq!(
            fs::read(&destination).expect("the file must be there"),
            b"one"
        );
        assert_eq!(dir.listing(), ["book.xlsx", "source.xlsx"]);
    }

    #[test]
    fn a_file_already_there_is_replaced_whole() {
        let dir = Dir::new("replace");
        let destination = dir.0.join("book.xlsx");
        fs::write(&destination, b"the old and rather longer contents").expect("a file to replace");

        replace(&destination, b"new", &destination).expect("the bytes must land");

        assert_eq!(
            fs::read(&destination).expect("the file must be there"),
            b"new"
        );
        assert_eq!(dir.listing(), ["book.xlsx"]);
    }

    #[test]
    fn a_destination_that_cannot_be_written_fails_before_it_touches_anything() {
        let dir = Dir::new("unwritable");
        let nowhere = dir.0.join("no-such-directory").join("book.xlsx");

        let source = dir.source();

        let err = replace(&nowhere, b"one", &source).expect_err("there is nowhere to write");

        assert_eq!(err.code(), ErrorCode::Internal);
        assert!(err.message().contains("Nothing was written"), "{err}");
        assert_eq!(dir.listing(), ["source.xlsx"]);
    }

    #[test]
    fn a_rename_that_fails_takes_the_temporary_file_with_it() {
        let dir = Dir::new("unrenameable");
        // A directory cannot be renamed over, so this fails at the rename
        // rather than before it: the one path that leaves a file to clean up.
        let occupied = dir.0.join("occupied");
        fs::create_dir(&occupied).expect("a directory to be in the way");
        fs::write(occupied.join("held"), b"x").expect("something to hold it open");

        let err =
            replace(&occupied, b"one", &occupied).expect_err("a directory cannot be replaced");

        assert_eq!(err.code(), ErrorCode::Internal);
        assert_eq!(
            dir.listing(),
            ["occupied"],
            "the temporary file must not outlive the failure"
        );
    }

    #[test]
    fn the_temporary_file_sits_beside_the_destination() {
        // The rename is only atomic within one filesystem, so where the
        // temporary file goes is the whole of that promise.
        let temporary = Temporary::beside(Path::new("/somewhere/else/book.xlsx"));

        assert_eq!(temporary.path.parent(), Some(Path::new("/somewhere/else")));
        assert!(
            temporary
                .path
                .file_name()
                .expect("a file name")
                .to_string_lossy()
                .starts_with("book.xlsx.xlsplice-"),
            "{}",
            temporary.path.display()
        );
    }

    #[test]
    fn the_temporary_file_is_named_plainly_rather_than_hidden() {
        // A dot-name can leave the destination Hidden on an SMB share (#48);
        // the mechanism is on `beside`. So the name is plain, and says what
        // the file is.
        let temporary = Temporary::beside(Path::new("/somewhere/book.xlsx"));
        let name = temporary
            .path
            .file_name()
            .expect("a file name")
            .to_string_lossy()
            .into_owned();

        assert!(!name.starts_with('.'), "{name}");
        assert!(name.ends_with(".tmp"), "{name}");
    }

    /// The bytes sit in the temporary file until the rename, so it starts
    /// out closed to everyone else, whatever the umask would have given it
    /// and whatever mode it is to end with (#95).
    #[cfg(unix)]
    #[test]
    fn the_temporary_file_is_created_for_its_owner_alone() {
        use std::os::unix::fs::PermissionsExt;

        let dir = Dir::new("owner-only");
        let mut temporary = Temporary::beside(&dir.0.join("book.xlsx"));

        temporary.create().expect("the file must be creatable");

        let mode = fs::metadata(&temporary.path)
            .expect("the file must be there")
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600, "{mode:o}");
    }

    /// A file already at the temporary name is somebody else's: one a dead
    /// process left, or a link planted to be written through. Creating over
    /// it would write the bytes at the mode it has, or wherever it points, so
    /// it is refused and left exactly as it was (#95).
    #[test]
    fn a_file_already_at_the_temporary_name_is_neither_written_nor_removed() {
        let dir = Dir::new("occupied-name");
        let mut temporary = Temporary::beside(&dir.0.join("book.xlsx"));
        fs::write(&temporary.path, b"not ours").expect("a file to be in the way");
        let path = temporary.path.clone();

        let err = temporary.create().expect_err("the name is taken");
        drop(temporary);

        assert_eq!(err.kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!(
            fs::read(&path).expect("it must still be there"),
            b"not ours"
        );
    }

    /// With no file at the destination and none to take its mode from, nothing
    /// says how wide the new file may be. The write fails rather than fall
    /// back on the umask (#95).
    #[cfg(unix)]
    #[test]
    fn a_write_with_no_mode_to_go_by_fails_and_leaves_nothing() {
        let dir = Dir::new("no-mode");
        let destination = dir.0.join("book.xlsx");

        let err = replace(&destination, b"one", &dir.0.join("no-such-source.xlsx"))
            .expect_err("there is no mode to give");

        assert_eq!(err.code(), ErrorCode::Internal);
        assert!(err.message().contains("Nothing was written"), "{err}");
        assert!(dir.listing().is_empty(), "{:?}", dir.listing());
    }

    #[test]
    fn two_temporary_files_in_one_process_do_not_meet() {
        let destination = Path::new("/somewhere/book.xlsx");
        let (one, two) = (
            Temporary::beside(destination),
            Temporary::beside(destination),
        );

        assert_ne!(one.path, two.path);
    }
}
