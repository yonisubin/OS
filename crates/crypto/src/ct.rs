//! Constant-time helpers.

/// Compares two byte strings without an early exit.
pub fn eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut d = 0u8;
    for (x, y) in a.iter().zip(b) {
        d |= x ^ y;
    }
    // Avoid letting the optimizer turn this into a branch on `d`.
    core::hint::black_box(d) == 0
}
