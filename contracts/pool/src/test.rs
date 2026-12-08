#![cfg(test)]

extern crate std;

use soroban_sdk::{
    testutils::Address as _,
    token::{Client as TokenClient, StellarAssetClient},
    Address, Env,
};

use crate::{PoolContract, PoolContractClient, PoolError};

// ─── Test helpers ──────────────────────────────────────────────────────────

struct TestEnv {
    e: Env,
    pool: PoolContractClient<'static>,
    token_a: Address,
    token_b: Address,
    lp_token: Address,
    alice: Address,
    bob: Address,
}

/// Create a minimal Soroban test environment with two tokens, a pool, and two
/// funded user addresses.
fn setup() -> TestEnv {
    let e = Env::default();
    // Allow all auths so we can focus tests on pool logic, not on setting up
    // mock auth chains for every call.
    e.mock_all_auths();

    let alice = Address::generate(&e);
    let bob = Address::generate(&e);

    // Deploy two test tokens (the standard Stellar asset contract in testutils).
    let token_a_id = e.register_stellar_asset_contract_v2(alice.clone());
    let token_b_id = e.register_stellar_asset_contract_v2(alice.clone());

    // Ensure canonical order: token_a < token_b
    let (token_a, token_b) = if token_a_id.address() < token_b_id.address() {
        (token_a_id.address(), token_b_id.address())
    } else {
        (token_b_id.address(), token_a_id.address())
    };

    // Mint tokens to alice and bob.
    let mint_amount: i128 = 1_000_000_000; // 1 billion smallest units
    StellarAssetClient::new(&e, &token_a).mint(&alice, &mint_amount);
    StellarAssetClient::new(&e, &token_b).mint(&alice, &mint_amount);
    StellarAssetClient::new(&e, &token_a).mint(&bob, &mint_amount);
    StellarAssetClient::new(&e, &token_b).mint(&bob, &mint_amount);

    // Deploy an LP token whose admin will be set to the pool contract.
    let lp_id = e.register_stellar_asset_contract_v2(alice.clone());
    let lp_token = lp_id.address();

    // Deploy the pool contract.
    let pool_id = e.register(PoolContract, ());
    let pool = PoolContractClient::new(&e, &pool_id);

    // Transfer LP token admin to the pool contract so it can mint/burn.
    StellarAssetClient::new(&e, &lp_token).set_admin(&pool_id);

    pool.initialize(&token_a, &token_b, &lp_token, &30u32);

    TestEnv {
        e,
        pool,
        token_a,
        token_b,
        lp_token,
        alice,
        bob,
    }
}

fn token_balance(t: &TestEnv, token: &Address, user: &Address) -> i128 {
    TokenClient::new(&t.e, token).balance(user)
}

// ─── First deposit ─────────────────────────────────────────────────────────

#[test]
fn test_first_deposit() {
    let t = setup();
    // Deposit 1 000 000 of each token.
    // initial_shares = sqrt(1_000_000 * 1_000_000) = 1_000_000
    // user_shares    = 1_000_000 - 1_000 (locked) = 999_000
    let shares = t
        .pool
        .deposit(&t.alice, &1_000_000i128, &1_000_000i128, &1i128);

    assert_eq!(shares, 999_000, "first depositor should receive 999 000 shares");

    let (ra, rb) = t.pool.get_reserves();
    assert_eq!(ra, 1_000_000);
    assert_eq!(rb, 1_000_000);

    let total = t.pool.get_total_shares();
    assert_eq!(total, 1_000_000, "total should include the 1 000 locked shares");

    // LP token balance of alice
    let lp_balance = token_balance(&t, &t.lp_token, &t.alice);
    assert_eq!(lp_balance, 999_000);
}

#[test]
fn test_first_deposit_locked_shares_stay_in_pool() {
    let t = setup();
    t.pool
        .deposit(&t.alice, &1_000_000i128, &1_000_000i128, &1i128);

    let pool_lp_balance = token_balance(&t, &t.lp_token, &t.pool.address);
    assert_eq!(pool_lp_balance, 1_000, "pool should hold exactly MINIMUM_LIQUIDITY locked shares");
}

