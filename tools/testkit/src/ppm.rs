//! Binary PPM ("P6") images with 8 bits per sample: the only image format
//! the tools read and write (phase plan E0, section 1: no "image format
//! beyond binary PPM (P6)"). The oracles write it and the render comparison
//! reads it one row at a time.
//!
//! The format, from the Netpbm manual page `ppm`: the two bytes `P6`;
//! white space; the width in ASCII decimal; white space; the height; white
//! space; the maximum sample value; exactly one white-space byte; then
//! height rows of width pixels, each pixel three bytes, red, green, blue.
//! In the header, `#` starts a comment that runs to the end of the line.
//! Of the maximum values the format allows (1 to 65535) only 255 is
//! accepted here, because nothing the tools compare uses another. A file
//! may hold more images after the first; whatever follows the first raster
//! is left unread.
//!
//! Input is untrusted: every header number is bounded, the pixel count is
//! capped at [`MAX_PIXELS`], and memory is taken as rows arrive, never from
//! the sizes the header claims.

use std::fmt;
use std::io::{self, Read, Write};

/// The largest number of pixels an image may have: 2^26, which is 192 MiB
/// of samples. An A4 page at 600 ppi has about 35 million.
pub const MAX_PIXELS: u64 = 1 << 26;

/// Why an image could not be read, written or built.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PpmError {
    /// The reader or writer failed.
    Io(io::ErrorKind),
    /// The data does not begin with `P6`.
    NotP6,
    /// The header is not `P6`, three decimal numbers and the separators the
    /// format asks for.
    BadHeader,
    /// The maximum sample value is this, not 255.
    Maxval(u32),
    /// The width or the height is 0.
    ZeroSize,
    /// A header number does not fit 32 bits, or the image has more than
    /// [`MAX_PIXELS`] pixels.
    TooLarge,
    /// The data ends inside the header or before the last row is complete.
    Truncated,
    /// The sample buffer given to [`Image::new`] has the wrong length.
    DataLength {
        /// 3 × width × height.
        expected: u64,
        /// The length of the buffer.
        found: u64,
    },
}

impl fmt::Display for PpmError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PpmError::Io(kind) => write!(f, "input or output failed: {kind}"),
            PpmError::NotP6 => f.write_str("not a binary PPM file: it does not begin with `P6`"),
            PpmError::BadHeader => f.write_str("malformed PPM header"),
            PpmError::Maxval(found) => {
                write!(f, "maximum sample value {found}; only 255 is supported")
            }
            PpmError::ZeroSize => f.write_str("the width or the height is 0"),
            PpmError::TooLarge => write!(f, "the image has more than {MAX_PIXELS} pixels"),
            PpmError::Truncated => f.write_str("the data ends before the image is complete"),
            PpmError::DataLength { expected, found } => {
                write!(f, "{found} bytes of samples, expected {expected}")
            }
        }
    }
}

impl std::error::Error for PpmError {}

impl From<io::Error> for PpmError {
    fn from(error: io::Error) -> PpmError {
        PpmError::Io(error.kind())
    }
}

/// An image held in memory: `height` rows of `width` pixels, three bytes
/// per pixel (red, green, blue), top row first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Image {
    width: u32,
    height: u32,
    data: Vec<u8>,
}

/// The number of sample bytes of an image of this size, after the checks
/// every image must pass. Cannot overflow: two 32-bit sides multiply to
/// less than 2^64, and the product is at most `max_pixels` before it is
/// tripled, which for the limits in use, up to 2^28, stays far below 2^64.
fn sample_count(width: u32, height: u32, max_pixels: u64) -> Result<u64, PpmError> {
    if width == 0 || height == 0 {
        return Err(PpmError::ZeroSize);
    }
    let pixels = u64::from(width).saturating_mul(u64::from(height));
    if pixels > max_pixels {
        return Err(PpmError::TooLarge);
    }
    Ok(pixels.saturating_mul(3))
}

