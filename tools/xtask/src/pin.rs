//! Readers for the two files that pin the toolchain: `rust-toolchain.toml`
//! (what rustup installs) and `tools/xtask/toolchains.tsv` (what the
//! compiler must report about itself). Phase plan E0, 6.1 and 7.2.

use std::fmt;

/// The six targets of the pin, in the order of phase plan E0, 6.1.
pub const PINNED_TARGETS: [&str; 6] = [
    "aarch64-apple-darwin",
    "x86_64-apple-darwin",
    "aarch64-unknown-linux-gnu",
    "x86_64-unknown-linux-gnu",
    "x86_64-pc-windows-msvc",
    "wasm32-unknown-unknown",
];

/// A pin file that cannot be used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PinError {
    /// 1-based line the error is about; 0 when it is about the whole file.
    pub line: usize,
    /// What is wrong.
    pub text: String,
}

impl fmt::Display for PinError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}: {}", self.line, self.text)
    }
}

impl std::error::Error for PinError {}

fn pin_error<T>(line: usize, text: impl Into<String>) -> Result<T, PinError> {
    Err(PinError {
        line,
        text: text.into(),
    })
}

/// The content of `rust-toolchain.toml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolchainFile {
    /// The pinned release, `major.minor.patch`.
    pub channel: String,
    /// 1-based line of the `channel` key.
    pub channel_line: usize,
    /// Components rustup installs with the toolchain.
    pub components: Vec<String>,
    /// Target triples whose standard library rustup installs.
    pub targets: Vec<String>,
    /// 1-based line of the `targets` key; 0 when the key is absent.
    pub targets_line: usize,
}

/// Reads `rust-toolchain.toml`. Accepts only the shape the repository uses:
/// comments, one `[toolchain]` table, and the keys `channel` (a string),
/// `components` and `targets` (arrays of strings on one line). The channel
/// must be a stable release number; a channel name such as `stable` or
/// `nightly-…` is rejected, because it does not pin anything.
pub fn parse_toolchain_file(text: &str) -> Result<ToolchainFile, PinError> {
    let mut in_table = false;
    let mut channel: Option<(String, usize)> = None;
    let mut components: Option<Vec<String>> = None;
    let mut targets: Option<(Vec<String>, usize)> = None;
    for (index, raw) in text.lines().enumerate() {
        let line = index + 1;
        let content = raw.trim();
        if content.is_empty() || content.starts_with('#') {
            continue;
        }
        if content == "[toolchain]" {
            if in_table {
                return pin_error(line, "`[toolchain]` is repeated");
            }
            in_table = true;
            continue;
        }
        let Some((key, value)) = content.split_once('=') else {
            return pin_error(line, "neither `[toolchain]` nor `key = value`");
        };
        let (key, value) = (key.trim(), value.trim());
        if !in_table {
            return pin_error(line, format!("`{key}` stands before `[toolchain]`"));
        }
        match key {
            "channel" => {
                if channel.is_some() {
                    return pin_error(line, "`channel` is repeated");
                }
                let Some(name) = quoted(value) else {
                    return pin_error(line, "`channel` must be a string in double quotes");
                };
                if !is_release_number(name) {
                    return pin_error(
                        line,
                        format!(
                            "`channel` must be a stable release number such as 1.100.1, not {name:?}"
                        ),
                    );
                }
                channel = Some((name.to_string(), line));
            }
            "components" => {
                if components.is_some() {
                    return pin_error(line, "`components` is repeated");
                }
                components = Some(string_array(value, line)?);
            }
            "targets" => {
                if targets.is_some() {
                    return pin_error(line, "`targets` is repeated");
                }
                targets = Some((string_array(value, line)?, line));
            }
            _ => return pin_error(line, format!("unknown key `{key}`")),
        }
    }
    let Some((channel, channel_line)) = channel else {
        return pin_error(0, "no `channel` key in `[toolchain]`");
    };
    let (targets, targets_line) = targets.unwrap_or_default();
    Ok(ToolchainFile {
        channel,
        channel_line,
        components: components.unwrap_or_default(),
        targets,
        targets_line,
    })
}

/// The text between double quotes, when `value` is one plain quoted string
/// without escapes.
fn quoted(value: &str) -> Option<&str> {
    let inner = value.strip_prefix('"')?.strip_suffix('"')?;
    if inner.contains(['"', '\\']) {
        return None;
    }
    Some(inner)
}