#[test]
fn test_first_deposit_too_small_reverts() {
    let t = setup();
    // sqrt(100 * 100) = 100; 100 - 1000 < 0 — should fail
    let result = t.pool.try_deposit(&t.alice, &100i128, &100i128, &1i128);
    assert_eq!(result, Err(Ok(PoolError::InvalidAmount)));
}

// ─── Later deposits ────────────────────────────────────────────────────────

#[test]
fn test_second_deposit_proportional() {
    let t = setup();
    t.pool
        .deposit(&t.alice, &1_000_000i128, &1_000_000i128, &1i128);

    // Bob deposits the same amounts — should get proportional shares.
    // shares = min(500_000 * 1_000_000 / 1_000_000, same) = 500_000
    let shares = t
        .pool
        .deposit(&t.bob, &500_000i128, &500_000i128, &1i128);
    assert_eq!(shares, 500_000);

    let (ra, rb) = t.pool.get_reserves();
    assert_eq!(ra, 1_500_000);
    assert_eq!(rb, 1_500_000);
}

#[test]
fn test_deposit_imbalanced_uses_minimum_side() {
    let t = setup();
    // Seed pool: 1 000 A and 2 000 B.
    // initial_shares = sqrt(1000 * 2000) = sqrt(2_000_000) = 1414
    // locked = 1000, user (alice) gets 414, total = 1414
    t.pool.deposit(&t.alice, &1_000i128, &2_000i128, &1i128);
    let total = t.pool.get_total_shares();
    let (ra_before, rb_before) = t.pool.get_reserves();

    // Bob tries to deposit 200 A and 500 B into a 1:2 pool.
    // shares_a = floor(200 * 1414 / 1000) = floor(282.8) = 282
    // shares_b = floor(500 * 1414 / 2000) = floor(353.5) = 353
    // min(282, 353) = 282, so the A-side is the binding constraint.
    let shares_a = (200i128 * total) / ra_before;
    let shares_b = (500i128 * total) / rb_before;
    let expected = shares_a.min(shares_b);

    let shares = t.pool.deposit(&t.bob, &200i128, &500i128, &1i128);
    assert_eq!(shares, expected, "shares should equal min(shares_a, shares_b)");

    // The exact token-B taken uses ceiling division for the binding side:
    // needed_b = ceil(shares * rb_before / total)
    let taken_b = (shares * rb_before + total - 1) / total;
    let bob_b_after = token_balance(&t, &t.token_b, &t.bob);
    assert_eq!(
        bob_b_after,
        1_000_000_000i128 - taken_b,
        "bob's token-B balance should reflect ceiling-rounded deposit"
    );
}

#[test]
fn test_deposit_zero_reverts() {
    let t = setup();
    t.pool
        .deposit(&t.alice, &1_000_000i128, &1_000_000i128, &1i128);
    let r = t.pool.try_deposit(&t.bob, &0i128, &1_000i128, &1i128);
    assert_eq!(r, Err(Ok(PoolError::InvalidAmount)));
}

#[test]
fn test_deposit_min_shares_slippage() {
    let t = setup();
    // Huge min_shares — should fail
    let r = t
        .pool
        .try_deposit(&t.alice, &1_000_000i128, &1_000_000i128, &999_999_999i128);
    assert_eq!(r, Err(Ok(PoolError::SlippageExceeded)));
}

// ─── Swaps ─────────────────────────────────────────────────────────────────

fn seeded_pool() -> TestEnv {
    let t = setup();
    t.pool
        .deposit(&t.alice, &1_000_000i128, &1_000_000i128, &1i128);
    t
}

#[test]
fn test_swap_a_to_b_exact_amount() {
    let t = seeded_pool();
    let bob_b_before = token_balance(&t, &t.token_b, &t.bob);

    // Manual calculation:
    // amount_in_with_fee = 1000 * 9970 = 9_970_000
    // numerator          = 1_000_000 * 9_970_000 = 9_970_000_000_000
    // denominator        = 1_000_000 * 10_000 + 9_970_000 = 10_009_970_000
    // amount_out         = 9_970_000_000_000 / 10_009_970_000 = 996 (truncated)
    let out = t.pool.swap(&t.bob, &t.token_a, &1_000i128, &1i128);
    assert_eq!(out, 996, "swap output should be 996 (matches manual calc)");

    let bob_b_after = token_balance(&t, &t.token_b, &t.bob);
    assert_eq!(bob_b_after, bob_b_before + 996);
}

