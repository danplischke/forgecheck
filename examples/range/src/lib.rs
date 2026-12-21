//! Inclusive ranges.
pub fn valid(start: u64, end: u64) -> bool {
    start <= end
}

#[cfg(test)]
mod tests {
    #[forgecheck::verifies("REQ-427", "REQ-428")]
    #[test]
    fn boundary() {
        assert!(!super::valid(3, 2));
        assert!(super::valid(2, 2));
    }
}