impl Image {
    /// An image of the given size over `data`, which must hold exactly
    /// 3 × width × height bytes. Neither side may be 0, and the pixel count
    /// may not exceed [`MAX_PIXELS`].
    pub fn new(width: u32, height: u32, data: Vec<u8>) -> Result<Image, PpmError> {
        let expected = sample_count(width, height, MAX_PIXELS)?;
        let found = u64::try_from(data.len()).unwrap_or(u64::MAX);
        if found != expected {
            return Err(PpmError::DataLength { expected, found });
        }
        Ok(Image {
            width,
            height,
            data,
        })
    }

    /// The number of pixels in a row.
    pub fn width(&self) -> u32 {
        self.width
    }

    /// The number of rows.
    pub fn height(&self) -> u32 {
        self.height
    }

    /// The samples: 3 × width × height bytes.
    pub fn data(&self) -> &[u8] {
        &self.data
    }
}

/// Reads the first image from `reader`, whole. The buffer grows as rows
/// arrive, so a header that claims a large image costs nothing until the
/// samples are there.
pub fn read<R: Read>(reader: R) -> Result<Image, PpmError> {
    let mut rows = RowReader::new(reader)?;
    let mut data = Vec::new();
    while let Some(row) = rows.next_row()? {
        data.extend_from_slice(row);
    }
    Image::new(rows.width(), rows.height(), data)
}

/// Writes `image` as `P6`, a line feed, width, a space, height, a line
/// feed, `255`, a line feed, and the samples.
pub fn write<W: Write>(image: &Image, mut writer: W) -> Result<(), PpmError> {
    write!(writer, "P6\n{} {}\n255\n", image.width, image.height)?;
    writer.write_all(&image.data)?;
    Ok(())
}

/// One byte of the header. The end of the data inside the header is
/// [`PpmError::Truncated`].
fn header_byte<R: Read>(reader: &mut R) -> Result<u8, PpmError> {
    // mutant-equivalent: a `read` that returns Ok(n) with n above 0 has written the byte, and
    // on Ok(0) or an error the byte is not used
    let mut byte = [0u8; 1];
    loop {
        match reader.read(&mut byte) {
            Ok(0) => return Err(PpmError::Truncated),
            Ok(_) => return Ok(u8::from_le_bytes(byte)),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(PpmError::from(error)),
        }
    }
}

/// White space as the Netpbm library's header reader knows it: what C's
/// `isspace` accepts.
fn is_white_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c)
}

/// A header number. `first` is the byte after the previous field; at least
/// one white-space byte or comment must come before the digits. Returns the
/// number and the byte that ended it.
fn header_number<R: Read>(reader: &mut R, first: u8) -> Result<(u32, u8), PpmError> {
    let mut byte = first;
    let mut separated = false;
    loop {
        if byte == b'#' {
            while !matches!(byte, b'\n' | b'\r') {
                byte = header_byte(reader)?;
            }
        } else if !is_white_space(byte) {
            break;
        }
        separated = true;
        byte = header_byte(reader)?;
    }
    if !separated || !byte.is_ascii_digit() {
        return Err(PpmError::BadHeader);
    }
    let mut value: u32 = 0;
    while byte.is_ascii_digit() {
        let digit = u32::from(byte.wrapping_sub(b'0'));
        value = value
            .checked_mul(10)
            .and_then(|v| v.checked_add(digit))
            .ok_or(PpmError::TooLarge)?;
        byte = header_byte(reader)?;
    }
    Ok((value, byte))
}

/// The most a [`RowReader`] reserves for a row before the row's data has
/// arrived: 64 KiB, so a header cannot make it hold more than the file
/// gives, and a row of up to 21,845 pixels is one allocation.
const ROW_CHUNK: usize = 1 << 16;

/// Reads an image one row at a time, holding one row in memory.
#[derive(Debug)]
pub struct RowReader<R> {
    reader: R,
    width: u32,
    height: u32,
    /// Rows not yet delivered.
    remaining: u32,
    /// 3 × width.
    row_bytes: u64,
    row: Vec<u8>,
}

impl<R: Read> RowReader<R> {
    /// Reads the header from `reader`. The reader is read a byte at a time
    /// up to the first sample and never beyond what is asked for, so give
    /// it a buffer of its own when it is a file.
    pub fn new(reader: R) -> Result<RowReader<R>, PpmError> {
        RowReader::with_limit(reader, MAX_PIXELS)
    }