/// True for `major.minor.patch` in decimal digits.
fn is_release_number(name: &str) -> bool {
    let parts: Vec<&str> = name.split('.').collect();
    parts.len() == 3
        && parts
            .iter()
            .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
}

/// Reads `["a", "b"]`, written on one line.
fn string_array(value: &str, line: usize) -> Result<Vec<String>, PinError> {
    let Some(inner) = value
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))
    else {
        return pin_error(line, "the value must be an array written on one line");
    };
    let mut items = Vec::new();
    if inner.trim().is_empty() {
        return Ok(items);
    }
    for item in inner.split(',') {
        let Some(name) = quoted(item.trim()) else {
            return pin_error(line, "each array item must be a string in double quotes");
        };
        items.push(name.to_string());
    }
    Ok(items)
}

/// The stable row of `tools/xtask/toolchains.tsv`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StablePin {
    /// The release, equal to the channel of `rust-toolchain.toml`.
    pub channel: String,
    /// The `commit-hash` line of `rustc -vV`.
    pub commit_hash: String,
    /// The `LLVM version` line of `rustc -vV`.
    pub llvm: String,
    /// 1-based line of the row.
    pub line: usize,
}

/// The nightly row of `tools/xtask/toolchains.tsv`: the one nightly
/// toolchain that Miri and the sanitisers run on (phase plan E0, 7.2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NightlyPin {
    /// The rustup channel name, `nightly-YYYY-MM-DD`.
    pub channel: String,
    /// The `commit-hash` line of its `rustc -vV`.
    pub commit_hash: String,
    /// The `LLVM version` line of its `rustc -vV`.
    pub llvm: String,
    /// 1-based line of the row.
    pub line: usize,
}

/// Both rows of `tools/xtask/toolchains.tsv`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolchainPins {
    /// The `stable` row.
    pub stable: StablePin,
    /// The `nightly` row.
    pub nightly: NightlyPin,
}

/// `nightly-YYYY-MM-DD`: a nightly named by its date, which rustup never
/// moves; the bare `nightly` is whatever was newest on the day of install.
fn is_dated_nightly(name: &str) -> bool {
    let Some(date) = name.strip_prefix("nightly-") else {
        return false;
    };
    let bytes = date.as_bytes();
    bytes.len() == 10
        && bytes.iter().enumerate().all(|(index, byte)| {
            if index == 4 || index == 7 {
                *byte == b'-'
            } else {
                byte.is_ascii_digit()
            }
        })
}

/// The header line of `toolchains.tsv`.
pub const TOOLCHAINS_HEADER: &str = "role\tchannel\tcommit-hash\tllvm";

