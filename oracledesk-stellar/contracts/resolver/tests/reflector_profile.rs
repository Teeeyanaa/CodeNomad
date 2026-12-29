//! Price-mode lifecycle against a feed with the profile of Reflector's live
//! Pulse contracts, as verified in `docs/reflector-feeds.md`: 14 decimals, a
//! 300 s grid, and history limited to the 256 most recent ticks (not the
//! 86 400 s that `history_retention_period()` advertises).
//!
//! These pin the operator guidance in that document: the recommended
//! `max_staleness`, the off-grid `close_time` rule and the snapshot deadline.
//! They use only the public interface, and every rejection is checked to leave
//! the ledger unchanged and emit nothing.

use market_core_native::{Category, MarketCore, MarketCoreClient, MarketStatus};
use resolver::{
    legacy_spec_hash, Error, GuardianReason, OracleAsset, Outcome, PriceConfig, PriceData,
    PriceDirection, ResolutionSpec, ResolutionState, Resolver, ResolverClient,
    MAX_LOOKBACK_RECORDS, ORACLE_GRACE_SECS, RESOLUTION_GRACE_SECS,
};
use soroban_sdk::{
    contract, contractimpl, symbol_short,
    testutils::{Address as _, Events as _, Ledger as _},
    token::StellarAssetClient,
    xdr, Address, BytesN, Env, InvokeError, String, Symbol, TryFromVal, Val,
};
use std::collections::BTreeMap;

/// `resolution()` of every catalogued feed.
const TICK: u64 = 300;
/// Ticks a feed can still answer for, newest included.
const HISTORY_TICKS: u64 = 256;
/// `history_retention_period()` as the live feeds report it.
const ADVERTISED_RETENTION: u64 = 86_400;
/// The catalog's recommended `max_staleness`: 3 × cadence.
const MAX_STALENESS: u64 = 900;

/// A tick boundary; the last one at or before both close times used here.
const T0: u64 = 1_800_000_000;
/// The recommended shape: mid-tick, after the T0 record has been published.
const OFF_GRID: u64 = T0 + 150;

/// 100 000 USD at 14 decimals.
const THRESHOLD: i128 = 100_000 * 10i128.pow(14);
const ABOVE: i128 = THRESHOLD + 1;
const BELOW: i128 = THRESHOLD - 1;

type Call<T> = Result<Result<T, soroban_sdk::ConversionError>, Result<Error, InvokeError>>;

/// Mirrors `price()` of reflector-contract's `oracle/src/prices.rs`: the
/// timestamp is floored to the grid, a tick newer than the last update or more
/// than 255 ticks older is `None`, and so is a tick without this asset.
#[contract]
struct PulseFeed;

#[contractimpl]
impl PulseFeed {
    pub fn publish(env: Env, timestamp: u64, price: Option<i128>) {
        assert!(timestamp.is_multiple_of(TICK));
        if let Some(price) = price {
            env.storage().persistent().set(&timestamp, &price);
        }
        env.storage()
            .instance()
            .set(&symbol_short!("last"), &timestamp);
    }

    pub fn set_down(env: Env, down: bool) {
        env.storage().instance().set(&symbol_short!("down"), &down);
    }

    fn last(env: &Env) -> u64 {
        let down = env.storage().instance().get(&symbol_short!("down"));
        assert!(down != Some(true), "feed down");
        env.storage()
            .instance()
            .get(&symbol_short!("last"))
            .unwrap_or(0)
    }

    pub fn decimals(_env: Env) -> u32 {
        14
    }

    pub fn resolution(env: Env) -> u32 {
        Self::last(&env);
        TICK as u32
    }

    pub fn price(env: Env, asset: OracleAsset, timestamp: u64) -> Option<PriceData> {
        let last = Self::last(&env);
        let timestamp = timestamp / TICK * TICK;
        if asset != OracleAsset::Other(Symbol::new(&env, "BTC"))
            || timestamp > last
            || (last - timestamp) / TICK >= HISTORY_TICKS
        {
            return None;
        }
        let price = env.storage().persistent().get(&timestamp)?;
        Some(PriceData { price, timestamp })
    }
}

