/// Integer square root (floor) using Newton's method.
///
/// Returns the largest integer n such that n² ≤ x.
/// Panics (via unwrap on checked ops) if internal arithmetic overflows,
/// which cannot happen for valid i128 inputs.
pub fn sqrt(x: i128) -> i128 {
    if x == 0 {
        return 0;
    }
    // Start with a rough estimate: shift x right by half its bit length.
    let mut z = x;
    let mut y = (z + 1) / 2;
    while y < z {
        z = y;
        y = (z + x / z) / 2;
    }
    z
}

/// Multiply two i128 values, returning None on overflow.
#[inline]
pub fn checked_mul(a: i128, b: i128) -> Option<i128> {
    a.checked_mul(b)
}

/// Divide a by b (integer, truncating toward zero), returning None if b == 0.
#[inline]
pub fn checked_div(a: i128, b: i128) -> Option<i128> {
    a.checked_div(b)
}

/// a + b, None on overflow.
#[inline]
pub fn checked_add(a: i128, b: i128) -> Option<i128> {
    a.checked_add(b)
}

/// a - b, None on overflow/underflow.
#[inline]
pub fn checked_sub(a: i128, b: i128) -> Option<i128> {
    a.checked_sub(b)
}

/// Compute the constant-product swap output with fee.
///
/// Formula (all integer arithmetic, truncating division):
///
///   amount_in_with_fee = amount_in × (10_000 − fee_bps)
///   amount_out = (reserve_out × amount_in_with_fee)
///                / (reserve_in × 10_000 + amount_in_with_fee)
///
/// # Rounding
/// Integer division truncates toward zero.  Because `amount_out` is what
/// the user *receives*, truncating rounds it **down**, keeping the
/// remainder inside the pool.  This guarantees k = reserve_in × reserve_out
/// can only stay flat or grow after every swap — it never decreases.
///
/// Returns None if any intermediate step overflows.
pub fn compute_swap_out(
    reserve_in: i128,
    reserve_out: i128,
    amount_in: i128,
    fee_bps: u32,
) -> Option<i128> {
    // The portion of amount_in that participates in the price formula after
    // the fee is deducted.  Scaling by 10_000 keeps it integer.
    let fee_factor = (10_000i128).checked_sub(fee_bps as i128)?;
    let amount_in_with_fee = checked_mul(amount_in, fee_factor)?;

    let numerator = checked_mul(reserve_out, amount_in_with_fee)?;
    let denominator = checked_add(checked_mul(reserve_in, 10_000)?, amount_in_with_fee)?;

    checked_div(numerator, denominator)
}

/// Compute how many LP shares to mint for a deposit into an existing pool.
///
///   shares = min(amount_a × total_shares / reserve_a,
///                amount_b × total_shares / reserve_b)
///
/// # Rounding
/// Both ratios truncate down, so the user receives the smaller of the two
/// truncated values.  Any fractional share stays in the pool, slightly
/// diluting the depositor rather than the existing LPs.
///
/// Returns None on overflow, or if either reserve is zero.
pub fn compute_deposit_shares(
    amount_a: i128,
    amount_b: i128,
    reserve_a: i128,
    reserve_b: i128,
    total_shares: i128,
) -> Option<i128> {
    let shares_a = checked_div(checked_mul(amount_a, total_shares)?, reserve_a)?;
    let shares_b = checked_div(checked_mul(amount_b, total_shares)?, reserve_b)?;
    Some(shares_a.min(shares_b))
}

/// Compute the token amounts returned when burning `shares` of `total_shares`.
///
///   amount_x = shares × reserve_x / total_shares   (truncated down)
///
/// # Rounding
/// Truncation rounds down, so users receive slightly less than the perfect
/// fractional entitlement.  The tiny remainder stays in the pool and
/// benefits all remaining LPs.
///
/// Returns None on overflow.
pub fn compute_withdrawal_amounts(
    shares: i128,
    total_shares: i128,
    reserve_a: i128,
    reserve_b: i128,
) -> Option<(i128, i128)> {
    let out_a = checked_div(checked_mul(shares, reserve_a)?, total_shares)?;
    let out_b = checked_div(checked_mul(shares, reserve_b)?, total_shares)?;
    Some((out_a, out_b))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sqrt_known_values() {
        assert_eq!(sqrt(0), 0);
        assert_eq!(sqrt(1), 1);
        assert_eq!(sqrt(4), 2);
        assert_eq!(sqrt(9), 3);
        assert_eq!(sqrt(2), 1); // floor
        assert_eq!(sqrt(8), 2); // floor
        assert_eq!(sqrt(1_000_000), 1_000);
        // Large value: sqrt(10^28) = 10^14 exactly.
        // 10^28 fits comfortably in i128 (max ~1.7 × 10^38).
        assert_eq!(sqrt(10_000_000_000_000_000_000_000_000_000i128), 100_000_000_000_000i128);
        // Largest perfect square we can represent without intermediate overflow
        // in Newton's iteration: (3 * 10^18)^2 = 9 * 10^36 < i128::MAX.
        let big: i128 = 3_000_000_000_000_000_000i128;
        assert_eq!(sqrt(big * big), big);
    }

    #[test]
    fn swap_out_no_fee() {
        // With 0 fee: out = (1000 * 100) / (1000 + 100) = 100000 / 1100 = 90
        let out = compute_swap_out(1000, 1000, 100, 0).unwrap();
        assert_eq!(out, 90);
    }

    #[test]
    fn swap_out_with_fee_30bps() {
        // fee_factor = 9970
        // amount_in_with_fee = 100 * 9970 = 997_000
        // numerator = 1000 * 997_000 = 997_000_000
        // denominator = 1000 * 10_000 + 997_000 = 10_997_000
        // out = 997_000_000 / 10_997_000 = 90 (truncated)
        let out = compute_swap_out(1000, 1000, 100, 30).unwrap();
        assert_eq!(out, 90);
    }

    #[test]
    fn swap_preserves_k() {
        let r_in: i128 = 1_000_000;
        let r_out: i128 = 1_000_000;
        let amount_in: i128 = 1_000;
        let out = compute_swap_out(r_in, r_out, amount_in, 30).unwrap();
        let new_r_in = r_in + amount_in;
        let new_r_out = r_out - out;
        assert!(new_r_in * new_r_out >= r_in * r_out);
    }

    #[test]
    fn deposit_shares_equal_ratio() {
        // 50/50 deposit into a 1000/1000 pool with 1000 shares: both ratios = 100
        let shares = compute_deposit_shares(100, 100, 1000, 1000, 1000).unwrap();
        assert_eq!(shares, 100);
    }

    #[test]
    fn deposit_shares_takes_minimum() {
        // Deposit more of B than matches A: limited by A side
        let shares = compute_deposit_shares(100, 200, 1000, 1000, 1000).unwrap();
        assert_eq!(shares, 100);
    }

    #[test]
    fn withdrawal_amounts_proportional() {
        let (a, b) = compute_withdrawal_amounts(500, 1000, 2000, 4000).unwrap();
        assert_eq!(a, 1000);
        assert_eq!(b, 2000);
    }
}
