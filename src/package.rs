//! The package layer: a zip container of parts, opened for reading and
//! rebuilt for writing.
//!
//! Nothing here knows what a part means. Its job is to say which parts a
//! package holds, in container order, to hand one over whole, and to put a
//! package back together with some of them changed. Container order is kept
//! because ADR-0001 says the write path must preserve it, and a part is handed
//! over exactly as stored, byte-order mark and all, because the splice layer
//! takes byte ranges from the same text roxmltree parsed.
//!
//! A part read as text is memoised, so an operation reading a part another
//! operation has already read costs nothing (ADR-0005). What is kept is the
//! decompressed text; the container is never asked for the same part twice.
//!
//! [`Package::rebuild`] copies every part it was given no new [`Content`] for
//! with the container crate's raw copy, which keeps the compressed bytes, the
//! method, the CRC and the timestamp; a replaced part is compressed afresh
//! under the options its own entry carried. A part the container does not
//! hold is created after the ones it does, at the zip epoch, because a new
//! entry has no stamp of its own to keep and a batch run twice must produce
//! the same bytes. A part given [`Content::Gone`] is left out. The
//! container's own bytes may differ from the original's, which ADR-0001
//! records as a known deviation.
//!
//! Rebuilding writes the container into whatever it is handed and holds none
//! of it: a write hands it the temporary file [`crate::atomic::replace_with`]
//! renames, so the package is never whole in memory, and a part given
//! [`Content::Through`] goes in as it is produced, so it need not be whole
//! either (ADR-0012). A part can be read the same way, through
//! [`Package::streamed`], which keeps nothing of it. A rebuild copies from
//! the container as it is when the rebuild starts, and refuses one whose
//! parts are no longer the parts that were read. Which file that is, and
//! putting it somewhere safely, is another level altogether, and lives in
//! [`crate::atomic`].
//!
//! What a package sits on is the caller's to choose: the container is read
//! through anything that reads and seeks. [`Package::open`] puts one on a
//! file, which is what every verb does; [`Package::of`] puts one on bytes in
//! hand, which is how a test builds the package it means to exercise with no
//! file to write out or clean up. Nothing above this layer changes with the
//! choice: a package over bytes reads, memoises and rebuilds exactly as a
//! package over a file does.
//!
//! Failures here are [`unreadable`](crate::error::ErrorCode::Unreadable), or
//! [`not_found`](crate::error::ErrorCode::NotFound) for a part the caller
//! named and the package does not have.

use std::collections::BTreeMap;
use std::fmt;
use std::fs::File;
use std::io::{BufReader, Cursor, Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::error::{Error, Result};
use crate::progress::Phase;

/// What a rebuild is to make of one part.
///
/// This is a part edit with the meaning taken out of it: by the time an edit
/// reaches the container, a splice has been applied and what is left is the
/// bytes the part is to hold, or nothing at all. Which of the two a byte edit
/// is, a replacement or a creation, is not something the caller has to say:
/// the container knows what it holds.
pub enum Content {
    /// The part holds these bytes.
    Bytes(Vec<u8>),
    /// The part holds what this makes of it as it is written: see [`Through`].
    Through(Through),
    /// The part is left out of the rebuilt container.
    Gone,
}

/// A part produced as it is written, by copying the part as stored through
/// with edits applied, so that it is never held whole (ADR-0012).
///
/// It is handed the part as the container holds it, decompressed, and the
/// container's writer for the part, and writes the part's new bytes into the
/// second as it reads the first. A part the container does not hold is
/// handed nothing to read. Why both ends: a worksheet part is written by
/// reading its own entry while the rebuilt one is written, and the rebuild is
/// the one place that has both open at once, so the entry is opened there
/// rather than a second time by the caller.
///
/// It is a `Fn`, not a `FnOnce`, because by the time it is called everything
/// has been decided: what it writes is a function of what it reads, and
/// nothing about it changes for having run. Its failure fails the rebuild,
/// and is handed back as it was.
pub type Through = Box<dyn Fn(&mut dyn Read, &mut dyn Write) -> Result<()>>;

impl fmt::Debug for Content {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Content::Bytes(bytes) => f.debug_tuple("Bytes").field(&bytes.len()).finish(),
            Content::Through(_) => f.write_str("Through"),
            Content::Gone => f.write_str("Gone"),
        }
    }
}

