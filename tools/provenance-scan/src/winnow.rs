//! k-gram hashes and winnowing. Phase plan E0, 6.11: "per function, winnow
//! the k-gram hashes (k = 12, w = 8 [E]: any shared run of 19 tokens is
//! detected)".
//!
//! Source: S. Schleimer, D. S. Wilkerson, A. Aiken, "Winnowing: Local
//! Algorithms for Document Fingerprinting", SIGMOD 2003. Section 3 defines
//! the k-grams and their hashes; section 3, "Definition 1 (Winnowing)":
//! "In each window select the minimum hash value. If there is more than
//! one hash with the minimum value, select the rightmost occurrence. Now
//! save all selected hashes as the fingerprints of the document." With
//! windows of w hashes this finds every match of at least t = w + k - 1
//! tokens (section 3: w = t - k + 1; Lemma 1 for the guarantee). Written
//! from the paper's text; no code of a plagiarism detector was used.

use crate::raw::fnv;

/// The length of a k-gram, in tokens of the shared alphabet.
pub const K: usize = 12;
/// The length of a window, in k-gram hashes.
pub const W: usize = 8;

/// A fingerprint: a selected k-gram hash and the index of the k-gram's
/// first token.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Print {
    /// The hash.
    pub hash: u64,
    /// The position of the k-gram in the sequence of tokens.
    pub pos: usize,
}

/// The hash of every run of `k` consecutive items of `classes`, in order:
/// `classes.len() - k + 1` hashes, none when there are fewer than `k`
/// items or `k` is 0.
pub fn kgram_hashes(classes: &[u8], k: usize) -> Vec<u64> {
    if k == 0 {
        return Vec::new();
    }
    classes.windows(k).map(|gram| fnv(b'f', gram)).collect()
}

/// The fingerprints of the sequence `hashes` for windows of `w` hashes
/// (Definition 1 of the paper), in order of position. A sequence shorter
/// than one window is one window. `w` of 0 selects nothing.
pub fn winnow(hashes: &[u64], w: usize) -> Vec<Print> {
    if w == 0 || hashes.is_empty() {
        return Vec::new();
    }
    let mut found: Vec<Print> = Vec::new();
    // `w` is at most 8 in use, so each window is searched anew: O(n w).
    for (start, window) in hashes.windows(w.min(hashes.len())).enumerate() {
        let mut best = Print {
            hash: u64::MAX,
            pos: start,
        };
        for (offset, hash) in window.iter().enumerate() {
            // `<=`: of equal minima the rightmost.
            if *hash <= best.hash {
                best = Print {
                    hash: *hash,
                    pos: start + offset,
                };
            }
        }
        if found.last() != Some(&best) {
            found.push(best);
        }
    }
    found
}

/// The fingerprints of a function's tokens with the plan's `K` and `W`.
pub fn prints(classes: &[u8]) -> Vec<Print> {
    winnow(&kgram_hashes(classes, K), W)
}

#[cfg(test)]
mod tests {
    use super::*;
    use testkit::prop;

    fn pairs(prints: &[Print]) -> Vec<(u64, usize)> {
        prints.iter().map(|p| (p.hash, p.pos)).collect()
    }

    // spec: none - Schleimer, Wilkerson, Aiken 2003, figure 2: the
    // hypothetical hashes of (d), "77 74 42 17 98 50 17 98 8 88 67 39 77
    // 74 42 17 98", with windows of length 4 (e), give the fingerprints of
    // (f), "17 17 8 39 17", at the positions of (g): [17,3] [17,6] [8,8]
    // [39,11] [17,15].
    #[test]
    fn winnowing_selects_the_fingerprints_of_the_papers_figure_2() {
        let hashes = [
            77, 74, 42, 17, 98, 50, 17, 98, 8, 88, 67, 39, 77, 74, 42, 17, 98,
        ];
        assert_eq!(
            pairs(&winnow(&hashes, 4)),
            [(17, 3), (17, 6), (8, 8), (39, 11), (17, 15)]
        );
    }

    // spec: none - the same paper, Definition 1: "If there is more than one
    // hash with the minimum value, select the rightmost occurrence", and a
    // selected hash is saved once however many windows select it. By hand,
    // w = 3 over 5 5 5 5: windows (5 5 5) at 0 and 1 select positions 2
    // and 3. Over 1 2 3 4 5: every window's minimum is its first hash, at
    // 0, 1, 2. Over 5 4 3 2 1: the last of each window, 2, 3, 4.
    #[test]
    fn winnowing_takes_the_rightmost_minimum_and_saves_it_once() {
        assert_eq!(pairs(&winnow(&[5, 5, 5, 5], 3)), [(5, 2), (5, 3)]);
        assert_eq!(
            pairs(&winnow(&[1, 2, 3, 4, 5], 3)),
            [(1, 0), (2, 1), (3, 2)]
        );
        assert_eq!(
            pairs(&winnow(&[5, 4, 3, 2, 1], 3)),
            [(3, 2), (2, 3), (1, 4)]
        );
        // One window exactly, and w = 1: every hash is selected.
        assert_eq!(pairs(&winnow(&[9, 3, 7], 3)), [(3, 1)]);
        assert_eq!(pairs(&winnow(&[9, 3, 7], 1)), [(9, 0), (3, 1), (7, 2)]);
    }