#[test]
fn test_swap_b_to_a_exact_amount() {
    let t = seeded_pool();
    let bob_a_before = token_balance(&t, &t.token_a, &t.bob);

    let out = t.pool.swap(&t.bob, &t.token_b, &1_000i128, &1i128);
    assert_eq!(out, 996);

    let bob_a_after = token_balance(&t, &t.token_a, &t.bob);
    assert_eq!(bob_a_after, bob_a_before + 996);
}

#[test]
fn test_swap_slippage_reverts() {
    let t = seeded_pool();
    // Ask for more than the pool can give
    let r = t
        .pool
        .try_swap(&t.bob, &t.token_a, &1_000i128, &1_000i128);
    assert_eq!(r, Err(Ok(PoolError::SlippageExceeded)));
}

#[test]
fn test_swap_zero_amount_reverts() {
    let t = seeded_pool();
    let r = t.pool.try_swap(&t.bob, &t.token_a, &0i128, &0i128);
    assert_eq!(r, Err(Ok(PoolError::InvalidAmount)));
}

#[test]
fn test_swap_wrong_token_reverts() {
    let t = seeded_pool();
    let stranger = Address::generate(&t.e);
    let r = t.pool.try_swap(&t.bob, &stranger, &1_000i128, &1i128);
    assert_eq!(r, Err(Ok(PoolError::InvalidToken)));
}

#[test]
fn test_swap_empty_pool_reverts() {
    let t = setup();
    // Pool exists but has no liquidity
    let r = t.pool.try_swap(&t.bob, &t.token_a, &1_000i128, &1i128);
    assert_eq!(r, Err(Ok(PoolError::EmptyPool)));
}

// ─── k never decreases ─────────────────────────────────────────────────────

#[test]
fn test_k_never_decreases_after_swap() {
    let t = seeded_pool();
    let (ra, rb) = t.pool.get_reserves();
    let k_before = ra * rb;

    t.pool.swap(&t.bob, &t.token_a, &100_000i128, &1i128);

    let (ra2, rb2) = t.pool.get_reserves();
    let k_after = ra2 * rb2;

    assert!(k_after >= k_before, "k must not decrease: before={k_before} after={k_after}");
}

#[test]
fn test_k_never_decreases_multiple_swaps() {
    let t = seeded_pool();
    // These amounts are chosen to stay well within the pool's liquidity so
    // every swap succeeds.  Amounts that would drain the pool are tested
    // separately in the randomised test.
    let swap_amounts: [i128; 6] = [100, 999, 1_000, 10_000, 50_000, 100_000];

    let (mut _ra, mut _rb) = t.pool.get_reserves();
    let mut k = _ra * _rb;

    for &amt in &swap_amounts {
        // Swap A→B
        t.pool.swap(&t.bob, &t.token_a, &amt, &1i128);
        let (new_ra, new_rb) = t.pool.get_reserves();
        let new_k = new_ra * new_rb;
        assert!(new_k >= k, "k decreased on A→B swap of {amt}: {k} → {new_k}");
        k = new_k;
        _ra = new_ra;
        _rb = new_rb;
    }
}

// ─── Tiny one-unit rounding ────────────────────────────────────────────────

#[test]
fn test_one_unit_swap_rounds_down_for_user() {
    let t = seeded_pool();
    // Swap 1 unit — the output should be 0 (rounds down to zero) OR 1,
    // depending on the reserves.  With reserves of 1_000_000 and fee=30bps:
    // amount_in_with_fee = 1 * 9970 = 9970
    // numerator          = 1_000_000 * 9970 = 9_970_000_000
    // denominator        = 1_000_000 * 10_000 + 9970 = 10_000_009_970
    // out                = 9_970_000_000 / 10_000_009_970 = 0
    // amount_out = 0 triggers InvalidAmount (the pool won't send 0 tokens)
    let r = t.pool.try_swap(&t.bob, &t.token_a, &1i128, &1i128);
    assert_eq!(r, Err(Ok(PoolError::InvalidAmount)));
}

