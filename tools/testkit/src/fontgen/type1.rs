//! Type 1 programs (Adobe Type 1 Font Format; pages as printed, those of the
//! file in parentheses): the two layers of encryption, and a font laid out as
//! the examples of section 2.3 and 2.4 (pp. 11 and 15 (17 and 21)).

/// The key of the part after `eexec` (p. 63 (69)).
pub const EEXEC: u16 = 55665;
/// The key of a charstring (p. 64 (70)).
pub const CHARSTRING: u16 = 4330;

/// Encrypts `plain` (p. 62 (68)). The random bytes are part of it.
pub fn encrypt(plain: &[u8], key: u16) -> Vec<u8> {
    let mut key = u32::from(key);
    plain
        .iter()
        .map(|&plain| {
            let cipher = plain ^ (key >> 8) as u8;
            key = ((u32::from(cipher) + key) * 52845 + 22719) % 65536;
            cipher
        })
        .collect()
}

/// A charstring with `random` zeros before it, encrypted.
pub fn charstring(plain: &[u8], random: usize) -> Vec<u8> {
    encrypt(&[&vec![0; random], plain].concat(), CHARSTRING)
}

/// `before`, the length of `data`, `RD`, one blank, `data`, and `after`.
pub fn entry(before: &str, data: &[u8], after: &str) -> Vec<u8> {
    let head = format!("{before} {} RD ", data.len());
    [head.as_bytes(), data, after.as_bytes(), b"\n"].concat()
}

/// `data` as hexadecimal digits in lines of `width` ended by `end`.
pub fn hexadecimal(data: &[u8], width: usize, end: &str) -> Vec<u8> {
    let digits: Vec<u8> = data
        .iter()
        .flat_map(|byte| format!("{byte:02x}").into_bytes())
        .collect();
    let lines = digits.chunks(width);
    lines
        .flat_map(|line| [line, end.as_bytes()].concat())
        .collect()
}

/// The encrypted part of a program: `plain` behind four bytes that make it
/// begin with no white space and no hexadecimal digit (p. 64 (70)).
pub fn eexec(plain: &[u8]) -> Vec<u8> {
    // The first is 00 ^ D9 = D9.
    encrypt(&[&[0; 4], plain].concat(), EEXEC)
}

/// The 512 zeros and `cleartomark` after it (p. 14 (20)).
pub fn trailer() -> Vec<u8> {
    [
        [&[b'0'; 64][..], b"\n"].concat().repeat(8),
        b"cleartomark\n".to_vec(),
    ]
    .concat()
}

/// A font. Its parts are text, so that a test can put others in their place.
#[derive(Debug, Clone)]
pub struct Type1 {
    /// The value of FontMatrix.
    pub matrix: String,
    /// The codes with a name. Without any the font has StandardEncoding.
    pub encoding: Vec<(u8, String)>,
    /// Entries of Private before `Subrs`.
    pub private: String,
    /// The value of lenIV; `None` leaves the entry out, which means 4.
    pub random: Option<usize>,
    /// The subroutines, not encrypted. Without any there is no `Subrs`.
    pub subrs: Vec<Vec<u8>>,
    /// The name of each glyph and its charstring, not encrypted.
    pub glyphs: Vec<(String, Vec<u8>)>,
}

impl Default for Type1 {
    fn default() -> Self {
        Self {
            matrix: "[0.001 0 0 0.001 0 0]".into(),
            encoding: Vec::new(),
            private: "/BlueValues [] def\n/MinFeature {16 16} def\n/password 5839 def\n".into(),
            random: None,
            subrs: Vec::new(),
            glyphs: Vec::new(),
        }
    }
}

impl Type1 {
    /// The clear text, `eexec` and the line feed after it included.
    pub fn head(&self) -> Vec<u8> {
        let mut encoding = "StandardEncoding def".to_owned();
        if !self.encoding.is_empty() {
            encoding = "256 array\n0 1 255 {1 index exch /.notdef put } for\n".into();
            for (code, name) in &self.encoding {
                encoding += &format!("dup {code} /{name} put\n");
            }
            encoding += "readonly def";
        }
        format!(
            "%!FontType1-1.0: Test 001.000\n11 dict begin\n/FontInfo 8 dict dup begin\n\
             /version (001.000) readonly def\n/isFixedPitch false def\nend readonly def\n\
             /FontName /Test def\n/PaintType 0 def\n/FontType 1 def\n\
             /FontMatrix {} readonly def\n/Encoding {encoding}\n\
             /FontBBox {{0 0 1000 1000}} readonly def\n/UniqueID 4000000 def\n\
             currentdict end\ncurrentfile eexec\n",
            self.matrix
        )
        .into_bytes()
    }

