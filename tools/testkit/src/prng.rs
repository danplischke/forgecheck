//! Deterministic pseudo-random numbers for the property harness and the
//! simulator. Phase plan E0, 2.2 and 6.2: "SplitMix64 seeds xoshiro256**,
//! and `fork(label)` derives an independent stream so that a new consumer
//! does not shift the others."
//!
//! Both generators are by David Blackman and Sebastiano Vigna, who placed
//! their reference code in the public domain (<https://prng.di.unimi.it/>,
//! `splitmix64.c` and `xoshiro256starstar.c`). The update rules below are
//! written from the description in those files; the tests compare the output
//! with what the reference C code prints.
//!
//! Nothing here is fit for cryptography.

/// SplitMix64: a 64-bit state that advances by a fixed odd constant, and an
/// output function that mixes it. Used to turn one 64-bit seed into the 256
/// bits of state of [`Xoshiro256ss`], as the authors suggest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SplitMix64 {
    state: u64,
}

impl SplitMix64 {
    /// A generator whose state is `seed`. Every value is a valid seed.
    pub fn new(seed: u64) -> SplitMix64 {
        SplitMix64 { state: seed }
    }

    /// The next 64 bits.
    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
}

/// xoshiro256** 1.0: 256 bits of state, 64 bits per step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Xoshiro256ss {
    state: [u64; 4],
}

impl Xoshiro256ss {
    /// A generator whose four state words are the first four outputs of
    /// [`SplitMix64`] started at `seed`.
    pub fn from_seed(seed: u64) -> Xoshiro256ss {
        Xoshiro256ss::filled_from(&mut SplitMix64::new(seed))
    }

    /// A generator with exactly this state, or `None` for the state that is
    /// zero everywhere, which the generator can never leave.
    pub fn from_state(state: [u64; 4]) -> Option<Xoshiro256ss> {
        if state == [0; 4] {
            None
        } else {
            Some(Xoshiro256ss { state })
        }
    }

    /// The state is the next four outputs of `seeder`. SplitMix64's output
    /// function is a bijection of its state, which takes a different value
    /// at each of four consecutive steps, so the four words differ and are
    /// not all zero.
    fn filled_from(seeder: &mut SplitMix64) -> Xoshiro256ss {
        let a = seeder.next_u64();
        let b = seeder.next_u64();
        let c = seeder.next_u64();
        let d = seeder.next_u64();
        Xoshiro256ss {
            state: [a, b, c, d],
        }
    }

    /// The next 64 bits.
    pub fn next_u64(&mut self) -> u64 {
        let [s0, s1, s2, s3] = self.state;
        let result = s1.wrapping_mul(5).rotate_left(7).wrapping_mul(9);
        let t = s1 << 17;
        let s2 = s2 ^ s0;
        let s3 = s3 ^ s1;
        let s1 = s1 ^ s2;
        let s0 = s0 ^ s3;
        self.state = [s0, s1, s2 ^ t, s3.rotate_left(45)];
        result
    }

    /// A number below `n`, every value equally likely; `None` when `n` is 0,
    /// in which case nothing is drawn.
    ///
    /// The rule, stated so that another implementation can reproduce the
    /// draws: let `r` be 2^64 mod `n`. Draw 64 bits until the draw `x` is at
    /// least `r`; the result is `x` mod `n`. The draws that are kept number
    /// 2^64 − `r`, a multiple of `n`, so every remainder occurs equally
    /// often. At least one draw is made, also for `n` = 1.
    pub fn below(&mut self, n: u64) -> Option<u64> {
        // 2^64 mod n, computed as (2^64 − n) mod n; `None` when n is 0.
        let threshold = n.wrapping_neg().checked_rem(n)?;
        loop {
            let x = self.next_u64();
            if x >= threshold {
                return x.checked_rem(n);
            }
        }
    }