/// Two contents are equal where they say the same bytes, or both say the
/// part is gone. A [`Through`] is equal to nothing, itself included: what it
/// writes is known only once it has run, so there is nothing to compare.
impl PartialEq for Content {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Content::Bytes(one), Content::Bytes(other)) => one == other,
            (Content::Gone, Content::Gone) => true,
            _ => false,
        }
    }
}

/// What a package with no path of its own is called in a message.
const IN_MEMORY: &str = "<memory>";

/// Where a package opened from a file reads its bytes.
pub type FromFile = BufReader<File>;

/// Where a package made from bytes in hand reads them. The bytes are shared
/// rather than owned, so that a second reader over them, for a part read on
/// a thread of its own, costs no copy.
pub type FromBytes = Cursor<Arc<[u8]>>;

/// What a package was opened over, kept so that another reader can be opened
/// over the same thing.
#[derive(Debug, Clone)]
enum Origin {
    File(PathBuf),
    Bytes(Arc<[u8]>),
}

/// Anything a container can be read through, and sent to another thread.
pub trait Source: Read + Seek + Send {}

impl<T: Read + Seek + Send> Source for T {}

/// A second way into a package's container, for a thread of its own.
///
/// A container is read by seeking, so two threads cannot share one reader;
/// each opens its own, over the same file or the same bytes. What comes back
/// is the bare container: nothing read through it is memoised, which is the
/// point of it, because the parts read this way are the worksheet parts that
/// are streamed rather than held (ADR-0010).
#[derive(Debug, Clone)]
pub struct Opener {
    name: String,
    origin: Origin,
}

impl Opener {
    /// A container of its own over the package's file or bytes.
    pub fn open(&self) -> Result<ZipArchive<Box<dyn Source>>> {
        let source: Box<dyn Source> = match &self.origin {
            Origin::File(path) => {
                Box::new(BufReader::new(File::open(path).map_err(|err| {
                    Error::unreadable(format!("cannot read {}: {err}", self.name))
                })?))
            }
            Origin::Bytes(bytes) => Box::new(Cursor::new(Arc::clone(bytes))),
        };
        ZipArchive::new(source)
            .map_err(|err| Error::unreadable(format!("{} is not a package: {err}", self.name)))
    }
}

/// An open package: the zip container, the paths of its parts in the order
/// the container lists them, and the text of every part read so far.
///
/// `R` is where the container's bytes are: a file, for a package a verb
/// opened, or a [`Cursor`] over bytes, for one a caller had in hand. The
/// container crate reads either the same way, so nothing here is written
/// twice for the two of them.
pub struct Package<R> {
    name: String,
    archive: ZipArchive<R>,
    part_paths: Vec<String>,
    text: BTreeMap<String, String>,
    reads: usize,
    /// The CRC-32 and the size of every part taken out of the container, as
    /// the container said them when it was read: what a rebuild holds the
    /// container it writes from to.
    read: BTreeMap<String, (u32, u64)>,
    origin: Origin,
}

impl Package<FromFile> {
    /// Open the package at `path`.
    ///
    /// A path that cannot be read, or that is not a zip container, is
    /// `unreadable`: a text file, an empty file and a directory all land here.
    pub fn open(path: &Path) -> Result<Self> {
        let file = File::open(path).map_err(|err| {
            Error::unreadable(format!(
                "cannot read {}: {err}. Give the path of an .xlsx or .xlsm package.",
                path.display()
            ))
        })?;
        Package::over(
            BufReader::new(file),
            path.display().to_string(),
            Origin::File(path.to_owned()),
        )
    }
}

