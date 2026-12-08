#![no_std]

mod errors;
mod math;
mod storage;

#[cfg(test)]
mod test;

pub use errors::PoolError;

use math::{
    checked_add, checked_mul, checked_sub, compute_deposit_shares, compute_swap_out,
    compute_withdrawal_amounts, sqrt,
};
use soroban_sdk::{contract, contractevent, contractimpl, contractmeta, token, Address, Env};
use storage::*;

/// LP shares permanently locked on the first deposit to prevent the
/// "inflation attack" (see README for a full explanation).
///
/// The first depositor loses at most 1 000 units of share value.  In
/// practice the pool's initial geometric-mean share price means this is a
/// negligible cost relative to any real deposit.
const MINIMUM_LIQUIDITY: i128 = 1_000;

contractmeta!(
    key = "Description",
    val = "SwapLoom AMM pool — constant-product x*y=k with fee"
);

// ─── Events ────────────────────────────────────────────────────────────────
//
// Each event is a plain struct tagged with #[contractevent].  The macro
// generates an XDR spec entry and a `.publish(&env)` method.  Topics and
// data layout are defined by the fields: the first field becomes the first
// topic (after the event name topic that the macro adds automatically).

/// Emitted when liquidity is added to the pool.
#[contractevent]
#[derive(Clone, Debug)]
pub struct DepositEvent {
    /// The address that deposited the tokens (indexed as a topic).
    #[topic]
    pub provider: Address,
    /// Token-A amount deposited.
    pub amount_a: i128,
    /// Token-B amount deposited.
    pub amount_b: i128,
    /// LP shares minted to the provider.
    pub shares: i128,
}

/// Emitted when liquidity is removed from the pool.
#[contractevent]
#[derive(Clone, Debug)]
pub struct WithdrawEvent {
    /// The address that withdrew the tokens (indexed as a topic).
    #[topic]
    pub provider: Address,
    /// Token-A amount returned.
    pub amount_a: i128,
    /// Token-B amount returned.
    pub amount_b: i128,
    /// LP shares burned by the provider.
    pub shares: i128,
}

/// Emitted on every swap.
#[contractevent]
#[derive(Clone, Debug)]
pub struct SwapEvent {
    /// The address that performed the swap (indexed as a topic).
    #[topic]
    pub trader: Address,
    /// The token that was sent into the pool (indexed as a topic).
    #[topic]
    pub token_in: Address,
    /// Amount of `token_in` received by the pool.
    pub amount_in: i128,
    /// Amount of the output token sent to the trader.
    pub amount_out: i128,
}

// ─── Contract ──────────────────────────────────────────────────────────────

#[contract]
pub struct PoolContract;

#[contractimpl]
impl PoolContract {
    // ── Initialisation ────────────────────────────────────────────────────

    /// Set up the pool for a given token pair and fee.
    ///
    /// `token_a` and `token_b` must already be sorted (smaller address first)
    /// by the caller (the factory does this).  The LP token address must be
    /// a freshly-deployed Stellar asset whose admin is set to this contract.
    ///
    /// `fee_bps` is the swap fee in basis points (e.g. 30 = 0.30 %).
    /// Passing 0 creates a zero-fee pool, which is valid but unusual.
    pub fn initialize(
        e: Env,
        token_a: Address,
        token_b: Address,
        lp_token: Address,
        fee_bps: u32,
    ) -> Result<(), PoolError> {
        if is_initialised(&e) {
            return Err(PoolError::AlreadyInitialised);
        }
        if token_a == token_b {
            return Err(PoolError::IdenticalTokens);
        }
        set_token_a(&e, &token_a);
        set_token_b(&e, &token_b);
        set_lp_token(&e, &lp_token);
        set_fee_bps(&e, fee_bps);
        set_reserve_a(&e, 0);
        set_reserve_b(&e, 0);
        set_total_shares(&e, 0);
        Ok(())
    }

    // ── Deposit ───────────────────────────────────────────────────────────

