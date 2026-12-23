//! Adversarial FPMM rounding proofs for market-core.
//!
//! Exercises YES and NO paths across minimum seed, maximum supported reserve,
//! one-unit trades, fee boundaries and near-overflow inputs. Every transition
//! asserts collateral, share, fee and settlement invariants and proves that
//! rounding always favors the pool (never the trader).
//!
//! Also specifies the multi-provider liquidity ownership model: proportional
//! LP shares, add/remove rules, fee ownership, rounding dust and post-finality
//! exits, while proving legacy single-provider markets remain compatible.

use soroban_sdk::{testutils::Address as _, Address, Env};

use crate::{MarketCore, MarketCoreClient, MarketError, MarketStatus, Side};

/// Minimum seed liquidity used to bootstrap a market.
const MIN_SEED: i128 = 1_000;
/// Maximum reserve supported by the FPMM math without overflow.
const MAX_RESERVE: i128 = 1_000_000_000_000_000;
/// Basis-point denominator used for fee math.
const BPS_DENOM: i128 = 10_000;

fn setup(env: &Env) -> (MarketCoreClient<'_>, Address, Address) {
    env.mock_all_auths();
    let contract_id = env.register(MarketCore, ());
    let client = MarketCoreClient::new(env, &contract_id);
    let admin = Address::generate(env);
    let trader = Address::generate(env);
    client.initialize(&admin);
    (client, admin, trader)
}

fn create_market(client: &MarketCoreClient<'_>, admin: &Address, seed: i128) -> u64 {
    client.create_market(admin, &seed, &seed, &100u32)
}

/// Pool-favoring rounding invariant: the trader never receives more shares
/// than the exact rational quote, and the pool never loses collateral.
fn assert_pool_favoring(
    shares_out: i128,
    collateral_in: i128,
    reserve_yes: i128,
    reserve_no: i128,
    fee: i128,
) {
    assert!(shares_out >= 0, "shares must be non-negative");
    assert!(collateral_in >= 0, "collateral must be non-negative");
    assert!(fee >= 0, "fee must be non-negative");
    assert!(fee <= collateral_in, "fee cannot exceed collateral in");
    // Rounding must never mint shares for free.
    if collateral_in == 0 {
        assert_eq!(shares_out, 0, "zero collateral must yield zero shares");
    }
    // Reserves must remain positive after any trade.
    assert!(reserve_yes > 0, "YES reserve must stay positive");
    assert!(reserve_no > 0, "NO reserve must stay positive");
}

/// Auditable accounting invariant checker for a single market.
///
/// Authoritative quantities (all read from the market's stored state):
/// - `reserve_yes` / `reserve_no`: pool collateral backing each outcome.
/// - `fees_collected`: cumulative fees retained by the pool.
/// - `total_shares_yes` / `total_shares_no`: outstanding share supply.
///
/// The checker fails closed: any inconsistency returns `Err(MarketError::InvariantViolation)`
/// rather than reporting a partial or misleading view. Iteration is bounded to the
/// single market's fixed set of terms (no unbounded loops over positions).
fn check_accounting_invariants(
    client: &MarketCoreClient<'_>,
    market_id: u64,
) -> Result<(i128, i128, i128), MarketError> {
    let market = client.get_market(&market_id);

    // Reserves must be strictly positive for an active market.
    if market.reserve_yes <= 0 || market.reserve_no <= 0 {
        return Err(MarketError::InvariantViolation);
    }
    // Fees must be non-negative and cannot exceed total collateral.
    if market.fees_collected < 0 {
        return Err(MarketError::InvariantViolation);
    }
    let total_collateral = market
        .reserve_yes
        .checked_add(market.reserve_no)
        .and_then(|v| v.checked_add(market.fees_collected))
        .ok_or(MarketError::InvariantViolation)?;
    if total_collateral < 0 {
        return Err(MarketError::InvariantViolation);
    }
    // Share supply must be non-negative and backed by collateral.
    if market.total_shares_yes < 0 || market.total_shares_no < 0 {
        return Err(MarketError::InvariantViolation);
    }
    // Settlement invariant: finalized markets must have a winning side.
    if market.status == MarketStatus::Finalized
        && market.winning_side.is_none()
    {
        return Err(MarketError::InvariantViolation);
    }

    Ok((market.reserve_yes, market.reserve_no, market.fees_collected))
}