    /// The part to be encrypted.
    pub fn body(&self) -> Vec<u8> {
        let random = self.random.unwrap_or(4);
        let mut out = format!(
            "dup /Private 8 dict dup begin\n\
             /RD {{string currentfile exch readstring pop}} executeonly def\n\
             /ND {{noaccess def}} executeonly def\n/NP {{noaccess put}} executeonly def\n{}",
            self.private
        )
        .into_bytes();
        if let Some(random) = self.random {
            out.extend(format!("/lenIV {random} def\n").bytes());
        }
        if !self.subrs.is_empty() {
            out.extend(format!("/Subrs {} array\n", self.subrs.len()).bytes());
            for (number, plain) in self.subrs.iter().enumerate() {
                let data = charstring(plain, random);
                out.extend(entry(&format!("dup {number}"), &data, " NP"));
            }
            out.extend(b"ND\n");
        }
        let count = self.glyphs.len();
        out.extend(format!("2 index /CharStrings {count} dict dup begin\n").bytes());
        for (name, plain) in &self.glyphs {
            let data = charstring(plain, random);
            out.extend(entry(&format!("/{name}"), &data, " ND"));
        }
        out.extend(
            b"end\nend\nreadonly put\nnoaccess put\ndup /FontName get exch definefont pop\n\
              mark currentfile closefile\n",
        );
        out
    }

    /// The program in the binary form.
    pub fn write(&self) -> Vec<u8> {
        [self.head(), eexec(&self.body()), trailer()].concat()
    }
}

#[cfg(test)]
mod tests {
    use super::{
        CHARSTRING, EEXEC, Type1, charstring, eexec, encrypt, entry, hexadecimal, trailer,
    };

    fn bytes(digits: &str) -> Vec<u8> {
        (0..digits.len())
            .step_by(2)
            .map(|at| u8::from_str_radix(&digits[at..at + 2], 16).unwrap())
            .collect()
    }

    // spec: none - phase plan E2b, 4.2: the font writer is held against bytes
    // it did not make, the charstring of the Type 1 book, 7.3, pp. 64-65 (70
    // and 71), before and after encryption, and the first bytes of case T11.
    #[test]
    fn the_example_of_the_book_is_encrypted_as_printed() {
        let plain = "BDF9B40D8BEF038BEF01F8ECEF018B16F9\
                     5006EF07FCEC06F88807F8EC06EF07FD5006090E";
        let cipher = "10BF31704FAB5B1F03F9B68B1F39A66521B1841F14\
                      81697F8E12B7F7DDD6E3D7248D965B1CD45E2114";
        assert_eq!(charstring(&bytes(plain), 4), bytes(cipher));
        assert_eq!(encrypt(&[0], EEXEC), [0xD9]);
        assert_eq!(encrypt(&[0], CHARSTRING), [0x10]);
    }

    // spec: none - the same: the layout of the examples on pp. 11 and 15 (17
    // and 21), typed in from there, with the keys this writer does not have
    // left out.
    #[test]
    fn a_font_is_laid_out_as_in_the_book() {
        let font = Type1 {
            encoding: vec![(32, "space".into()), (254, "bracerightbt".into())],
            private: "/BlueValues [-17 0 487 500 673 685] def\n".into(),
            random: Some(0),
            subrs: vec![vec![11]],
            glyphs: vec![(".notdef".into(), vec![14])],
            ..Type1::default()
        };
        let head = String::from_utf8(font.head()).unwrap();
        for line in [
            "/FontName /Test def\n/PaintType 0 def\n/FontType 1 def\n",
            "\n/FontMatrix [0.001 0 0 0.001 0 0] readonly def\n/Encoding 256 array\n\
             0 1 255 {1 index exch /.notdef put } for\ndup 32 /space put\n\
             dup 254 /bracerightbt put\nreadonly def\n/FontBBox {",
        ] {
            assert!(head.contains(line), "{head}");
        }
        assert!(head.starts_with("%!FontType1-1.0: "));
        assert!(head.ends_with("\ncurrentdict end\ncurrentfile eexec\n"));
        // 0B ^ 10 = 1B and 0E ^ 10 = 1E.
        let body = "dup /Private 8 dict dup begin\n\
             /RD {string currentfile exch readstring pop} executeonly def\n\
             /ND {noaccess def} executeonly def\n/NP {noaccess put} executeonly def\n\
             /BlueValues [-17 0 487 500 673 685] def\n/lenIV 0 def\n\
             /Subrs 1 array\ndup 0 1 RD \x1B NP\nND\n\
             2 index /CharStrings 1 dict dup begin\n/.notdef 1 RD \x1E ND\n\
             end\nend\nreadonly put\nnoaccess put\n\
             dup /FontName get exch definefont pop\nmark currentfile closefile\n";
        assert_eq!(String::from_utf8(font.body()).unwrap(), body);
        let parts = [font.head(), eexec(body.as_bytes()), trailer()];
        assert_eq!(font.write(), parts.concat());
        assert_eq!(trailer().iter().filter(|&&byte| byte == b'0').count(), 512);
        assert!(trailer().ends_with(b"\ncleartomark\n"));
    }

    // spec: none - the same: one font without an encoding of its own, one
    // entry, and two lines of digits.
    #[test]
    fn the_small_parts_are_written() {
        let head = String::from_utf8(Type1::default().head()).unwrap();
        assert!(head.contains("\n/Encoding StandardEncoding def\n"));
        assert_eq!(entry("/A", b"xy", " ND"), b"/A 2 RD xy ND\n");
        assert_eq!(
            hexadecimal(&[0x05, 0xf3, 0xac], 4, "\r\n"),
            b"05f3\r\nac\r\n"
        );
    }
}