/// Reads `toolchains.tsv`: its one `stable` and its one `nightly` row, in
/// either order. Both must be there.
pub fn parse_toolchain_pins(text: &str) -> Result<ToolchainPins, PinError> {
    let mut lines = text
        .lines()
        .enumerate()
        .map(|(index, line)| (index + 1, line));
    if lines.next().map(|(_, line)| line) != Some(TOOLCHAINS_HEADER) {
        return pin_error(1, format!("the header must be {TOOLCHAINS_HEADER:?}"));
    }
    let mut stable: Option<StablePin> = None;
    let mut nightly: Option<NightlyPin> = None;
    for (line, row) in lines {
        let fields: Vec<&str> = row.split('\t').collect();
        let [role, channel, commit_hash, llvm] = fields.as_slice() else {
            return pin_error(
                line,
                format!("a row has 4 fields, this one has {}", fields.len()),
            );
        };
        if commit_hash.len() != 40
            || !commit_hash
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        {
            return pin_error(
                line,
                "the commit hash must be 40 hexadecimal digits in lower case",
            );
        }
        if llvm.is_empty() {
            return pin_error(line, "the LLVM version is empty");
        }
        let (channel, commit_hash, llvm) = (
            (*channel).to_string(),
            (*commit_hash).to_string(),
            (*llvm).to_string(),
        );
        match *role {
            "stable" => {
                if stable.is_some() {
                    return pin_error(line, "second `stable` row");
                }
                if !is_release_number(&channel) {
                    return pin_error(
                        line,
                        format!("the channel must be a stable release number, not {channel:?}"),
                    );
                }
                stable = Some(StablePin {
                    channel,
                    commit_hash,
                    llvm,
                    line,
                });
            }
            "nightly" => {
                if nightly.is_some() {
                    return pin_error(line, "second `nightly` row");
                }
                if !is_dated_nightly(&channel) {
                    return pin_error(
                        line,
                        format!("the channel must be nightly-YYYY-MM-DD, not {channel:?}"),
                    );
                }
                nightly = Some(NightlyPin {
                    channel,
                    commit_hash,
                    llvm,
                    line,
                });
            }
            _ => return pin_error(line, format!("unknown role {role:?}")),
        }
    }
    let Some(stable) = stable else {
        return pin_error(0, "no `stable` row");
    };
    let Some(nightly) = nightly else {
        return pin_error(0, "no `nightly` row");
    };
    Ok(ToolchainPins { stable, nightly })
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: &str = "# comment\n[toolchain]\nchannel = \"1.100.1\"\ncomponents = [\"rustfmt\", \"clippy\"]\ntargets = [\"aarch64-apple-darwin\", \"x86_64-apple-darwin\", \"aarch64-unknown-linux-gnu\", \"x86_64-unknown-linux-gnu\", \"x86_64-pc-windows-msvc\", \"wasm32-unknown-unknown\"]\n";

    fn repo_file(path: &str) -> String {
        let full = format!("{}/{path}", crate::fixture_root());
        std::fs::read_to_string(&full).unwrap_or_else(|e| panic!("{full}: {e}"))
    }

    // spec: none - phase plan E0, 6.1: "`rust-toolchain.toml` pins `1.100.1`
    // with `rustfmt`, `clippy` and the targets" (six names, in this order).
    #[test]
    fn toolchain_file_reader_returns_channel_components_and_targets() {
        let file = parse_toolchain_file(GOOD).unwrap();
        assert_eq!(file.channel, "1.100.1");
        assert_eq!(file.channel_line, 3);
        assert_eq!(file.components, ["rustfmt", "clippy"]);
        assert_eq!(
            file.targets,
            [
                "aarch64-apple-darwin",
                "x86_64-apple-darwin",
                "aarch64-unknown-linux-gnu",
                "x86_64-unknown-linux-gnu",
                "x86_64-pc-windows-msvc",
                "wasm32-unknown-unknown"
            ]
        );
        assert_eq!(file.targets_line, 5);
    }

    // spec: rules:conventions:4
    // CLAUDE.md, "Code conventions": "Rust stable for everything that is
    // built, shipped or gated". A channel that is not a release number pins
    // nothing, so the reader rejects it. The good twin is the test above.
    #[test]
    fn toolchain_file_reader_rejects_a_channel_that_is_not_a_stable_release() {
        for channel in [
            "stable",
            "beta",
            "nightly",
            "nightly-2026-12-01",
            "1.100",
            "1.100.1-beta.2",
            "1..100",
            "1.10x.1",
            "",
        ] {
            let text = format!("[toolchain]\nchannel = \"{channel}\"\n");
            let error = parse_toolchain_file(&text).unwrap_err();
            assert_eq!(error.line, 2, "channel {channel:?}");
            assert!(error.text.contains("stable release"), "{}", error.text);
        }
    }

    // spec: none - phase plan E0, 6.1; the reader refuses what it does not
    // understand instead of ignoring it.
    #[test]
    fn toolchain_file_reader_rejects_each_malformed_shape() {
        let cases: [(&str, usize, &str); 8] = [
            (
                "[toolchain]\ncomponents = [\"clippy\"]\n",
                0,
                "no `channel`",
            ),
            ("channel = \"1.100.1\"\n", 1, "before `[toolchain]`"),
            (
                "[toolchain]\nchannel = \"1.100.1\"\nchannel = \"1.100.1\"\n",
                3,
                "repeated",
            ),
            (
                "[toolchain]\nchannel = \"1.100.1\"\nprofile = \"minimal\"\n",
                3,
                "unknown key",
            ),
            (
                "[toolchain]\nchannel = \"1.100.1\"\ntargets = [\"a\", \"b\"\n",
                3,
                "array",
            ),
            (
                "[toolchain]\nchannel = \"1.100.1\"\ntargets = [a]\n",
                3,
                "string",
            ),
            ("[toolchain]\nchannel = 1.100.1\n", 2, "string"),
            (
                "[toolchain]\n[toolchain]\nchannel = \"1.100.1\"\n",
                2,
                "repeated",
            ),
        ];
        for (text, line, word) in cases {
            let error = parse_toolchain_file(text).unwrap_err();
            assert_eq!(error.line, line, "{text:?}: {error}");
            assert!(error.text.contains(word), "{text:?}: {error}");
        }
    }

    // spec: rules:conventions:4
    // CLAUDE.md, "Code conventions": "Rust stable for everything that is
    // built, shipped or gated". Phase plan E0, 6.1 gives the pinned values.
    #[test]
    #[ignore = "requires FORGECHECK_FIXTURES with project fixtures"]
    fn repository_pins_stable_1_100_1_with_six_targets() {
        let file = parse_toolchain_file(&repo_file("rust-toolchain.toml")).unwrap();
        assert_eq!(file.channel, "1.100.1");
        assert_eq!(file.components, ["rustfmt", "clippy"]);
        assert_eq!(file.targets, PINNED_TARGETS);
        assert_eq!(PINNED_TARGETS.len(), 6);
    }

    // spec: none - phase plan E0, 7.2: the pinned toolchains are recorded in
    // `tools/xtask/toolchains.tsv`.
    #[test]
    fn toolchains_tsv_reader_returns_the_stable_row() {
        let text = "role\tchannel\tcommit-hash\tllvm\nstable\t1.2.3\t0123456789abcdef0123456789abcdef01234567\t17.0.6\nnightly\tnightly-2024-02-29\t89abcdef0123456789abcdef0123456789abcdef\t18.1.0\n";
        assert_eq!(
            parse_toolchain_pins(text).unwrap().stable,
            StablePin {
                channel: "1.2.3".to_string(),
                commit_hash: "0123456789abcdef0123456789abcdef01234567".to_string(),
                llvm: "17.0.6".to_string(),
                line: 2,
            }
        );
    }

    // spec: none - phase plan E0, 7.2: the nightly's "date and the commit
    // hash `rustc -vV` prints go into `tools/xtask/toolchains.tsv`". The two
    // rows may stand in either order.
    #[test]
    fn toolchains_tsv_reader_returns_the_nightly_row() {
        let stable = "stable\t1.2.3\t0123456789abcdef0123456789abcdef01234567\t17.0.6\n";
        let nightly =
            "nightly\tnightly-2024-02-29\t89abcdef0123456789abcdef0123456789abcdef\t18.1.0\n";
        let pins =
            parse_toolchain_pins(&format!("{TOOLCHAINS_HEADER}\n{stable}{nightly}")).unwrap();
        assert_eq!(
            pins.nightly,
            NightlyPin {
                channel: "nightly-2024-02-29".to_string(),
                commit_hash: "89abcdef0123456789abcdef0123456789abcdef".to_string(),
                llvm: "18.1.0".to_string(),
                line: 3,
            }
        );
        assert_eq!(pins.stable.channel, "1.2.3");
        assert_eq!(pins.stable.line, 2);

        let pins =
            parse_toolchain_pins(&format!("{TOOLCHAINS_HEADER}\n{nightly}{stable}")).unwrap();
        assert_eq!(pins.nightly.line, 2);
        assert_eq!(pins.stable.line, 3);
    }

    // spec: none - phase plan E0, 7.2; each way the file can be wrong has
    // its own case.
    #[test]
    fn toolchains_tsv_reader_rejects_each_malformed_shape() {
        let hash = "0123456789abcdef0123456789abcdef01234567";
        let nightly = format!("nightly\tnightly-2024-02-29\t{hash}\t18.1.0\n");
        let cases: [(String, usize, &str); 11] = [
            (
                format!("{TOOLCHAINS_HEADER}\nstable\t1.2.3\t{hash}\t17.0.6\n{nightly}{nightly}"),
                4,
                "second `nightly` row",
            ),
            (
                format!("{TOOLCHAINS_HEADER}\nnightly\tnightly\t{hash}\t18.1.0\n"),
                2,
                "nightly-YYYY-MM-DD",
            ),
            (
                format!("{TOOLCHAINS_HEADER}\nnightly\tnightly-2024-2-29\t{hash}\t18.1.0\n"),
                2,
                "nightly-YYYY-MM-DD",
            ),
            (
                format!("{TOOLCHAINS_HEADER}\nnightly\t1.2.3\t{hash}\t18.1.0\n"),
                2,
                "nightly-YYYY-MM-DD",
            ),
            (
                "role\tchannel\tllvm\nstable\t1.2.3\t17.0.6\n".to_string(),
                1,
                "header",
            ),
            (
                format!("{TOOLCHAINS_HEADER}\n{nightly}"),
                0,
                "no `stable` row",
            ),
            (
                format!("{TOOLCHAINS_HEADER}\nstable\t1.2.3\t{hash}\t17.0.6\n"),
                0,
                "no `nightly` row",
            ),
            (
                format!("{TOOLCHAINS_HEADER}\nstable\t1.2.3\t{hash}\n"),
                2,
                "4 fields",
            ),
            (
                format!(
                    "{TOOLCHAINS_HEADER}\nstable\t1.2.3\t{hash}\t17.0.6\nstable\t1.2.4\t{hash}\t17.0.6\n"
                ),
                3,
                "second `stable` row",
            ),
            (
                format!("{TOOLCHAINS_HEADER}\nstable\t1.2.3\t0123abc\t17.0.6\n"),
                2,
                "40 hexadecimal",
            ),
            (
                format!("{TOOLCHAINS_HEADER}\nold\t1.2.3\t{hash}\t17.0.6\n"),
                2,
                "unknown role",
            ),
        ];
        for (text, line, word) in cases {
            let error = parse_toolchain_pins(&text).unwrap_err();
            assert_eq!(error.line, line, "{text:?}: {error}");
            assert!(error.text.contains(word), "{text:?}: {error}");
        }
    }

    // spec: rules:dependencies:5
    // CLAUDE.md, "Dependencies": a tool that is installed and run as a
    // program is listed "with its pinned version". Phase plan E0, section 0
    // conventions: the rustup toolchain is 1.100.1 with LLVM 23.1.5.
    #[test]
    #[ignore = "requires FORGECHECK_FIXTURES with project fixtures"]
    fn repository_records_the_stable_toolchain_with_its_llvm_version() {
        let pin = parse_toolchain_pins(&repo_file("tools/xtask/toolchains.tsv"))
            .unwrap()
            .stable;
        assert_eq!(pin.channel, "1.100.1");
        assert_eq!(pin.llvm, "23.1.5");
        let file = parse_toolchain_file(&repo_file("rust-toolchain.toml")).unwrap();
        assert_eq!(pin.channel, file.channel);
    }

    // spec: rules:dependencies:5 rules:conventions:4
    // CLAUDE.md, "Dependencies": a tool that is installed and run as a
    // program is listed "with its pinned version"; "Code conventions": "a
    // pinned nightly is a listed test tool for Miri and sanitisers only".
    // Phase plan E0, 7.2: its date and the commit hash and LLVM version
    // `rustc -vV` prints stand in `toolchains.tsv`. The values are those the
    // toolchain installed on 2026-12-07 printed.
    #[test]
    #[ignore = "requires FORGECHECK_FIXTURES with project fixtures"]
    fn repository_records_the_nightly_toolchain_by_date_commit_and_llvm() {
        let pin = parse_toolchain_pins(&repo_file("tools/xtask/toolchains.tsv"))
            .unwrap()
            .nightly;
        assert_eq!(
            pin,
            NightlyPin {
                channel: "nightly-2026-12-07".to_string(),
                commit_hash: "d25cb07212941b71917f49611ea55e2472ac2f40".to_string(),
                llvm: "23.1.7".to_string(),
                line: 3,
            }
        );
    }

    // spec: none - phase plan E0, 7.2: the nightly is named
    // `nightly-YYYY-MM-DD`, ten characters of date with `-` at the fifth
    // and the eighth, so a longer or shorter date names no fixed nightly.
    #[test]
    fn a_dated_nightly_has_a_date_of_ten_characters() {
        assert!(is_dated_nightly("nightly-2024-02-29"));
        for name in [
            "nightly-2024-02-290",
            "nightly-2024-02-2",
            "nightly-2024-0229x",
            "nightly",
        ] {
            assert!(!is_dated_nightly(name), "{name}");
        }
    }
}