    /// An independent generator for the consumer named `label`. The parent
    /// is not advanced, so adding a consumer does not change what the parent
    /// or any other consumer draws; the same parent state and label always
    /// give the same child.
    ///
    /// The rule: start a [`SplitMix64`] at the first state word. For each of
    /// the other three state words, then the length of the label in bytes,
    /// then each byte of the label, replace the SplitMix64 state by its next
    /// output XOR that word. The child's four state words are the next four
    /// outputs.
    pub fn fork(&self, label: &str) -> Xoshiro256ss {
        let [s0, s1, s2, s3] = self.state;
        let mut mixer = SplitMix64::new(s0);
        let length = u64::try_from(label.len()).unwrap_or(u64::MAX);
        let words = [s1, s2, s3, length]
            .into_iter()
            .chain(label.bytes().map(u64::from));
        for word in words {
            mixer = SplitMix64::new(mixer.next_u64() ^ word);
        }
        Xoshiro256ss::filled_from(&mut mixer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // How the expected outputs of the two generators were obtained (phase
    // plan E0, 4.1: "against the authors' reference C code, run once outside
    // the repository and cited"). On 2026-12-07 these files were fetched
    // into an empty scratch directory:
    //
    //   https://prng.di.unimi.it/splitmix64.c (redirects to splitmix.c)
    //     SHA-256 920282fcf60da413d5d823b4049b4962db16816de59d5cc63507d816f2938742
    //   https://prng.di.unimi.it/xoshiro256starstar.c
    //     SHA-256 01d518abeb28cdfc86d2d019f0ae4678fff37f25bc306c7367ee5298a7f443a7
    //   https://prng.di.unimi.it/f2x.c (included by the second file for its
    //     arbitrary-jump functions, which were not called)
    //     SHA-256 62e9b22bd882c6dade29a57cabcd079abf83522218415e3e9a95a4e6086dac99
    //
    // and a main program of ours included both, renaming each file's `next`
    // with `#define`, and printed with `%016llx`: for seed 0 and seed 1 the
    // first five values of SplitMix64's `next()` with `x = seed`; then, with
    // `x = seed` again and `s[0..4]` filled from four calls of SplitMix64's
    // `next()`, the first five values of xoshiro256**'s `next()`. Built with
    // `cc -std=c99 -O1` (Apple clang, arm64). The numbers below are that
    // program's output, pasted.
    const SPLITMIX_SEED_0: [u64; 5] = [
        0xe220a8397b1dcdaf,
        0x6e789e6aa1b965f4,
        0x06c45d188009454f,
        0xf88bb8a8724c81ec,
        0x1b39896a51a8749b,
    ];
    const SPLITMIX_SEED_1: [u64; 5] = [
        0x910a2dec89025cc1,
        0xbeeb8da1658eec67,
        0xf893a2eefb32555e,
        0x71c18690ee42c90b,
        0x71bb54d8d101b5b9,
    ];
    const XOSHIRO_SEED_0: [u64; 5] = [
        0x99ec5f36cb75f2b4,
        0xbf6e1f784956452a,
        0x1a5f849d4933e6e0,
        0x6aa594f1262d2d2c,
        0xbba5ad4a1f842e59,
    ];
    const XOSHIRO_SEED_1: [u64; 5] = [
        0xb3f2af6d0fc710c5,
        0x853b559647364cea,
        0x92f89756082a4514,
        0x642e1c7bc266a3a7,
        0xb27a48e29a233673,
    ];

    fn take5(mut next: impl FnMut() -> u64) -> [u64; 5] {
        [next(), next(), next(), next(), next()]
    }

    // spec: none - Blackman and Vigna, `splitmix64.c`; phase plan E0, 4.1:
    // "first five outputs of SplitMix64 ... for seeds 0 and 1 against the
    // authors' reference C code". Values: see the comment above.
    #[test]
    fn splitmix64_matches_the_reference_code_for_seeds_0_and_1() {
        let mut zero = SplitMix64::new(0);
        assert_eq!(take5(|| zero.next_u64()), SPLITMIX_SEED_0);
        let mut one = SplitMix64::new(1);
        assert_eq!(take5(|| one.next_u64()), SPLITMIX_SEED_1);
    }

    // spec: none - Blackman and Vigna, `xoshiro256starstar.c`; phase plan
    // E0, 4.1: "first five outputs of ... xoshiro256** for seeds 0 and 1
    // against the authors' reference C code", and 6.2: "SplitMix64 seeds
    // xoshiro256**". Values: see the comment above.
    #[test]
    fn xoshiro256ss_matches_the_reference_code_for_seeds_0_and_1() {
        let mut zero = Xoshiro256ss::from_seed(0);
        assert_eq!(take5(|| zero.next_u64()), XOSHIRO_SEED_0);
        let mut one = Xoshiro256ss::from_seed(1);
        assert_eq!(take5(|| one.next_u64()), XOSHIRO_SEED_1);
    }

    // spec: none - Blackman and Vigna, `xoshiro256starstar.c`: "If you have
    // a 64-bit seed, we suggest to seed a SplitMix generator and use its
    // output to fill s." The state after seeding is the first four reference
    // outputs of SplitMix64, in order.
    #[test]
    fn seeding_fills_the_state_from_splitmix64() {
        let [a, b, c, d, _] = SPLITMIX_SEED_0;
        assert_eq!(
            Some(Xoshiro256ss::from_seed(0)),
            Xoshiro256ss::from_state([a, b, c, d])
        );
    }

    // spec: none - Blackman and Vigna, `xoshiro256starstar.c`: "The state
    // must be seeded so that it is not everywhere zero."
    #[test]
    fn the_all_zero_state_is_refused() {
        assert_eq!(Xoshiro256ss::from_state([0; 4]), None);
        for i in 0..4 {
            let mut state = [0; 4];
            state[i] = 1;
            assert!(Xoshiro256ss::from_state(state).is_some(), "{i}");
        }
    }

    // spec: none - Blackman and Vigna, `xoshiro256starstar.c`, the function
    // `next`, worked by hand from the state (0, 1, 0, 0). The output is
    // rotl(s1 × 5, 7) × 9. Step 1: s1 = 1, so 5 << 7 = 640, × 9 = 5760; the
    // state becomes (1, 1, 2^17, 2^45). Step 2: s1 = 1 again, 5760; the
    // state becomes (2^45, 2^17, 1, 2^45 + 2^26). Step 3: s1 = 2^17, so
    // 5 × 2^17 << 7 = 5 × 2^24, × 9 = 45 × 2^24 = 754,974,720.
    #[test]
    fn xoshiro256ss_step_by_hand() {
        let mut g = Xoshiro256ss::from_state([0, 1, 0, 0]).unwrap();
        assert_eq!(g.next_u64(), 5760);
        assert_eq!(
            Some(g.clone()),
            Xoshiro256ss::from_state([1, 1, 1 << 17, 1 << 45])
        );
        assert_eq!(g.next_u64(), 5760);
        assert_eq!(
            Some(g.clone()),
            Xoshiro256ss::from_state([1 << 45, 1 << 17, 1, (1 << 45) + (1 << 26)])
        );
        assert_eq!(g.next_u64(), 754_974_720);
    }

    // spec: none - phase plan E0, 4.1: "`below(n)` < n". For every n from 1
    // to 300, and for the largest n, every one of 50 draws is below n; n = 0
    // has no answer and draws nothing.
    #[test]
    fn below_is_below() {
        let mut g = Xoshiro256ss::from_seed(7);
        for n in (1..=300).chain([u64::MAX]) {
            for _ in 0..50 {
                let x = g.below(n).unwrap();
                assert!(x < n, "{x} is not below {n}");
            }
        }
        let before = g.clone();
        assert_eq!(g.below(0), None);
        assert_eq!(g, before);
    }

    // spec: none - phase plan E0, 6.6: the simulator's choice is
    // `below(number of runnable tasks)`, and tests derive it "from an
    // independent xoshiro256** implementation", so the rule must be exact.
    // For n = 2^32 nothing is rejected (2^64 mod 2^32 = 0) and the result is
    // the low half of each reference output. For n = 1 the result is 0 and
    // one draw is used.
    #[test]
    fn below_a_power_of_two_is_the_remainder_of_each_draw() {
        let mut g = Xoshiro256ss::from_seed(0);
        assert_eq!(g.below(1 << 32), Some(0xcb75f2b4));
        assert_eq!(g.below(1 << 32), Some(0x4956452a));
        assert_eq!(g.below(1), Some(0));
        assert_eq!(g.next_u64(), XOSHIRO_SEED_0[3]);
    }

    // spec: none - the rule in the documentation of `below`, worked by hand
    // for n = 2^63 + 1 on the reference outputs for seed 0. 2^64 mod n is
    // 2^63 − 1, so a draw below 0x7fffffffffffffff is rejected. Draw 1,
    // 0x99ec5f36cb75f2b4, is kept: minus n = 0x19ec5f36cb75f2b3. Draw 2,
    // 0xbf6e1f784956452a, is kept: 0x3f6e1f7849564529. Draws 3 and 4
    // (0x1a5f…, 0x6aa5…) are rejected; draw 5, 0xbba5ad4a1f842e59, is kept:
    // 0x3ba5ad4a1f842e58.
    #[test]
    fn below_rejects_the_draws_that_would_bias_the_result() {
        let n = (1 << 63) + 1;
        let mut g = Xoshiro256ss::from_seed(0);
        assert_eq!(g.below(n), Some(0x19ec5f36cb75f2b3));
        assert_eq!(g.below(n), Some(0x3f6e1f7849564529));
        assert_eq!(g.below(n), Some(0x3ba5ad4a1f842e58));
    }

    // spec: none - the rule in the documentation of `below`, at its
    // boundary. From the state (0, 1, 0, 0) the draws are 5760, 5760,
    // 754,974,720 (`xoshiro256ss_step_by_hand`). For n = 2^64 − 5760 the
    // remainder 2^64 mod n is 5760, and a draw equal to it is kept: the
    // result is 5760. For n = 2^64 − 5761 the remainder is 5761, both draws
    // of 5760 are rejected, and the result is the third draw.
    #[test]
    fn below_keeps_a_draw_equal_to_the_threshold_and_rejects_one_less() {
        let mut kept = Xoshiro256ss::from_state([0, 1, 0, 0]).unwrap();
        assert_eq!(kept.below(u64::MAX - 5759), Some(5760));
        let mut rejected = Xoshiro256ss::from_state([0, 1, 0, 0]).unwrap();
        assert_eq!(rejected.below(u64::MAX - 5760), Some(754_974_720));
    }

    // spec: none - phase plan E0, 6.2: "`fork(label)` derives an independent
    // stream so that a new consumer does not shift the others". Forking
    // leaves the parent where it was: its outputs are still the reference
    // outputs.
    #[test]
    fn fork_does_not_advance_the_parent() {
        let mut parent = Xoshiro256ss::from_seed(0);
        let _ = parent.fork("a");
        let _ = parent.fork("b");
        assert_eq!(take5(|| parent.next_u64()), XOSHIRO_SEED_0);
    }

    // spec: none - phase plan E0, 6.2, and the rule in the documentation of
    // `fork`. Expected values from an independent implementation of that
    // rule and of both generators in Python 3 (integers masked to 64 bits),
    // run once on 2026-12-07; its xoshiro256** reproduced the five reference
    // outputs for seed 0 above. For the parent seeded with 0 it printed the
    // child's state and first two outputs for the labels "", "a" and "sim".
    #[test]
    fn fork_follows_its_documented_rule() {
        let parent = Xoshiro256ss::from_seed(0);
        let cases: [(&str, [u64; 4], [u64; 2]); 3] = [
            (
                "",
                [
                    0x60d54fac89a9a197,
                    0xe323711c7596d9b0,
                    0x5d7813f487e6cf5e,
                    0xd8279c547a17596d,
                ],
                [0x9d710055c221f9ef, 0x7efa84e2a2a0240c],
            ),
            (
                "a",
                [
                    0xb46731c075e92380,
                    0x17cf2482853bcae7,
                    0x6293bed1213a3262,
                    0xa89437e1e94e140a,
                ],
                [0xb4b578b5c1554f93, 0xbe947df2f73ff3fb],
            ),
            (
                "sim",
                [
                    0x1fd68d4a1d2455cd,
                    0xffe84af4f9982d73,
                    0xf9a22292b6d75502,
                    0xda7e74c593a44335,
                ],
                [0xea9687efdffe9ff7, 0x4a24653e6b850840],
            ),
        ];
        for (label, state, outputs) in cases {
            let mut child = parent.fork(label);
            assert_eq!(
                Some(child.clone()),
                Xoshiro256ss::from_state(state),
                "{label:?}"
            );
            assert_eq!([child.next_u64(), child.next_u64()], outputs, "{label:?}");
        }
    }

    // spec: none - phase plan E0, 6.2: an "independent stream". The same
    // label gives the same child; another label, another parent state, or
    // the parent itself give other streams.
    #[test]
    fn fork_depends_on_the_label_and_on_the_parent_state() {
        let parent = Xoshiro256ss::from_seed(0);
        assert_eq!(parent.fork("sim"), parent.fork("sim"));
        assert_ne!(parent.fork("sim"), parent.fork("sin"));
        assert_ne!(parent.fork("ab"), parent.fork("ba"));
        assert_ne!(parent.fork(""), parent);
        let mut advanced = parent.clone();
        advanced.next_u64();
        assert_ne!(parent.fork("sim"), advanced.fork("sim"));
        // Each of the four state words matters.
        let base = [1, 2, 3, 4];
        for i in 0..4 {
            let mut other = base;
            other[i] ^= 1 << 40;
            assert_ne!(
                Xoshiro256ss::from_state(base).unwrap().fork("x"),
                Xoshiro256ss::from_state(other).unwrap().fork("x"),
                "{i}"
            );
        }
    }
}