    // spec: none - a choice of this step, where the paper says nothing: a
    // sequence shorter than one window is treated as one window, so that a
    // short function still has a fingerprint; no hashes, or windows of
    // length 0, give none.
    #[test]
    fn a_sequence_shorter_than_a_window_is_one_window() {
        assert_eq!(pairs(&winnow(&[9, 3, 7], 8)), [(3, 1)]);
        assert_eq!(pairs(&winnow(&[4], 8)), [(4, 0)]);
        assert_eq!(pairs(&winnow(&[], 8)), []);
        assert_eq!(pairs(&winnow(&[1, 2], 0)), []);
    }

    // spec: none - the same paper, section 3: a document of n tokens has
    // n - k + 1 k-grams; equal k-grams have equal hashes whatever stands
    // around them. The hash is FNV-1a 64 of the k class bytes after the
    // domain byte `f` (`raw::fnv`).
    #[test]
    fn there_is_one_hash_per_k_gram() {
        let hashes = kgram_hashes(&[1, 2, 3, 1, 2, 3], 3);
        assert_eq!(hashes.len(), 4);
        assert_eq!(hashes[0], fnv(b'f', &[1, 2, 3]));
        assert_eq!(hashes[1], fnv(b'f', &[2, 3, 1]));
        assert_eq!(hashes[2], fnv(b'f', &[3, 1, 2]));
        assert_eq!(hashes[3], hashes[0]);
        assert_eq!(kgram_hashes(&[1, 2, 3], 3).len(), 1);
        assert_eq!(kgram_hashes(&[1, 2], 3), []);
        assert_eq!(kgram_hashes(&[1, 2], 0), []);
        assert_eq!(kgram_hashes(&[], 3), []);
    }

    // spec: none - phase plan E0, 6.11: "k = 12, w = 8 [E]: any shared run
    // of 19 tokens is detected"; 19 = w + k - 1.
    #[test]
    fn the_plans_parameters_are_k_12_and_w_8() {
        assert_eq!((K, W, W + K - 1), (12, 8, 19));
        // 19 tokens are 8 k-grams, one window: one fingerprint. 20 tokens
        // of rising classes are 9 k-grams whose hashes are whatever FNV
        // gives; at least one and at most two fingerprints.
        let run: Vec<u8> = (0..19).collect();
        assert_eq!(prints(&run).len(), 1);
        assert_eq!(prints(&run[..11]).len(), 0);
        assert_eq!(prints(&run[..12]).len(), 1);
    }

    // spec: none - phase plan E0, 6.11: "k = 12, w = 8". Classes 1 to 19
    // are 8 k-grams, one window of 8, so one fingerprint. Of their 8
    // hashes the last is the smallest (FNV-1a 64 of `f` and the 12
    // classes, computed apart from this code with Python), so a window of
    // 7 would select a second one from the first seven.
    #[test]
    fn nineteen_tokens_are_one_window() {
        let run: Vec<u8> = (1..20).collect();
        let positions: Vec<usize> = prints(&run).iter().map(|p| p.pos).collect();
        assert_eq!(positions, [7]);
    }

    // spec: none - phase plan E0, 4.6: "winnowing: any run of at least
    // w + k - 1 shared tokens yields a shared fingerprint" (the guarantee
    // of the paper, section 3). Two sequences over 39 classes with
    // different surroundings share a run of 19 to 40 tokens; some
    // fingerprint hash must stand in both, and one whose k-gram lies in
    // the run.
    #[test]
    fn any_shared_run_of_w_plus_k_minus_1_tokens_shares_a_fingerprint() {
        prop::check(
            "winnow_guarantee",
            prop::cases(),
            |source| {
                let class = |source: &mut prop::Source| source.choice(38) as u8;
                let run_len = 19 + source.size(21);
                let run: Vec<u8> = (0..run_len).map(|_| class(source)).collect();
                let mut around = || -> Vec<u8> {
                    let n = source.size(60);
                    (0..n).map(|_| class(source)).collect()
                };
                let (a0, a1, b0, b1) = (around(), around(), around(), around());
                (run, a0, a1, b0, b1)
            },
            |(run, a0, a1, b0, b1)| {
                let a = [a0.as_slice(), run, a1].concat();
                let b = [b0.as_slice(), run, b1].concat();
                let (pa, pb) = (prints(&a), prints(&b));
                let inside = |prints: &[Print], before: usize| -> Vec<u64> {
                    prints
                        .iter()
                        .filter(|p| p.pos >= before && p.pos + K <= before + run.len())
                        .map(|p| p.hash)
                        .collect()
                };
                let in_a = inside(&pa, a0.len());
                let in_b = inside(&pb, b0.len());
                if in_a.iter().any(|hash| in_b.contains(hash)) {
                    Ok(())
                } else {
                    Err(format!(
                        "no shared fingerprint in the run: {pa:?} and {pb:?}"
                    ))
                }
            },
        );
    }
}