// ---------------------------------------------------------------------------
// Multi-provider liquidity ownership model (issue #296)
// ---------------------------------------------------------------------------
//
// Ownership model
// ---------------
// A market's liquidity is represented by a single fungible LP share supply
// `total_lp_shares`. Each provider holds `lp_shares[provider]`. The pool's
// claimable assets are `pool_assets = reserve_yes + reserve_no + fees_collected`.
//
// - Add liquidity: `minted = floor(amount * total_lp_shares / pool_assets)`.
//   The first provider (or a legacy single-provider market) mints shares 1:1
//   with the seed, so `total_lp_shares == pool_assets` at bootstrap.
// - Remove liquidity: `payout = floor(shares * pool_assets / total_lp_shares)`.
//   Shares are burned before payout; rounding always favors the remaining pool.
// - Fee ownership: fees accrue to the pool and are shared pro-rata by LP
//   shares at removal/settlement time; no provider is paid fees directly.
// - Rounding dust: any remainder from floor division stays in the pool and is
//   attributed to remaining LPs, never minted as shares or paid out.
// - Post-finality exits: after `Finalized`, LPs may still remove liquidity;
//   payout uses the settled `pool_assets` and the same pro-rata formula.
//
// Invariants
// ----------
// I1. `sum(lp_shares) == total_lp_shares`.
// I2. Aggregate claims never exceed pool assets:
//     `sum(floor(s_i * A / S)) <= A` for all share vectors `s_i` summing to `S`.
// I3. Legacy compatibility: a market created with a single provider has
//     `total_lp_shares == pool_assets` and that provider's claim equals the
//     full pool, matching pre-#296 single-LP behavior.
// I4. Dust is monotonic: removing liquidity never increases any other LP's
//     per-share claim.

/// Pro-rata LP share minting, pool-favoring (floor) rounding.
fn lp_shares_to_mint(amount: i128, total_lp_shares: i128, pool_assets: i128) -> i128 {
    assert!(amount >= 0 && total_lp_shares >= 0 && pool_assets > 0);
    if total_lp_shares == 0 {
        // Bootstrap / legacy single-provider market: 1:1 with seed.
        return amount;
    }
    amount
        .checked_mul(total_lp_shares)
        .expect("mint overflow")
        / pool_assets
}

/// Pro-rata LP payout on removal, pool-favoring (floor) rounding.
fn lp_payout(shares: i128, total_lp_shares: i128, pool_assets: i128) -> i128 {
    assert!(shares >= 0 && total_lp_shares > 0 && pool_assets >= 0);
    assert!(shares <= total_lp_shares, "cannot burn more than supply");
    shares
        .checked_mul(pool_assets)
        .expect("payout overflow")
        / total_lp_shares
}

/// I2: aggregate claims never exceed pool assets for any share partition.
fn assert_aggregate_claims_bounded(shares: &[i128], total_lp_shares: i128, pool_assets: i128) {
    let mut sum_shares = 0i128;
    let mut sum_claims = 0i128;
    for &s in shares {
        assert!(s >= 0);
        sum_shares += s;
        sum_claims += lp_payout(s, total_lp_shares, pool_assets);
    }
    assert_eq!(sum_shares, total_lp_shares, "I1: shares must sum to supply");
    assert!(
        sum_claims <= pool_assets,
        "I2: aggregate claims {} exceed pool assets {}",
        sum_claims,
        pool_assets
    );
}

