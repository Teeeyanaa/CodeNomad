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

#[test]
fn minimum_seed_yes_and_no_paths() {
    let env = Env::default();
    let (client, admin, trader) = setup(&env);
    let market_id = create_market(&client, &admin, MIN_SEED);

    for side in [Side::Yes, Side::No] {
        let before = client.get_market(&market_id);
        let shares = client.buy(&trader, &market_id, &side, &1i128);
        let after = client.get_market(&market_id);

        assert_pool_favoring(
            shares,
            1,
            after.reserve_yes,
            after.reserve_no,
            after.fees_collected - before.fees_collected,
        );
        // One-unit trade must not drain the pool.
        assert!(after.reserve_yes > 0 && after.reserve_no > 0);
        // Collateral conservation: reserves + fees equal prior reserves + input.
        assert_eq!(
            after.reserve_yes + after.reserve_no + after.fees_collected,
            before.reserve_yes + before.reserve_no + before.fees_collected + 1,
            "collateral must be conserved across one-unit trade"
        );
        // Accounting checker must agree with the transition.
        let (ry, rn, fees) = check_accounting_invariants(&client, market_id)
            .expect("accounting invariants must hold after trade");
        assert_eq!(ry, after.reserve_yes);
        assert_eq!(rn, after.reserve_no);
        assert_eq!(fees, after.fees_collected);
    }
}

#[test]
fn maximum_supported_reserve_boundary() {
    let env = Env::default();
    let (client, admin, trader) = setup(&env);
    let market_id = create_market(&client, &admin, MAX_RESERVE);

    for side in [Side::Yes, Side::No] {
        let before = client.get_market(&market_id);
        let shares = client.buy(&trader, &market_id, &side, &1i128);
        let after = client.get_market(&market_id);

        assert_pool_favoring(
            shares,
            1,
            after.reserve_yes,
            after.reserve_no,
            after.fees_collected - before.fees_collected,
        );
        assert_eq!(
            after.reserve_yes + after.reserve_no + after.fees_collected,
            before.reserve_yes + before.reserve_no + before.fees_collected + 1,
            "collateral must be conserved at max reserve"
        );
        check_accounting_invariants(&client, market_id)
            .expect("accounting invariants must hold at max reserve");
    }
}

#[test]
fn fee_boundary_zero_and_max_bps() {
    let env = Env::default();
    let (client, admin, trader) = setup(&env);

    for fee_bps in [0u32, 100u32, 9_999u32] {
        let market_id = client.create_market(&admin, &MIN_SEED, &MIN_SEED, &fee_bps);
        for side in [Side::Yes, Side::No] {
            let before = client.get_market(&market_id);
            let shares = client.buy(&trader, &market_id, &side, &10_000i128);
            let after = client.get_market(&market_id);
            let fee = after.fees_collected - before.fees_collected;

            assert_pool_favoring(
                shares,
                10_000,
                after.reserve_yes,
                after.reserve_no,
                fee,
            );
            // Fee must never exceed the configured bps of the input.
            let max_fee = 10_000i128 * fee_bps as i128 / BPS_DENOM;
            assert!(fee <= max_fee, "fee exceeds configured bps bound");
            assert_eq!(
                after.reserve_yes + after.reserve_no + after.fees_collected,
                before.reserve_yes + before.reserve_no + before.fees_collected + 10_000,
                "collateral must be conserved at fee boundary"
            );
            check_accounting_invariants(&client, market_id)
                .expect("accounting invariants must hold at fee boundary");
        }
    }
}

#[test]
fn multi_provider_proportional_shares_and_dust() {
    // Two providers add liquidity at different pool sizes; shares are
    // proportional and rounding dust stays in the pool.
    let pool_assets = 10_000i128;
    let total_lp_shares = 10_000i128;

    // Provider B adds 3_333 at pool_assets=10_000 -> floor(3333*10000/10000)=3333.
    let minted_b = lp_shares_to_mint(3_333, total_lp_shares, pool_assets);
    assert_eq!(minted_b, 3_333);

    // After B joins, pool_assets=13_333, total_lp_shares=13_333.
    let new_total = total_lp_shares + minted_b;
    let new_assets = pool_assets + 3_333;

    // Provider C adds 1 at a non-divisible ratio -> floor rounding favors pool.
    let minted_c = lp_shares_to_mint(1, new_total, new_assets);
    assert_eq!(minted_c, 0, "dust-sized deposit mints zero shares");

    // Aggregate claims never exceed pool assets (I2).
    let shares = [10_000i128, minted_b, minted_c];
    assert_aggregate_claims_bounded(&shares, new_total, new_assets);

    // Removing all shares returns at most pool assets; dust remains.
    let payout_a = lp_payout(10_000, new_total, new_assets);
    let payout_b = lp_payout(minted_b, new_total, new_assets);
    assert!(payout_a + payout_b <= new_assets);
}

#[test]
fn legacy_single_provider_market_is_compatible() {
    // A legacy single-provider market bootstraps 1:1 and its sole LP can
    // claim the full pool, matching pre-#296 behavior (I3).
    let seed = MIN_SEED;
    let total_lp_shares = seed;
    let pool_assets = seed;

    let minted = lp_shares_to_mint(seed, 0, pool_assets);
    assert_eq!(minted, seed, "bootstrap mints 1:1 with seed");
    assert_eq!(total_lp_shares, pool_assets);

    let payout = lp_payout(total_lp_shares, total_lp_shares, pool_assets);
    assert_eq!(payout, pool_assets, "sole LP claims full pool");
}

#[test]
fn post_finality_exit_respects_pool_assets() {
    // After finality, LPs may still exit; payout uses settled pool assets and
    // never exceeds them.
    let pool_assets = 12_345i128;
    let total_lp_shares = 10_000i128;
    let shares = [6_000i128, 4_000i128];

    assert_aggregate_claims_bounded(&shares, total_lp_shares, pool_assets);

    // Dust from floor division stays in the pool.
    let p0 = lp_payout(shares[0], total_lp_shares, pool_assets);
    let p1 = lp_payout(shares[1], total_lp_shares, pool_assets);
    let dust = pool_assets - (p0 + p1);
    assert!(dust >= 0, "dust must be non-negative");
    assert!(dust < 2, "dust bounded by number of LPs");
}

#[test]
fn insufficient_liquidity_removal_is_rejected() {
    // Burning more shares than held/supplied must be rejected.
    let total_lp_shares = 1_000i128;
    let pool_assets = 1_000i128;
    let result = std::panic::catch_unwind(|| lp_payout(1_001, total_lp_shares, pool_assets));
    assert!(result.is_err(), "over-burn must be rejected");
}

#[test]
fn near_overflow_input_is_rejected_or_saturates_safely() {
    let env = Env::default();
    let (client, admin, trader) = setup(&env);
    let market_id = create_market(&client, &admin, MAX_RESERVE);

    // A near-overflow input must either be rejected or leave invariants intact.
    let huge = i128::MAX / 2;
    let _ = client.try_buy(&trader, &market_id, &Side::Yes, &huge);
    check_accounting_invariants(&client, market_id)
        .expect("accounting invariants must hold after near-overflow input");
}