    /// The same for an image of at most `max_pixels` pixels instead of
    /// [`MAX_PIXELS`]: for a picture that is reduced while it is read and
    /// never held whole.
    pub fn with_limit(mut reader: R, max_pixels: u64) -> Result<RowReader<R>, PpmError> {
        if header_byte(&mut reader)? != b'P' || header_byte(&mut reader)? != b'6' {
            return Err(PpmError::NotP6);
        }
        let first = header_byte(&mut reader)?;
        let (width, after_width) = header_number(&mut reader, first)?;
        let (height, after_height) = header_number(&mut reader, after_width)?;
        let (maxval, after_maxval) = header_number(&mut reader, after_height)?;
        if !is_white_space(after_maxval) {
            return Err(PpmError::BadHeader);
        }
        if maxval != 255 {
            return Err(PpmError::Maxval(maxval));
        }
        sample_count(width, height, max_pixels)?;
        Ok(RowReader {
            reader,
            width,
            height,
            remaining: height,
            row_bytes: u64::from(width).saturating_mul(3),
            row: Vec::new(),
        })
    }

    /// The number of pixels in a row.
    pub fn width(&self) -> u32 {
        self.width
    }

    /// The number of rows.
    pub fn height(&self) -> u32 {
        self.height
    }

    /// The next row, 3 × width bytes, or `None` after the last one. A row
    /// that the data does not complete is [`PpmError::Truncated`]. The
    /// slice is valid until the next call.
    pub fn next_row(&mut self) -> Result<Option<&[u8]>, PpmError> {
        let Some(remaining) = self.remaining.checked_sub(1) else {
            return Ok(None);
        };
        self.row.clear();
        // Mutation note (A17): replacing the `map_or` default is an
        // equivalent mutant on every target we build for: `row_bytes` is at
        // most 3 · (2^32 − 1), which fits a 64-bit `usize`, so the default
        // is never taken.
        let first = usize::try_from(self.row_bytes).map_or(ROW_CHUNK, |n| n.min(ROW_CHUNK));
        self.row.reserve_exact(first);
        let got = (&mut self.reader)
            .take(self.row_bytes)
            .read_to_end(&mut self.row)?;
        if u64::try_from(got).ok() != Some(self.row_bytes) {
            return Err(PpmError::Truncated);
        }
        self.remaining = remaining;
        Ok(Some(&self.row))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(header: &str, samples: &[u8]) -> Vec<u8> {
        let mut bytes = header.as_bytes().to_vec();
        bytes.extend_from_slice(samples);
        bytes
    }

    fn rows_of<R: Read>(reader: &mut RowReader<R>) -> Result<Vec<Vec<u8>>, PpmError> {
        let mut rows = Vec::new();
        while let Some(row) = reader.next_row()? {
            rows.push(row.to_vec());
        }
        Ok(rows)
    }

    /// Hands out one byte per call, as a pipe may.
    struct OneByteAtATime<'a>(&'a [u8]);

