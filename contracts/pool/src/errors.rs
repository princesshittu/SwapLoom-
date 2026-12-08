use soroban_sdk::contracterror;

/// Every expected failure in the pool contract.
///
/// These are returned as typed errors rather than panics so callers can
/// distinguish them and so the XDR result carries a machine-readable code.
#[contracterror]
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
#[repr(u32)]
pub enum PoolError {
    /// A token amount of zero or below was supplied.
    InvalidAmount = 1,
    /// The two tokens supplied to the pool are the same address.
    IdenticalTokens = 2,
    /// A swap or withdrawal was attempted against a pool with no liquidity.
    EmptyPool = 3,
    /// The output or share amount fell below the caller's stated minimum.
    SlippageExceeded = 4,
    /// An arithmetic operation would overflow i128.
    Overflow = 5,
    /// The caller tried to burn more shares than they hold.
    InsufficientShares = 6,
    /// The token passed to `swap` is not one of the pool's two tokens.
    InvalidToken = 7,
    /// The pool has not been initialised yet.
    NotInitialised = 8,
    /// The pool has already been initialised (init called twice).
    AlreadyInitialised = 9,
}