struct World {
    env: Env,
    core: MarketCoreClient<'static>,
    resolver: ResolverClient<'static>,
    feed: PulseFeedClient<'static>,
    keeper: Address,
    market_id: u64,
    spec: PriceConfig,
}

impl World {
    fn new(close_time: u64) -> Self {
        Self::with(close_time, MAX_STALENESS, None)
    }

    /// A revealed "BTC above 100k" market closing at `close_time`.
    fn with(close_time: u64, max_staleness: u64, wasm: Option<&[u8]>) -> Self {
        let env = Env::default();
        env.mock_all_auths();
        env.ledger().set_timestamp(T0 - 7_200);
        let admin = Address::generate(&env);
        let creator = Address::generate(&env);
        let asset = env.register_stellar_asset_contract_v2(admin.clone());
        StellarAssetClient::new(&env, &asset.address()).mint(&creator, &(1_000 * 10_000_000));
        let feed = PulseFeedClient::new(&env, &env.register(PulseFeed, ()));
        let resolver_id = Address::generate(&env);
        let core_id = env.register(
            MarketCore,
            (
                admin.clone(),
                asset.address(),
                Address::generate(&env),
                resolver_id.clone(),
                100u32,
                10_000u32,
            ),
        );
        let args = (admin, core_id.clone());
        match wasm {
            Some(wasm) => env.register_at(&resolver_id, wasm, args),
            None => env.register_at(&resolver_id, Resolver, args),
        };
        let spec = PriceConfig {
            reflector: feed.address.clone(),
            asset: OracleAsset::Other(Symbol::new(&env, "BTC")),
            threshold: THRESHOLD,
            direction: PriceDirection::Above,
            max_staleness,
        };
        let core = MarketCoreClient::new(&env, &core_id);
        let market_id = core.create_market(
            &creator,
            &BytesN::from_array(&env, &[42; 32]),
            &legacy_spec_hash(&env, &ResolutionSpec::Price(spec.clone())),
            &String::from_str(&env, "ipfs://reflector-profile"),
            &Category::Crypto,
            &close_time,
            &(100 * 10_000_000),
            &5_000,
        );
        let resolver = ResolverClient::new(&env, &resolver_id);
        resolver.register_price_spec(&market_id, &spec);
        Self {
            keeper: Address::generate(&env),
            env,
            core,
            resolver,
            feed,
            market_id,
            spec,
        }
    }

    fn at(&self, timestamp: u64) -> &Self {
        self.env.ledger().set_timestamp(timestamp);
        self
    }

    fn publish(&self, timestamp: u64, price: i128) -> &Self {
        self.feed.publish(&timestamp, &Some(price));
        self
    }

    /// The feed keeps updating without a record for this asset.
    fn advance_feed(&self, timestamp: u64) -> &Self {
        self.feed.publish(&timestamp, &None);
        self
    }

    fn resolve(&self) -> Outcome {
        self.resolver.resolve_price(&self.market_id)
    }

    fn snapshot(&self) -> PriceData {
        self.resolver.snapshot_price(&self.market_id, &self.keeper)
    }

    fn status(&self) -> MarketStatus {
        self.core.get_market(&self.market_id).status
    }

    /// Every ledger entry of every contract (values only, TTLs excluded).
    fn ledger(&self) -> BTreeMap<xdr::LedgerKey, xdr::LedgerEntry> {
        self.env
            .to_ledger_snapshot()
            .ledger_entries
            .into_iter()
            .map(|(key, (entry, _ttl))| (*key, *entry))
            .collect()
    }

