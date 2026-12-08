use soroban_sdk::{contracttype, Address};

/// Keys for all items stored in the pool's instance storage.
///
/// We use a single enum rather than raw byte keys so the compiler catches
/// typos and the storage layout is self-documenting.
#[contracttype]
#[derive(Clone)]
pub enum DataKey {
    /// The first token in the sorted pair.
    TokenA,
    /// The second token in the sorted pair.
    TokenB,
    /// The pool's internal record of how many units of token A it holds.
    /// This is updated before any token transfer (checks-effects-interactions).
    ReserveA,
    /// Same for token B.
    ReserveB,
    /// Address of the LP share token contract this pool mints and burns.
    LpToken,
    /// Total LP shares currently in circulation (including the locked minimum).
    TotalShares,
    /// Fee charged on each swap, expressed in basis points (1 bp = 0.01 %).
    /// A value of 30 means 0.30 %.
    FeeBps,
}

/// Convenience wrappers so each call site reads as a named operation.

pub fn get_token_a(e: &soroban_sdk::Env) -> Address {
    e.storage().instance().get(&DataKey::TokenA).unwrap()
}

pub fn get_token_b(e: &soroban_sdk::Env) -> Address {
    e.storage().instance().get(&DataKey::TokenB).unwrap()
}

pub fn get_reserve_a(e: &soroban_sdk::Env) -> i128 {
    e.storage().instance().get(&DataKey::ReserveA).unwrap_or(0)
}

pub fn get_reserve_b(e: &soroban_sdk::Env) -> i128 {
    e.storage().instance().get(&DataKey::ReserveB).unwrap_or(0)
}

pub fn get_lp_token(e: &soroban_sdk::Env) -> Address {
    e.storage().instance().get(&DataKey::LpToken).unwrap()
}

pub fn get_total_shares(e: &soroban_sdk::Env) -> i128 {
    e.storage()
        .instance()
        .get(&DataKey::TotalShares)
        .unwrap_or(0)
}

pub fn get_fee_bps(e: &soroban_sdk::Env) -> u32 {
    e.storage().instance().get(&DataKey::FeeBps).unwrap_or(30)
}

pub fn set_token_a(e: &soroban_sdk::Env, addr: &Address) {
    e.storage().instance().set(&DataKey::TokenA, addr);
}

pub fn set_token_b(e: &soroban_sdk::Env, addr: &Address) {
    e.storage().instance().set(&DataKey::TokenB, addr);
}

pub fn set_reserve_a(e: &soroban_sdk::Env, val: i128) {
    e.storage().instance().set(&DataKey::ReserveA, &val);
}

pub fn set_reserve_b(e: &soroban_sdk::Env, val: i128) {
    e.storage().instance().set(&DataKey::ReserveB, &val);
}

pub fn set_lp_token(e: &soroban_sdk::Env, addr: &Address) {
    e.storage().instance().set(&DataKey::LpToken, addr);
}

pub fn set_total_shares(e: &soroban_sdk::Env, val: i128) {
    e.storage().instance().set(&DataKey::TotalShares, &val);
}

pub fn set_fee_bps(e: &soroban_sdk::Env, val: u32) {
    e.storage().instance().set(&DataKey::FeeBps, &val);
}

pub fn is_initialised(e: &soroban_sdk::Env) -> bool {
    e.storage().instance().has(&DataKey::TokenA)
}
