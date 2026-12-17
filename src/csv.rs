//! The CSV file a _block_ is read from, a record at a time.
//!
//! RFC 4180: fields are separated by commas and records by a line end, CRLF
//! or LF. A field that opens with a quote runs to the quote that closes it,
//! and may hold commas, line ends and quotes, each quote doubled. Whitespace
//! in a field is part of it. Every record is data: there is no header. The
//! file is UTF-8, and a byte order mark in front of it is skipped.
//!
//! A block reads its file in both of ADR-0012's passes and never holds it
//! whole, so the reader holds one record at a time and whatever its buffer
//! has read ahead. A record is counted as a _row_ of the file, from 1, which
//! is what a failure names: a record holding a quoted line break is one row
//! however many lines it spans, because it is one row of the block.
//!
//! A file that is not CSV is the caller's mistake, so it is a usage error,
//! naming the row: a quoted field the file ends inside, a quote inside a
//! field that does not open with one, anything but a comma or a line end
//! after a closing quote, and bytes that are not UTF-8. A lone carriage
//! return, one not followed by a line feed, is data, as it is in a field.

use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

use crate::error::{Error, Result};

/// The records of one CSV file, read in order.
pub struct Records<R> {
    input: R,
    /// What has been read of the input and not yet taken.
    buffer: Vec<u8>,
    at: usize,
    /// How the file is named in what a failure says.
    name: String,
    /// The row of the record last read, counted from 1; 0 before the first.
    row: u64,
    /// Whether the input has been looked at for a byte order mark.
    started: bool,
}

/// How much is read from the file at a time.
const CHUNK: usize = 64 << 10;

impl Records<File> {
    /// The records of the file at `path`, or why it cannot be read.
    pub fn open(path: &Path) -> Result<Self> {
        let file = File::open(path).map_err(|err| {
            Error::unreadable(format!(
                "cannot read the CSV file {}: {err}. Give the path of a CSV file holding \
                 the block's values.",
                path.display()
            ))
        })?;
        Ok(Records::new(file, path.display().to_string()))
    }
}

impl<R: Read> Records<R> {
    /// The records of `input`, which a failure calls `name`.
    pub fn new(input: R, name: impl Into<String>) -> Self {
        Records {
            input,
            buffer: Vec::with_capacity(CHUNK),
            at: 0,
            name: name.into(),
            row: 0,
            started: false,
        }
    }

    /// The row the record last read is, counted from 1.
    pub fn row(&self) -> u64 {
        self.row
    }

    /// How a failure names the file.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The next record's fields, or `None` once the file has ended.
    ///
    /// A file ending with a line end ends there, so a last record is not
    /// followed by an empty one; a line holding nothing between two line
    /// ends is a record of one empty field.
    pub fn next_record(&mut self) -> Result<Option<Vec<String>>> {
        if !self.started {
            self.started = true;
            if self.peek()? == Some(0xEF) {
                self.fill(3)?;
                if self.buffer[self.at..].starts_with(&[0xEF, 0xBB, 0xBF]) {
                    self.at += 3;
                }
            }
        }
        if self.peek()?.is_none() {
            return Ok(None);
        }
        self.row += 1;
        let mut fields = Vec::new();
        loop {
            let (field, ended) = self.field()?;
            fields.push(String::from_utf8(field).map_err(|_| {
                self.malformed(format!(
                    "field {} is not UTF-8 text; save the file as UTF-8",
                    fields.len() + 1
                ))
            })?);
            if ended {
                return Ok(Some(fields));
            }
        }
    }

    /// One field's bytes, and whether its record ends with it.
    fn field(&mut self) -> Result<(Vec<u8>, bool)> {
        let mut field = Vec::new();
        if self.peek()? == Some(b'"') {
            self.at += 1;
            loop {
                match self.take()? {
                    None => {
                        return Err(self.malformed(
                            "a field opens a quote that the file ends inside; close the \
                             quote, and write a quote inside the field twice"
                                .to_owned(),
                        ));
                    }
                    Some(b'"') if self.peek()? == Some(b'"') => {
                        self.at += 1;
                        field.push(b'"');
                    }
                    Some(b'"') => break,
                    Some(byte) => field.push(byte),
                }
            }
            return match self.ended()? {
                Some(ended) => Ok((field, ended)),
                None => Err(self.malformed(
                    "a quoted field is followed by something other than a comma or a line \
                     end; a quote inside a quoted field is written twice"
                        .to_owned(),
                )),
            };
        }
        loop {
            if let Some(ended) = self.ended()? {
                return Ok((field, ended));
            }
            match self.take()? {
                Some(b'"') => {
                    return Err(self.malformed(
                        "a field that does not open with a quote holds one; quote the whole \
                         field and write the quote inside it twice"
                            .to_owned(),
                    ));
                }
                Some(byte) => field.push(byte),
                None => return Ok((field, true)),
            }
        }
    }

    /// Whether what comes next ends a field, taking it: `Some(false)` for a
    /// comma, `Some(true)` for a line end or the end of the file, and `None`
    /// for anything else, which is left where it is.
    fn ended(&mut self) -> Result<Option<bool>> {
        match self.peek()? {
            None => Ok(Some(true)),
            Some(b',') => {
                self.at += 1;
                Ok(Some(false))
            }
            Some(b'\n') => {
                self.at += 1;
                Ok(Some(true))
            }
            Some(b'\r') => {
                self.fill(2)?;
                match self.buffer.get(self.at + 1) {
                    Some(b'\n') => {
                        self.at += 2;
                        Ok(Some(true))
                    }
                    _ => Ok(None),
                }
            }
            Some(_) => Ok(None),
        }
    }