    /// Deposit `amount_a` of token A and `amount_b` of token B.
    ///
    /// Returns the number of LP shares minted to `provider`.
    ///
    /// `min_shares` is the minimum the caller will accept; the call reverts
    /// with `SlippageExceeded` if fewer shares would be minted.
    ///
    /// **First deposit** sets the starting price.  The geometric mean of the
    /// two amounts is taken as the share value, and `MINIMUM_LIQUIDITY`
    /// shares are locked in the pool forever to prevent the inflation attack.
    ///
    /// **Later deposits** must match the pool's current ratio.  The contract
    /// computes how many tokens are actually needed to match the ratio for
    /// the shares the smaller side entitles the depositor to, then transfers
    /// only those amounts.  Any excess the caller approved but isn't needed
    /// is never touched.
    pub fn deposit(
        e: Env,
        provider: Address,
        amount_a: i128,
        amount_b: i128,
        min_shares: i128,
    ) -> Result<i128, PoolError> {
        // ── checks ────────────────────────────────────────────────────────
        provider.require_auth();
        if !is_initialised(&e) {
            return Err(PoolError::NotInitialised);
        }
        if amount_a <= 0 || amount_b <= 0 {
            return Err(PoolError::InvalidAmount);
        }

        let reserve_a = get_reserve_a(&e);
        let reserve_b = get_reserve_b(&e);
        let total_shares = get_total_shares(&e);

        let (shares_to_mint, actual_a, actual_b) = if total_shares == 0 {
            // ── First deposit ─────────────────────────────────────────────
            // shares = sqrt(amount_a * amount_b)
            let product = checked_mul(amount_a, amount_b).ok_or(PoolError::Overflow)?;
            let initial_shares = sqrt(product);
            // Lock MINIMUM_LIQUIDITY; the user receives the rest.
            let user_shares = checked_sub(initial_shares, MINIMUM_LIQUIDITY)
                .ok_or(PoolError::Overflow)?;
            if user_shares <= 0 {
                // The deposit is too small to cover even the minimum lock.
                return Err(PoolError::InvalidAmount);
            }
            (user_shares, amount_a, amount_b)
        } else {
            // ── Later deposit ─────────────────────────────────────────────
            // Determine how many shares each side entitles the depositor to,
            // then take the minimum so we never accept an imbalanced deposit.
            let shares = compute_deposit_shares(
                amount_a,
                amount_b,
                reserve_a,
                reserve_b,
                total_shares,
            )
            .ok_or(PoolError::Overflow)?;
            if shares <= 0 {
                return Err(PoolError::InvalidAmount);
            }
            // Back-calculate the exact token amounts that correspond to
            // `shares`, using ceiling division so the pool receives at least
            // as many tokens as the shares are worth.
            //
            // ceiling(shares * reserve_x / total_shares)
            //   = floor((shares * reserve_x + total_shares - 1) / total_shares)
            //
            // This is the "round in pool's favor on what users pay" rule: the
            // user pays slightly more than the ideal fractional amount rather
            // than slightly less, ensuring the reserves back every share.
            let needed_a = {
                let num = checked_add(
                    checked_mul(shares, reserve_a).ok_or(PoolError::Overflow)?,
                    checked_sub(total_shares, 1).ok_or(PoolError::Overflow)?,
                )
                .ok_or(PoolError::Overflow)?;
                num / total_shares
            };
            let needed_b = {
                let num = checked_add(
                    checked_mul(shares, reserve_b).ok_or(PoolError::Overflow)?,
                    checked_sub(total_shares, 1).ok_or(PoolError::Overflow)?,
                )
                .ok_or(PoolError::Overflow)?;
                num / total_shares
            };
            // The caller must have approved at least the needed amounts.
            if needed_a > amount_a || needed_b > amount_b {
                return Err(PoolError::SlippageExceeded);
            }
            (shares, needed_a, needed_b)
        };

        if shares_to_mint < min_shares {
            return Err(PoolError::SlippageExceeded);
        }

        // ── effects ───────────────────────────────────────────────────────
        // Update reserves and share supply BEFORE transferring tokens in
        // (checks-effects-interactions pattern).
        let new_reserve_a = checked_add(reserve_a, actual_a).ok_or(PoolError::Overflow)?;
        let new_reserve_b = checked_add(reserve_b, actual_b).ok_or(PoolError::Overflow)?;

        // On first deposit: total supply = MINIMUM_LIQUIDITY + user shares.
        let new_total = if total_shares == 0 {
            checked_add(MINIMUM_LIQUIDITY, shares_to_mint).ok_or(PoolError::Overflow)?
        } else {
            checked_add(total_shares, shares_to_mint).ok_or(PoolError::Overflow)?
        };

        set_reserve_a(&e, new_reserve_a);
        set_reserve_b(&e, new_reserve_b);
        set_total_shares(&e, new_total);

        // ── interactions ──────────────────────────────────────────────────
        let contract_addr = e.current_contract_address();
        let token_a = get_token_a(&e);
        let token_b = get_token_b(&e);
        let lp_token_addr = get_lp_token(&e);

        token::Client::new(&e, &token_a).transfer(&provider, &contract_addr, &actual_a);
        token::Client::new(&e, &token_b).transfer(&provider, &contract_addr, &actual_b);

        // Mint locked shares to the pool itself on first deposit.
        if total_shares == 0 {
            token::StellarAssetClient::new(&e, &lp_token_addr)
                .mint(&contract_addr, &MINIMUM_LIQUIDITY);
        }
        token::StellarAssetClient::new(&e, &lp_token_addr).mint(&provider, &shares_to_mint);

        DepositEvent {
            provider: provider.clone(),
            amount_a: actual_a,
            amount_b: actual_b,
            shares: shares_to_mint,
        }
        .publish(&e);

        Ok(shares_to_mint)
    }

