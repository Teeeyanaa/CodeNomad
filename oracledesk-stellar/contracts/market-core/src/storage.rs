use soroban_sdk::{contracttype, Address, Env};

use crate::types::{Market, MarketStatus};

/// Stable, read-only view of a market's redemption/finalization deadline and
/// settlement state. `deadline` is `None` for legacy markets that were created
/// before deadline data was persisted, so callers can distinguish "no deadline
/// recorded" from "deadline reached" without panicking.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RedemptionExpiryView {
    pub market_id: u64,
    pub deadline: Option<u64>,
    pub status: MarketStatus,
    pub finalized: bool,
    pub settled: bool,
}

const MARKET_KEY: &str = "market";
const DEADLINE_KEY: &str = "deadline";

pub fn get_market(env: &Env, market_id: u64) -> Option<Market> {
    env.storage()
        .persistent()
        .get(&(MARKET_KEY, market_id))
}

pub fn set_market(env: &Env, market_id: u64, market: &Market) {
    env.storage()
        .persistent()
        .set(&(MARKET_KEY, market_id), market);
}

/// Persist the finalization/redemption deadline for a market.
pub fn set_deadline(env: &Env, market_id: u64, deadline: u64) {
    env.storage()
        .persistent()
        .set(&(DEADLINE_KEY, market_id), &deadline);
}

/// Read the stored deadline, returning `None` for legacy markets that have no
/// deadline data recorded.
pub fn get_deadline(env: &Env, market_id: u64) -> Option<u64> {
    env.storage()
        .persistent()
        .get(&(DEADLINE_KEY, market_id))
}

/// Pure, non-mutating view exposing the finalization deadline and settlement
/// state for a market. Returns `None` if the market does not exist. Legacy
/// markets without deadline data yield `deadline: None` rather than panicking.
pub fn get_redemption_expiry(env: &Env, market_id: u64) -> Option<RedemptionExpiryView> {
    let market = get_market(env, market_id)?;
    let deadline = get_deadline(env, market_id);
    let finalized = matches!(market.status, MarketStatus::Finalized | MarketStatus::Settled);
    let settled = matches!(market.status, MarketStatus::Settled);
    Some(RedemptionExpiryView {
        market_id,
        deadline,
        status: market.status,
        finalized,
        settled,
    })
}