impl Package<FromBytes> {
    /// A package over bytes already in hand.
    ///
    /// The bytes are a whole container, the sort [`Package::rebuild`] writes
    /// back, and no file is involved at any point. A caller that has just
    /// rebuilt a package can read the result with this, and a test can build
    /// the package it means to exercise rather than write one out first.
    pub fn of(bytes: Vec<u8>) -> Result<Self> {
        let bytes: Arc<[u8]> = bytes.into();
        Package::over(
            Cursor::new(Arc::clone(&bytes)),
            IN_MEMORY.to_owned(),
            Origin::Bytes(bytes),
        )
    }
}

impl<R: Read + Seek> Package<R> {
    /// A package over `source`, called `name` in whatever it has to say.
    fn over(source: R, name: String, origin: Origin) -> Result<Self> {
        let archive = ZipArchive::new(source).map_err(|err| {
            Error::unreadable(format!(
                "{name} is not a package: {err}. An .xlsx or .xlsm package is a zip container."
            ))
        })?;
        let part_paths = archive.file_names().map(str::to_owned).collect();
        Ok(Package {
            name,
            archive,
            part_paths,
            text: BTreeMap::new(),
            reads: 0,
            read: BTreeMap::new(),
            origin,
        })
    }

    /// Another way into this package's container, which a thread of its own
    /// can open and stream parts through.
    pub fn opener(&self) -> Opener {
        Opener {
            name: self.name.clone(),
            origin: self.origin.clone(),
        }
    }

    /// What to call the package in a message: the path it was opened from,
    /// or that it was never a file.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Every part's path, in container order.
    pub fn part_paths(&self) -> &[String] {
        &self.part_paths
    }

    /// Whether the package holds a part at `part`.
    pub fn has_part(&self, part: &str) -> bool {
        self.archive.index_for_name(part).is_some()
    }

    /// How many parts have been taken out of the container.
    ///
    /// A part read twice as text is decompressed once, so this counts parts
    /// rather than askings. It is here so that the memo is observable: that a
    /// part two operations both read is read once is a promise, and this is
    /// what lets a test hold the tool to it.
    pub fn reads(&self) -> usize {
        self.reads
    }