    // ── Swap ──────────────────────────────────────────────────────────────

    /// Swap `amount_in` of `token_in` for the other token in the pool.
    ///
    /// Returns the amount of the output token sent to `trader`.
    ///
    /// `min_out` is the slippage guard: the call reverts if the pool cannot
    /// give at least this many tokens back.
    pub fn swap(
        e: Env,
        trader: Address,
        token_in: Address,
        amount_in: i128,
        min_out: i128,
    ) -> Result<i128, PoolError> {
        // ── checks ────────────────────────────────────────────────────────
        trader.require_auth();
        if !is_initialised(&e) {
            return Err(PoolError::NotInitialised);
        }
        if amount_in <= 0 {
            return Err(PoolError::InvalidAmount);
        }

        let token_a = get_token_a(&e);
        let token_b = get_token_b(&e);

        let (reserve_in, reserve_out, token_out) = if token_in == token_a {
            (get_reserve_a(&e), get_reserve_b(&e), token_b.clone())
        } else if token_in == token_b {
            (get_reserve_b(&e), get_reserve_a(&e), token_a.clone())
        } else {
            return Err(PoolError::InvalidToken);
        };

        if reserve_in == 0 || reserve_out == 0 {
            return Err(PoolError::EmptyPool);
        }

        let fee_bps = get_fee_bps(&e);
        let amount_out =
            compute_swap_out(reserve_in, reserve_out, amount_in, fee_bps)
                .ok_or(PoolError::Overflow)?;

        if amount_out <= 0 {
            return Err(PoolError::InvalidAmount);
        }
        if amount_out < min_out {
            return Err(PoolError::SlippageExceeded);
        }

        // ── effects ───────────────────────────────────────────────────────
        // Update the reserves BEFORE the outbound transfer.
        let new_reserve_in = checked_add(reserve_in, amount_in).ok_or(PoolError::Overflow)?;
        let new_reserve_out = checked_sub(reserve_out, amount_out).ok_or(PoolError::Overflow)?;

        // Invariant check: k must not decrease.
        // We use 128-bit multiplication; for very large reserves this could
        // overflow, so we use checked arithmetic and return an error.
        let old_k = checked_mul(reserve_in, reserve_out).ok_or(PoolError::Overflow)?;
        let new_k = checked_mul(new_reserve_in, new_reserve_out).ok_or(PoolError::Overflow)?;
        if new_k < old_k {
            // This should be unreachable with correct math, but we keep it as
            // a belt-and-suspenders safety net.
            return Err(PoolError::Overflow);
        }

        if token_in == token_a {
            set_reserve_a(&e, new_reserve_in);
            set_reserve_b(&e, new_reserve_out);
        } else {
            set_reserve_b(&e, new_reserve_in);
            set_reserve_a(&e, new_reserve_out);
        }

        // ── interactions ──────────────────────────────────────────────────
        let contract_addr = e.current_contract_address();
        token::Client::new(&e, &token_in).transfer(&trader, &contract_addr, &amount_in);
        token::Client::new(&e, &token_out).transfer(&contract_addr, &trader, &amount_out);

        SwapEvent {
            trader: trader.clone(),
            token_in: token_in.clone(),
            amount_in,
            amount_out,
        }
        .publish(&e);

        Ok(amount_out)
    }

