//! A reader for the part of TOML that `Cargo.lock` and Cargo manifests are
//! written in. Phase plan E0, 2.1 and 7.1: the dependency gate reads the
//! lock file and the manifests with code of our own.
//!
// source: TOML v1.0.0 (https://toml.io/en/v1.0.0), sections "Comment",
// "Key/Value Pair", "Keys", "String", "Integer", "Boolean", "Array",
// "Table", "Inline Table" and "Array of Tables". The grammar is taken from
// that text; nothing here is derived from another implementation.
//!
//! What is read: comments, bare and quoted keys, dotted keys, basic and
//! literal strings in their one-line and multi-line forms, decimal
//! integers, booleans, arrays, inline tables, tables and arrays of tables.
//! Any other value that is one bare word (a float, a date, a hexadecimal
//! number) is kept as [`Value::Other`] with its text, so that a manifest
//! that holds one can still be read; no check looks into such a value.
//!
//! The input is untrusted. Every fault is a [`TomlError`] with its line;
//! nesting is limited to [`MAX_DEPTH`] and the text to [`MAX_TEXT`] bytes,
//! so no input makes the reader recurse or allocate without bound.

use std::collections::HashMap;
use std::fmt;

/// The longest text that is read, in bytes.
pub const MAX_TEXT: usize = 4 << 20;
/// The deepest nesting of arrays and inline tables, and the most segments a
/// key may have.
pub const MAX_DEPTH: usize = 16;

/// A value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    /// A string of any of the four forms, with its escapes resolved.
    String(String),
    /// A decimal integer.
    Integer(i64),
    /// `true` or `false`.
    Boolean(bool),
    /// Any other bare word, as written.
    Other(String),
    /// An array, also an array of tables.
    Array(Vec<Value>),
    /// A table of any form.
    Table(Table),
}

impl Value {
    /// The string, if the value is one.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::String(text) => Some(text),
            _ => None,
        }
    }

    /// The boolean, if the value is one.
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Value::Boolean(value) => Some(*value),
            _ => None,
        }
    }

    /// The table, if the value is one.
    pub fn as_table(&self) -> Option<&Table> {
        match self {
            Value::Table(table) => Some(table),
            _ => None,
        }
    }

    /// The elements, if the value is an array.
    pub fn as_array(&self) -> Option<&[Value]> {
        match self {
            Value::Array(values) => Some(values),
            _ => None,
        }
    }
}

/// How a table came to be, which decides what may still be added to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Origin {
    /// Named only as the parent in a header such as `[a.b]`.
    Implicit,
    /// Opened by its own header, `[a]` or `[[a]]`.
    Header,
    /// Made by a dotted key, `a.b = 1`.
    Dotted,
    /// Written as `{ ... }`.
    Inline,
}

/// One key of a table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// The key, unquoted.
    pub key: String,
    /// The 1-based line the key stands on.
    pub line: usize,
    /// Its value.
    pub value: Value,
}

/// A table: its keys in the order written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Table {
    /// The 1-based line of the header or of the opening brace; 0 for the
    /// root table and for a table no line of its own opens.
    pub line: usize,
    /// The keys, in the order written.
    pub entries: Vec<Entry>,
    origin: Origin,
    /// Where each key stands in `entries`, so that a table of many keys is
    /// built in linear time. Only looked up, never iterated.
    index: HashMap<String, usize>,
}

impl Table {
    fn new(line: usize, origin: Origin) -> Table {
        Table {
            line,
            entries: Vec::new(),
            origin,
            index: HashMap::new(),
        }
    }

    fn position(&self, key: &str) -> Option<usize> {
        self.index.get(key).copied()
    }

    /// Appends a key that is not there yet and returns its position.
    fn add(&mut self, key: String, line: usize, value: Value) -> usize {
        let at = self.entries.len();
        self.index.insert(key.clone(), at);
        self.entries.push(Entry { key, line, value });
        at
    }

    /// The entry of `key`.
    pub fn entry(&self, key: &str) -> Option<&Entry> {
        self.entries.get(self.position(key)?)
    }

    /// The value of `key`.
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.entry(key).map(|entry| &entry.value)
    }

    /// The table that is the value of `key`.
    pub fn table(&self, key: &str) -> Option<&Table> {
        self.get(key).and_then(Value::as_table)
    }
}

/// What is wrong with a text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TomlErrorKind {
    /// The text is longer than [`MAX_TEXT`].
    TooLarge,
    /// Arrays and inline tables are nested deeper than [`MAX_DEPTH`], or a
    /// key has more segments.
    TooDeep,
    /// The text ends inside a string, an array, an inline table or a line.
    UnexpectedEnd,
    /// A character stands where the grammar allows none; the text says what
    /// was expected.
    Unexpected(&'static str),
    /// An escape sequence that TOML does not define, or one that names no
    /// character.
    BadEscape,
    /// A control character in a string or a comment.
    ControlCharacter,
    /// A key is given twice in one table.
    DuplicateKey(String),
    /// A table is opened twice, or a header names something that is not a
    /// table.
    DuplicateTable(String),
    /// A key is used as a table in one place and as another value, or as a
    /// table that is closed, in another.
    KeyConflict(String),
}

/// A fault in a text and the line it is on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TomlError {
    /// The 1-based line.
    pub line: usize,
    /// What is wrong.
    pub kind: TomlErrorKind,
}

impl fmt::Display for TomlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}: ", self.line)?;
        match &self.kind {
            TomlErrorKind::TooLarge => write!(f, "more than {MAX_TEXT} bytes"),
            TomlErrorKind::TooDeep => write!(f, "nested deeper than {MAX_DEPTH}"),
            TomlErrorKind::UnexpectedEnd => write!(f, "the text ends too early"),
            TomlErrorKind::Unexpected(expected) => write!(f, "expected {expected}"),
            TomlErrorKind::BadEscape => write!(f, "unknown escape sequence"),
            TomlErrorKind::ControlCharacter => write!(f, "control character"),
            TomlErrorKind::DuplicateKey(key) => write!(f, "the key {key:?} is given twice"),
            TomlErrorKind::DuplicateTable(key) => write!(f, "the table {key:?} is opened twice"),
            TomlErrorKind::KeyConflict(key) => {
                write!(f, "the key {key:?} cannot be extended here")
            }
        }
    }
}