    /// The bytes of one part, exactly as stored.
    pub fn read_part(&mut self, part: &str) -> Result<Vec<u8>> {
        let mut entry = self.archive.by_name(part).map_err(|_| {
            Error::not_found(format!(
                "no part '{part}' in {}; the package holds: {}",
                self.name,
                self.part_paths.join(", ")
            ))
        })?;
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes).map_err(|err| {
            Error::unreadable(format!(
                "{}: part '{part}' cannot be read: {err}",
                self.name
            ))
        })?;
        let held = (entry.crc32(), entry.size());
        drop(entry);
        self.counted(part, held);
        Ok(bytes)
    }

    /// Whether the text of `part` is held, having been read whole.
    #[cfg(test)]
    pub(crate) fn holds_text(&self, part: &str) -> bool {
        self.text.contains_key(part)
    }

    /// Hand `read` one part as stored, decompressed as it is read, and
    /// answer what it makes of it. Nothing of the part is kept here, which
    /// is what a part too large to hold is read through (ADR-0012); the
    /// part is counted as read, and its CRC-32 and size are held to by a
    /// rebuild, as a part read whole is.
    pub fn streamed<T>(&mut self, part: &str, read: impl FnOnce(&mut dyn Read) -> T) -> Result<T> {
        let mut entry = self.archive.by_name(part).map_err(|_| {
            Error::not_found(format!(
                "no part '{part}' in {}; the package holds: {}",
                self.name,
                self.part_paths.join(", ")
            ))
        })?;
        let answer = read(&mut entry);
        let held = (entry.crc32(), entry.size());
        drop(entry);
        self.counted(part, held);
        Ok(answer)
    }

    /// Count `part` as read, holding the CRC-32 and size it was read with.
    fn counted(&mut self, part: &str, held: (u32, u64)) {
        self.reads += 1;
        self.read.insert(part.to_owned(), held);
    }

    /// One part as text. Every part xlsplice parses is UTF-8 XML, so a part
    /// that is not is unreadable rather than lossily converted.
    ///
    /// The text is kept, so a part asked for again is the same text handed
    /// back rather than the container asked twice. The text of a part is what
    /// a splice's byte ranges are taken from, so two callers reading one part
    /// are reading one string and their ranges mean the same thing.
    pub fn read_part_text(&mut self, part: &str) -> Result<&str> {
        if !self.text.contains_key(part) {
            let bytes = self.read_part(part)?;
            let text = String::from_utf8(bytes).map_err(|_| {
                Error::unreadable(format!("{}: part '{part}' is not UTF-8 text", self.name))
            })?;
            self.text.insert(part.to_owned(), text);
        }
        Ok(&self.text[part])
    }

    /// The whole package, written into `out`, with the parts named in
    /// `content` carrying what it says and every other part copied raw.
    ///
    /// A part the container already holds keeps its place in it; one it does
    /// not is created after them all, in path order, so that a batch run
    /// twice produces the same bytes. What goes into `out` is written as it
    /// is produced and nothing of it is kept here; `out` is the temporary
    /// file [`crate::atomic::replace_with`] hands a write, or bytes in hand
    /// for a test. A failure part way leaves `out` holding part of a
    /// container, which is the caller's to throw away.
    ///
    /// The parts are copied from the container as it is when the rebuild
    /// starts, opened again for it, not through the handle the parts were
    /// read through: a rebuild is the second of ADR-0012's two passes, and
    /// another writer may have saved over the file since the first. So the
    /// container must still hold the parts it held, in the same order, and
    /// every part read so far, whole or [`streamed`](Package::streamed),
    /// must still have the CRC-32 and the size it was read with; where it
    /// does not, the rebuild fails as `internal`, because what it would
    /// write was decided against a package that is no longer there.
    ///
    /// While a part is written with its edits, `writing` is told which part
    /// it is, as often as its interval allows: a part copied as it is takes
    /// no time worth saying.
    pub fn rebuild<W: Write + Seek>(
        &mut self,
        content: &BTreeMap<String, Content>,
        out: W,
        writing: &mut Phase,
    ) -> Result<()> {
        let file = self.name.clone();
        let mut archive = self.as_read()?;
        let mut writer = ZipWriter::new(out);
        for index in 0..archive.len() {
            let mut entry = archive.by_index(index).map_err(|err| {
                Error::unreadable(format!("{file}: part {index} cannot be read: {err}"))
            })?;
            let part = entry.name().to_owned();
            if let Some(&(crc32, size)) = self.read.get(&part)
                && (entry.crc32(), entry.size()) != (crc32, size)
            {
                return Err(changed(
                    &file,
                    &format!(
                        "part '{part}' was read holding {size} bytes under CRC-32 {crc32:08x}, and \
                         now holds {} under {:08x}",
                        entry.size(),
                        entry.crc32()
                    ),
                ));
            }
            let cannot_write = |err: &dyn fmt::Display| {
                Error::internal(format!("{file}: part '{part}' cannot be written: {err}"))
            };
            match content.get(&part) {
                None => writer
                    .raw_copy_file(entry)
                    .map_err(|err| cannot_write(&err))?,
                Some(Content::Gone) => {}
                Some(holds) => {
                    // The entry's own options carry its method, timestamp and
                    // permissions, so a replaced part keeps everything about
                    // its place in the container but its length.
                    let options = entry.options();
                    writer
                        .start_file(&part, options)
                        .map_err(|err| cannot_write(&err))?;
                    let mut into = Reporting {
                        out: &mut writer,
                        part: &part,
                        written: 0,
                        writing: &mut *writing,
                    };
                    fill(holds, &mut entry, &mut into, |err| cannot_write(&err))?;
                }
            }
        }
        for (part, holds) in content {
            if matches!(holds, Content::Gone) || self.has_part(part) {
                continue;
            }
            let cannot_create = |err: &dyn fmt::Display| {
                Error::internal(format!("{file}: part '{part}' cannot be created: {err}"))
            };
            writer
                .start_file(part, created_options())
                .map_err(|err| cannot_create(&err))?;
            fill(holds, &mut std::io::empty(), &mut writer, |err| {
                cannot_create(&err)
            })?;
        }
        writer.finish().map_err(|err| {
            Error::internal(format!(
                "{file}: the rebuilt container will not close: {err}"
            ))
        })?;
        Ok(())
    }

    /// The container opened again, as it is now, and held to the one the
    /// parts were read from: the same parts in the same order.
    ///
    /// A rebuild is the second of ADR-0012's two passes, and what it splices
    /// was decided against the parts as the first read them, so it is the
    /// container as it is now that is copied from, not a handle opened
    /// before another writer saved over the file. Whether the parts the
    /// first pass read are still those parts is held entry by entry, on the
    /// CRC-32 and the size each was read with, as the rebuild meets it.
    fn as_read(&self) -> Result<ZipArchive<Box<dyn Source>>> {
        let archive = self
            .opener()
            .open()
            .map_err(|err| changed(&self.name, err.message()))?;
        let paths: Vec<&str> = archive.file_names().collect();
        if paths != self.part_paths {
            return Err(changed(
                &self.name,
                &format!(
                    "it was read holding {}, and now holds {}",
                    self.part_paths.join(", "),
                    paths.join(", ")
                ),
            ));
        }
        Ok(archive)
    }
}