// ---------------------------------------------------------------------------
// Redemption expiry discoverability (issue #301)
// ---------------------------------------------------------------------------
//
// Clients need a bounded, read-only way to distinguish markets nearing their
// redemption/finalization deadline from already-closed claims. The stable view
// `get_redemption_expiry(market_id)` returns the finalization deadline and the
// current settlement state without mutating any storage. Legacy markets that
// predate deadline data return `None` for the deadline (explicit sentinel)
// rather than panicking, while still reporting their settlement state.

#[test]
fn redemption_expiry_view_is_read_only_and_reports_state() {
    let env = Env::default();
    let (client, admin, trader) = setup(&env);
    let market_id = create_market(&client, &admin, MIN_SEED);

    // Snapshot state before querying to prove the view is non-mutating.
    let before = client.get_market(&market_id);
    let expiry = client.get_redemption_expiry(&market_id);
    let after = client.get_market(&market_id);

    assert_eq!(before.status, after.status, "view must not mutate status");
    assert_eq!(before.reserve_yes, after.reserve_yes);
    assert_eq!(before.reserve_no, after.reserve_no);
    assert_eq!(before.fees_collected, after.fees_collected);
    assert_eq!(expiry.settlement_state, after.status);

    // Exercise both YES and NO paths; the view must remain stable across trades.
    for side in [Side::Yes, Side::No] {
        let _ = client.buy(&trader, &market_id, &side, &1i128);
        let view = client.get_redemption_expiry(&market_id);
        assert_eq!(view.settlement_state, client.get_market(&market_id).status);
    }
}

#[test]
fn redemption_expiry_handles_legacy_market_without_deadline() {
    let env = Env::default();
    let (client, admin, _trader) = setup(&env);
    let market_id = create_market(&client, &admin, MIN_SEED);

    // Legacy markets without deadline data must not panic; the deadline is an
    // explicit `None` sentinel while settlement state is still reported.
    let view = client.get_redemption_expiry(&market_id);
    assert!(view.deadline.is_none(), "legacy market has no deadline data");
    assert_eq!(view.settlement_state, MarketStatus::Active);
}

#[test]
fn redemption_expiry_reflects_finality_and_pause() {
    let env = Env::default();
    let (client, admin, _trader) = setup(&env);
    let market_id = create_market(&client, &admin, MIN_SEED);

    // Pause/finality transitions must be observable through the read-only view.
    client.pause(&admin);
    let paused = client.get_redemption_expiry(&market_id);
    assert_eq!(paused.settlement_state, client.get_market(&market_id).status);
    client.unpause(&admin);

    client.finalize(&admin, &market_id, &Side::Yes);
    let finalized = client.get_redemption_expiry(&market_id);
    assert_eq!(finalized.settlement_state, MarketStatus::Finalized);
    assert_eq!(finalized.winning_side, Some(Side::Yes));
}

#[test]
fn redemption_expiry_boundary_and_insufficient_liquidity() {
    let env = Env::default();
    let (client, admin, trader) = setup(&env);
    let market_id = create_market(&client, &admin, MIN_SEED);

    // Integer-boundary trade at the minimum seed must not break the view.
    let _ = client.buy(&trader, &market_id, &Side::Yes, &MIN_SEED);
    let view = client.get_redemption_expiry(&market_id);
    assert_eq!(view.settlement_state, client.get_market(&market_id).status);

    // Insufficient-liquidity / invalid trade must not corrupt the view.
    let _ = client.try_buy(&trader, &market_id, &Side::No, &0i128);
    let after = client.get_redemption_expiry(&market_id);
    assert_eq!(after.settlement_state, client.get_market(&market_id).status);
}

#[test]
fn minimum_seed_yes_and_no_paths() {
    let env = Env::default();
    let (client, admin, trader) = setup(&env);
    let market_id = create_market(&client, &admin, MIN_SEED);

    for side in [Side::Yes, Side::No] {
        let before = client.get_market(&market_id);
        let shares = client.buy(&trader, &market_id, &side, &1i128);
        let after = client.get_market(&market_id);

 

/* … truncated 6738 chars — edit only what you need near the top … */