impl std::error::Error for TomlError {}

/// Reads `text`.
///
/// # Errors
///
/// The first fault, with its line. Nothing is returned for a text that has
/// one, so a caller cannot act on half a file.
pub fn parse(text: &str) -> Result<Table, TomlError> {
    if text.len() > MAX_TEXT {
        return Err(TomlError {
            line: 1,
            kind: TomlErrorKind::TooLarge,
        });
    }
    let mut reader = Reader {
        bytes: text.as_bytes(),
        at: 0,
        line: 1,
    };
    let mut root = Table::new(0, Origin::Header);
    let mut current: Vec<String> = Vec::new();
    loop {
        reader.skip_blank();
        match reader.peek() {
            None => return Ok(root),
            Some(b'\n' | b'\r' | b'#') => {}
            Some(b'[') => {
                let line = reader.line;
                reader.at += 1;
                let array = reader.peek() == Some(b'[');
                if array {
                    reader.at += 1;
                }
                let path = reader.key_path()?;
                reader.expect(b']', "`]`")?;
                if array {
                    reader.expect(b']', "`]]`")?;
                }
                open(&mut root, &path, line, array)?;
                current = path;
            }
            Some(_) => {
                let line = reader.line;
                let (path, value) = reader.pair_at(0)?;
                let table = resolve(&mut root, &current).ok_or_else(|| TomlError {
                    line,
                    kind: TomlErrorKind::KeyConflict(current.join(".")),
                })?;
                insert(table, &path, line, value)?;
            }
        }
        reader.end_of_line()?;
    }
}

/// The table a header path names, after [`open`] has made it.
fn resolve<'t>(root: &'t mut Table, path: &[String]) -> Option<&'t mut Table> {
    let mut table = root;
    for key in path {
        let at = table.position(key)?;
        table = match &mut table.entries.get_mut(at)?.value {
            Value::Table(table) => table,
            Value::Array(values) => match values.last_mut()? {
                Value::Table(table) => table,
                _ => return None,
            },
            _ => return None,
        };
    }
    Some(table)
}

/// Opens the table of the header `[path]`, or appends one for `[[path]]`.
fn open(root: &mut Table, path: &[String], line: usize, array: bool) -> Result<(), TomlError> {
    let Some((last, parents)) = path.split_last() else {
        return Ok(());
    };
    let mut table = root;
    for key in parents {
        table = parent(table, key, line)?;
    }
    let duplicate = || TomlError {
        line,
        kind: TomlErrorKind::DuplicateTable(last.clone()),
    };
    let Some(at) = table.position(last) else {
        let opened = Value::Table(Table::new(line, Origin::Header));
        let value = if array {
            Value::Array(vec![opened])
        } else {
            opened
        };
        table.add(last.clone(), line, value);
        return Ok(());
    };
    match table.entries.get_mut(at).map(|entry| &mut entry.value) {
        Some(Value::Table(found)) if !array && found.origin == Origin::Implicit => {
            found.origin = Origin::Header;
            found.line = line;
            Ok(())
        }
        Some(Value::Array(values)) if array && is_array_of_tables(values) => {
            values.push(Value::Table(Table::new(line, Origin::Header)));
            Ok(())
        }
        _ => Err(duplicate()),
    }
}

/// Whether headers made the array: its last element is then a table that a
/// `[[...]]` header opened. An array written as a value never is.
fn is_array_of_tables(values: &[Value]) -> bool {
    matches!(values.last(), Some(Value::Table(table)) if table.origin == Origin::Header)
}

/// One step of a header path that is not its last: the table `key` names,
/// made if it is not there. TOML v1.0.0, "Table": a parent need not be
/// written; "Array of Tables": the path leads into the last element.
fn parent<'t>(table: &'t mut Table, key: &str, line: usize) -> Result<&'t mut Table, TomlError> {
    let at = match table.position(key) {
        Some(at) => at,
        None => table.add(
            key.to_string(),
            line,
            Value::Table(Table::new(0, Origin::Implicit)),
        ),
    };
    let conflict = TomlError {
        line,
        kind: TomlErrorKind::KeyConflict(key.to_string()),
    };
    match table.entries.get_mut(at).map(|entry| &mut entry.value) {
        Some(Value::Table(found)) if found.origin != Origin::Inline => Ok(found),
        Some(Value::Array(values)) if is_array_of_tables(values) => match values.last_mut() {
            Some(Value::Table(found)) => Ok(found),
            _ => Err(conflict),
        },
        _ => Err(conflict),
    }
}

/// Sets `path = value` in `table`. TOML v1.0.0, "Keys": a dotted key makes
/// the tables before its last segment, and may extend only tables that
/// dotted keys made.
fn insert(table: &mut Table, path: &[String], line: usize, value: Value) -> Result<(), TomlError> {
    let Some((last, parents)) = path.split_last() else {
        return Ok(());
    };
    let mut table = table;
    for key in parents {
        let at = match table.position(key) {
            Some(at) => at,
            None => table.add(
                key.clone(),
                line,
                Value::Table(Table::new(0, Origin::Dotted)),
            ),
        };
        table = match table.entries.get_mut(at).map(|entry| &mut entry.value) {
            Some(Value::Table(found)) if found.origin == Origin::Dotted => found,
            _ => {
                return Err(TomlError {
                    line,
                    kind: TomlErrorKind::KeyConflict(key.clone()),
                });
            }
        };
    }
    if table.position(last).is_some() {
        return Err(TomlError {
            line,
            kind: TomlErrorKind::DuplicateKey(last.clone()),
        });
    }
    table.add(last.clone(), line, value);
    Ok(())
}

/// The position in the text and the line it is on.
struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
    line: usize,
}

/// Whether a byte is a control character that no string or comment may
/// hold. TOML v1.0.0, "Comment" and "String": U+0000 to U+0008, U+000A to
/// U+001F and U+007F; the tab is allowed.
fn is_control(byte: u8) -> bool {
    (byte < 0x20 && byte != b'\t') || byte == 0x7f
}