/// The failure of a rebuild that finds the package is no longer the one its
/// parts were read from. What was decided was decided against what was read,
/// so it is not written over what is there now.
fn changed(file: &str, how: &str) -> Error {
    Error::internal(format!(
        "{file} changed while it was being written: {how}. Nothing was written; run the \
         command again."
    ))
}

/// Write what `holds` says a part holds into `out`, the part the container's
/// writer has just started. `stored` is the part as the container held it,
/// for content that is made from it; `cannot` says what a failure to write
/// bytes in hand means here.
fn fill(
    holds: &Content,
    stored: &mut dyn Read,
    out: &mut dyn Write,
    cannot: impl FnOnce(std::io::Error) -> Error,
) -> Result<()> {
    match holds {
        Content::Bytes(bytes) => out.write_all(bytes).map_err(cannot),
        Content::Through(through) => through(stored, out),
        Content::Gone => Ok(()),
    }
}

/// A part being written, saying which it is and how much of it has been
/// written to the phase writing it, each time some of it is written and the
/// phase's interval has passed: one part can hold most of a package, and take
/// most of the time spent writing it.
struct Reporting<'w, 'p, W> {
    out: &'w mut W,
    part: &'w str,
    /// The bytes of the part written so far, before compression.
    written: u64,
    writing: &'w mut Phase<'p>,
}

