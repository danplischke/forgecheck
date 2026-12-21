//! Which lines of which files a `git diff` changed. Phase plan E0, 6.10,
//! "What is mutated per commit".
//!
//! The text read is what `git diff --unified=0 --no-renames
//! --src-prefix=a/ --dst-prefix=b/` prints (the unified format of
//! git-diff(1), "Generating patch text with -p"). Lines inside a hunk are
//! counted by the hunk's header, so a changed line that itself begins with
//! `+++` or `@@` is not taken for a header.

use std::collections::{BTreeMap, BTreeSet};

/// The changed lines of each file, as 1-based line numbers of the new side.
pub type Changed = BTreeMap<String, BTreeSet<usize>>;

/// Reads a unified diff without context lines.
///
/// A hunk that adds or replaces lines marks those lines. A hunk that only
/// removes lines marks the line before and the line after the gap, because
/// what was removed can only be noticed in what now surrounds it; a line
/// number past the end of the file is the caller's to drop. A file that was
/// deleted has no lines, and a binary file is no source file.
///
/// # Errors
///
/// A text that is not such a diff, with the 1-based line of the diff.
pub fn changed_lines(diff: &str) -> Result<Changed, String> {
    /// Lines git prints between the hunks of two files.
    const BETWEEN: [&str; 9] = [
        "diff --git ",
        "index ",
        "--- ",
        "new file mode ",
        "deleted file mode ",
        "old mode ",
        "new mode ",
        "Binary files ",
        "\\ ",
    ];
    let mut changed = Changed::new();
    // The file of the hunks that follow: `None` before the first `+++`,
    // `Some(None)` for a deleted file.
    let mut file: Option<Option<String>> = None;
    let mut lines = diff
        .lines()
        .enumerate()
        .map(|(index, line)| (index + 1, line));
    while let Some((number, line)) = lines.next() {
        let fail = |text: String| Err(format!("line {number}: {text}"));
        if let Some(name) = line.strip_prefix("+++ ") {
            file = Some(match name {
                "/dev/null" => None,
                name if name.starts_with('"') => {
                    return fail(format!("a file name git had to quote: {line:?}"));
                }
                name => match name.strip_prefix("b/") {
                    Some(path) => Some(path.to_string()),
                    None => return fail(format!("a file name without the prefix `b/`: {line:?}")),
                },
            });
        } else if line.starts_with("@@ ") {
            let Some((removed, start, added)) = hunk_header(line) else {
                return fail(format!("not a hunk header: {line:?}"));
            };
            let Some(file) = &file else {
                return fail("a hunk before the name of its file".to_string());
            };
            let (mut removed_left, mut added_left) = (removed, added);
            while removed_left + added_left > 0 {
                match lines.next() {
                    Some((_, line)) if line.starts_with('-') && removed_left > 0 => {
                        removed_left -= 1;
                    }
                    Some((_, line)) if line.starts_with('+') && added_left > 0 => added_left -= 1,
                    Some((_, line)) if line.starts_with('\\') => {}
                    _ if added_left > 0 => {
                        return fail(format!(
                            "the hunk ends after {} of its {added} added lines",
                            added - added_left
                        ));
                    }
                    _ => {
                        return fail(format!(
                            "the hunk ends after {} of its {removed} removed lines",
                            removed - removed_left
                        ));
                    }
                }
            }
            let Some(path) = file else { continue };
            let marked = if added == 0 {
                // `start` is the line before the gap; 0 when the gap is at
                // the top.
                start.max(1)..start + 2
            } else {
                start..start + added
            };
            changed.entry(path.clone()).or_default().extend(marked);
        } else if !BETWEEN.iter().any(|prefix| line.starts_with(prefix)) {
            return fail(format!("a line that belongs to no hunk: {line:?}"));
        }
    }
    Ok(changed)
}