impl Reader<'_> {
    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.at).copied()
    }

    fn peek_at(&self, offset: usize) -> Option<u8> {
        self.bytes.get(self.at.saturating_add(offset)).copied()
    }

    fn starts_with(&self, prefix: &[u8]) -> bool {
        self.bytes
            .get(self.at..)
            .is_some_and(|rest| rest.starts_with(prefix))
    }

    fn error(&self, kind: TomlErrorKind) -> TomlError {
        TomlError {
            line: self.line,
            kind,
        }
    }

    /// The error for a byte that may not stand here: the end of the text if
    /// there is none.
    fn unexpected(&self, expected: &'static str) -> TomlError {
        match self.peek() {
            None => self.error(TomlErrorKind::UnexpectedEnd),
            Some(_) => self.error(TomlErrorKind::Unexpected(expected)),
        }
    }

    fn expect(&mut self, byte: u8, expected: &'static str) -> Result<(), TomlError> {
        if self.peek() == Some(byte) {
            self.at += 1;
            Ok(())
        } else {
            Err(self.unexpected(expected))
        }
    }

    /// Skips spaces and tabs.
    fn skip_blank(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t')) {
            self.at += 1;
        }
    }

    /// Takes a line end if one stands here.
    fn newline(&mut self) -> bool {
        let length = match (self.peek(), self.peek_at(1)) {
            (Some(b'\n'), _) => 1,
            (Some(b'\r'), Some(b'\n')) => 2,
            _ => return false,
        };
        self.at += length;
        self.line += 1;
        true
    }

    /// Skips a comment, up to its line end.
    fn comment(&mut self) -> Result<(), TomlError> {
        if self.peek() != Some(b'#') {
            return Ok(());
        }
        loop {
            match self.peek() {
                None | Some(b'\n') => return Ok(()),
                Some(b'\r') if self.peek_at(1) == Some(b'\n') => return Ok(()),
                Some(byte) if is_control(byte) => {
                    return Err(self.error(TomlErrorKind::ControlCharacter));
                }
                Some(_) => self.at += 1,
            }
        }
    }

    /// What must follow a header or a pair: blanks, a comment, and the end
    /// of the line or of the text.
    fn end_of_line(&mut self) -> Result<(), TomlError> {
        self.skip_blank();
        self.comment()?;
        if self.peek().is_none() || self.newline() {
            Ok(())
        } else {
            Err(self.error(TomlErrorKind::Unexpected("the end of the line")))
        }
    }

    /// Skips blanks, comments and line ends, as an array allows between its
    /// parts.
    fn skip_lines(&mut self) -> Result<(), TomlError> {
        loop {
            self.skip_blank();
            self.comment()?;
            if !self.newline() {
                return Ok(());
            }
        }
    }

    /// One segment of a key.
    fn key(&mut self) -> Result<String, TomlError> {
        match self.peek() {
            Some(b'"') => {
                self.at += 1;
                self.basic(false)
            }
            Some(b'\'') => {
                self.at += 1;
                self.literal(false)
            }
            _ => {
                let start = self.at;
                while matches!(self.peek(), Some(byte) if byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
                {
                    self.at += 1;
                }
                if self.at == start {
                    return Err(self.unexpected("a key"));
                }
                self.text(start)
            }
        }
    }

    /// The text from `start` to here.
    fn text(&self, start: usize) -> Result<String, TomlError> {
        let bytes = self.bytes.get(start..self.at).unwrap_or_default();
        self.string(bytes.to_vec())
    }

    fn string(&self, bytes: Vec<u8>) -> Result<String, TomlError> {
        String::from_utf8(bytes)
            .map_err(|_| self.error(TomlErrorKind::Unexpected("a whole character")))
    }

    /// A key of one or more segments, with the blanks around it.
    fn key_path(&mut self) -> Result<Vec<String>, TomlError> {
        let mut path = Vec::new();
        loop {
            self.skip_blank();
            if path.len() == MAX_DEPTH {
                return Err(self.error(TomlErrorKind::TooDeep));
            }
            path.push(self.key()?);
            self.skip_blank();
            if self.peek() != Some(b'.') {
                return Ok(path);
            }
            self.at += 1;
        }
    }

    /// `key = value`.
    fn pair_at(&mut self, depth: usize) -> Result<(Vec<String>, Value), TomlError> {
        let path = self.key_path()?;
        self.expect(b'=', "`=` or `.`")?;
        self.skip_blank();
        let value = self.value(depth)?;
        Ok((path, value))
    }

    fn value(&mut self, depth: usize) -> Result<Value, TomlError> {
        match self.peek() {
            Some(b'"') if self.starts_with(b"\"\"\"") => {
                self.at += 3;
                self.basic(true).map(Value::String)
            }
            Some(b'"') => {
                self.at += 1;
                self.basic(false).map(Value::String)
            }
            Some(b'\'') if self.starts_with(b"'''") => {
                self.at += 3;
                self.literal(true).map(Value::String)
            }
            Some(b'\'') => {
                self.at += 1;
                self.literal(false).map(Value::String)
            }
            Some(b'[') => self.array(depth),
            Some(b'{') => self.inline_table(depth),
            _ => self.word(),
        }
    }

    /// A bare word: a boolean, an integer, or anything else kept as text.
    fn word(&mut self) -> Result<Value, TomlError> {
        let start = self.at;
        while matches!(self.peek(), Some(byte) if byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'-' | b'_' | b'.' | b':'))
        {
            self.at += 1;
        }
        if self.at == start {
            return Err(self.unexpected("a value"));
        }
        let word = self.text(start)?;
        Ok(match word.as_str() {
            "true" => Value::Boolean(true),
            "false" => Value::Boolean(false),
            _ => match integer(&word) {
                Some(number) => Value::Integer(number),
                None => Value::Other(word),
            },
        })
    }

    fn array(&mut self, depth: usize) -> Result<Value, TomlError> {
        // mutant-equivalent: (`==`) the depth starts at 0 and grows by one
        // per level, so it meets the limit before it could pass it.
        if depth >= MAX_DEPTH {
            return Err(self.error(TomlErrorKind::TooDeep));
        }
        self.at += 1;
        let mut values = Vec::new();
        loop {
            self.skip_lines()?;
            if self.peek() == Some(b']') {
                break;
            }
            values.push(self.value(depth + 1)?);
            self.skip_lines()?;
            if self.peek() == Some(b',') {
                self.at += 1;
            } else if self.peek() != Some(b']') {
                return Err(self.unexpected("`,` or `]`"));
            }
        }
        self.at += 1;
        Ok(Value::Array(values))
    }

    fn inline_table(&mut self, depth: usize) -> Result<Value, TomlError> {
        // mutant-equivalent: (`==`) the depth starts at 0 and grows by one
        // per level, so it meets the limit before it could pass it.
        if depth >= MAX_DEPTH {
            return Err(self.error(TomlErrorKind::TooDeep));
        }
        let line = self.line;
        self.at += 1;
        let mut table = Table::new(line, Origin::Inline);
        self.skip_blank();
        if self.peek() == Some(b'}') {
            self.at += 1;
            return Ok(Value::Table(table));
        }
        loop {
            let (path, value) = self.pair_at(depth + 1)?;
            insert(&mut table, &path, line, value)?;
            self.skip_blank();
            match self.peek() {
                Some(b',') => self.at += 1,
                Some(b'}') => break,
                _ => return Err(self.unexpected("`,` or `}`")),
            }
        }
        self.at += 1;
        Ok(Value::Table(table))
    }

    /// How many of `quote` stand here in a row.
    fn run(&self, quote: u8) -> usize {
        // mutant-equivalent: (0 with 1) the only caller stands on a quote,
        // so the first byte is counted either way.
        let mut length = 0;
        while self.peek_at(length) == Some(quote) {
            length += 1;
        }
        length
    }

    /// Handles a quote inside a multi-line string: `Ok(true)` when it
    /// closes the string. TOML v1.0.0, "String": one or two quotes may
    /// stand anywhere inside, so a run of three to five ends the string and
    /// what exceeds three belongs to it.
    fn quotes(&mut self, quote: u8, out: &mut Vec<u8>) -> Result<bool, TomlError> {
        let run = self.run(quote);
        if run > 5 {
            return Err(self.error(TomlErrorKind::Unexpected(
                "at most two quotes before the closing delimiter",
            )));
        }
        self.at += run;
        let closes = run >= 3;
        let kept = if closes { run - 3 } else { run };
        out.extend(std::iter::repeat_n(quote, kept));
        Ok(closes)
    }

    /// A basic string, after its opening delimiter.
    fn basic(&mut self, multi_line: bool) -> Result<String, TomlError> {
        let mut out = Vec::new();
        if multi_line {
            self.newline();
        }
        loop {
            match self.peek() {
                None => return Err(self.error(TomlErrorKind::UnexpectedEnd)),
                Some(b'"') if multi_line => {
                    if self.quotes(b'"', &mut out)? {
                        break;
                    }
                }
                Some(b'"') => {
                    self.at += 1;
                    break;
                }
                Some(b'\\') => {
                    self.at += 1;
                    if !(multi_line && self.line_ending_backslash()) {
                        self.escape(&mut out)?;
                    }
                }
                Some(_) => self.plain(multi_line, &mut out)?,
            }
        }
        self.string(out)
    }

    /// A literal string, after its opening delimiter.
    fn literal(&mut self, multi_line: bool) -> Result<String, TomlError> {
        let mut out = Vec::new();
        if multi_line {
            self.newline();
        }
        loop {
            match self.peek() {
                None => return Err(self.error(TomlErrorKind::UnexpectedEnd)),
                Some(b'\'') if multi_line => {
                    if self.quotes(b'\'', &mut out)? {
                        break;
                    }
                }
                Some(b'\'') => {
                    self.at += 1;
                    break;
                }
                Some(_) => self.plain(multi_line, &mut out)?,
            }
        }
        self.string(out)
    }

    /// One byte of a string that is neither a delimiter nor an escape.
    fn plain(&mut self, multi_line: bool, out: &mut Vec<u8>) -> Result<(), TomlError> {
        let start = self.at;
        if self.newline() {
            if !multi_line {
                self.line -= 1;
                return Err(self.error(TomlErrorKind::Unexpected("the closing quote")));
            }
            out.extend(self.bytes.get(start..self.at).unwrap_or_default());
            return Ok(());
        }
        match self.peek() {
            Some(byte) if is_control(byte) => Err(self.error(TomlErrorKind::ControlCharacter)),
            Some(byte) => {
                out.push(byte);
                self.at += 1;
                Ok(())
            }
            None => Err(self.error(TomlErrorKind::UnexpectedEnd)),
        }
    }

    /// After a backslash in a multi-line basic string: if only blanks
    /// follow up to the line end, skips them and all blanks and line ends
    /// after them. TOML v1.0.0, "String", the line ending backslash.
    fn line_ending_backslash(&mut self) -> bool {
        let start = self.at;
        self.skip_blank();
        if !self.newline() {
            self.at = start;
            return false;
        }
        loop {
            self.skip_blank();
            if !self.newline() {
                return true;
            }
        }
    }

    /// An escape sequence, after its backslash.
    fn escape(&mut self, out: &mut Vec<u8>) -> Result<(), TomlError> {
        let Some(byte) = self.peek() else {
            return Err(self.error(TomlErrorKind::UnexpectedEnd));
        };
        self.at += 1;
        let character = match byte {
            b'b' => '\u{8}',
            b't' => '\t',
            b'n' => '\n',
            b'f' => '\u{c}',
            b'r' => '\r',
            b'"' => '"',
            b'\\' => '\\',
            b'u' => self.scalar(4)?,
            b'U' => self.scalar(8)?,
            _ => return Err(self.error(TomlErrorKind::BadEscape)),
        };
        // mutant-equivalent: (0 with 1) `encode_utf8` overwrites every byte
        // it returns.
        let mut buffer = [0; 4];
        out.extend(character.encode_utf8(&mut buffer).as_bytes());
        Ok(())
    }

    /// The character that `digits` hexadecimal digits name.
    fn scalar(&mut self, digits: usize) -> Result<char, TomlError> {
        let mut code: u32 = 0;
        for _ in 0..digits {
            let Some(byte) = self.peek() else {
                return Err(self.error(TomlErrorKind::UnexpectedEnd));
            };
            let Some(digit) = char::from(byte).to_digit(16) else {
                return Err(self.error(TomlErrorKind::BadEscape));
            };
            // mutant-equivalent: (`|` with `^`) the low four bits of the
            // shifted code are 0, so both give the same.
            code = code << 4 | digit;
            self.at += 1;
        }
        char::from_u32(code).ok_or_else(|| self.error(TomlErrorKind::BadEscape))
    }
}