    impl Read for OneByteAtATime<'_> {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            match (self.0.split_first(), buffer.first_mut()) {
                (Some((byte, rest)), Some(slot)) => {
                    *slot = *byte;
                    self.0 = rest;
                    Ok(1)
                }
                _ => Ok(0),
            }
        }
    }

    /// Gives `good` and then fails.
    struct FailsAfter<'a>(&'a [u8]);

    impl Read for FailsAfter<'_> {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            if self.0.is_empty() {
                return Err(io::Error::from(io::ErrorKind::PermissionDenied));
            }
            OneByteAtATime(self.0).read(buffer).inspect(|n| {
                self.0 = self.0.get(*n..).unwrap_or(&[]);
            })
        }
    }

    struct FullDisk;

    impl Write for FullDisk {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::Error::from(io::ErrorKind::StorageFull))
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    // spec: none - Netpbm manual page `ppm`: magic number, width, height,
    // maxval in ASCII decimal, one white-space byte, then the raster of
    // height rows, each of width pixels of red, green, blue.
    #[test]
    fn read_gives_size_and_samples() {
        let samples: Vec<u8> = (10..22).collect();
        let image = read(&file("P6\n2 2\n255\n", &samples)[..]).unwrap();
        assert_eq!((image.width(), image.height()), (2, 2));
        assert_eq!(image.data(), &samples[..]);
        // Width and height are not interchangeable.
        let wide = read(&file("P6\n3 1\n255\n", &[1, 2, 3, 4, 5, 6, 7, 8, 9])[..]).unwrap();
        assert_eq!((wide.width(), wide.height()), (3, 1));
    }

    // spec: none - Netpbm manual page `ppm`: the header fields are
    // separated by "whitespace (blanks, TABs, CRs, LFs)", any amount of it;
    // after the maxval comes "a single whitespace character", so a raster
    // that begins with a byte that looks like white space or like a comment
    // is still the raster.
    #[test]
    fn header_separators_may_be_any_white_space_but_only_one_byte_ends_it() {
        let image = read(&file("P6 \t3\r\n\n1\x0b\x0c255 ", &[9; 9])[..]).unwrap();
        assert_eq!((image.width(), image.height()), (3, 1));
        let image = read(&file("P6\n1 1\n255\n", b" #\n")[..]).unwrap();
        assert_eq!(image.data(), b" #\n");
        let image = read(&file("P6\n1 1\n255\t", b"\n\n\n")[..]).unwrap();
        assert_eq!(image.data(), b"\n\n\n");
        // Leading zeros are decimal digits like any other.
        let image = read(&file("P6\n0002 01\n0255\n", &[7; 6])[..]).unwrap();
        assert_eq!((image.width(), image.height()), (2, 1));
    }

    // spec: none - Netpbm manual page `ppm`: "Strings starting with "#" may
    // be comments", to the end of the line, before the maxval line. Phase
    // plan E0, 4.1: "PPM header comments".
    #[test]
    fn header_comments_are_skipped() {
        let text = "P6\n# made by hand\n2 1 # width and height\n#\n# 7 7\n255\n";
        let image = read(&file(text, &[1, 2, 3, 4, 5, 6])[..]).unwrap();
        assert_eq!((image.width(), image.height()), (2, 1));
        assert_eq!(image.data(), &[1, 2, 3, 4, 5, 6]);
        // A comment may follow a number directly, and may end with a
        // carriage return.
        let image = read(&file("P6#a\r1#b\n1#c\n255\n", &[1, 2, 3])[..]).unwrap();
        assert_eq!((image.width(), image.height()), (1, 1));
    }

    // spec: none - Netpbm manual page `ppm`: the magic number of the binary
    // format is "P6"; P3 is the plain format and P5 a graymap, neither of
    // which is read here (phase plan E0, section 1).
    #[test]
    fn other_magic_numbers_are_refused() {
        for magic in ["P3", "P5", "p6", "6P", "PP", "\nP6"] {
            let bytes = file(magic, b"\n1 1\n255\n\0\0\0");
            assert_eq!(read(&bytes[..]), Err(PpmError::NotP6), "{magic:?}");
        }
    }

    // spec: none - Netpbm manual page `ppm`: the fields are decimal numbers
    // separated by white space, and one white-space byte follows the
    // maxval. Anything else in the header is refused.
    #[test]
    fn malformed_headers_are_refused() {
        for header in [
            "P61 1\n255\n",
            "P6\nx 1\n255\n",
            "P6\n1 -1\n255\n",
            "P6\n1 1,255\n",
            "P6\n1 1\n255x",
            "P6\n1 1\n255#",
            "P6\n1 1\n0xff\n",
            "P6\n+1 1\n255\n",
        ] {
            let bytes = file(header, &[0; 8]);
            assert_eq!(read(&bytes[..]), Err(PpmError::BadHeader), "{header:?}");
        }
    }

    // spec: plan:3.12:13
    // docs/plan.md 3.12: renders are compared "to 8-bit sRGB"; an image of
    // more than 8 bits a sample is never compared. Phase plan E0, 4.1:
    // "maxval ≠ 255". The Netpbm manual
    // page allows 1 to 65535, with two bytes per sample above 255; none of
    // them but 255 is supported, and the error says which was found.
    #[test]
    fn a_maxval_other_than_255_is_refused() {
        for maxval in [0, 1, 254, 256, 65535, 65536] {
            let bytes = file(&format!("P6\n1 1\n{maxval}\n"), &[0; 6]);
            assert_eq!(read(&bytes[..]), Err(PpmError::Maxval(maxval)), "{maxval}");
        }
    }

    // spec: none - phase plan E0, 4.1: "truncation". Every proper prefix of
    // a file is an incomplete file, whether it ends in the magic number, in
    // a comment, in a number, before the separator or in the raster.
    #[test]
    fn every_proper_prefix_is_truncated() {
        let whole = file("P6\n# c\n2 2\n255\n", &[5; 12]);
        assert!(read(&whole[..]).is_ok());
        for length in 0..whole.len() {
            assert_eq!(
                read(&whole[..length]),
                Err(PpmError::Truncated),
                "{length} bytes"
            );
        }
    }

    // spec: none - phase plan E0, 4.1: "zero size". The Netpbm manual page
    // defines the raster as height rows of width pixels; an image with
    // none is of no use to a comparison and is refused.
    #[test]
    fn a_zero_width_or_height_is_refused() {
        for header in ["P6\n0 1\n255\n", "P6\n1 0\n255\n", "P6\n0 0\n255\n"] {
            assert_eq!(
                read(header.as_bytes()),
                Err(PpmError::ZeroSize),
                "{header:?}"
            );
        }
    }

    // spec: none - phase plan E0, 4.1: "overflow of width × height × 3".
    // 4294967295² × 3 does not fit 64 bits, and 4294967296 does not fit the
    // 32 bits of a side; 99999999999999999999 does not fit 64 bits. The cap
    // is in pixels: 8192 × 8192 = 2^26 is allowed (and here truncated,
    // since no sample follows), one more row or column is not.
    #[test]
    fn sizes_that_overflow_or_exceed_the_cap_are_refused() {
        for header in [
            "P6\n4294967295 4294967295\n255\n",
            "P6\n4294967296 1\n255\n",
            "P6\n1 4294967296\n255\n",
            "P6\n99999999999999999999 1\n255\n",
            "P6\n1 1\n99999999999999999999\n",
            "P6\n8193 8192\n255\n",
            "P6\n8192 8193\n255\n",
            "P6\n67108865 1\n255\n",
            "P6\n1 67108865\n255\n",
        ] {
            assert_eq!(
                read(header.as_bytes()),
                Err(PpmError::TooLarge),
                "{header:?}"
            );
        }
        assert_eq!(MAX_PIXELS, 67_108_864);
        for header in [
            "P6\n8192 8192\n255\n",
            "P6\n67108864 1\n255\n",
            "P6\n1 67108864\n255\n",
            "P6\n4294967295 1\n255\n",
        ] {
            let got = read(header.as_bytes());
            let expected = if header.contains("4294967295") {
                PpmError::TooLarge
            } else {
                PpmError::Truncated
            };
            assert_eq!(got, Err(expected), "{header:?}");
        }
    }

    // spec: none - phase plan E0, 4.1: "`RowReader` yields exactly `height`
    // rows of `3 × width` bytes". What follows the raster (the Netpbm
    // manual page allows further images) is not a row.
    #[test]
    fn row_reader_yields_height_rows_of_three_times_width_bytes() {
        let samples: Vec<u8> = (0..18).collect();
        let mut bytes = file("P6\n2 3\n255\n", &samples);
        bytes.extend_from_slice(b"P6\n1 1\n255\nabc");
        let mut reader = RowReader::new(&bytes[..]).unwrap();
        assert_eq!((reader.width(), reader.height()), (2, 3));
        assert_eq!(reader.next_row().unwrap(), Some(&samples[0..6]));
        assert_eq!(reader.next_row().unwrap(), Some(&samples[6..12]));
        assert_eq!(reader.next_row().unwrap(), Some(&samples[12..18]));
        assert_eq!(reader.next_row().unwrap(), None);
        assert_eq!(reader.next_row().unwrap(), None);

        let bytes = file("P6\n3 2\n255\n", &samples);
        let mut wide = RowReader::new(&bytes[..]).unwrap();
        assert_eq!(
            rows_of(&mut wide).unwrap(),
            [samples[0..9].to_vec(), samples[9..18].to_vec()]
        );
    }

    /// Fails each read of the header with `Interrupted` once before it
    /// hands out the byte, as a read cut short by a signal does.
    struct InterruptedBeforeEachByte<'a> {
        bytes: &'a [u8],
        interrupted: bool,
    }

    impl Read for InterruptedBeforeEachByte<'_> {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            self.interrupted = !self.interrupted;
            if self.interrupted {
                return Err(io::Error::from(io::ErrorKind::Interrupted));
            }
            OneByteAtATime(self.bytes).read(buffer).inspect(|n| {
                self.bytes = self.bytes.get(*n..).unwrap_or_default();
            })
        }
    }

    // spec: none - the contract of `std::io::Read::read`: "If this function
    // encounters an error of the kind `ErrorKind::Interrupted` then the
    // error is ignorable and the read operation should be retried". A
    // header read through such interruptions is the same header.
    #[test]
    fn an_interrupted_read_of_the_header_is_retried() {
        let bytes = file("P6\n2 1\n255\n", &[1, 2, 3, 4, 5, 6]);
        let reader = InterruptedBeforeEachByte {
            bytes: &bytes,
            interrupted: false,
        };
        let reader = RowReader::new(reader).map(|r| (r.width(), r.height()));
        assert_eq!(reader, Ok((2, 1)));
    }

    // spec: none - doc of `ROW_CHUNK`: "The most a [`RowReader`] reserves
    // for a row before the row's data has arrived: 64 KiB". A row of
    // 65,536 pixels is 196,608 bytes, more than that; with three bytes
    // given the buffer holds exactly 65,536.
    #[test]
    fn a_long_row_reserves_64_kib_before_its_data_arrives() {
        let promised = file("P6 65536 1 255\n", &[1, 2, 3]);
        let mut reader = RowReader::new(&promised[..]).unwrap();
        assert_eq!(reader.next_row(), Err(PpmError::Truncated));
        assert_eq!(reader.row.capacity(), 65_536);
    }

    // spec: none - phase plan E0, 2.2: "one row at a time from any `Read`".
    // A reader that returns a single byte per call gives the same header
    // and rows.
    #[test]
    fn row_reader_accepts_short_reads() {
        let samples: Vec<u8> = (100..112).collect();
        let bytes = file("P6\n# c\n2 2\n255\n", &samples);
        let mut reader = RowReader::new(OneByteAtATime(&bytes)).unwrap();
        assert_eq!(
            rows_of(&mut reader).unwrap(),
            [samples[0..6].to_vec(), samples[6..12].to_vec()]
        );
        assert_eq!(read(OneByteAtATime(&bytes)).unwrap().data(), &samples[..]);
    }

    // spec: none - phase plan E0, 5.2, budget of `rendercmp_a4`: "a fixed
    // number of row buffers and one table, none per row" (16 allocations
    // for two readers and the comparison). The row buffer is sized to the
    // row once, by one allocation, not grown by doubling: 1190 pixels make
    // 3570 bytes, where doubling from the read's probe would end at 4096.
    // A header that promises a row longer than [`ROW_CHUNK`] reserves no
    // more than that before the data is there, so a short hostile file
    // cannot make the reader hold more than it gave.
    #[test]
    fn the_row_buffer_is_sized_once_and_only_as_far_as_the_data_goes() {
        let samples = vec![7u8; 3 * 1190 * 2];
        let bytes = file("P6 1190 2 255\n", &samples);
        let mut reader = RowReader::new(&bytes[..]).unwrap();
        assert_eq!(reader.next_row().unwrap().map(<[u8]>::len), Some(3570));
        assert_eq!(reader.row.capacity(), 3570);
        assert_eq!(reader.next_row().unwrap().map(<[u8]>::len), Some(3570));
        assert_eq!(reader.row.capacity(), 3570);
        let promised = file("P6 8192 8192 255\n", &[1, 2, 3]);
        let mut reader = RowReader::new(&promised[..]).unwrap();
        assert_eq!(reader.next_row(), Err(PpmError::Truncated));
        assert!(
            reader.row.capacity() <= ROW_CHUNK,
            "{}",
            reader.row.capacity()
        );
    }

    // spec: none - phase plan E0, 4.1: "truncation". The complete rows are
    // delivered; the row that is cut short, by one byte or entirely, is an
    // error and not a short row.
    #[test]
    fn row_reader_reports_the_row_that_is_cut_short() {
        let samples: Vec<u8> = (0..12).collect();
        for length in [6, 7, 11] {
            let bytes = file("P6\n2 2\n255\n", &samples[..length]);
            let mut reader = RowReader::new(&bytes[..]).unwrap();
            assert_eq!(reader.next_row().unwrap(), Some(&samples[0..6]), "{length}");
            assert_eq!(reader.next_row(), Err(PpmError::Truncated), "{length}");
        }
    }

    // spec: none - Netpbm manual page `ppm` for the layout; the choice of
    // separators (line feeds, one space between width and height, no
    // comment) is ours, phase plan E0, 2.2 `write`.
    #[test]
    fn write_emits_the_header_and_the_samples() {
        let image = Image::new(2, 1, vec![1, 2, 3, 250, 251, 252]).unwrap();
        let mut out = Vec::new();
        write(&image, &mut out).unwrap();
        assert_eq!(out, b"P6\n2 1\n255\n\x01\x02\x03\xfa\xfb\xfc");

        let tall = Image::new(1, 12, vec![32; 36]).unwrap();
        let mut out = Vec::new();
        write(&tall, &mut out).unwrap();
        assert_eq!(out, file("P6\n1 12\n255\n", &[32; 36]));
    }

    // spec: none - phase plan E0, 2.2 `Image`: an image always has
    // 3 × width × height bytes of samples, so that `write` cannot emit a
    // file `read` refuses.
    #[test]
    fn image_new_checks_size_and_length() {
        let image = Image::new(2, 3, vec![4; 18]).unwrap();
        assert_eq!((image.width(), image.height()), (2, 3));
        assert_eq!(image.data(), &[4; 18]);
        assert_eq!(
            Image::new(2, 3, vec![0; 17]),
            Err(PpmError::DataLength {
                expected: 18,
                found: 17
            })
        );
        assert_eq!(
            Image::new(2, 3, vec![0; 19]),
            Err(PpmError::DataLength {
                expected: 18,
                found: 19
            })
        );
        assert_eq!(Image::new(0, 3, Vec::new()), Err(PpmError::ZeroSize));
        assert_eq!(Image::new(3, 0, Vec::new()), Err(PpmError::ZeroSize));
        assert_eq!(Image::new(8193, 8192, Vec::new()), Err(PpmError::TooLarge));
        assert_eq!(
            Image::new(8192, 8192, Vec::new()),
            Err(PpmError::DataLength {
                expected: 201_326_592,
                found: 0
            })
        );
    }

    // spec: none - phase plan E0, 4.1 and 4.2: what `write` emits, `read`
    // gives back (one hand-made case here; the generated ones are the
    // property test of step A5).
    #[test]
    fn read_gives_back_what_write_wrote() {
        let samples: Vec<u8> = (0..=255).chain(0..=43).collect();
        let image = Image::new(10, 10, samples).unwrap();
        let mut out = Vec::new();
        write(&image, &mut out).unwrap();
        assert_eq!(read(&out[..]), Ok(image));
    }

    // spec: none - phase plan E0, 2.2: `read` and `write` work on any
    // `Read` and `Write`; when those fail, the error carries the kind and
    // is not mistaken for a truncated or malformed file.
    #[test]
    fn failures_of_the_reader_and_writer_are_reported_as_such() {
        let denied = PpmError::Io(io::ErrorKind::PermissionDenied);
        let whole = file("P6\n1 2\n255\n", &[1, 2, 3, 4, 5, 6]);
        for length in [0, 1, 4, 10, 11, 13, 16] {
            let got = read(FailsAfter(&whole[..length]));
            assert_eq!(got, Err(denied.clone()), "{length}");
        }
        let image = Image::new(1, 1, vec![1, 2, 3]).unwrap();
        assert_eq!(
            write(&image, FullDisk),
            Err(PpmError::Io(io::ErrorKind::StorageFull))
        );
    }

    // spec: none - phase plan E0, 2.1: tools print errors for people; the
    // texts are ours.
    #[test]
    fn errors_say_what_is_wrong() {
        let text = |e: PpmError| e.to_string();
        assert_eq!(
            text(PpmError::NotP6),
            "not a binary PPM file: it does not begin with `P6`"
        );
        assert_eq!(text(PpmError::BadHeader), "malformed PPM header");
        assert_eq!(
            text(PpmError::Maxval(65535)),
            "maximum sample value 65535; only 255 is supported"
        );
        assert_eq!(text(PpmError::ZeroSize), "the width or the height is 0");
        assert_eq!(
            text(PpmError::TooLarge),
            "the image has more than 67108864 pixels"
        );
        assert_eq!(
            text(PpmError::Truncated),
            "the data ends before the image is complete"
        );
        assert_eq!(
            text(PpmError::DataLength {
                expected: 18,
                found: 17
            }),
            "17 bytes of samples, expected 18"
        );
        assert_eq!(
            text(PpmError::Io(io::ErrorKind::PermissionDenied)),
            "input or output failed: permission denied"
        );
    }

    // spec: none - phase plan E0, 4.6: "TSV and PPM round trips". An image
    // of generated size (1 to 6 pixels each way) and generated samples,
    // which include every byte that means something in a header (white
    // space, digits, `#`), is written and read: `read` gives the image
    // back, and `RowReader` gives its size and its rows, top row first.
    #[test]
    fn a_written_image_reads_back() {
        crate::prop::check(
            "ppm_round_trip",
            crate::prop::cases(),
            |source| {
                let width = 1 + source.size(5);
                let height = 1 + source.size(5);
                let data: Vec<u8> = (0..3 * width * height).map(|_| source.byte()).collect();
                (width, height, data)
            },
            |(width, height, data)| {
                let size = (
                    u32::try_from(*width).unwrap(),
                    u32::try_from(*height).unwrap(),
                );
                let image = Image::new(size.0, size.1, data.clone())
                    .map_err(|error| format!("new: {error}"))?;
                let mut bytes = Vec::new();
                write(&image, &mut bytes).map_err(|error| format!("write: {error}"))?;
                let back = read(bytes.as_slice()).map_err(|error| format!("read: {error}"))?;
                if back != image {
                    return Err(format!("read back as {back:?}"));
                }
                let mut reader =
                    RowReader::new(bytes.as_slice()).map_err(|error| format!("header: {error}"))?;
                if (reader.width(), reader.height()) != size {
                    return Err(format!("size {}x{}", reader.width(), reader.height()));
                }
                let rows = rows_of(&mut reader).map_err(|error| format!("rows: {error}"))?;
                let expected: Vec<Vec<u8>> = data.chunks(3 * width).map(<[u8]>::to_vec).collect();
                if rows != expected {
                    return Err(format!("rows {rows:?}"));
                }
                Ok(())
            },
        );
    }

    // spec: none - phase plan E2b, 4.11: the stand-in is drawn at 1,152 ppi,
    // where a page has more than `MAX_PIXELS` pixels. The limit of a reader
    // is the one it is given, and holds from both sides: 2^26 + 2^13 is
    // 8192 x 8193.
    #[test]
    fn a_reader_takes_the_limit_it_is_given() {
        let header = b"P6 8192 8193 255\n";
        let pixels = MAX_PIXELS + 8192;
        assert_eq!(
            RowReader::new(&header[..]).map(|r| r.height()),
            Err(PpmError::TooLarge)
        );
        assert_eq!(
            RowReader::with_limit(&header[..], pixels).map(|r| r.height()),
            Ok(8193)
        );
        assert_eq!(
            RowReader::with_limit(&header[..], pixels - 1).map(|r| r.height()),
            Err(PpmError::TooLarge)
        );
        assert_eq!(
            RowReader::with_limit(&b"P6 3 2 255\n"[..], 5).map(|r| r.height()),
            Err(PpmError::TooLarge)
        );
    }
}