/// `@@ -<start>[,<count>] +<start>[,<count>] @@`: the count of the old
/// side, the start and the count of the new side. A count left out is 1.
fn hunk_header(line: &str) -> Option<(usize, usize, usize)> {
    let mut words = line.split(' ');
    let side = |word: Option<&str>, sign: char| -> Option<(usize, usize)> {
        let range = word?.strip_prefix(sign)?;
        match range.split_once(',') {
            Some((start, count)) => Some((start.parse().ok()?, count.parse().ok()?)),
            None => Some((range.parse().ok()?, 1)),
        }
    };
    if words.next() != Some("@@") {
        return None;
    }
    let (_, removed) = side(words.next(), '-')?;
    let (start, added) = side(words.next(), '+')?;
    (words.next() == Some("@@")).then_some((removed, start, added))
}

/// Every line of `text`: a file git does not track yet is new as a whole.
pub fn whole(text: &str) -> BTreeSet<usize> {
    (1..=text.lines().count()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(lines: &[usize]) -> BTreeSet<usize> {
        lines.iter().copied().collect()
    }

    // spec: none - phase plan E0, 6.10: "the lines that differ between the
    // working tree and `HEAD`, plus those between `HEAD` and the base
    // revision". The format is git-diff(1), unified, with `--unified=0`:
    // "@@ -<start>,<count> +<start>,<count> @@", a count of 1 left out.
    #[test]
    fn added_and_replaced_lines_are_the_lines_of_the_new_side() {
        let diff = "diff --git a/a/src/lib.rs b/a/src/lib.rs\n\
index 1111111..2222222 100644\n\
--- a/a/src/lib.rs\n\
+++ b/a/src/lib.rs\n\
@@ -3 +3 @@ fn f() {\n\
-    old\n\
+    new\n\
@@ -9,0 +10,3 @@\n\
+one\n\
+two\n\
+three\n\
diff --git a/b.rs b/b.rs\n\
new file mode 100644\n\
index 0000000..3333333\n\
--- /dev/null\n\
+++ b/b.rs\n\
@@ -0,0 +1,2 @@\n\
+x\n\
+y\n";
        let changed = changed_lines(diff).unwrap();
        assert_eq!(
            changed,
            Changed::from([
                ("a/src/lib.rs".to_string(), set(&[3, 10, 11, 12])),
                ("b.rs".to_string(), set(&[1, 2])),
            ])
        );
    }

    // spec: none - phase plan E0, 6.10, "the lines that differ". A removal
    // leaves no line of its own on the new side; the stricter reading marks
    // both lines around the gap (row A16 of the plan says so).
    #[test]
    fn a_removal_marks_the_lines_around_the_gap() {
        let diff = "diff --git a/a.rs b/a.rs\n\
--- a/a.rs\n\
+++ b/a.rs\n\
@@ -5,2 +4,0 @@\n\
-gone\n\
-gone too\n\
@@ -1 +0,0 @@\n\
-first\n";
        assert_eq!(
            changed_lines(diff).unwrap(),
            Changed::from([("a.rs".to_string(), set(&[1, 4, 5]))])
        );
    }

    // spec: none - git-diff(1): a deleted file has "+++ /dev/null", and a
    // binary file has the line "Binary files ... differ" and no hunk.
    // Neither has lines to mutate.
    #[test]
    fn deleted_and_binary_files_have_no_lines() {
        let diff = "diff --git a/gone.rs b/gone.rs\n\
deleted file mode 100644\n\
index 1111111..0000000\n\
--- a/gone.rs\n\
+++ /dev/null\n\
@@ -1,2 +0,0 @@\n\
-a\n\
-b\n\
diff --git a/p.png b/p.png\n\
index 1111111..2222222 100644\n\
Binary files a/p.png and b/p.png differ\n\
diff --git a/mode.rs b/mode.rs\n\
old mode 100644\n\
new mode 100755\n";
        assert_eq!(changed_lines(diff).unwrap(), Changed::new());
        assert_eq!(changed_lines("").unwrap(), Changed::new());
    }

    // spec: none - the lines of a hunk are counted by its header, so that
    // content which looks like a header is content. "\ No newline at end of
    // file" (git-diff(1)) is no line of either side.
    #[test]
    fn content_that_looks_like_a_header_is_content() {
        let diff = "diff --git a/a.rs b/a.rs\n\
--- a/a.rs\n\
+++ b/a.rs\n\
@@ -2,2 +2,3 @@\n\
--- a/x.rs\n\
-@@ -1 +1 @@\n\
+++ b/y.rs\n\
+@@ -7 +7 @@\n\
+diff --git a/z b/z\n\
\\ No newline at end of file\n\
@@ -8 +9 @@\n\
-a\n\
\\ No newline at end of file\n\
+b\n";
        assert_eq!(
            changed_lines(diff).unwrap(),
            Changed::from([("a.rs".to_string(), set(&[2, 3, 4, 9]))])
        );
    }

    // spec: none - phase plan E0, section 2: a tool never passes when it
    // could not read its input. Each text below is not a diff this reader
    // understands; the error names the line.
    #[test]
    fn what_is_not_a_diff_is_an_error_that_names_the_line() {
        for (diff, error) in [
            (
                "@@ -1 +1 @@\n-a\n+b\n",
                "line 1: a hunk before the name of its file",
            ),
            (
                "--- a/a.rs\n+++ b/a.rs\n@@ -1 +1,2 @@\n-a\n+b\n",
                "line 3: the hunk ends after 1 of its 2 added lines",
            ),
            (
                "--- a/a.rs\n+++ b/a.rs\n@@ -1,2 +1 @@\n-a\n+b\n",
                "line 3: the hunk ends after 1 of its 2 removed lines",
            ),
            // A removed line where only added ones are left, the reverse,
            // and a line of context: none of them is skipped.
            (
                "--- a/a.rs\n+++ b/a.rs\n@@ -1,0 +1,2 @@\n+a\n-b\n+c\n",
                "line 3: the hunk ends after 1 of its 2 added lines",
            ),
            (
                "--- a/a.rs\n+++ b/a.rs\n@@ -1,2 +1,0 @@\n-a\n+b\n-c\n",
                "line 3: the hunk ends after 1 of its 2 removed lines",
            ),
            (
                "--- a/a.rs\n+++ b/a.rs\n@@ -1 +1,2 @@\n-a\n+b\n c\n+d\n",
                "line 3: the hunk ends after 1 of its 2 added lines",
            ),
            (
                "--- a/a.rs\n+++ b/a.rs\n@@ -x +1 @@\n",
                "line 3: not a hunk header: \"@@ -x +1 @@\"",
            ),
            (
                "--- a/a.rs\n+++ b/a.rs\n@@ -1 +1\n",
                "line 3: not a hunk header: \"@@ -1 +1\"",
            ),
            (
                "--- a/a.rs\n+++ \"b/a\\tb.rs\"\n@@ -1 +1 @@\n-a\n+b\n",
                "line 2: a file name git had to quote: \"+++ \\\"b/a\\\\tb.rs\\\"\"",
            ),
            (
                "--- a/a.rs\n+++ a.rs\n",
                "line 2: a file name without the prefix `b/`: \"+++ a.rs\"",
            ),
            (
                "--- a/a.rs\n+++ b/a.rs\n@@ -1 +1 @@\n-a\n+b\n c\n",
                "line 6: a line that belongs to no hunk: \" c\"",
            ),
        ] {
            assert_eq!(changed_lines(diff), Err(error.to_string()), "{diff:?}");
        }
    }

    // spec: none - a file git does not track is new as a whole (phase plan
    // E0, 6.10, "the lines that differ between the working tree and
    // `HEAD`"). A last line without a line break is a line.
    #[test]
    fn every_line_of_an_untracked_file_is_changed() {
        assert_eq!(whole(""), set(&[]));
        assert_eq!(whole("a\n"), set(&[1]));
        assert_eq!(whole("a\nb\n\nd"), set(&[1, 2, 3, 4]));
    }
}