/// The value of a decimal integer. TOML v1.0.0, "Integer": an optional
/// sign, digits, underscores only between digits, no leading zero. `None`
/// for any other word, also for a number outside 64 bits.
fn integer(word: &str) -> Option<i64> {
    // What is not digits and underscores, also an empty word or a second
    // sign, the parse below refuses.
    let digits = word.strip_prefix(['+', '-']).unwrap_or(word);
    let well_formed = !digits.starts_with('_')
        && !digits.ends_with('_')
        && !digits.contains("__")
        && (digits == "0" || !digits.starts_with('0'));
    if !well_formed {
        return None;
    }
    word.replace('_', "").parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A table in one line, without line numbers: `{a=1,b={c="x"}}`.
    fn dump_table(table: &Table) -> String {
        let entries: Vec<String> = table
            .entries
            .iter()
            .map(|entry| format!("{}={}", entry.key, dump(&entry.value)))
            .collect();
        format!("{{{}}}", entries.join(","))
    }

    fn dump(value: &Value) -> String {
        match value {
            Value::String(text) => format!("{text:?}"),
            Value::Integer(number) => number.to_string(),
            Value::Boolean(value) => value.to_string(),
            Value::Other(text) => format!("<{text}>"),
            Value::Array(values) => {
                let parts: Vec<String> = values.iter().map(dump).collect();
                format!("[{}]", parts.join(","))
            }
            Value::Table(table) => dump_table(table),
        }
    }

    fn read(text: &str) -> String {
        match parse(text) {
            Ok(table) => dump_table(&table),
            Err(error) => format!("error {error}"),
        }
    }

    fn kind(text: &str) -> (usize, TomlErrorKind) {
        let error = parse(text).expect_err(text);
        (error.line, error.kind)
    }

    // spec: none - TOML v1.0.0, "Key/Value Pair", "Comment", "Boolean",
    // "Integer": a key, `=`, a value, one pair per line; `#` begins a
    // comment that runs to the end of the line.
    #[test]
    fn pairs_comments_integers_and_booleans_are_read() {
        assert_eq!(read(""), "{}");
        assert_eq!(read("\n# only a comment\n\n"), "{}");
        assert_eq!(
            read("a = 1 # one\nb=true\n  c\t=\tfalse\nd = -17\ne = +1_000\nf = 0"),
            "{a=1,b=true,c=false,d=-17,e=1000,f=0}"
        );
        assert_eq!(read("a = 1\r\nb = 2\r\n"), "{a=1,b=2}");
        assert_eq!(
            read("a = 9223372036854775807\nb = -9223372036854775808"),
            "{a=9223372036854775807,b=-9223372036854775808}"
        );
    }

    // spec: none - TOML v1.0.0, "Float", "Offset Date-Time", "Integer": the
    // forms this reader does not interpret are kept as written, so that a
    // manifest holding one can be read; a number too large for 64 bits is
    // kept in the same way and never wraps.
    #[test]
    fn other_bare_words_are_kept_as_written() {
        assert_eq!(
            read("a = 1.5\nb = 1979-05-27T07:32:00Z\nc = 0xff\nd = inf\ne = 9223372036854775808"),
            "{a=<1.5>,b=<1979-05-27T07:32:00Z>,c=<0xff>,d=<inf>,e=<9223372036854775808>}"
        );
    }

    // spec: none - TOML v1.0.0, "String": basic strings with the escapes
    // `\b \t \n \f \r \" \\ \uXXXX \UXXXXXXXX`; literal strings without
    // escapes.
    #[test]
    fn one_line_strings_are_read_with_their_escapes() {
        assert_eq!(read(r#"a = "x y""#), r#"{a="x y"}"#);
        assert_eq!(read(r#"a = """#), r#"{a=""}"#);
        assert_eq!(
            read(r#"a = "q\"b\\t\tn\nr\rf\fb\bu\u00e9U\U0001F600""#),
            "{a=\"q\\\"b\\\\t\\tn\\nr\\rf\\u{c}b\\u{8}u\u{e9}U\u{1F600}\"}"
        );
        assert_eq!(read(r"a = 'C:\dir\n'"), r#"{a="C:\\dir\\n"}"#);
        assert_eq!(
            read("a = '#no comment' # comment"),
            r##"{a="#no comment"}"##
        );
        assert_eq!(read("a = \"tab\there\""), "{a=\"tab\\there\"}");
    }

    // spec: none - TOML v1.0.0, "String": multi-line basic and literal
    // strings; a newline directly after the opening delimiter is trimmed; a
    // backslash at the end of a line trims the whitespace that follows; one
    // or two quotation marks may stand inside, also directly before the
    // closing delimiter.
    #[test]
    fn multi_line_strings_are_read() {
        assert_eq!(
            read("a = \"\"\"\none\ntwo\"\"\"\nb = 1"),
            "{a=\"one\\ntwo\",b=1}"
        );
        assert_eq!(read("a = \"\"\"one \\\n    two\"\"\""), r#"{a="one two"}"#);
        assert_eq!(read("a = \"\"\"x\"\"y\"\"\"\"\""), r#"{a="x\"\"y\"\""}"#);
        assert_eq!(
            read("a = '''\n[not.a.table]\n\\n'''"),
            "{a=\"[not.a.table]\\n\\\\n\"}"
        );
        assert_eq!(read("a = '''x''''"), r#"{a="x'"}"#);
        assert_eq!(read("a = \"\"\"\r\nx\r\ny\"\"\""), "{a=\"x\\r\\ny\"}");
        // The line of what follows counts the lines inside the string.
        let table = parse("a = \"\"\"\n\n\n\"\"\"\nb = 1").unwrap();
        assert_eq!(table.entry("b").unwrap().line, 5);
    }

    // spec: none - TOML v1.0.0, "Keys": bare keys of letters, digits, `_`
    // and `-`; quoted keys; dotted keys make tables; whitespace around the
    // dots is ignored.
    #[test]
    fn bare_quoted_and_dotted_keys_are_read() {
        assert_eq!(
            read("a-b_1 = 1\n\"x y\" = 2\n'z.z' = 3\n1234 = 4"),
            "{a-b_1=1,x y=2,z.z=3,1234=4}"
        );
        assert_eq!(
            read("a.b = 1\na . c = 2\nd.\"e.f\".g = 3"),
            "{a={b=1,c=2},d={e.f={g=3}}}"
        );
    }

    // spec: none - TOML v1.0.0, "Array": values between brackets, separated
    // by commas, over any number of lines, with comments, with a trailing
    // comma, nested.
    #[test]
    fn arrays_are_read_over_lines_with_comments_and_trailing_comma() {
        assert_eq!(read("a = []"), "{a=[]}");
        assert_eq!(read("a = [1, 2,3 ]"), "{a=[1,2,3]}");
        assert_eq!(
            read("a = [\n \"x\", # first\n \"y\",\n]\nb = 1"),
            r#"{a=["x","y"],b=1}"#
        );
        assert_eq!(read("a = [[1, 2], [\"x\"], []]"), r#"{a=[[1,2],["x"],[]]}"#);
        let table = parse("a = [\n 1,\n]\nb = 1").unwrap();
        assert_eq!(table.entry("b").unwrap().line, 4);
    }

    // spec: none - TOML v1.0.0, "Inline Table": key/value pairs between
    // braces on one line, separated by commas; dotted keys inside.
    #[test]
    fn inline_tables_are_read() {
        assert_eq!(read("a = {}"), "{a={}}");
        assert_eq!(
            read("a = { path = \"../x\", default-features = false, features = [\"f\"] }"),
            r#"{a={path="../x",default-features=false,features=["f"]}}"#
        );
        assert_eq!(
            read("a = { b.c = 1, d = { e = 2 } }"),
            "{a={b={c=1},d={e=2}}}"
        );
    }

    // spec: none - TOML v1.0.0, "Table" and "Array of Tables": `[a.b]`
    // opens a table, `[[a]]` appends one to an array, and a header below an
    // array of tables belongs to its last element.
    #[test]
    fn tables_and_arrays_of_tables_are_read() {
        assert_eq!(
            read("top = 1\n[a]\nx = 1\n[b.c]\ny = 2\n[b]\nz = 3\n[ d . \"e f\" ]\n"),
            "{top=1,a={x=1},b={c={y=2},z=3},d={e f={}}}"
        );
        assert_eq!(
            read("[[p]]\nname = \"a\"\n\n[[p]]\nname = \"b\"\n[p.q]\nr = 1\n[[p]]\n"),
            r#"{p=[{name="a"},{name="b",q={r=1}},{}]}"#
        );
        let table = parse("\n[[p]]\nn = 1\n[[p]]\n\nn = 2\n[t]\n").unwrap();
        let elements = table.get("p").unwrap().as_array().unwrap();
        assert_eq!(elements[0].as_table().unwrap().line, 2);
        assert_eq!(elements[1].as_table().unwrap().line, 4);
        assert_eq!(elements[1].as_table().unwrap().entry("n").unwrap().line, 6);
        assert_eq!(table.table("t").unwrap().line, 7);
        assert_eq!(table.line, 0);
    }

    // spec: none - the accessors of this module: a value of another type is
    // `None`, never a default.
    #[test]
    fn accessors_return_none_for_another_type() {
        let table = parse("s = \"x\"\nb = true\nt = {}\na = []\n").unwrap();
        assert_eq!(table.get("s").unwrap().as_str(), Some("x"));
        assert_eq!(table.get("b").unwrap().as_str(), None);
        assert_eq!(table.get("b").unwrap().as_bool(), Some(true));
        assert_eq!(table.get("s").unwrap().as_bool(), None);
        assert!(table.get("t").unwrap().as_table().is_some());
        assert!(table.get("a").unwrap().as_table().is_none());
        assert_eq!(table.get("a").unwrap().as_array(), Some(&[][..]));
        assert!(table.get("t").unwrap().as_array().is_none());
        assert!(table.table("s").is_none());
        assert!(table.get("missing").is_none());
    }

    // spec: none - TOML v1.0.0, "Keys": "Defining a key multiple times is
    // invalid"; "Table": "you cannot define a table more than once";
    // "Inline Table": inline tables "cannot be used to add keys or
    // sub-tables to an already-defined table"; "Array of Tables": a static
    // array cannot be appended to.
    #[test]
    fn duplicate_and_conflicting_definitions_are_errors() {
        use TomlErrorKind::{DuplicateKey, DuplicateTable, KeyConflict};
        let key = |text: &str| text.to_string();
        assert_eq!(kind("a = 1\na = 2"), (2, DuplicateKey(key("a"))));
        assert_eq!(kind("a.b = 1\na.b = 2"), (2, DuplicateKey(key("b"))));
        assert_eq!(kind("a = { b = 1, b = 2 }"), (1, DuplicateKey(key("b"))));
        assert_eq!(kind("[a]\n[a]"), (2, DuplicateTable(key("a"))));
        assert_eq!(kind("[a.b]\n[a]\n[a.b]"), (3, DuplicateTable(key("b"))));
        assert_eq!(kind("a = 1\n[a]"), (2, DuplicateTable(key("a"))));
        assert_eq!(kind("a = {}\n[a]"), (2, DuplicateTable(key("a"))));
        assert_eq!(kind("a.b = 1\n[a]"), (2, DuplicateTable(key("a"))));
        assert_eq!(kind("[a]\n[[a]]"), (2, DuplicateTable(key("a"))));
        assert_eq!(kind("a = []\n[[a]]"), (2, DuplicateTable(key("a"))));
        assert_eq!(kind("a = [{}]\n[[a]]"), (2, DuplicateTable(key("a"))));
        assert_eq!(kind("[[a]]\n[a]"), (2, DuplicateTable(key("a"))));
        assert_eq!(kind("a = 1\na.b = 2"), (2, KeyConflict(key("a"))));
        assert_eq!(kind("a = {}\na.b = 2"), (2, KeyConflict(key("a"))));
        assert_eq!(kind("a = 1\n[a.b]"), (2, KeyConflict(key("a"))));
        assert_eq!(kind("a = { b = 1 }\n[a.c]"), (2, KeyConflict(key("a"))));
        assert_eq!(kind("a = [1]\n[a.c]"), (2, KeyConflict(key("a"))));
        assert_eq!(kind("[a.b]\n[a]\nb.c = 1"), (3, KeyConflict(key("b"))));
        // A parent named in a header may be opened once afterwards.
        assert_eq!(read("[a.b]\n[a]\nc = 1"), "{a={b={},c=1}}");
    }

    // spec: none - TOML v1.0.0: each construct that is cut short or
    // malformed is an error that names its line, never a guess.
    #[test]
    fn malformed_text_is_an_error_with_its_line() {
        use TomlErrorKind::{BadEscape, ControlCharacter, Unexpected, UnexpectedEnd};
        for (text, line) in [
            ("a", 1),
            ("\na =", 2),
            ("a = \"x", 1),
            ("a = 'x", 1),
            ("a = \"\"\"x\"\"", 1),
            ("a = '''x\n\n", 3),
            ("a = [1,", 1),
            ("a = [\n1\n", 3),
            ("a = { b = 1", 1),
            ("[a", 1),
            ("[[a]", 1),
            ("a = \"x\\", 1),
        ] {
            assert_eq!(kind(text), (line, UnexpectedEnd), "{text:?}");
        }
        for text in [
            "= 1",
            "a b = 1",
            "a = 1 b = 2",
            "a = 1 2",
            "a = \"x\" y",
            "[a] b",
            "[a]]",
            "[[a]] ]",
            "[]",
            "[a..b]",
            "a. = 1",
            ".a = 1",
            "a = [1 2]",
            "a = [,]",
            "a = {,}",
            "a = { b = 1, }",
            "a = { b }",
            "a = \"x\ny\"",
            "a = 'x\ny'",
            "a = { b = 1\n}",
            "a = ?",
            "é = 1",
            "a = 1\rb = 2",
        ] {
            let (line, kind) = kind(text);
            assert_eq!(line, 1, "{text:?}");
            assert!(matches!(kind, Unexpected(_)), "{text:?}: {kind:?}");
        }
        for text in [
            r#"a = "\x""#,
            r#"a = "\u12""#,
            r#"a = "\uD800""#,
            r#"a = "\U00110000""#,
            r#"a = "\ x""#,
            "a = \"\"\"\\ x\"\"\"",
        ] {
            assert_eq!(kind(text), (1, BadEscape), "{text:?}");
        }
        for text in [
            "a = \"x\u{0}\"",
            "a = 'x\u{7f}'",
            "# c\u{1}",
            "a = \"\"\"\u{2}\"\"\"",
        ] {
            assert_eq!(kind(text), (1, ControlCharacter), "{text:?}");
        }
        assert_eq!(
            parse("a = 1 2").unwrap_err().to_string(),
            "line 1: expected the end of the line"
        );
    }

    // spec: rules:never-broken:11
    // CLAUDE.md, rule 9: "**Hostile input never panics, hangs or exhausts
    // memory.** Parsers and decoders return errors, respect the limits".
    // Nesting one deeper than the limit and a text one byte longer than the
    // limit are errors; at the limit both are read.
    #[test]
    fn nesting_and_size_are_limited() {
        let nested = |depth: usize| format!("a = {}{}", "[".repeat(depth), "]".repeat(depth));
        assert!(parse(&nested(MAX_DEPTH)).is_ok());
        assert_eq!(kind(&nested(MAX_DEPTH + 1)), (1, TomlErrorKind::TooDeep));
        let tables =
            |depth: usize| format!("a = {}1{}", "{ b = ".repeat(depth), " }".repeat(depth));
        assert!(parse(&tables(MAX_DEPTH)).is_ok());
        assert_eq!(kind(&tables(MAX_DEPTH + 1)), (1, TomlErrorKind::TooDeep));
        let dotted = |segments: usize| format!("{} = 1", vec!["k"; segments].join("."));
        assert!(parse(&dotted(MAX_DEPTH)).is_ok());
        assert_eq!(kind(&dotted(MAX_DEPTH + 1)), (1, TomlErrorKind::TooDeep));
        assert_eq!(
            kind(&format!("[{}]", ["k"; MAX_DEPTH + 1].join("."))),
            (1, TomlErrorKind::TooDeep)
        );
        // A deep unclosed nesting is refused at the limit, not followed.
        assert_eq!(
            kind(&"[".repeat(100_000).replacen('[', "a = [", 1)),
            (1, TomlErrorKind::TooDeep)
        );

        let filler = "#".repeat(MAX_TEXT - 6);
        assert!(parse(&format!("a = 1\n{filler}")).is_ok());
        assert_eq!(
            kind(&format!("a = 1\n{filler}#")),
            (1, TomlErrorKind::TooLarge)
        );
    }

    // spec: rules:never-broken:11
    // CLAUDE.md, rule 9: "**Hostile input never panics, hangs or exhausts
    // memory.**"; parsers "have a fuzz target from the first commit" (the
    // fuzz harness is built in step A15; until then this property stands in
    // its place). Arbitrary bytes, and valid documents with bytes changed,
    // are read to a table or to an error whose line lies in the text.
    #[test]
    fn arbitrary_and_damaged_text_gives_a_table_or_an_error() {
        const SEED: &str = "version = 4\n[[package]]\nname = \"a\"\ndependencies = [\n \"b 1.0\",\n]\n\
            [x.'y z']\nk = { a = [1, { b = \"\"\"m\n\"\"\" }], c.d = 'l' }\n";
        const PIECES: [&str; 16] = [
            "[", "]", "{", "}", "\"", "'", "=", ".", ",", "\n", "\\", "#", " ", "a", "1", "\"\"\"",
        ];
        testkit::prop::check(
            "toml_reader_never_panics",
            testkit::prop::cases(),
            |source| {
                let mut text = if source.bool() {
                    String::from_utf8_lossy(&source.bytes(64)).into_owned()
                } else {
                    SEED.to_string()
                };
                for _ in 0..source.size(8) {
                    let mut at = source.size(text.len());
                    while !text.is_char_boundary(at) {
                        at -= 1;
                    }
                    match source.pick(&PIECES) {
                        Some(piece) if source.bool() => text.insert_str(at, piece),
                        _ => text.truncate(at),
                    }
                }
                text
            },
            |text| match parse(text) {
                Ok(_) => Ok(()),
                Err(error) => {
                    let lines = text.split('\n').count();
                    if (1..=lines).contains(&error.line) {
                        Ok(())
                    } else {
                        Err(format!("line {} of {lines}", error.line))
                    }
                }
            },
        );
    }

    // spec: rules:never-broken:11
    // CLAUDE.md, rule 9: parsers "respect the limits"; the limits of this
    // reader are 4 MiB of text and 16 levels, written out here rather than
    // read from the constants, so that a changed limit fails. A text of
    // 4 MiB is read (and fails on its first byte); one byte more is
    // refused before it is read, two bytes more too.
    #[test]
    fn the_limits_are_four_mebibytes_and_sixteen_levels() {
        let text = format!("={}", " ".repeat((4 << 20) + 1));
        assert!(matches!(
            kind(&text[..4 << 20]),
            (1, TomlErrorKind::Unexpected(_))
        ));
        assert_eq!(kind(&text[..(4 << 20) + 1]), (1, TomlErrorKind::TooLarge));
        assert_eq!(kind(&text), (1, TomlErrorKind::TooLarge));

        let arrays = |depth: usize| format!("a = {}{}", "[".repeat(depth), "]".repeat(depth));
        let tables =
            |depth: usize| format!("a = {}1{}", "{ b = ".repeat(depth), " }".repeat(depth));
        let dotted = |segments: usize| format!("{} = 1", vec!["k"; segments].join("."));
        let header = |segments: usize| format!("[{}]", vec!["k"; segments].join("."));
        for nested in [arrays, tables, dotted, header] {
            assert!(parse(&nested(16)).is_ok(), "{}", nested(16));
            assert_eq!(
                kind(&nested(17)),
                (1, TomlErrorKind::TooDeep),
                "{}",
                nested(17)
            );
        }
    }

    // spec: none - TOML v1.0.0, "Integer": "Leading zeros are not allowed";
    // an underscore "must be surrounded by at least one digit on each
    // side". A word that breaks either rule is no integer, and is kept as
    // written.
    #[test]
    fn integers_with_misplaced_underscores_or_leading_zeros_are_kept() {
        assert_eq!(
            read("a = _1\nb = 1_\nc = 1__2\nd = 07\ne = -_1\nf = +\ng = 1_x\nh = +-1"),
            "{a=<_1>,b=<1_>,c=<1__2>,d=<07>,e=<-_1>,f=<+>,g=<1_x>,h=<+-1>}"
        );
    }

    // spec: none - TOML v1.0.0, "Table": "Indentation is treated as
    // whitespace and ignored", also on an empty line; "Spec": "Newline
    // means LF (0x0A) or CRLF (0x0D 0x0A)", so a comment ends at either;
    // "Comment": "Control characters other than tab (U+0000 to U+0008,
    // U+000A to U+001F, U+007F) are not permitted", a carriage return alone
    // and U+001F among them; "String": at most two quotes stand before the
    // closing delimiter, so a run of six is an error.
    #[test]
    fn blanks_line_ends_and_control_characters_are_told_apart() {
        assert_eq!(read("  [a]\n \t\nx = 1"), "{a={x=1}}");
        assert_eq!(read("a = 1 # c\r\nb = 2"), "{a=1,b=2}");
        assert_eq!(kind("# c\rx"), (1, TomlErrorKind::ControlCharacter));
        assert_eq!(kind("a = \"\u{1f}\""), (1, TomlErrorKind::ControlCharacter));
        assert!(matches!(
            kind("a = \"\"\"x\"\"\"\"\"\""),
            (1, TomlErrorKind::Unexpected(_))
        ));
    }

    // spec: none - TOML v1.0.0, "Inline Table": "zero or more
    // comma-separated key/value pairs may appear" within the braces; blanks
    // inside them are allowed, and none is needed after a comma.
    #[test]
    fn inline_tables_take_blanks_and_bare_commas() {
        assert_eq!(read("a = { }"), "{a={}}");
        assert_eq!(read("a = {b=1,c=2}"), "{a={b=1,c=2}}");
    }

    // spec: none - TOML v1.0.0, "String": a line ending backslash trims
    // "all whitespace (including newlines) up to the next non-whitespace
    // character", also blanks before its line end and several empty lines;
    // a backslash before anything else is an escape, also when a blank
    // follows it; `\u` takes hexadecimal digits only.
    #[test]
    fn a_backslash_ends_a_line_only_before_blanks_and_a_line_end() {
        assert_eq!(read("a = \"\"\"a \\ \t\n\n  b\"\"\""), r#"{a="a b"}"#);
        assert_eq!(kind("a = \"\"\"\\ n\"\"\""), (1, TomlErrorKind::BadEscape));
        assert_eq!(kind(r#"a = "\u000g""#), (1, TomlErrorKind::BadEscape));
    }

    // spec: none - the field `Table::line`: the line of the header that
    // opens a table, also when a header named it as a parent before; 0 for
    // a table that only a header's path or a dotted key made. TOML v1.0.0,
    // "Table": such a parent may be opened once, and no more.
    #[test]
    fn a_table_takes_the_line_of_its_own_header() {
        let table = parse("[a.b]\n[a]").unwrap();
        assert_eq!(table.table("a").unwrap().line, 2);
        assert_eq!(parse("[a.b]").unwrap().table("a").unwrap().line, 0);
        assert_eq!(parse("a.b = 1").unwrap().table("a").unwrap().line, 0);
        assert_eq!(
            kind("[a.b]\n[a]\n[a]"),
            (3, TomlErrorKind::DuplicateTable("a".to_string()))
        );
    }

    // spec: none - TOML v1.0.0, "Array of Tables": "Attempting to append to
    // a statically defined array, even if that array is empty, must produce
    // an error at parse time"; nor can a header path lead into one, even
    // when its elements are tables.
    #[test]
    fn a_header_cannot_lead_into_an_array_of_inline_tables() {
        assert_eq!(
            kind("a = [{}]\n[a.b]"),
            (2, TomlErrorKind::KeyConflict("a".to_string()))
        );
    }
}