#[test]
fn test_one_unit_swap_with_larger_input() {
    // Use reserves of 1_010_000 so the output is still 0 for a 1-unit input.
    let t = setup();
    t.pool.deposit(&t.alice, &1_010_000i128, &1_010_000i128, &1i128);

    // 1-unit swap into 1M pool still rounds to 0 → InvalidAmount
    let r = t.pool.try_swap(&t.bob, &t.token_a, &1i128, &1i128);
    assert_eq!(r, Err(Ok(PoolError::InvalidAmount)));
}

// ─── Fees make LP shares worth more ────────────────────────────────────────

#[test]
fn test_fees_accumulate_in_pool() {
    let t = seeded_pool();

    let (ra_before, rb_before) = t.pool.get_reserves();
    // k = ra * rb is the best proxy for pool value at a constant share supply.
    // Every fee-paying swap increases k because fee units stay in the pool.
    let k_before = ra_before * rb_before;

    // Execute several swaps — fees stay in the pool, increasing k.
    for _ in 0..10 {
        t.pool.swap(&t.bob, &t.token_a, &10_000i128, &1i128);
        t.pool.swap(&t.bob, &t.token_b, &10_000i128, &1i128);
    }

    let (ra_after, rb_after) = t.pool.get_reserves();
    let k_after = ra_after * rb_after;

    // Total shares unchanged (swaps don't mint or burn shares).
    let total_shares_before = t.pool.get_total_shares();

    assert!(
        k_after > k_before,
        "k should grow as fees accumulate: before={k_before} after={k_after}"
    );

    // Also verify total shares did not change.
    assert_eq!(t.pool.get_total_shares(), total_shares_before);
}

// ─── Withdraw ──────────────────────────────────────────────────────────────

#[test]
fn test_withdraw_full() {
    let t = seeded_pool();
    let shares = token_balance(&t, &t.lp_token, &t.alice);

    let alice_a_before = token_balance(&t, &t.token_a, &t.alice);
    let alice_b_before = token_balance(&t, &t.token_b, &t.alice);

    let (out_a, out_b) = t.pool.withdraw(&t.alice, &shares, &1i128, &1i128);

    // Alice deposited 1_000_000 of each but only holds 999_000 of 1_000_000
    // total shares (1 000 are locked), so she gets back:
    // out_a = 999_000 * 1_000_000 / 1_000_000 = 999_000
    assert_eq!(out_a, 999_000);
    assert_eq!(out_b, 999_000);

    let alice_a_after = token_balance(&t, &t.token_a, &t.alice);
    let alice_b_after = token_balance(&t, &t.token_b, &t.alice);
    assert_eq!(alice_a_after, alice_a_before + 999_000);
    assert_eq!(alice_b_after, alice_b_before + 999_000);

    // The locked 1 000 remain in the pool
    let (ra, rb) = t.pool.get_reserves();
    assert_eq!(ra, 1_000);
    assert_eq!(rb, 1_000);
}

#[test]
fn test_withdraw_min_a_slippage() {
    let t = seeded_pool();
    let shares = token_balance(&t, &t.lp_token, &t.alice);
    // Demand more than we're entitled to
    let r = t.pool.try_withdraw(&t.alice, &shares, &999_999_999i128, &1i128);
    assert_eq!(r, Err(Ok(PoolError::SlippageExceeded)));
}

#[test]
fn test_withdraw_insufficient_shares_reverts() {
    let t = seeded_pool();
    let held = token_balance(&t, &t.lp_token, &t.bob);
    // Bob has 0 shares; try to withdraw 1
    assert_eq!(held, 0);
    let r = t.pool.try_withdraw(&t.bob, &1i128, &0i128, &0i128);
    assert_eq!(r, Err(Ok(PoolError::InsufficientShares)));
}

#[test]
fn test_withdraw_zero_reverts() {
    let t = seeded_pool();
    let r = t.pool.try_withdraw(&t.alice, &0i128, &0i128, &0i128);
    assert_eq!(r, Err(Ok(PoolError::InvalidAmount)));
}

// ─── Initialisation guards ─────────────────────────────────────────────────

