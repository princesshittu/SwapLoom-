#![no_std]

use soroban_sdk::{
    contract, contractimpl, contractmeta, contracttype, Address, BytesN, ContractExecutable, Env,
};
use swaploom_pool::PoolContractClient;

contractmeta!(
    key = "Description",
    val = "SwapLoom factory — deploys and indexes AMM pools"
);

/// Error codes for the factory contract.
#[soroban_sdk::contracterror]
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
#[repr(u32)]
pub enum FactoryError {
    /// A pool for this token pair already exists.
    DuplicatePool = 1,
    /// No pool found for the requested pair.
    PoolNotFound = 2,
    /// The two tokens supplied are the same address.
    IdenticalTokens = 3,
}

/// Storage key for the factory.
#[contracttype]
#[derive(Clone)]
pub enum FactoryKey {
    /// Maps a sorted (token_a, token_b) pair to its pool address.
    Pool(Address, Address),
}

/// Sort two token addresses so pairs are always stored in a canonical order.
/// This means `(X, Y)` and `(Y, X)` resolve to the same pool.
fn sort_tokens(a: Address, b: Address) -> (Address, Address) {
    // Address implements PartialOrd in the SDK — comparison is lexicographic
    // over the raw bytes of the address.
    if a < b {
        (a, b)
    } else {
        (b, a)
    }
}

#[contract]
pub struct FactoryContract;

#[contractimpl]
impl FactoryContract {
    /// Deploy a new pool for the given token pair.
    ///
    /// `deployer` must authorise the call; they pay the deployment fee.
    /// `pool_wasm_hash` is the hash of the pool contract's compiled WASM,
    /// uploaded to the network beforehand with `stellar contract upload`.
    /// `lp_token` must be a freshly-deployed Stellar asset whose admin is
    /// the pool contract address that will be deployed here — work this out
    /// ahead of time using `stellar contract id` with the salt you supply.
    /// `fee_bps` is the pool's swap fee in basis points.
    /// `salt` is used to make the pool's address deterministic; callers can
    /// choose any 32-byte value.
    pub fn create_pool(
        e: Env,
        deployer: Address,
        token_a: Address,
        token_b: Address,
        lp_token: Address,
        fee_bps: u32,
        salt: BytesN<32>,
        pool_wasm_hash: BytesN<32>,
    ) -> Result<Address, FactoryError> {
        deployer.require_auth();

        if token_a == token_b {
            return Err(FactoryError::IdenticalTokens);
        }

        let (ta, tb) = sort_tokens(token_a, token_b);
        let key = FactoryKey::Pool(ta.clone(), tb.clone());

        if e.storage().instance().has(&key) {
            return Err(FactoryError::DuplicatePool);
        }

        // Deploy the pool contract.  The deployer pays the ledger fee for
        // the new contract entry.
        let pool_address = e
            .deployer()
            .with_current_contract(salt)
            .deploy_contract(ContractExecutable::Wasm(pool_wasm_hash), ());

        // Initialise the pool.
        let pool_client = PoolContractClient::new(&e, &pool_address);
        // Ignore the Result here — if it fails the whole tx reverts anyway.
        pool_client.initialize(&ta, &tb, &lp_token, &fee_bps);

        // Record the pool before returning.
        e.storage().instance().set(&key, &pool_address);

        Ok(pool_address)
    }

    /// Look up the pool for a token pair.  Order does not matter.
    pub fn get_pool(
        e: Env,
        token_a: Address,
        token_b: Address,
    ) -> Result<Address, FactoryError> {
        if token_a == token_b {
            return Err(FactoryError::IdenticalTokens);
        }
        let (ta, tb) = sort_tokens(token_a, token_b);
        let key = FactoryKey::Pool(ta, tb);
        e.storage()
            .instance()
            .get(&key)
            .ok_or(FactoryError::PoolNotFound)
    }

    /// Returns true if a pool exists for the given pair.
    pub fn pool_exists(e: Env, token_a: Address, token_b: Address) -> bool {
        if token_a == token_b {
            return false;
        }
        let (ta, tb) = sort_tokens(token_a, token_b);
        let key = FactoryKey::Pool(ta, tb);
        e.storage().instance().has(&key)
    }
}