impl<W: Write> Write for Reporting<'_, '_, W> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let (part, written) = (self.part, self.written);
        self.writing
            .reached(|| format!("writing: {part}, {} of it so far", size(written)));
        let wrote = self.out.write(bytes)?;
        self.written += wrote as u64;
        Ok(wrote)
    }

    fn flush(&mut self) -> std::io::Result<()> {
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

/// The bytes of a container holding `parts`, in the order given.
///
/// This is what a test hands [`Package::of`] when the package is what it
/// means to exercise: the parts it cares about and nothing else, built where
/// they are read and gone when the test is.
#[cfg(test)]
pub(crate) fn container_of(parts: &[(&str, &str)]) -> Vec<u8> {
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    for (part, text) in parts {
        writer
            .start_file(*part, SimpleFileOptions::default())
            .expect("a part must start");
        writer
            .write_all(text.as_bytes())
            .expect("a part must be written");
    }
    writer
        .finish()
        .expect("the container must close")
        .into_inner()
}

/// How a created part is stored.
///
/// Deflate is what Excel writes, and the zip epoch of 1980-01-01 is the one
/// stamp that is not the moment the run happened: a created part has no entry
/// of its own to keep the stamp of, and a batch run twice must produce the
/// same bytes.
fn created_options() -> SimpleFileOptions {
    SimpleFileOptions::default().compression_method(CompressionMethod::Deflated)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The three parts these tests are about, in an order nobody would have
    /// sorted them into, because container order is a promise.
    const PARTS: [(&str, &str); 3] = [
        ("xl/workbook.xml", "<workbook/>"),
        ("[Content_Types].xml", "<Types/>"),
        ("xl/worksheets/sheet1.xml", "<worksheet/>"),
    ];

    /// A package over those parts, built where it is read.
    fn package() -> Package<FromBytes> {
        Package::of(container_of(&PARTS)).expect("the bytes are a container")
    }

    /// The bytes of `package` rebuilt with `content`, written into bytes in
    /// hand rather than a file.
    fn rebuilt(package: &mut Package<FromBytes>, content: &BTreeMap<String, Content>) -> Vec<u8> {
        let mut out = Cursor::new(Vec::new());
        package
            .rebuild(
                content,
                &mut out,
                &mut crate::progress::Progress::OFF.phase(),
            )
            .expect("a package rebuilds");
        out.into_inner()
    }

    /// What a rebuilt package holds, in the order it holds it.
    fn parts_of(bytes: Vec<u8>) -> Vec<(String, String)> {
        let mut rebuilt = Package::of(bytes).expect("a rebuilt package is a package");
        rebuilt
            .part_paths()
            .to_vec()
            .into_iter()
            .map(|part| {
                let text = rebuilt
                    .read_part_text(&part)
                    .expect("a part it lists is a part it holds")
                    .to_owned();
                (part, text)
            })
            .collect()
    }

    #[test]
    fn a_package_lists_its_parts_in_the_order_the_container_holds_them() {
        assert_eq!(
            package().part_paths(),
            [
                "xl/workbook.xml",
                "[Content_Types].xml",
                "xl/worksheets/sheet1.xml"
            ],
            "container order, not path order"
        );
    }

    #[test]
    fn a_package_holds_the_parts_it_lists_and_no_others() {
        let package = package();

        assert!(package.has_part("xl/workbook.xml"));
        assert!(!package.has_part("xl/styles.xml"));
        assert!(
            !package.has_part("xl/workbook.XML"),
            "a part path is compared against the container's own listing, which is exact"
        );
    }

    #[test]
    fn a_part_comes_back_exactly_as_it_was_stored() {
        let mut package = package();

        assert_eq!(
            package
                .read_part("xl/workbook.xml")
                .expect("the package holds it"),
            b"<workbook/>"
        );
    }

    /// The memo ADR-0005 rests on: an operation owns its own reading, and the
    /// second operation to want a part pays nothing for it.
    #[test]
    fn a_part_read_as_text_twice_is_taken_out_of_the_container_once() {
        let mut package = package();

        let first = package
            .read_part_text("xl/workbook.xml")
            .expect("the package holds it")
            .to_owned();
        assert_eq!(package.reads(), 1);
        let again = package
            .read_part_text("xl/workbook.xml")
            .expect("the package holds it");

        assert_eq!(first, again);
        assert_eq!(
            package.reads(),
            1,
            "the second asking is the first answer handed back"
        );
    }

    #[test]
    fn two_parts_read_as_text_are_two_reads() {
        let mut package = package();

        package.read_part_text("xl/workbook.xml").expect("held");
        package.read_part_text("[Content_Types].xml").expect("held");

        assert_eq!(package.reads(), 2, "the memo is per part, not a lid on all");
    }

    #[test]
    fn a_part_the_package_does_not_hold_is_not_found_and_says_what_it_holds() {
        let mut package = package();

        let error = package
            .read_part("xl/styles.xml")
            .expect_err("the package holds no styles");

        assert_eq!(error.code(), crate::ErrorCode::NotFound);
        assert!(
            error.message().contains("xl/worksheets/sheet1.xml"),
            "the message lists the parts there are: {}",
            error.message()
        );
    }

    #[test]
    fn a_part_that_is_not_utf8_text_is_unreadable() {
        let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
        writer
            .start_file("xl/media/image1.png", SimpleFileOptions::default())
            .expect("a part must start");
        writer
            .write_all(&[0x89, 0x50, 0x4e, 0x47, 0xff])
            .expect("a part must be written");
        let bytes = writer
            .finish()
            .expect("the container must close")
            .into_inner();
        let mut package = Package::of(bytes).expect("the bytes are a container");

        assert!(
            package.read_part("xl/media/image1.png").is_ok(),
            "as bytes it is just a part"
        );
        let error = package
            .read_part_text("xl/media/image1.png")
            .expect_err("as text it is not one");

        assert_eq!(error.code(), crate::ErrorCode::Unreadable);
    }

    #[test]
    fn bytes_that_are_not_a_container_are_unreadable() {
        let Err(error) = Package::of(b"this is not a package".to_vec()) else {
            panic!("a package is a zip container");
        };

        assert_eq!(error.code(), crate::ErrorCode::Unreadable);
    }

    /// A package with no path of its own still has to be nameable, because
    /// every message this layer writes names the package it is about.
    #[test]
    fn a_package_over_bytes_is_named_for_having_no_file() {
        let mut package = package();

        assert_eq!(package.name(), "<memory>");
        assert!(
            package
                .read_part("nowhere.xml")
                .expect_err("no such part")
                .message()
                .contains("<memory>")
        );
    }

    #[test]
    fn a_rebuild_of_nothing_holds_every_part_the_package_held() {
        let mut package = package();

        let bytes = rebuilt(&mut package, &BTreeMap::new());

        assert_eq!(
            parts_of(bytes),
            PARTS.map(|(part, text)| (part.to_owned(), text.to_owned())),
            "every part, in the order it was in"
        );
    }

    #[test]
    fn a_replaced_part_carries_the_new_bytes_and_keeps_its_place() {
        let mut package = package();
        let content = BTreeMap::from([(
            "[Content_Types].xml".to_owned(),
            Content::Bytes(b"<Types count=\"1\"/>".to_vec()),
        )]);

        let bytes = rebuilt(&mut package, &content);

        assert_eq!(
            parts_of(bytes),
            [
                ("xl/workbook.xml".to_owned(), "<workbook/>".to_owned()),
                (
                    "[Content_Types].xml".to_owned(),
                    "<Types count=\"1\"/>".to_owned()
                ),
                (
                    "xl/worksheets/sheet1.xml".to_owned(),
                    "<worksheet/>".to_owned()
                ),
            ]
        );
    }

    #[test]
    fn a_part_that_is_gone_is_left_out_and_the_rest_keep_their_order() {
        let mut package = package();
        let content = BTreeMap::from([("[Content_Types].xml".to_owned(), Content::Gone)]);

        let bytes = rebuilt(&mut package, &content);

        assert_eq!(
            parts_of(bytes),
            [
                ("xl/workbook.xml".to_owned(), "<workbook/>".to_owned()),
                (
                    "xl/worksheets/sheet1.xml".to_owned(),
                    "<worksheet/>".to_owned()
                ),
            ]
        );
    }

    /// A created part has no place of its own in the container, so it goes
    /// after the ones that have, in path order, and a batch run twice
    /// produces the same bytes.
    #[test]
    fn parts_the_package_does_not_hold_are_created_after_the_ones_it_does() {
        let (mut once, mut twice) = (package(), package());
        let content = BTreeMap::from([
            (
                "docProps/custom.xml".to_owned(),
                Content::Bytes(b"<Properties/>".to_vec()),
            ),
            (
                "_rels/.rels".to_owned(),
                Content::Bytes(b"<Relationships/>".to_vec()),
            ),
        ]);

        let bytes = rebuilt(&mut once, &content);

        assert_eq!(
            parts_of(bytes.clone())
                .into_iter()
                .map(|(part, _)| part)
                .collect::<Vec<_>>(),
            [
                "xl/workbook.xml",
                "[Content_Types].xml",
                "xl/worksheets/sheet1.xml",
                "_rels/.rels",
                "docProps/custom.xml",
            ]
        );
        assert_eq!(
            bytes,
            rebuilt(&mut twice, &content),
            "the same batch twice is the same bytes"
        );
    }

    /// A part copied through is read from its own entry and written as it is
    /// read, so the rebuild never holds it (ADR-0012), and it keeps its place
    /// as a part given bytes does. A part the container does not hold has
    /// nothing to be copied from.
    #[test]
    fn a_part_copied_through_is_what_it_makes_of_the_part_as_stored() {
        let mut package = package();
        let upper: Through = Box::new(|stored, out| {
            let mut byte = [0; 1];
            while stored
                .read(&mut byte)
                .map_err(|err| Error::internal(err.to_string()))?
                == 1
            {
                out.write_all(&byte.map(|b| b.to_ascii_uppercase()))
                    .map_err(|err| Error::internal(err.to_string()))?;
            }
            Ok(())
        });
        let made: Through = Box::new(|stored, out| {
            let mut held = Vec::new();
            stored
                .read_to_end(&mut held)
                .map_err(|err| Error::internal(err.to_string()))?;
            assert!(held.is_empty(), "a created part has no entry to read");
            out.write_all(b"<Properties/>")
                .map_err(|err| Error::internal(err.to_string()))
        });
        let content = BTreeMap::from([
            ("xl/workbook.xml".to_owned(), Content::Through(upper)),
            ("docProps/custom.xml".to_owned(), Content::Through(made)),
        ]);

        let bytes = rebuilt(&mut package, &content);

        assert_eq!(
            parts_of(bytes),
            [
                ("xl/workbook.xml".to_owned(), "<WORKBOOK/>".to_owned()),
                ("[Content_Types].xml".to_owned(), "<Types/>".to_owned()),
                (
                    "xl/worksheets/sheet1.xml".to_owned(),
                    "<worksheet/>".to_owned()
                ),
                ("docProps/custom.xml".to_owned(), "<Properties/>".to_owned()),
            ]
        );
    }

    /// A part copied through can fail after the parts before it have gone
    /// into the container. Its failure is the rebuild's, as it was, and what
    /// was written up to it is the caller's to throw away.
    #[test]
    fn a_part_that_fails_as_it_is_copied_through_fails_the_rebuild_as_it_failed() {
        let mut package = package();
        let fails: Through = Box::new(|_, out| {
            out.write_all(b"<worksh")
                .map_err(|err| Error::internal(err.to_string()))?;
            Err(Error::refused("pass 2 met what pass 1 did not plan for"))
        });
        let content = BTreeMap::from([(
            "xl/worksheets/sheet1.xml".to_owned(),
            Content::Through(fails),
        )]);
        let mut out = Cursor::new(Vec::new());

        let error = package
            .rebuild(
                &content,
                &mut out,
                &mut crate::progress::Progress::OFF.phase(),
            )
            .expect_err("the part failed");

        assert_eq!(error.code(), crate::ErrorCode::Refused);
        assert_eq!(error.message(), "pass 2 met what pass 1 did not plan for");
        assert!(
            !out.get_ref().is_empty(),
            "the parts before it were written before it failed"
        );
    }

    #[test]
    fn rebuilding_asks_the_container_for_nothing_it_has_already_read() {
        let mut package = package();
        package.read_part_text("xl/workbook.xml").expect("held");
        let before = package.reads();

        rebuilt(&mut package, &BTreeMap::new());

        assert_eq!(
            package.reads(),
            before,
            "a raw copy is not a read: the parts go across compressed"
        );
    }
}