    // ── Withdraw ──────────────────────────────────────────────────────────

    /// Burn `shares` LP tokens and receive a proportional share of both
    /// reserves back.
    ///
    /// `min_a` and `min_b` are slippage guards on each token.
    pub fn withdraw(
        e: Env,
        provider: Address,
        shares: i128,
        min_a: i128,
        min_b: i128,
    ) -> Result<(i128, i128), PoolError> {
        // ── checks ────────────────────────────────────────────────────────
        provider.require_auth();
        if !is_initialised(&e) {
            return Err(PoolError::NotInitialised);
        }
        if shares <= 0 {
            return Err(PoolError::InvalidAmount);
        }

        let total_shares = get_total_shares(&e);
        let reserve_a = get_reserve_a(&e);
        let reserve_b = get_reserve_b(&e);

        if reserve_a == 0 && reserve_b == 0 {
            return Err(PoolError::EmptyPool);
        }

        // Check the caller actually holds this many shares.
        let lp_token_addr = get_lp_token(&e);
        let held = token::Client::new(&e, &lp_token_addr).balance(&provider);
        if held < shares {
            return Err(PoolError::InsufficientShares);
        }

        let (out_a, out_b) =
            compute_withdrawal_amounts(shares, total_shares, reserve_a, reserve_b)
                .ok_or(PoolError::Overflow)?;

        if out_a < min_a || out_b < min_b {
            return Err(PoolError::SlippageExceeded);
        }

        // ── effects ───────────────────────────────────────────────────────
        let new_reserve_a = checked_sub(reserve_a, out_a).ok_or(PoolError::Overflow)?;
        let new_reserve_b = checked_sub(reserve_b, out_b).ok_or(PoolError::Overflow)?;
        let new_total = checked_sub(total_shares, shares).ok_or(PoolError::Overflow)?;

        set_reserve_a(&e, new_reserve_a);
        set_reserve_b(&e, new_reserve_b);
        set_total_shares(&e, new_total);

        // ── interactions ──────────────────────────────────────────────────
        let contract_addr = e.current_contract_address();
        let token_a = get_token_a(&e);
        let token_b = get_token_b(&e);

        // Burn the shares first, then transfer tokens out.
        token::StellarAssetClient::new(&e, &lp_token_addr).burn(&provider, &shares);
        token::Client::new(&e, &token_a).transfer(&contract_addr, &provider, &out_a);
        token::Client::new(&e, &token_b).transfer(&contract_addr, &provider, &out_b);

        WithdrawEvent {
            provider: provider.clone(),
            amount_a: out_a,
            amount_b: out_b,
            shares,
        }
        .publish(&e);

        Ok((out_a, out_b))
    }

    // ── View functions ────────────────────────────────────────────────────

    /// Returns (reserve_a, reserve_b).
    pub fn get_reserves(e: Env) -> (i128, i128) {
        (get_reserve_a(&e), get_reserve_b(&e))
    }

    /// Returns the total LP share supply.
    pub fn get_total_shares(e: Env) -> i128 {
        storage::get_total_shares(&e)
    }

    /// Returns (token_a, token_b).
    pub fn get_tokens(e: Env) -> (Address, Address) {
        (get_token_a(&e), get_token_b(&e))
    }

    /// Returns the fee in basis points.
    pub fn get_fee_bps(e: Env) -> u32 {
        storage::get_fee_bps(&e)
    }

    /// Simulate a swap without executing it.  Returns the output amount.
    pub fn quote_swap(e: Env, token_in: Address, amount_in: i128) -> Result<i128, PoolError> {
        if amount_in <= 0 {
            return Err(PoolError::InvalidAmount);
        }
        let token_a = get_token_a(&e);
        let token_b = get_token_b(&e);
        let (reserve_in, reserve_out) = if token_in == token_a {
            (get_reserve_a(&e), get_reserve_b(&e))
        } else if token_in == token_b {
            (get_reserve_b(&e), get_reserve_a(&e))
        } else {
            return Err(PoolError::InvalidToken);
        };
        if reserve_in == 0 || reserve_out == 0 {
            return Err(PoolError::EmptyPool);
        }
        compute_swap_out(reserve_in, reserve_out, amount_in, storage::get_fee_bps(&e))
            .ok_or(PoolError::Overflow)
    }
}
