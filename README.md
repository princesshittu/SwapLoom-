# SwapLoom

An automated market maker (AMM) for the [Stellar](https://stellar.org) network, written as [Soroban](https://soroban.stellar.org) smart contracts in Rust.

SwapLoom holds two tokens in a pool. Liquidity providers deposit both tokens and receive LP shares. Traders swap one token for the other. The price is set by the ratio of what is in the pool — no order book, no oracle. Fees from every swap stay in the pool, so LP shares become worth more over time.

---

## How it works

### The constant-product rule

The pool tracks two reserves, `R_a` and `R_b`. After every swap, the product must stay the same or grow:

```
R_a × R_b ≥ k
```

This rule, known as x\*y=k, automatically sets the price. The more you buy of one token, the more expensive it becomes, because doing so reduces its reserve while growing the other.

### Swap formula

The fee is taken from the input before computing the output, which means the fee accrues to the pool rather than leaving it.

```
amount_in_with_fee  =  amount_in × (10 000 − fee_bps)

amount_out  =  (R_out × amount_in_with_fee)
               ─────────────────────────────────────────
               (R_in × 10 000) + amount_in_with_fee
```

For the default 30 bp (0.30 %) fee, `fee_bps = 30`.

Integer division truncates the result downward, so the user receives slightly less than the ideal fractional amount. The remainder stays in the pool. This guarantees `k` never decreases.

### LP share formula — first deposit

The first depositor sets the starting price by choosing how much of each token to put in. Their shares are the geometric mean of the two amounts:

```
initial_shares  =  √(amount_a × amount_b)
```

Of those, `1 000` shares are locked in the pool forever (see [Inflation attack protection](#inflation-attack-protection)). The depositor receives the rest:

```
user_shares  =  initial_shares − 1 000
```

### LP share formula — later deposits

Later depositors must match the pool's current ratio. The contract computes shares from both sides and takes the smaller value, so depositing in the wrong ratio never inflates your entitlement:

```
shares  =  min( amount_a × S / R_a ,  amount_b × S / R_b )
```

where `S` is the current total supply of LP shares. The contract then back-calculates the exact token amounts needed for those shares, using ceiling division so the pool receives at least as much as the shares represent.

### Withdrawal formula

Burning `shares` out of a total supply of `S` returns a proportional slice of both reserves:

```
out_a  =  shares × R_a / S
out_b  =  shares × R_b / S
```

Both divisions truncate downward, so the tiny fractional remainder stays in the pool and benefits remaining LPs.

### Why rounding direction matters

Every formula divides integers, which always truncates. If truncation consistently favored users (rounding up their receipts or rounding down what they pay in), the pool would leak a few units on every operation. Across thousands of transactions this drains the pool below `k`, making it insolvent. SwapLoom always rounds in the pool's favor:

- **Outputs to users** are rounded **down** (they receive a little less than the ideal fractional amount).
- **Inputs from users** (the token amounts taken on a proportional deposit) are rounded **up** (they pay a little more).

The cumulative effect is that `k` grows or stays flat, never shrinks.

---

## Inflation attack protection

The inflation attack targets pools where the total share supply can be made very small. An attacker mints 1 share, then directly transfers tokens to the pool address, inflating the value of that 1 share enormously. The next legitimate depositor's shares round down to zero — they lose their tokens.

SwapLoom counters this by locking `MINIMUM_LIQUIDITY = 1 000` shares into the pool contract on the very first deposit. Those shares can never be burned. The share supply therefore never falls below 1 000, keeping share prices too low for the rounding attack to work.

---

## Contract structure

```
SwapLoom/
├── contracts/
│   ├── pool/        # AMM pool — deposit, swap, withdraw
│   └── factory/     # Deploys and indexes one pool per token pair
└── README.md
```

The **Pool** contract holds the reserves, mints and burns LP shares, enforces the constant-product invariant, and emits events.

The **Factory** contract sorts any token pair into canonical order (smaller address first), deploys a pool for that pair, and refuses to create a duplicate.

---

## Building

Install Rust and the WASM target:

```bash
rustup target add wasm32-unknown-unknown
```

Build all contracts:

```bash
cargo build --target wasm32-unknown-unknown --release
```

WASM blobs land in `target/wasm32-unknown-unknown/release/`.

Run the tests (native, no WASM needed):

```bash
cargo test
```

---

## Deploying to testnet

> Prerequisites: [Stellar CLI](https://developers.stellar.org/docs/tools/developer-tools/cli/stellar-cli) installed and a funded testnet identity called `alice`.

### 1 — Fund an identity

```bash
stellar keys generate alice --network testnet
stellar keys fund alice --network testnet
```

### 2 — Upload contract WASMs

```bash
POOL_HASH=$(stellar contract upload \
  --network testnet \
  --source alice \
  --wasm target/wasm32-unknown-unknown/release/swaploom_pool.wasm)

FACTORY_HASH=$(stellar contract upload \
  --network testnet \
  --source alice \
  --wasm target/wasm32-unknown-unknown/release/swaploom_factory.wasm)
```

### 3 — Deploy the factory

```bash
FACTORY=$(stellar contract deploy \
  --network testnet \
  --source alice \
  --wasm-hash $FACTORY_HASH)
echo "Factory: $FACTORY"
```

### 4 — Issue two test tokens

The quickest way on testnet is to wrap existing Stellar classic assets:

```bash
TOKEN_A=$(stellar contract asset deploy \
  --network testnet --source alice --asset "USDC:GBBD47IF6LWK7P7MDEVSCWR7DPUWV3NY3DTQEVFL4NAT4AQH3ZLLFLA5")

TOKEN_B=$(stellar contract asset deploy \
  --network testnet --source alice --asset "XLM:native")
```

Or deploy your own test token contracts.

### 5 — Deploy an LP token for the pool

The LP token's admin must be the pool contract address, which is deterministic given your factory address and a salt. Compute it first, then deploy an asset whose admin you transfer to that address.

```bash
# Compute the pool address (salt must match what you pass to create_pool)
POOL=$(stellar contract id wasm \
  --network testnet \
  --source alice \
  --wasm-hash $POOL_HASH \
  --salt "swaploom-pool-v1")

# Deploy and admin-transfer an LP token to the pool
LP_TOKEN=$(stellar contract asset deploy \
  --network testnet --source alice --asset "SWLP:$(stellar keys address alice)")

stellar contract invoke \
  --network testnet --source alice \
  --id $LP_TOKEN \
  -- set_admin --new_admin $POOL
```

### 6 — Create the pool

```bash
stellar contract invoke \
  --network testnet \
  --source alice \
  --id $FACTORY \
  -- create_pool \
    --deployer $(stellar keys address alice) \
    --token_a $TOKEN_A \
    --token_b $TOKEN_B \
    --lp_token $LP_TOKEN \
    --fee_bps 30 \
    --salt "73776170-6c6f6f6d-706f6f6c-76310000000000000000000000000000" \
    --pool_wasm_hash $POOL_HASH
```

### 7 — Add liquidity

```bash
stellar contract invoke \
  --network testnet \
  --source alice \
  --id $POOL \
  -- deposit \
    --provider $(stellar keys address alice) \
    --amount_a 1000000 \
    --amount_b 1000000 \
    --min_shares 1
```

### 8 — Make a swap

```bash
stellar contract invoke \
  --network testnet \
  --source alice \
  --id $POOL \
  -- swap \
    --trader $(stellar keys address alice) \
    --token_in $TOKEN_A \
    --amount_in 10000 \
    --min_out 1
```

### 9 — Withdraw liquidity

```bash
# First check your LP balance
stellar contract invoke --network testnet --source alice \
  --id $LP_TOKEN -- balance --id $(stellar keys address alice)

# Then withdraw
stellar contract invoke \
  --network testnet \
  --source alice \
  --id $POOL \
  -- withdraw \
    --provider $(stellar keys address alice) \
    --shares <YOUR_LP_BALANCE> \
    --min_a 1 \
    --min_b 1
```

---

## Events

Every state-changing call emits a Soroban event that an indexer or frontend can consume.

| Event | Topics | Data |
|---|---|---|
| `deposit` | `("deposit", provider)` | `(amount_a, amount_b, shares_minted)` |
| `withdraw` | `("withdraw", provider)` | `(amount_a, amount_b, shares_burned)` |
| `swap` | `("swap", trader)` | `(token_in, amount_in, amount_out)` |

---

## Known limitations

**Price manipulation on thin pools.** The constant-product formula means large trades against small reserves move the price significantly. There is no circuit breaker or TWAP oracle. Users must set sensible `min_out` / `min_shares` slippage guards on every call.

**First-depositor price setting.** The first depositor can set any ratio they like, which sets the starting price. If they choose a ratio far from the market price, arbitrageurs will immediately drain the mispriced side, and the first depositor loses the difference to arbitrage. The minimum-liquidity lock does not protect against this.

**Fee-on-transfer tokens.** If a token takes a fee on every transfer, the pool will credit more tokens than it actually receives. Reserve accounting will drift, and the invariant `k` can break. SwapLoom is not compatible with fee-on-transfer tokens without a modified deposit function that measures actual balances.

**Rebasing tokens.** Tokens whose balances change without a transfer (e.g. staked ETH derivatives) will cause the pool's internal reserve records to diverge from actual balances over time.

**No governance or fee update mechanism.** The fee is fixed at deployment. Changing it requires deploying a new pool and migrating liquidity.

**No price oracle.** SwapLoom does not accumulate a time-weighted average price (TWAP). It cannot serve as an on-chain price feed without that addition.

**Integer overflow on extreme reserves.** The k-invariant check multiplies two i128 reserves together. If either reserve exceeds roughly `1.3 × 10^19` (about half the i128 maximum), the multiplication overflows. The checked arithmetic returns an error rather than corrupting state, but the pool becomes unusable at that scale. Real deployments with high-value tokens should consider a scaled-down representation or 256-bit arithmetic.

**Single-contract per pair.** The factory enforces exactly one pool per sorted pair at a fixed fee tier. Supporting multiple fee tiers (like Uniswap v3) would require a different factory design.
