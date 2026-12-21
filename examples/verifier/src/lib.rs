pub fn valid(start: u32, end: u32) -> bool {
    start <= end
}

pub fn even(value: u32) -> bool {
    value % 2 == 0
}

#[cfg(test)]
mod tests {
    #[forgecheck::verifies("BOUNDARY")]
    #[test]
    fn boundary() {
        assert!(super::valid(2, 2));
    }

    #[forgecheck::verifies("VACUOUS")]
    #[test]
    fn placeholder() {
        // This comment should not count as a call to valid().
        assert!(true);
    }

    #[forgecheck::verifies("IGNORED")]
    #[test]
    #[ignore]
    fn ignored() {
        assert!(super::valid(1, 2));
    }

    #[forgecheck::verifies("DISABLED")]
    #[cfg(any())]
    #[test]
    fn disabled() {
        assert!(super::valid(1, 2));
    }

    #[forgecheck::verifies("WEAK")]
    #[test]
    fn misses_equality() {
        assert!(super::valid(1, 2));
    }
}
