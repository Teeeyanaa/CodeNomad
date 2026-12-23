use soroban_sdk::{contracttype, Address, Env};

/// Emitted when a liquidity provider adds collateral to a market.
///
/// `shares` is the number of LP shares minted to `provider` for the deposit.
/// `total_shares` is the aggregate LP share supply after the deposit.
/// `total_liquidity` is the aggregate pool collateral after the deposit.
///
/// Legacy single-provider markets emit this event with the creator as
/// `provider`; consumers that only understand the original single-LP model
/// can ignore the share fields and continue to treat the creator as the sole
/// owner of the pool.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LiquidityAdded {
    pub market_id: u64,
    pub provider: Address,
    pub amount: i128,
    pub shares: i128,
    pub total_shares: i128,
    pub total_liquidity: i128,
}

/// Emitted when a liquidity provider removes collateral from a market.
///
/// `shares_burned` is the number of LP shares burned from `provider`.
/// `amount` is the collateral returned to `provider` after rounding dust is
/// retained in the pool. `total_shares` and `total_liquidity` reflect the
/// pool state after the withdrawal.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LiquidityRemoved {
    pub market_id: u64,
    pub provider: Address,
    pub shares_burned: i128,
    pub amount: i128,
    pub total_shares: i128,
    pub total_liquidity: i128,
}

/// Emitted when fees are distributed to liquidity providers.
///
/// `provider` receives `amount` of the accrued fee pool proportional to its
/// share of `total_shares` at distribution time. Rounding dust remains in the
/// fee pool and is carried forward to the next distribution.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FeesDistributed {
    pub market_id: u64,
    pub provider: Address,
    pub amount: i128,
    pub shares: i128,
    pub total_shares: i128,
}

/// Emitted when a provider exits a market after finality.
///
/// Post-finality exits settle against the resolved pool. `amount` is the
/// provider's proportional claim on remaining pool assets after settlement,
/// and `shares_burned` is the provider's full share balance. Aggregate claims
/// across all providers never exceed pool assets because each exit burns
/// shares before transferring collateral.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PostFinalityExit {
    pub market_id: u64,
    pub provider: Address,
    pub shares_burned: i128,
    pub amount: i128,
    pub total_shares: i128,
    pub total_liquidity: i128,
}

pub fn emit_liquidity_added(env: &Env, event: &LiquidityAdded) {
    env.events().publish(("liquidity_added",), event.clone());
}

pub fn emit_liquidity_removed(env: &Env, event: &LiquidityRemoved) {
    env.events().publish(("liquidity_removed",), event.clone());
}

pub fn emit_fees_distributed(env: &Env, event: &FeesDistributed) {
    env.events().publish(("fees_distributed",), event.clone());
}

pub fn emit_post_finality_exit(env: &Env, event: &PostFinalityExit) {
    env.events().publish(("post_finality_exit",), event.clone());
}