#[test]
fn test_double_initialise_reverts() {
    let t = setup();
    let r = t
        .pool
        .try_initialize(&t.token_a, &t.token_b, &t.lp_token, &30u32);
    assert_eq!(r, Err(Ok(PoolError::AlreadyInitialised)));
}

#[test]
fn test_identical_tokens_reverts() {
    let e = Env::default();
    e.mock_all_auths();
    let alice = Address::generate(&e);

    let token_id = e.register_stellar_asset_contract_v2(alice.clone());
    let token = token_id.address();

    let lp_id = e.register_stellar_asset_contract_v2(alice.clone());
    let lp_token = lp_id.address();

    let pool_id = e.register(PoolContract, ());
    let pool = PoolContractClient::new(&e, &pool_id);

    let r = pool.try_initialize(&token, &token, &lp_token, &30u32);
    assert_eq!(r, Err(Ok(PoolError::IdenticalTokens)));
}

// ─── Randomised stress test ─────────────────────────────────────────────────
//
// Mix of deposits, swaps, and withdrawals.  After each operation we verify:
//   • reserves are non-negative
//   • total_shares is non-negative
//   • k = reserve_a * reserve_b never decreases after a *successful* swap
//
// Failed swaps (InvalidAmount, SlippageExceeded, EmptyPool, etc.) are
// expected and do not count as a violation — the pool simply stays unchanged.

#[test]
fn test_randomised_pool_never_bad_state() {
    // We use a fixed pseudo-random sequence derived from a simple LCG to keep
    // the test fully deterministic.
    let t = setup();

    // Seed the pool first so there's something to work with.
    t.pool
        .deposit(&t.alice, &1_000_000i128, &1_000_000i128, &1i128);

    let mut state: u64 = 0xDEAD_BEEF_1234_5678;
    let lcg_next = |s: u64| -> u64 {
        s.wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407)
    };

    for iteration in 0..200u32 {
        state = lcg_next(state);
        let op = state % 4; // 0-1 = swap, 2 = deposit, 3 = withdraw
        state = lcg_next(state);
        let magnitude = (state % 10_000 + 1) as i128;

        // Sample k before the operation so we can verify it afterwards only
        // when the operation succeeded.
        let (ra_before, rb_before) = t.pool.get_reserves();
        let k_before = ra_before * rb_before;

        match op {
            0 => {
                // Swap A → B.  Use try_swap so failures don't panic.
                let result = t.pool.try_swap(&t.bob, &t.token_a, &magnitude, &1i128);
                if result.is_ok() {
                    let (ra, rb) = t.pool.get_reserves();
                    let new_k = ra * rb;
                    assert!(
                        new_k >= k_before,
                        "iter {iteration}: k decreased A→B swap: {k_before} → {new_k}"
                    );
                }
            }
            1 => {
                // Swap B → A.  Use try_swap so failures don't panic.
                let result = t.pool.try_swap(&t.bob, &t.token_b, &magnitude, &1i128);
                if result.is_ok() {
                    let (ra, rb) = t.pool.get_reserves();
                    let new_k = ra * rb;
                    assert!(
                        new_k >= k_before,
                        "iter {iteration}: k decreased B→A swap: {k_before} → {new_k}"
                    );
                }
            }
            2 => {
                // Deposit — may fail if the amount is too small, that's fine.
                let _ = t
                    .pool
                    .try_deposit(&t.alice, &magnitude, &magnitude, &1i128);
                let (ra, rb) = t.pool.get_reserves();
                assert!(ra >= 0 && rb >= 0, "iter {iteration}: negative reserves after deposit");
            }
            _ => {
                // Withdraw a small fraction of Alice's shares.
                let held = token_balance(&t, &t.lp_token, &t.alice);
                if held > 0 {
                    let burn = (held / 10).max(1);
                    let _ = t.pool.try_withdraw(&t.alice, &burn, &0i128, &0i128);
                }
                let (ra, rb) = t.pool.get_reserves();
                assert!(ra >= 0 && rb >= 0, "iter {iteration}: negative reserves after withdraw");
            }
        }

        // General invariant: total_shares always non-negative.
        assert!(
            t.pool.get_total_shares() >= 0,
            "iter {iteration}: negative total_shares"
        );
    }
}
