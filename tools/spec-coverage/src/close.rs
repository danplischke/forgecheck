//! `untested --phase <p>` and `close <phase>`. Phase plan E0, 2.6: `close`
//! "refuses unless `untested --phase` is empty", and records, for the rows
//! of the project's own documents, the hash of the lines each quote stands
//! on, so that a later check can list the "rows whose source changed since
//! <phase>" (SC008).

use crate::check::{Checked, PHASES, closed_path};
use crate::rows::Status;

/// The rows of phase `phase` that keep it open, one line of text each: a
/// row that is still `planned`, a `tested` row that no test of the commit
/// tier carries, a `deviation` whose named test does not exist.
pub fn untested(checked: &Checked, phase: &str) -> Vec<String> {
    checked
        .rows
        .iter()
        .filter(|row| row.phase.as_deref() == Some(phase))
        // A replaced row needs no test (rules, "Requirement list").
        .filter(|row| !row.replaced)
        .filter_map(|row| {
            let why = match row.status {
                Status::Planned => "planned",
                Status::Tested if row.tests == 0 => "tested, but no test carries it",
                Status::Deviation if !row.named_test => "deviation, but its test does not exist",
                _ => return None,
            };
            Some(format!("{} {}:{}: {why}", row.id, row.file, row.line))
        })
        .collect()
}

/// What `close` decided.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Closing {
    /// The phase stays open: the lines of [`untested`].
    Refused(Vec<String>),
    /// The phase is closed once these files are written: path and content.
    Files(Vec<(String, String)>),
}

/// Closes `phase`: the new content of the list of closed phases and of the
/// file of hashes, or the rows that forbid it. `None` when the phase is
/// closed already.
pub fn close(checked: &Checked, phase: &str) -> Option<Closing> {
    if checked.closed.iter().any(|closed| closed == phase) {
        return None;
    }
    let open = untested(checked, phase);
    if !open.is_empty() {
        return Some(Closing::Refused(open));
    }
    let mut phases = String::from("phase\n");
    for closed in checked.closed.iter().map(String::as_str).chain([phase]) {
        phases.push_str(closed);
        phases.push('\n');
    }
    let mut hashes = String::from("id\tsha256\n");
    for row in &checked.rows {
        if let Some(source) = row.source.as_ref().filter(|source| source.own) {
            hashes.push_str(&format!("{}\t{}\n", row.id, source.hash));
        }
    }
    Some(Closing::Files(vec![
        (closed_path(phase), hashes),
        (PHASES.to_string(), phases),
    ]))
}