    #[track_caller]
    fn failed<T: core::fmt::Debug>(
        &self,
        call: impl FnOnce(&ResolverClient<'static>) -> Call<T>,
    ) -> Result<Error, InvokeError> {
        let before = self.ledger();
        let error = call(&self.resolver).expect_err("call must fail");
        assert!(
            self.env.events().all().events().is_empty(),
            "rejected call emitted events"
        );
        assert!(self.ledger() == before, "rejected call changed the ledger");
        error
    }

    #[track_caller]
    fn rejected<T: core::fmt::Debug>(
        &self,
        error: Error,
        call: impl FnOnce(&ResolverClient<'static>) -> Call<T>,
    ) {
        assert_eq!(self.failed(call), Ok(error));
    }

    #[track_caller]
    fn cannot_resolve(&self, error: Error) {
        self.rejected(error, |r| r.try_resolve_price(&self.market_id));
    }

    #[track_caller]
    fn cannot_snapshot(&self, error: Error) {
        self.rejected(error, |r| {
            r.try_snapshot_price(&self.market_id, &self.keeper)
        });
    }

    /// Fields of the resolver event `name` emitted by the last call.
    #[track_caller]
    fn event(&self, name: &str) -> BTreeMap<std::string::String, Val> {
        let events = self
            .env
            .events()
            .all()
            .filter_by_contract(&self.resolver.address);
        for event in events.events() {
            let xdr::ContractEventBody::V0(body) = &event.body;
            let xdr::ScVal::Symbol(topic) = &body.topics[0] else {
                continue;
            };
            if topic.to_utf8_string_lossy() != name {
                continue;
            }
            let id = Val::try_from_val(&self.env, &body.topics[1]).unwrap();
            assert_eq!(u64::try_from_val(&self.env, &id), Ok(self.market_id));
            let xdr::ScVal::Map(Some(map)) = &body.data else {
                panic!("{name}: map data expected")
            };
            return map
                .iter()
                .map(|entry| {
                    let xdr::ScVal::Symbol(key) = &entry.key else {
                        panic!("symbol key")
                    };
                    let value = Val::try_from_val(&self.env, &entry.val).unwrap();
                    (key.to_utf8_string_lossy(), value)
                })
                .collect();
        }
        panic!("no {name} event");
    }

    fn field<T: TryFromVal<Env, Val>>(
        &self,
        event: &BTreeMap<std::string::String, Val>,
        name: &str,
    ) -> T {
        T::try_from_val(&self.env, &event[name])
            .ok()
            .unwrap_or_else(|| panic!("{name}"))
    }
}

// ----- close time ------------------------------------------------------------

#[test]
fn nothing_settles_before_close_time() {
    let w = World::new(OFF_GRID);
    w.publish(T0, ABOVE).at(OFF_GRID - 1);
    w.cannot_resolve(Error::MarketNotClosed);
    w.cannot_snapshot(Error::MarketNotClosed);
    assert_eq!(w.at(OFF_GRID).resolve(), Outcome::Yes);
}

/// With an off-grid close the committed tick is already on chain at
/// `close_time`, so when the call lands cannot change the answer.
#[test]
fn off_grid_close_gives_the_same_answer_whenever_it_is_resolved() {
    for delay in [0, TICK, 10 * TICK] {
        let w = World::new(OFF_GRID);
        w.publish(T0 - TICK, BELOW).publish(T0, ABOVE);
        // Later ticks disagree and must be ignored.
        for i in 1..=delay / TICK {
            w.publish(T0 + i * TICK, BELOW);
        }
        assert_eq!(w.at(OFF_GRID + delay).resolve(), Outcome::Yes);
        let event = w.event("price_resolution_v2");
        assert_eq!(w.field::<u64>(&event, "price_timestamp"), T0);
    }
}

/// Known hazard, and why the catalog tells creators to close off-grid:
/// Reflector publishes tick T some 21-32 s after T. A market closing exactly
/// at T can be settled in that gap from T - 300, so the caller's timing picks
/// between two prices.
#[test]
fn on_grid_close_depends_on_whether_the_tick_was_published_yet() {
    let early = World::new(T0);
    early.publish(T0 - TICK, BELOW).at(T0);
    assert_eq!(early.snapshot().timestamp, T0 - TICK);
    // The pin holds even though the T0 record arrives moments later.
    early.publish(T0, ABOVE).at(T0 + 30);
    assert_eq!(early.resolve(), Outcome::No);

    let late = World::new(T0);
    late.publish(T0 - TICK, BELOW).publish(T0, ABOVE);
    assert_eq!(late.at(T0 + 30).resolve(), Outcome::Yes);
}

// ----- freshness and availability --------------------------------------------

#[test]
fn recommended_staleness_tolerates_two_missed_ticks() {
    // (close, newest usable tick that must resolve, the next older one)
    for (close, fresh, stale) in [
        (OFF_GRID, T0 - 2 * TICK, T0 - 3 * TICK),
        // Worst alignment: 299 s into the tick.
        (T0 + TICK - 1, T0 - 2 * TICK, T0 - 3 * TICK),
        // On-grid, 900 s is exactly the bound and still accepted.
        (T0, T0 - 3 * TICK, T0 - 4 * TICK),
    ] {
        let w = World::new(close);
        w.publish(stale, ABOVE).advance_feed(T0).at(close);
        w.cannot_resolve(Error::StalePrice);
        w.cannot_snapshot(Error::StalePrice);

        let w = World::new(close);
        w.publish(fresh, ABOVE).advance_feed(T0).at(close);
        assert_eq!(w.resolve(), Outcome::Yes, "close {close}");
    }
}

/// An unavailable, unpriced or broken feed rejects cleanly, and the market
/// still resolves once the feed is back.
#[test]
fn unusable_feed_rejects_without_side_effects_then_recovers() {
    let w = World::new(OFF_GRID);
    // Listed but unpriced: what an expired asset looks like on mainnet.
    w.advance_feed(T0).at(OFF_GRID);
    w.cannot_resolve(Error::StalePrice);
    w.cannot_snapshot(Error::StalePrice);

    w.feed.set_down(&true);
    w.cannot_resolve(Error::PriceUnavailable);
    w.cannot_snapshot(Error::PriceUnavailable);
    w.feed.set_down(&false);

    for broken in [0, -1] {
        w.publish(T0, broken);
        w.cannot_resolve(Error::InvalidPrice);
        w.cannot_snapshot(Error::InvalidPrice);
    }

    w.publish(T0, BELOW);
    assert_eq!(w.resolve(), Outcome::No);
    assert_eq!(w.status(), MarketStatus::Resolved(Outcome::No));
}

/// The last tick that still serves the close record is 255 ticks later, well
/// before the advertised 24 h.
#[test]
fn close_record_ages_out_after_256_ticks() {
    let last_chance = T0 + (HISTORY_TICKS - 1) * TICK;
    assert_eq!(last_chance - T0, 76_500);
    assert!(last_chance + TICK - T0 < ADVERTISED_RETENTION);

    let w = World::new(OFF_GRID);
    w.publish(T0, ABOVE).advance_feed(last_chance);
    assert_eq!(w.at(last_chance).resolve(), Outcome::Yes);

    // One tick later the record is gone; a snapshot taken in time survives.
    let gone = last_chance + TICK;
    let w = World::new(OFF_GRID);
    w.publish(T0, ABOVE).advance_feed(gone).at(gone);
    w.cannot_resolve(Error::StalePrice);
    w.cannot_snapshot(Error::StalePrice);

    let w = World::new(OFF_GRID);
    w.publish(T0, ABOVE).at(OFF_GRID).snapshot();
    w.advance_feed(gone).at(gone);
    assert_eq!(w.resolve(), Outcome::Yes);
}

// ----- authorization and duplicates ------------------------------------------

#[test]
fn snapshot_needs_the_named_caller_and_only_the_first_counts() {
    let w = World::new(OFF_GRID);
    w.publish(T0, ABOVE).at(OFF_GRID);
    w.env.set_auths(&[]);
    let error = w.failed(|r| r.try_snapshot_price(&w.market_id, &w.keeper));
    assert!(error.is_err(), "expected a host auth error, got {error:?}");

    w.env.mock_all_auths();
    w.snapshot();
    // Even a rewritten feed cannot replace the pinned price.
    w.publish(T0, BELOW);
    w.cannot_snapshot(Error::SnapshotExists);

    // Resolution is permissionless.
    w.env.set_auths(&[]);
    assert_eq!(w.resolve(), Outcome::Yes);
}

// ----- competing transitions -------------------------------------------------

#[test]
fn every_later_transition_loses_to_a_resolution() {
    let w = World::new(OFF_GRID);
    w.publish(T0, ABOVE).at(OFF_GRID).resolve();
    w.at(OFF_GRID + RESOLUTION_GRACE_SECS);
    w.cannot_resolve(Error::AlreadyFinalized);
    w.cannot_snapshot(Error::AlreadyFinalized);
    w.rejected(Error::AlreadyFinalized, |r| {
        r.try_expire_market(&w.market_id)
    });
    w.rejected(Error::AlreadyFinalized, |r| {
        r.try_guardian_void_market(&w.market_id, &GuardianReason::OracleUnavailable)
    });
}

/// `ORACLE_GRACE_SECS` (24 h) outlasts the feed's history (21 h 15 m), so by
/// the time the guardian may void, only a snapshot can prevent it.
#[test]
fn guardian_void_after_grace_is_blocked_only_by_a_snapshot() {
    let grace_over = OFF_GRID + ORACLE_GRACE_SECS;
    let feed_now = grace_over / TICK * TICK;
    let reason = GuardianReason::OracleUnavailable;

    let w = World::new(OFF_GRID);
    w.publish(T0, ABOVE).at(OFF_GRID).snapshot();
    w.advance_feed(feed_now).at(grace_over);
    w.rejected(Error::GuardianNotAllowed, |r| {
        r.try_guardian_void_market(&w.market_id, &reason)
    });
    assert_eq!(w.resolve(), Outcome::Yes);

    let w = World::new(OFF_GRID);
    w.publish(T0, ABOVE).advance_feed(feed_now);
    w.at(grace_over - 1);
    w.rejected(Error::GuardianNotAllowed, |r| {
        r.try_guardian_void_market(&w.market_id, &reason)
    });
    w.at(grace_over);
    w.resolver.guardian_void_market(&w.market_id, &reason);
    assert_eq!(w.status(), MarketStatus::Void);
    w.cannot_resolve(Error::AlreadyFinalized);
}

#[test]
fn expiry_resolves_from_a_snapshot_and_voids_without_one() {
    let deadline = OFF_GRID + RESOLUTION_GRACE_SECS;
    for (snapshot, expected, state) in [
        (
            true,
            MarketStatus::Resolved(Outcome::Yes),
            ResolutionState::Finalized,
        ),
        (false, MarketStatus::Void, ResolutionState::Expired),
    ] {
        let w = World::new(OFF_GRID);
        w.publish(T0, ABOVE).at(OFF_GRID);
        if snapshot {
            w.snapshot();
        }
        w.advance_feed(deadline / TICK * TICK).at(deadline - 1);
        w.rejected(Error::DeadlineNotReached, |r| {
            r.try_expire_market(&w.market_id)
        });
        w.at(deadline).resolver.expire_market(&w.market_id);
        assert_eq!(w.status(), expected);
        assert_eq!(w.resolver.state(&w.market_id), state);
        w.cannot_resolve(Error::AlreadyFinalized);
    }
}

// ----- replay ----------------------------------------------------------------

/// An indexer re-derives the outcome from the price events plus the published
/// spec, which it authenticates against the market's on-chain commitment.
/// Price-mode reveals emit no event, so the spec itself is the one input that
/// does not come from the event stream (see `docs/reflector-feeds.md` §7).
#[test]
fn outcome_replays_from_events_and_the_committed_spec() {
    for (price, via_snapshot) in [
        (ABOVE, false),
        (ABOVE, true),
        (THRESHOLD, true),
        (BELOW, false),
    ] {
        let w = World::new(OFF_GRID);
        w.publish(T0, price).at(OFF_GRID);
        if via_snapshot {
            w.snapshot();
            let event = w.event("price_snapshotted");
            assert_eq!(w.field::<i128>(&event, "price"), price);
            assert_eq!(w.field::<u64>(&event, "price_timestamp"), T0);
            assert_eq!(w.field::<Address>(&event, "taken_by"), w.keeper);
        }
        let outcome = w.resolve();
        // Read both before any other call replaces the last call's events.
        let (v1, v2) = (w.event("price_resolution"), w.event("price_resolution_v2"));
        for event in [&v1, &v2] {
            assert_eq!(w.field::<i128>(event, "price"), price);
            assert_eq!(w.field::<u64>(event, "price_timestamp"), T0);
            assert_eq!(w.field::<Outcome>(event, "outcome"), outcome);
        }
        assert_eq!(w.field::<bool>(&v2, "from_snapshot"), via_snapshot);

        let market = w.core.get_market(&w.market_id);
        let spec = ResolutionSpec::Price(w.spec.clone());
        assert_eq!(legacy_spec_hash(&w.env, &spec), market.resolution_hash);
        let age = market.close_time - w.field::<u64>(&v2, "price_timestamp");
        assert!(age <= w.spec.max_staleness);
        let replayed = if w.field::<i128>(&v2, "price") > w.spec.threshold {
            Outcome::Yes
        } else {
            Outcome::No
        };
        assert_eq!(replayed, outcome);
        assert_eq!(market.status, MarketStatus::Resolved(replayed));
    }
}

// ----- resource budget -------------------------------------------------------

/// Resolution cost by how far the lookback has to walk. `RESOLVER_WASM=<path>`
/// measures the built contract, for which the ceilings leave about 25%
/// headroom; without it the resolver runs natively, where CPU is
/// under-reported. The fixture feed is native either way: a live
/// `price()` simulates at 0.75-0.9M instructions, which is added per lookup.
#[test]
fn lookback_stays_within_budget() {
    const LIVE_PRICE_CPU: i64 = 900_000;
    const TX_CPU_LIMIT: i64 = 400_000_000;
    let wasm = std::env::var("RESOLVER_WASM")
        .ok()
        .map(|path| std::fs::read(&path).unwrap_or_else(|e| panic!("{path}: {e}")));
    let cap = u64::from(MAX_LOOKBACK_RECORDS);
    for (missed, max_staleness, lookups, ceiling) in [
        (0, MAX_STALENESS, 1, 2_600_000),
        (2, MAX_STALENESS, 3, 2_700_000),
        (cap - 1, cap * TICK, cap, 3_200_000),
    ] {
        let w = World::with(OFF_GRID, max_staleness, wasm.as_deref());
        w.publish(T0 - missed * TICK, ABOVE).advance_feed(T0);
        w.at(OFF_GRID);
        w.env.cost_estimate().budget().reset_default();
        assert_eq!(w.resolve(), Outcome::Yes);
        let used = w.env.cost_estimate().resources();
        println!(
            "lookups={lookups:<2} cpu={} mem={} writes={} events={}B",
            used.instructions, used.mem_bytes, used.write_entries, used.contract_events_size_bytes
        );
        assert!(used.instructions <= ceiling, "{}", used.instructions);
        let live = used.instructions + lookups as i64 * LIVE_PRICE_CPU;
        assert!(live < TX_CPU_LIMIT / 10, "{live}");
    }

    // The cap, not `max_staleness`, bounds the walk.
    let w = World::with(OFF_GRID, u64::MAX, wasm.as_deref());
    w.publish(T0 - cap * TICK, ABOVE).advance_feed(T0);
    w.at(OFF_GRID).cannot_resolve(Error::StalePrice);
}