    /// The next byte, left where it is.
    fn peek(&mut self) -> Result<Option<u8>> {
        self.fill(1)?;
        Ok(self.buffer.get(self.at).copied())
    }

    /// The next byte, taken.
    fn take(&mut self) -> Result<Option<u8>> {
        let byte = self.peek()?;
        self.at += usize::from(byte.is_some());
        Ok(byte)
    }

    /// Read until `count` bytes are waiting or the input has ended.
    fn fill(&mut self, count: usize) -> Result<()> {
        while self.buffer.len() - self.at < count {
            if self.at > 0 {
                self.buffer.drain(..self.at);
                self.at = 0;
            }
            let held = self.buffer.len();
            self.buffer.resize(held + CHUNK, 0);
            let read = loop {
                match self.input.read(&mut self.buffer[held..]) {
                    Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
                    other => break other,
                }
            };
            let read = read.map_err(|err| {
                Error::unreadable(format!("cannot read the CSV file {}: {err}", self.name))
            });
            self.buffer.truncate(held + *read.as_ref().unwrap_or(&0));
            if read? == 0 {
                return Ok(());
            }
        }
        Ok(())
    }

    /// The usage error saying the file is not CSV, at the row being read.
    fn malformed(&self, why: String) -> Error {
        Error::usage(format!(
            "row {} of the CSV file {} cannot be read: {why}.",
            self.row, self.name
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::error::ErrorCode;

    /// Every record of `text`, read in chunks of `chunk` bytes, so that a
    /// field or a line end split across two reads is read as one.
    fn records(text: &[u8], chunk: usize) -> Result<Vec<Vec<String>>> {
        struct Trickle<'t>(&'t [u8], usize);
        impl Read for Trickle<'_> {
            fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
                let count = self.0.len().min(self.1).min(into.len());
                into[..count].copy_from_slice(&self.0[..count]);
                self.0 = &self.0[count..];
                Ok(count)
            }
        }
        let mut reading = Records::new(Trickle(text, chunk), "block.csv");
        let mut all = Vec::new();
        while let Some(record) = reading.next_record()? {
            all.push(record);
        }
        Ok(all)
    }

    fn rows(rows: &[&[&str]]) -> Vec<Vec<String>> {
        rows.iter()
            .map(|row| row.iter().map(|field| (*field).to_owned()).collect())
            .collect()
    }

    /// A quoted field holds a comma, a doubled quote and a line break as
    /// one value, whitespace is kept, and an empty field, quoted or not, is
    /// empty.
    #[test]
    fn a_quoted_field_holds_commas_quotes_and_line_breaks_as_one_value() {
        let text = b"1, two ,\"a,b\"\n\"say \"\"hi\"\"\",\"line\nbreak\",\n\"\",x\n";

        for chunk in [1, 2, 7, CHUNK] {
            assert_eq!(
                records(text, chunk).expect("the file is CSV"),
                rows(&[
                    &["1", " two ", "a,b"],
                    &["say \"hi\"", "line\nbreak", ""],
                    &["", "x"],
                ]),
                "read {chunk} bytes at a time"
            );
        }
    }

    /// CRLF and LF read the same, a last record needs no line end, a byte
    /// order mark is skipped, and a line holding nothing is a record of one
    /// empty field.
    #[test]
    fn crlf_and_lf_read_the_same_and_a_bom_is_skipped() {
        let expected = rows(&[&["a", "1"], &[""], &["b", "2"]]);

        for text in [
            &b"a,1\n\nb,2\n"[..],
            b"a,1\r\n\r\nb,2\r\n",
            b"a,1\r\n\nb,2",
            b"\xEF\xBB\xBFa,1\n\nb,2\n",
        ] {
            for chunk in [1, CHUNK] {
                assert_eq!(
                    records(text, chunk).expect("the file is CSV"),
                    expected,
                    "{text:?} read {chunk} bytes at a time"
                );
            }
        }
        assert_eq!(
            records(b"a\rb\n", 1).expect("the file is CSV"),
            rows(&[&["a\rb"]]),
            "a lone carriage return is data"
        );
    }

    /// An empty file, or one holding only a byte order mark, has no records.
    #[test]
    fn an_empty_file_has_no_records() {
        for text in [&b""[..], b"\xEF\xBB\xBF"] {
            assert_eq!(records(text, 1).expect("the file is CSV"), rows(&[]));
        }
    }

    /// A file that is not CSV is a usage error naming the row it was reading,
    /// a record with a quoted line break being one row.
    #[test]
    fn a_file_that_is_not_csv_is_a_usage_error_naming_the_row() {
        for (text, row, says) in [
            (&b"a\n\"b\nc\nd"[..], 2, "ends inside"),
            (b"\"a\nb\"\nc,d\"e\n", 2, "does not open with a quote"),
            (b"a\n\"b\"c\n", 2, "other than a comma"),
            (b"a\nb\xFF\n", 2, "not UTF-8"),
        ] {
            let err = records(text, 3).expect_err("the file is not CSV");
            assert_eq!(err.code(), ErrorCode::Usage, "{err}");
            assert!(
                err.message()
                    .starts_with(&format!("row {row} of the CSV file block.csv ")),
                "{err}"
            );
            assert!(err.message().contains(says), "{err}");
        }
    }
}
