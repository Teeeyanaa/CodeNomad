//! Lifecycle, replay, atomicity and resource tests for the bonded dispute flow
//! (`ResolutionSpec::SignersDisputable`). The state machine they exercise is
//! described in `docs/bonded-dispute-lifecycle.md` and model-checked in
//! `docs/formal/bonded_dispute.tla`.
//!
//! These use only the public contract interface. Every invocation goes through
//! [`World::ok`] or [`World::rejected`]: the first appends the resolver's
//! events to a log, the second proves the failed call changed no ledger entry
//! and emitted nothing.

use market_core_native::{Category, MarketCore, MarketCoreClient, MarketStatus};
use resolver::{
    legacy_spec_hash, spec_v2_hash, AttestedOutcome, DisputableSignerConfig, Error, Escalation,
    EvidencePolicy, GuardianReason, Outcome, ResolutionSpec, ResolutionSpecV2, ResolutionState,
    Resolver, ResolverClient, SignerConfig, Verdict, MAX_REVEALED_ADDRESSES, ORACLE_GRACE_SECS,
    RESOLUTION_GRACE_SECS, SIGNER_GRACE_SECS,
};
use soroban_sdk::{
    contract, contractimpl,
    testutils::{Address as _, Events as _, IssuerFlags, Ledger as _, MockAuth, MockAuthInvoke},
    token::{StellarAssetClient, TokenClient},
    xdr, Address, BytesN, Env, IntoVal, InvokeError, String, Symbol, TryFromVal, Val, Vec,
};
use std::{cell::RefCell, collections::BTreeMap, vec::Vec as StdVec};

mod reasoning_registry {
    soroban_sdk::contractimport!(file = "reasoning_registry.wasm");
}

const BOND: i128 = 25 * 10_000_000;
const CLOSE: u64 = 2_000;
const WINDOW: u64 = 100;
const TIMEOUT: u64 = 1_000;
const NETWORK_ID: [u8; 32] = [7; 32];

type Call<T> = Result<Result<T, soroban_sdk::ConversionError>, Result<Error, InvokeError>>;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Authority {
    Guardian,
    /// 2-of-3.
    Committee,
}

const AUTHORITIES: [Authority; 2] = [Authority::Guardian, Authority::Committee];

struct Options {
    authority: Authority,
    timeout: u64,
    /// Replace the two signers by this many generated ones.
    signers: Option<u32>,
    /// Commit through the salted V2 envelope instead of the legacy hash.
    salt: Option<[u8; 32]>,
    /// Run the resolver from this wasm instead of natively.
    wasm: Option<StdVec<u8>>,
}

impl Options {
    fn new(authority: Authority) -> Self {
        Self {
            authority,
            timeout: TIMEOUT,
            signers: None,
            salt: None,
            wasm: None,
        }
    }
}

struct World {
    env: Env,
    admin: Address,
    treasury: Address,
    disputer: Address,
    signers: [Address; 2],
    members: [Address; 3],
    token: Address,
    core: MarketCoreClient<'static>,
    core_id: Address,
    resolver: ResolverClient<'static>,
    resolver_id: Address,
    market_id: u64,
    spec: DisputableSignerConfig,
    commitment: BytesN<32>,
    options: Options,
    log: RefCell<StdVec<xdr::ContractEvent>>,
}

/// An event as an off-chain indexer sees it: name, topics, data map.
struct Event {
    name: std::string::String,
    topics: StdVec<Val>,
    data: BTreeMap<std::string::String, Val>,
}

impl Event {
    fn get<T: TryFromVal<Env, Val>>(&self, env: &Env, field: &str) -> T {
        let value = self
            .data
            .get(field)
            .unwrap_or_else(|| panic!("{}.{field}", self.name));
        T::try_from_val(env, value)
            .ok()
            .unwrap_or_else(|| panic!("{}.{field}", self.name))
    }
}

impl World {
    fn new(authority: Authority) -> Self {
        Self::with(Options::new(authority))
    }

    fn with(options: Options) -> Self {
        Self::build(options, None)
    }

    /// `rule` replaces the disputable spec as the market's committed rule.
    fn build(options: Options, rule: Option<fn(&World) -> ResolutionSpec>) -> Self {
        let env = Env::default();
        env.mock_all_auths();
        env.ledger().set_timestamp(1_000);
        env.ledger().set_network_id(NETWORK_ID);
        let admin = Address::generate(&env);
        let treasury = Address::generate(&env);
        let disputer = Address::generate(&env);
        let creator = Address::generate(&env);
        let signers = [Address::generate(&env), Address::generate(&env)];
        let members = core::array::from_fn(|_| Address::generate(&env));
        let asset = env.register_stellar_asset_contract_v2(admin.clone());
        asset.issuer().set_flag(IssuerFlags::RevocableFlag);
        let token = asset.address();
        let mint = StellarAssetClient::new(&env, &token);
        mint.mint(&creator, &(1_000 * 10_000_000));
        mint.mint(&disputer, &BOND);
        let resolver_id = Address::generate(&env);
        let core_id = env.register(
            MarketCore,
            (
                admin.clone(),
                token.clone(),
                treasury.clone(),
                resolver_id.clone(),
                100u32,
                10_000u32,
            ),
        );
        let args = (admin.clone(), core_id.clone());
        match &options.wasm {
            Some(wasm) => env.register_at(&resolver_id, wasm.as_slice(), args),
            None => env.register_at(&resolver_id, Resolver, args),
        };
        let spec = DisputableSignerConfig {
            signers: match options.signers {
                None => Vec::from_array(&env, signers.clone()),
                Some(n) => Vec::from_iter(&env, (0..n).map(|_| Address::generate(&env))),
            },
            threshold: 2,
            dispute_window: WINDOW,
            dispute_bond: BOND,
            escalation: match options.authority {
                Authority::Guardian => Escalation::Guardian,
                Authority::Committee => {
                    Escalation::Committee(Vec::from_array(&env, members.clone()), 2)
                }
            },
            escalation_timeout: options.timeout,
        };
        let mut world = Self {
            core: MarketCoreClient::new(&env, &core_id),
            resolver: ResolverClient::new(&env, &resolver_id),
            commitment: BytesN::from_array(&env, &[0; 32]),
            market_id: 0,
            log: RefCell::default(),
            env,
            admin,
            treasury,
            disputer,
            signers,
            members,
            token,
            core_id,
            resolver_id,
            spec,
            options,
        };
        world.commitment = match rule {
            Some(rule) => legacy_spec_hash(&world.env, &rule(&world)),
            None => world.expected_commitment(&world.spec, world.salt()),
        };
        world.market_id = world.core.create_market(
            &creator,
            &BytesN::from_array(&world.env, &[42; 32]),
            &world.commitment,
            &String::from_str(&world.env, "ipfs://bonded-dispute"),
            &Category::Crypto,
            &CLOSE,
            &(100 * 10_000_000),
            &5_000,
        );
        world
    }

    fn salt(&self) -> Option<BytesN<32>> {
        self.options.salt.map(|s| BytesN::from_array(&self.env, &s))
    }

    /// The commitment an indexer recomputes from a `DisputableSpecRevealed`.
    fn expected_commitment(
        &self,
        spec: &DisputableSignerConfig,
        salt: Option<BytesN<32>>,
    ) -> BytesN<32> {
        let rule = ResolutionSpec::SignersDisputable(spec.clone());
        match salt {
            None => legacy_spec_hash(&self.env, &rule),
            Some(salt) => spec_v2_hash(&self.env, &self.envelope(rule, salt)),
        }
    }

    fn envelope(&self, rule: ResolutionSpec, salt: BytesN<32>) -> ResolutionSpecV2 {
        ResolutionSpecV2 {
            version: 2,
            network_id: BytesN::from_array(&self.env, &NETWORK_ID),
            market_core: self.core_id.clone(),
            salt,
            rule,
        }
    }

    // ----- calls -----------------------------------------------------------

    fn ok<T>(&self, call: impl FnOnce(&ResolverClient<'static>) -> T) -> T {
        let value = call(&self.resolver);
        let events = self
            .env
            .events()
            .all()
            .filter_by_contract(&self.resolver_id);
        self.log.borrow_mut().extend_from_slice(events.events());
        value
    }

    /// Every ledger entry (value only; TTLs excluded), all contracts.
    fn ledger(&self) -> BTreeMap<xdr::LedgerKey, xdr::LedgerEntry> {
        self.env
            .to_ledger_snapshot()
            .ledger_entries
            .into_iter()
            .map(|(key, (entry, _ttl))| (*key, *entry))
            .collect()
    }

    /// Asserts `call` fails with `error`, leaves the ledger byte-identical and
    /// emits no resolver event.
    #[track_caller]
    fn rejected<T: core::fmt::Debug>(
        &self,
        error: Error,
        call: impl FnOnce(&ResolverClient<'static>) -> Call<T>,
    ) {
        match self.failed(call) {
            Ok(actual) => assert_eq!(actual, error),
            Err(host) => panic!("expected {error:?}, got host error {host:?}"),
        }
    }

    /// Like [`World::rejected`] for a missing authorization, which the host
    /// raises rather than the contract.
    #[track_caller]
    fn aborted<T: core::fmt::Debug>(&self, call: impl FnOnce(&ResolverClient<'static>) -> Call<T>) {
        if let Ok(error) = self.failed(call) {
            panic!("expected a host error, got {error:?}");
        }
    }

    #[track_caller]
    fn failed<T: core::fmt::Debug>(
        &self,
        call: impl FnOnce(&ResolverClient<'static>) -> Call<T>,
    ) -> Result<Error, InvokeError> {
        let before = self.ledger();
        let result = call(&self.resolver).expect_err("call must fail");
        assert!(
            self.env.events().all().events().is_empty(),
            "rejected call emitted events"
        );
        assert!(self.ledger() == before, "rejected call changed the ledger");
        result
    }

    // ----- lifecycle steps -------------------------------------------------

    fn at(&self, timestamp: u64) -> &Self {
        self.env.ledger().set_timestamp(timestamp);
        self
    }

    fn reveal(&self) -> &Self {
        match self.salt() {
            None => self.ok(|r| r.register_disputable_spec(&self.market_id, &self.spec)),
            Some(salt) => {
                let rule = ResolutionSpec::SignersDisputable(self.spec.clone());
                self.ok(|r| r.register_spec_v2(&self.market_id, &self.envelope(rule, salt)))
            }
        }
        self
    }

    /// Reveals and proposes `outcome` at `CLOSE`.
    fn propose(&self, outcome: AttestedOutcome) -> &Self {
        self.reveal().at(CLOSE);
        for signer in &self.signers {
            self.ok(|r| r.attest(&self.market_id, signer, &outcome));
        }
        self
    }

    fn open(&self, alternative: Option<Outcome>) -> &Self {
        self.ok(|r| r.dispute(&self.market_id, &self.disputer, &alternative));
        assert_eq!(self.state(), ResolutionState::Disputed);
        assert_eq!(
            (
                self.balance(&self.resolver_id),
                self.balance(&self.disputer)
            ),
            (BOND, 0)
        );
        self
    }

    fn rule(&self, verdict: Verdict) -> &Self {
        match self.options.authority {
            Authority::Guardian => self.ok(|r| r.settle_dispute(&self.market_id, &verdict)),
            Authority::Committee => {
                for member in &self.members[..2] {
                    self.ok(|r| r.escalation_attest(&self.market_id, member, &verdict));
                }
            }
        }
        self
    }

    fn state(&self) -> ResolutionState {
        self.resolver.state(&self.market_id)
    }

    fn status(&self) -> MarketStatus {
        self.core.get_market(&self.market_id).status
    }

    fn balance(&self, who: &Address) -> i128 {
        TokenClient::new(&self.env, &self.token).balance(who)
    }

    fn events(&self) -> StdVec<Event> {
        let env = &self.env;
        self.log
            .borrow()
            .iter()
            .map(|event| {
                let xdr::ContractEventBody::V0(body) = &event.body;
                let xdr::ScVal::Map(Some(map)) = &body.data else {
                    panic!("map data expected")
                };
                let xdr::ScVal::Symbol(name) = &body.topics[0] else {
                    panic!("symbol topic")
                };
                Event {
                    name: name.to_utf8_string_lossy(),
                    topics: body.topics[1..]
                        .iter()
                        .map(|topic| Val::try_from_val(env, topic).unwrap())
                        .collect(),
                    data: map
                        .iter()
                        .map(|entry| {
                            let xdr::ScVal::Symbol(key) = &entry.key else {
                                panic!("symbol key")
                            };
                            (
                                key.to_utf8_string_lossy(),
                                Val::try_from_val(env, &entry.val).unwrap(),
                            )
                        })
                        .collect(),
                }
            })
            .collect()
    }

    fn event_names(&self) -> StdVec<std::string::String> {
        self.events().into_iter().map(|event| event.name).collect()
    }
}

// ----- replay ----------------------------------------------------------------

#[derive(Debug, PartialEq, Clone)]
enum Escrow {
    Held,
    Owed(Address),
    Paid(Address),
}

/// Market state reconstructed from resolver events only. Each step also checks
/// the transition was legal, so a missing or reordered event fails the replay.
#[derive(Default)]
struct Replay {
    spec: Option<DisputableSignerConfig>,
    commitment: Option<BytesN<32>>,
    votes: BTreeMap<std::string::String, u32>,
    evidence: StdVec<u64>,
    proposal: Option<(AttestedOutcome, u64)>,
    deadline: Option<u64>,
    escalation: BTreeMap<std::string::String, u32>,
    escrow: Option<Escrow>,
    outcome: Option<AttestedOutcome>,
}

impl Replay {
    fn run(w: &World) -> Self {
        let env = &w.env;
        let mut s = Self::default();
        for e in w.events() {
            assert_eq!(u64::try_from_val(env, &e.topics[0]).unwrap(), w.market_id);
            match e.name.as_str() {
                "disputable_spec_revealed" => {
                    let spec: DisputableSignerConfig = e
                        .get::<Option<_>>(env, "spec")
                        .expect("spec small enough to repeat");
                    let hash: BytesN<32> = e.get(env, "resolution_hash");
                    assert_eq!(w.expected_commitment(&spec, e.get(env, "salt")), hash);
                    s.spec = Some(spec);
                    s.commitment = Some(hash);
                }
                "attested" => {
                    let signer = Address::try_from_val(env, &e.topics[1]).unwrap();
                    assert!(s.spec.as_ref().unwrap().signers.contains(&signer));
                    let outcome: AttestedOutcome = e.get(env, "outcome");
                    let votes = s.votes.entry(format!("{outcome:?}")).or_default();
                    *votes += 1;
                    assert_eq!(*votes, e.get::<u32>(env, "count"));
                    s.evidence.extend(e.get::<Option<u64>>(env, "trace_id"));
                }
                "resolution_proposed_v2" => {
                    let outcome: AttestedOutcome = e.get(env, "outcome");
                    let votes = s.votes[&format!("{outcome:?}")];
                    assert!(votes >= s.spec.as_ref().unwrap().threshold);
                    s.proposal = Some((outcome, e.get(env, "proposed_at")));
                }
                "disputed" => {
                    assert!(s.escrow.is_none() && s.outcome.is_none());
                    let bond: i128 = e.get(env, "bond");
                    assert_eq!(bond, s.spec.as_ref().unwrap().dispute_bond);
                    s.escrow = Some(Escrow::Held);
                }
                "dispute_opened" => {
                    let spec = s.spec.as_ref().unwrap();
                    let (outcome, proposed_at) = s.proposal.unwrap();
                    let opened: u64 = e.get(env, "opened_at");
                    assert_eq!(e.get::<AttestedOutcome>(env, "proposal"), outcome);
                    assert_eq!(e.get::<u64>(env, "proposed_at"), proposed_at);
                    assert!(opened < proposed_at + spec.dispute_window);
                    let deadline = opened.saturating_add(spec.escalation_timeout);
                    assert_eq!(e.get::<u64>(env, "escalation_deadline"), deadline);
                    s.deadline = Some(deadline);
                }
                "escalation_voted" => {
                    let verdict: Verdict = e.get(env, "verdict");
                    let votes = s.escalation.entry(format!("{verdict:?}")).or_default();
                    *votes += 1;
                    assert_eq!(*votes, e.get::<u32>(env, "count"));
                }
                "dispute_closed" => {
                    assert_eq!(s.escrow, Some(Escrow::Held));
                    let result: resolver::DisputeResult = e.get(env, "result");
                    let outcome: AttestedOutcome = e.get(env, "outcome");
                    let closed: u64 = e.get(env, "closed_at");
                    let proposed = s.proposal.unwrap().0;
                    use resolver::DisputeResult::*;
                    match result {
                        Upheld => assert!(outcome == proposed && closed < s.deadline.unwrap()),
                        Overturned => assert!(outcome != proposed && closed < s.deadline.unwrap()),
                        TimedOut => {
                            assert_eq!(outcome, AttestedOutcome::Invalid);
                            assert!(closed >= s.deadline.unwrap());
                        }
                        GuardianVoided => assert_eq!(outcome, AttestedOutcome::Invalid),
                    }
                    s.outcome = Some(outcome);
                    s.escrow = Some(Escrow::Owed(e.get(env, "payee")));
                }
                "dispute_bond_claimed" => {
                    let payee: Address = e.get(env, "payee");
                    assert_eq!(s.escrow, Some(Escrow::Owed(payee.clone())));
                    s.escrow = Some(Escrow::Paid(payee));
                }
                "resolution_finalized_v2" => {
                    assert!(
                        s.escrow.is_none(),
                        "a disputed proposal cannot finalize unchallenged"
                    );
                    let outcome: AttestedOutcome = e.get(env, "outcome");
                    assert_eq!(outcome, s.proposal.unwrap().0);
                    s.outcome = Some(outcome);
                }
                // Pre-existing summaries; everything they say is covered above.
                "dispute_settled" | "guardian_action" | "committee_voided" => {}
                other => panic!("event {other} is not part of the dispute lifecycle"),
            }
        }
        s
    }
}

fn expected_status(outcome: AttestedOutcome) -> MarketStatus {
    match outcome {
        AttestedOutcome::Yes => MarketStatus::Resolved(Outcome::Yes),
        AttestedOutcome::No => MarketStatus::Resolved(Outcome::No),
        AttestedOutcome::Invalid => MarketStatus::Void,
    }
}

/// Drives one terminal path to the end and checks chain state, balances and the
/// event replay agree before and after the bond is claimed.
fn check_terminal(w: &World, outcome: AttestedOutcome, payee: Option<&Address>) {
    assert_eq!(w.state(), ResolutionState::Finalized);
    assert_eq!(w.status(), expected_status(outcome));
    let replay = Replay::run(w);
    assert_eq!(replay.outcome, Some(outcome));
    assert_eq!(replay.spec.as_ref(), Some(&w.spec));
    assert_eq!(
        replay.commitment.as_ref(),
        Some(&w.core.get_market(&w.market_id).resolution_hash)
    );

    let Some(payee) = payee else {
        assert_eq!(replay.escrow, None);
        w.rejected(Error::NoDispute, |r| r.try_claim_dispute_bond(&w.market_id));
        return;
    };
    assert_eq!(replay.escrow, Some(Escrow::Owed(payee.clone())));
    // Settlement never moves the bond by itself.
    assert_eq!((w.balance(&w.resolver_id), w.balance(payee)), (BOND, 0));

    // Claiming is permissionless and pays exactly once.
    w.env.set_auths(&[]);
    w.ok(|r| r.claim_dispute_bond(&w.market_id));
    w.env.mock_all_auths();
    assert_eq!((w.balance(&w.resolver_id), w.balance(payee)), (0, BOND));
    assert_eq!(Replay::run(w).escrow, Some(Escrow::Paid(payee.clone())));
    w.rejected(Error::NoDispute, |r| r.try_claim_dispute_bond(&w.market_id));
    assert_eq!(w.status(), expected_status(outcome));
}

// ----- terminal outcomes -------------------------------------------------------

const OUTCOMES: [AttestedOutcome; 3] = [
    AttestedOutcome::Yes,
    AttestedOutcome::No,
    AttestedOutcome::Invalid,
];

/// A claim that contradicts `proposal`.
fn challenge(proposal: AttestedOutcome) -> Option<Outcome> {
    match proposal {
        AttestedOutcome::Yes => Some(Outcome::No),
        _ => Some(Outcome::Yes),
    }
}

#[test]
fn uncontested_proposals_finalize_without_a_bond() {
    for proposal in OUTCOMES {
        let w = World::new(Authority::Guardian);
        w.propose(proposal).at(CLOSE + WINDOW);
        w.ok(|r| r.finalize_signers(&w.market_id));
        check_terminal(&w, proposal, None);
    }
}

#[test]
fn every_ruling_on_every_proposal_settles_and_replays() {
    for authority in AUTHORITIES {
        for proposal in OUTCOMES {
            for (verdict, ruled) in [
                (Verdict::Yes, AttestedOutcome::Yes),
                (Verdict::No, AttestedOutcome::No),
                (Verdict::Invalid, AttestedOutcome::Invalid),
            ] {
                let w = World::new(authority);
                w.propose(proposal).open(challenge(proposal)).rule(verdict);
                let slashed = ruled == proposal;
                let payee = if slashed { &w.treasury } else { &w.disputer };
                check_terminal(&w, ruled, Some(payee));
            }
        }
    }
}

#[test]
fn timeout_voids_refunds_and_replays() {
    for authority in AUTHORITIES {
        let w = World::new(authority);
        w.propose(AttestedOutcome::No).open(None);
        if authority == Authority::Committee {
            // A split committee is no ruling.
            w.ok(|r| r.escalation_attest(&w.market_id, &w.members[0], &Verdict::Yes));
            w.ok(|r| r.escalation_attest(&w.market_id, &w.members[1], &Verdict::No));
            w.ok(|r| r.escalation_attest(&w.market_id, &w.members[2], &Verdict::Invalid));
        }
        w.at(CLOSE + TIMEOUT);
        w.env.set_auths(&[]);
        w.ok(|r| r.expire_dispute(&w.market_id));
        check_terminal(&w, AttestedOutcome::Invalid, Some(&w.disputer));
    }
}

#[test]
fn guardian_void_refunds_and_replays() {
    for authority in AUTHORITIES {
        let w = World::new(authority);
        w.propose(AttestedOutcome::Yes).open(None);
        w.ok(|r| r.guardian_void_market(&w.market_id, &GuardianReason::DisputeUpheld));
        check_terminal(&w, AttestedOutcome::Invalid, Some(&w.disputer));
    }
}

/// `DisputeSettled` alone cannot tell a timeout (refund) from an upheld
/// `Invalid` proposal (slash). `DisputeClosed` can.
#[test]
fn timeout_and_upheld_invalid_are_distinguishable_from_events() {
    let timeout = World::new(Authority::Guardian);
    timeout
        .propose(AttestedOutcome::Invalid)
        .open(Some(Outcome::Yes))
        .at(CLOSE + TIMEOUT);
    timeout.ok(|r| r.expire_dispute(&timeout.market_id));
    let upheld = World::new(Authority::Guardian);
    upheld
        .propose(AttestedOutcome::Invalid)
        .open(Some(Outcome::Yes))
        .rule(Verdict::Invalid);

    let settled = |w: &World| {
        let events = w.events();
        let e = events.iter().find(|e| e.name == "dispute_settled").unwrap();
        let env = &w.env;
        (
            e.get::<Verdict>(env, "verdict"),
            e.get::<bool>(env, "disputer_won"),
            e.get::<i128>(env, "payout"),
        )
    };
    assert_eq!(settled(&timeout), settled(&upheld));
    assert_eq!(
        Replay::run(&timeout).escrow,
        Some(Escrow::Owed(timeout.disputer.clone()))
    );
    assert_eq!(
        Replay::run(&upheld).escrow,
        Some(Escrow::Owed(upheld.treasury.clone()))
    );
}

// ----- commitment, evidence and compatibility ------------------------------------

#[test]
fn salted_v2_commitment_is_recomputable_from_events() {
    let mut options = Options::new(Authority::Committee);
    options.salt = Some([9; 32]);
    let w = World::with(options);
    w.propose(AttestedOutcome::Yes).open(None).rule(Verdict::No);
    check_terminal(&w, AttestedOutcome::No, Some(&w.disputer));
}

#[test]
fn a_spec_that_breaks_the_commitment_is_rejected() {
    let w = World::new(Authority::Guardian);
    let mut altered = w.spec.clone();
    altered.dispute_bond -= 1;
    w.rejected(Error::SpecHashMismatch, |r| {
        r.try_register_disputable_spec(&w.market_id, &altered)
    });
    w.reveal();
    w.rejected(Error::MarketAlreadyConfigured, |r| {
        r.try_register_disputable_spec(&w.market_id, &w.spec)
    });
}

#[test]
fn unbacked_or_self_judging_specs_are_invalid() {
    let w = World::new(Authority::Committee);
    let with = |edit: &dyn Fn(&mut DisputableSignerConfig)| {
        let mut spec = w.spec.clone();
        edit(&mut spec);
        w.rejected(Error::InvalidConfig, |r| {
            r.try_register_disputable_spec(&w.market_id, &spec)
        });
    };
    with(&|s| s.dispute_bond = 0);
    with(&|s| s.dispute_bond = -1);
    with(&|s| s.dispute_window = 0);
    with(&|s| s.escalation_timeout = 0);
    with(&|s| s.threshold = 3);
    // Signers may not judge disputes over their own proposal.
    with(&|s| s.escalation = Escalation::Committee(s.signers.clone(), 1));
    with(&|s| s.escalation = Escalation::Committee(Vec::new(&w.env), 1));
}

/// The reveal event repeats specs up to the cap only: an unusually large one
/// must stay revealable within the network's per-transaction event limit.
#[test]
fn large_specs_stay_revealable() {
    for (signers, repeated) in [(MAX_REVEALED_ADDRESSES, true), (400, false)] {
        let mut options = Options::new(Authority::Guardian);
        options.signers = Some(signers);
        let w = World::with(options);
        w.reveal();
        assert!(w.env.cost_estimate().resources().contract_events_size_bytes < 8_192);
        let events = w.events();
        let spec: Option<DisputableSignerConfig> = events[0].get(&w.env, "spec");
        assert_eq!(spec, repeated.then(|| w.spec.clone()));
        assert_eq!(
            events[0].get::<BytesN<32>>(&w.env, "resolution_hash"),
            w.commitment
        );
    }
}

/// Plain signer markets keep their exact event stream and never see a bond.
#[test]
fn plain_signer_markets_are_unchanged() {
    fn rule(w: &World) -> ResolutionSpec {
        ResolutionSpec::Signers(SignerConfig {
            signers: w.spec.signers.clone(),
            threshold: 2,
            dispute_window: WINDOW,
        })
    }
    let w = World::build(Options::new(Authority::Guardian), Some(rule));
    let ResolutionSpec::Signers(spec) = rule(&w) else {
        unreachable!()
    };
    w.ok(|r| r.register_signer_spec(&w.market_id, &spec));
    w.at(CLOSE);
    for signer in &w.signers {
        w.ok(|r| r.attest(&w.market_id, signer, &AttestedOutcome::Yes));
    }
    w.rejected(Error::MarketNotConfigured, |r| {
        r.try_dispute(&w.market_id, &w.disputer, &None)
    });
    w.rejected(Error::MarketNotConfigured, |r| {
        r.try_settle_dispute(&w.market_id, &Verdict::No)
    });
    w.rejected(Error::MarketNotConfigured, |r| {
        r.try_escalation_attest(&w.market_id, &w.members[0], &Verdict::No)
    });
    w.rejected(Error::MarketNotConfigured, |r| {
        r.try_expire_dispute(&w.market_id)
    });
    w.at(CLOSE + WINDOW);
    w.ok(|r| r.finalize_signers(&w.market_id));
    assert_eq!(w.status(), MarketStatus::Resolved(Outcome::Yes));
    assert_eq!(
        w.event_names(),
        [
            "attested",
            "attested",
            "resolution_proposed_v2",
            "resolution_finalized_v2"
        ]
    );
}

/// `cancel_proposal` and a guardian void without a dispute touch no bond and
/// report no dispute.
#[test]
fn guardian_paths_without_a_dispute_emit_no_dispute_events() {
    let w = World::new(Authority::Guardian);
    w.propose(AttestedOutcome::Yes);
    w.ok(|r| r.guardian_void_market(&w.market_id, &GuardianReason::DisputeUpheld));
    assert_eq!(w.status(), MarketStatus::Void);
    assert!(!w
        .event_names()
        .iter()
        .any(|name| name.starts_with("dispute")));
    w.rejected(Error::NoDispute, |r| r.try_claim_dispute_bond(&w.market_id));
}

#[test]
fn attestation_evidence_is_replayable_and_its_absence_is_atomic() {
    use reasoning_registry::{Client, TraceAction, WASM};
    let w = World::new(Authority::Guardian);
    let registry_id = w.env.register(WASM, (w.admin.clone(), w.core_id.clone()));
    let registry = Client::new(&w.env, &registry_id);
    w.ok(|r| r.set_evidence_config(&registry_id, &EvidencePolicy::Required));
    w.reveal().at(CLOSE);
    let yes = AttestedOutcome::Yes;
    w.rejected(Error::EvidenceRequired, |r| {
        r.try_attest(&w.market_id, &w.signers[0], &yes)
    });
    w.rejected(Error::EvidenceNotFound, |r| {
        r.try_attest_with_evidence(&w.market_id, &w.signers[0], &yes, &99)
    });
    let traces: StdVec<u64> = w
        .signers
        .iter()
        .enumerate()
        .map(|(i, signer)| {
            registry.register_agent(signer);
            registry.publish_trace(
                signer,
                &w.market_id,
                &TraceAction::Resolve,
                &BytesN::from_array(&w.env, &[i as u8 + 1; 32]),
                &String::from_str(
                    &w.env,
                    "bafybeigdyrzt5sfp7udm7hu76uh7y26nf3efuylqabf3oclgtqy55fbzdi",
                ),
            )
        })
        .collect();
    for (signer, trace) in w.signers.iter().zip(&traces) {
        w.ok(|r| r.attest_with_evidence(&w.market_id, signer, &yes, trace));
    }
    w.open(None);
    // Evidence is written before the dispute guard runs; the guard must still
    // roll the evidence back.
    let late = registry.publish_trace(
        &w.signers[0],
        &w.market_id,
        &TraceAction::Resolve,
        &BytesN::from_array(&w.env, &[9; 32]),
        &String::from_str(
            &w.env,
            "bafybeigdyrzt5sfp7udm7hu76uh7y26nf3efuylqabf3oclgtqy55fbzdi",
        ),
    );
    w.rejected(Error::DisputeActive, |r| {
        r.try_attest_with_evidence(&w.market_id, &w.signers[0], &AttestedOutcome::No, &late)
    });
    assert_eq!(w.resolver.evidence_count(&w.market_id), 2);
    w.rule(Verdict::Yes);
    assert_eq!(Replay::run(&w).evidence, traces);
    check_terminal(&w, yes, Some(&w.treasury));
}

/// A dispute opened by the previous code has the same storage layout: the
/// entry is read back through an independent copy of that layout.
#[test]
fn stored_dispute_layout_is_unchanged() {
    #[soroban_sdk::contracttype]
    #[derive(Debug, PartialEq)]
    struct StoredDispute {
        disputer: Address,
        bond: i128,
        token: Address,
        opened_at: u64,
        payee: Option<Address>,
    }
    let w = World::new(Authority::Guardian);
    w.propose(AttestedOutcome::No).open(None);
    let key = (Symbol::new(&w.env, "Dispute"), w.market_id);
    let read = || -> StoredDispute {
        w.env.as_contract(&w.resolver_id, || {
            w.env.storage().persistent().get(&key).unwrap()
        })
    };
    let open = StoredDispute {
        disputer: w.disputer.clone(),
        bond: BOND,
        token: w.token.clone(),
        opened_at: CLOSE,
        payee: None,
    };
    assert_eq!(read(), open);
    // Re-written through the old layout, as if it predated an upgrade.
    w.env.as_contract(&w.resolver_id, || {
        w.env.storage().persistent().set(&key, &open)
    });
    w.rule(Verdict::No);
    assert_eq!(
        read(),
        StoredDispute {
            payee: Some(w.treasury.clone()),
            ..open
        }
    );
    check_terminal(&w, AttestedOutcome::No, Some(&w.treasury));
}

// ----- boundaries ------------------------------------------------------------------

#[test]
fn close_time_boundary() {
    let w = World::new(Authority::Guardian);
    w.reveal().at(CLOSE - 1);
    let no = AttestedOutcome::No;
    w.rejected(Error::MarketNotClosed, |r| {
        r.try_attest(&w.market_id, &w.signers[0], &no)
    });
    w.rejected(Error::NoProposal, |r| {
        r.try_dispute(&w.market_id, &w.disputer, &None)
    });
    w.at(CLOSE);
    w.ok(|r| r.attest(&w.market_id, &w.signers[0], &no));
    // Below threshold there is nothing to challenge yet.
    w.rejected(Error::NoProposal, |r| {
        r.try_dispute(&w.market_id, &w.disputer, &None)
    });
    w.ok(|r| r.attest(&w.market_id, &w.signers[1], &no));
    w.open(None);
}

#[test]
fn dispute_window_boundary_admits_exactly_one_of_dispute_and_finalize() {
    let w = World::new(Authority::Guardian);
    w.propose(AttestedOutcome::No).at(CLOSE + WINDOW - 1);
    w.rejected(Error::DisputeWindowOpen, |r| {
        r.try_finalize_signers(&w.market_id)
    });
    w.open(None);

    let w = World::new(Authority::Guardian);
    w.propose(AttestedOutcome::No).at(CLOSE + WINDOW);
    w.rejected(Error::DisputeWindowClosed, |r| {
        r.try_dispute(&w.market_id, &w.disputer, &None)
    });
    w.ok(|r| r.finalize_signers(&w.market_id));
}

#[test]
fn escalation_deadline_boundary_admits_exactly_one_of_ruling_and_expiry() {
    for authority in AUTHORITIES {
        let opened = CLOSE + WINDOW - 1;
        let ruling = |w: &World| -> Call<()> {
            match authority {
                Authority::Guardian => w.resolver.try_settle_dispute(&w.market_id, &Verdict::No),
                Authority::Committee => {
                    w.resolver
                        .try_escalation_attest(&w.market_id, &w.members[1], &Verdict::No)
                }
            }
        };
        let start = || {
            let w = World::new(authority);
            w.propose(AttestedOutcome::No).at(opened).open(None);
            if authority == Authority::Committee {
                w.ok(|r| r.escalation_attest(&w.market_id, &w.members[0], &Verdict::No));
            }
            w
        };
        let w = start();
        w.at(opened + TIMEOUT - 1);
        w.rejected(Error::DeadlineNotReached, |r| {
            r.try_expire_dispute(&w.market_id)
        });
        w.ok(|_| ruling(&w).unwrap().unwrap());
        check_terminal(&w, AttestedOutcome::No, Some(&w.treasury));

        let w = start();
        w.at(opened + TIMEOUT);
        w.rejected(Error::DisputeWindowClosed, |_| ruling(&w));
        w.ok(|r| r.expire_dispute(&w.market_id));
        check_terminal(&w, AttestedOutcome::Invalid, Some(&w.disputer));
    }
}

/// An unreachable deadline saturates instead of wrapping into an early expiry.
#[test]
fn maximal_timeout_saturates() {
    let mut options = Options::new(Authority::Guardian);
    options.timeout = u64::MAX;
    let w = World::with(options);
    w.propose(AttestedOutcome::No)
        .open(None)
        .at(CLOSE + 1_000 * RESOLUTION_GRACE_SECS);
    w.rejected(Error::DeadlineNotReached, |r| {
        r.try_expire_dispute(&w.market_id)
    });
    w.rule(Verdict::Yes);
    check_terminal(&w, AttestedOutcome::Yes, Some(&w.disputer));
}

/// SEP-40 feed that fails the test if the resolver ever consults it.
#[contract]
struct ForbiddenFeed;

#[contractimpl]
impl ForbiddenFeed {
    pub fn decimals(_env: Env) -> u32 {
        panic!("bonded disputes must not read an oracle")
    }
}

/// This mode has no oracle, so feed freshness or availability can neither
/// settle a disputed market nor give the guardian a reason to void it. The
/// price entrypoints and `OracleUnavailable` stay closed however late it is.
#[test]
fn oracle_paths_never_apply() {
    let w = World::new(Authority::Guardian);
    w.env.register(ForbiddenFeed, ());
    w.propose(AttestedOutcome::No).open(None);
    for now in [
        CLOSE,
        CLOSE + ORACLE_GRACE_SECS,
        CLOSE + RESOLUTION_GRACE_SECS,
    ] {
        w.at(now);
        w.rejected(Error::GuardianNotAllowed, |r| {
            r.try_guardian_void_market(&w.market_id, &GuardianReason::OracleUnavailable)
        });
        assert!(!w
            .resolver
            .guardian_options(&w.market_id)
            .contains(GuardianReason::OracleUnavailable));
        w.failed(|r| r.try_resolve_price(&w.market_id)).unwrap();
        w.failed(|r| r.try_resolve_twap(&w.market_id)).unwrap();
        w.failed(|r| r.try_snapshot_price(&w.market_id, &w.disputer))
            .unwrap();
        w.failed(|r| r.try_open_fallback(&w.market_id)).unwrap();
    }
}

// ----- competing and duplicate transitions --------------------------------------------

/// Every entrypoint that could race an open dispute is refused, atomically.
#[test]
fn an_open_dispute_blocks_every_competing_transition() {
    for authority in AUTHORITIES {
        let w = World::new(authority);
        w.propose(AttestedOutcome::No).open(None);
        let id = w.market_id;
        let mint = StellarAssetClient::new(&w.env, &w.token);
        mint.mint(&w.disputer, &BOND);
        let steps = [
            CLOSE,
            CLOSE + WINDOW,
            CLOSE + SIGNER_GRACE_SECS,
            CLOSE + RESOLUTION_GRACE_SECS,
        ];
        for now in steps {
            w.at(now);
            w.rejected(Error::DisputeActive, |r| {
                r.try_dispute(&id, &w.disputer, &None)
            });
            w.rejected(Error::DisputeActive, |r| r.try_finalize_signers(&id));
            w.rejected(Error::DisputeActive, |r| r.try_expire_market(&id));
            w.rejected(Error::DisputeActive, |r| r.try_claim_dispute_bond(&id));
            w.rejected(Error::DisputeActive, |r| {
                r.try_attest(&id, &w.signers[0], &AttestedOutcome::Invalid)
            });
            w.rejected(Error::DisputeActive, |r| {
                r.try_cancel_proposal(&id, &GuardianReason::DisputeUpheld)
            });
            w.rejected(Error::MarketAlreadyConfigured, |r| {
                r.try_register_disputable_spec(&id, &w.spec)
            });
            for reason in [
                GuardianReason::SignersStalled,
                GuardianReason::UnrevealedSpec,
            ] {
                w.rejected(Error::GuardianNotAllowed, |r| {
                    r.try_guardian_void_market(&id, &reason)
                });
            }
            if now >= CLOSE + WINDOW {
                // Past the window the guardian can no longer pre-empt the
                // escalation authority.
                w.rejected(Error::GuardianNotAllowed, |r| {
                    r.try_guardian_void_market(&id, &GuardianReason::DisputeUpheld)
                });
            }
            // The other authority's entrypoint never applies.
            match authority {
                Authority::Guardian => w.rejected(Error::WrongMode, |r| {
                    r.try_escalation_attest(&id, &w.members[0], &Verdict::No)
                }),
                Authority::Committee => w.rejected(Error::WrongMode, |r| {
                    r.try_settle_dispute(&id, &Verdict::No)
                }),
            }
        }
    }
}

/// After any terminal path nothing moves again except the single claim, also
/// once that claim is spent.
#[test]
fn terminal_states_are_final() {
    let paths: [fn(&World); 4] = [
        |w| {
            w.rule(Verdict::No);
        },
        |w| {
            w.rule(Verdict::Yes);
        },
        |w| {
            w.at(CLOSE + TIMEOUT);
            w.ok(|r| r.expire_dispute(&w.market_id));
        },
        |w| w.ok(|r| r.guardian_void_market(&w.market_id, &GuardianReason::DisputeUpheld)),
    ];
    for authority in AUTHORITIES {
        for path in paths {
            let w = World::new(authority);
            w.propose(AttestedOutcome::No).open(None);
            path(&w);
            let id = w.market_id;
            for claimed in [false, true] {
                // Settling again is `AlreadyFinalized` while the entitlement
                // exists and `NoDispute` once it has been paid out.
                let again = if claimed {
                    Error::NoDispute
                } else {
                    Error::AlreadyFinalized
                };
                for now in [
                    w.env.ledger().timestamp(),
                    CLOSE + 2 * RESOLUTION_GRACE_SECS,
                ] {
                    w.at(now);
                    match authority {
                        Authority::Guardian => {
                            w.rejected(again, |r| r.try_settle_dispute(&id, &Verdict::Yes))
                        }
                        Authority::Committee => w.rejected(again, |r| {
                            r.try_escalation_attest(&id, &w.members[2], &Verdict::Yes)
                        }),
                    }
                    w.rejected(again, |r| r.try_expire_dispute(&id));
                    w.rejected(Error::AlreadyFinalized, |r| {
                        r.try_dispute(&id, &w.disputer, &None)
                    });
                    w.rejected(Error::AlreadyFinalized, |r| r.try_expire_market(&id));
                    w.rejected(Error::AlreadyFinalized, |r| {
                        r.try_attest(&id, &w.signers[0], &AttestedOutcome::Yes)
                    });
                    w.rejected(Error::AlreadyFinalized, |r| {
                        r.try_guardian_void_market(&id, &GuardianReason::DisputeUpheld)
                    });
                    w.failed(|r| r.try_finalize_signers(&id)).unwrap();
                }
                if !claimed {
                    w.ok(|r| r.claim_dispute_bond(&id));
                }
            }
        }
    }
}

#[test]
fn duplicate_submissions_are_rejected() {
    let w = World::new(Authority::Committee);
    w.reveal().at(CLOSE);
    let no = AttestedOutcome::No;
    w.ok(|r| r.attest(&w.market_id, &w.signers[0], &no));
    w.rejected(Error::AlreadyAttested, |r| {
        r.try_attest(&w.market_id, &w.signers[0], &no)
    });
    w.ok(|r| r.attest(&w.market_id, &w.signers[1], &no));
    // A challenge has to disagree with the proposal.
    w.rejected(Error::InvalidConfig, |r| {
        r.try_dispute(&w.market_id, &w.disputer, &Some(Outcome::No))
    });
    w.open(None);
    w.ok(|r| r.escalation_attest(&w.market_id, &w.members[0], &Verdict::Yes));
    for verdict in [Verdict::Yes, Verdict::No] {
        w.rejected(Error::AlreadyAttested, |r| {
            r.try_escalation_attest(&w.market_id, &w.members[0], &verdict)
        });
    }
    assert_eq!(w.state(), ResolutionState::Disputed);
}

// ----- authorization and custody ----------------------------------------------------------

#[test]
fn every_privileged_step_needs_its_own_signature() {
    for authority in AUTHORITIES {
        let w = World::new(authority);
        let id = w.market_id;
        w.propose(AttestedOutcome::No);
        w.env.set_auths(&[]);
        w.aborted(|r| r.try_dispute(&id, &w.disputer, &None));
        // The disputer's signature must also cover the exact bond transfer.
        let args = (id, w.disputer.clone(), None::<Outcome>).into_val(&w.env);
        let invoke = MockAuthInvoke {
            contract: &w.resolver_id,
            fn_name: "dispute",
            args,
            sub_invokes: &[],
        };
        w.env.mock_auths(&[MockAuth {
            address: &w.disputer,
            invoke: &invoke,
        }]);
        w.rejected(Error::BondTransferFailed, |r| {
            r.try_dispute(&id, &w.disputer, &None)
        });
        w.env.mock_all_auths();
        w.open(None);
        w.env.set_auths(&[]);
        match authority {
            Authority::Guardian => w.aborted(|r| r.try_settle_dispute(&id, &Verdict::No)),
            Authority::Committee => {
                w.aborted(|r| r.try_escalation_attest(&id, &w.members[0], &Verdict::No));
                w.env.mock_all_auths();
                for outsider in [&w.signers[0], &w.disputer, &w.admin] {
                    w.rejected(Error::NotSigner, |r| {
                        r.try_escalation_attest(&id, outsider, &Verdict::No)
                    });
                }
                w.env.set_auths(&[]);
            }
        }
        w.aborted(|r| r.try_guardian_void_market(&id, &GuardianReason::DisputeUpheld));
        assert_eq!(w.state(), ResolutionState::Disputed);
        assert_eq!(w.balance(&w.resolver_id), BOND);
    }
}

#[test]
fn an_unfunded_dispute_does_not_freeze_the_market() {
    let w = World::new(Authority::Guardian);
    w.propose(AttestedOutcome::No);
    let pauper = Address::generate(&w.env);
    w.rejected(Error::BondTransferFailed, |r| {
        r.try_dispute(&w.market_id, &pauper, &None)
    });
    assert_eq!(w.state(), ResolutionState::SignersPending);
    w.at(CLOSE + WINDOW);
    w.ok(|r| r.finalize_signers(&w.market_id));
    check_terminal(&w, AttestedOutcome::No, None);
}

/// A payee that cannot receive the token blocks neither settlement nor a later
/// retry of the claim.
#[test]
fn a_failed_payout_keeps_the_entitlement() {
    let w = World::new(Authority::Guardian);
    w.propose(AttestedOutcome::No).open(None);
    let asset = StellarAssetClient::new(&w.env, &w.token);
    asset.set_authorized(&w.disputer, &false);
    w.rule(Verdict::Yes);
    assert_eq!(w.status(), MarketStatus::Resolved(Outcome::Yes));
    w.rejected(Error::BondTransferFailed, |r| {
        r.try_claim_dispute_bond(&w.market_id)
    });
    asset.set_authorized(&w.disputer, &true);
    check_terminal(&w, AttestedOutcome::Yes, Some(&w.disputer));
}

// ----- resource budget -------------------------------------------------------------------

/// Reviewed ceilings for each step of the flow with the largest supported
/// fixture here (2 signers, 3 committee members): CPU instructions, ledger
/// entries written and event bytes.
///
/// `RESOLVER_WASM=<path>` measures the built contract, which is what the CPU
/// figure is meant for; without it the resolver runs natively, where CPU is
/// under-reported but entry counts and event sizes are the same.
#[test]
fn dispute_steps_stay_within_budget() {
    let path = std::env::var("RESOLVER_WASM").ok();
    let wasm = path.map(|path| std::fs::read(&path).unwrap_or_else(|e| panic!("{path}: {e}")));
    let world = |authority| {
        let mut options = Options::new(authority);
        options.wasm.clone_from(&wasm);
        World::with(options)
    };
    let mut over = StdVec::new();
    let mut measure = |w: &World, step: &str, ceiling: (i64, u32, u32), call: &dyn Fn()| {
        w.env.cost_estimate().budget().reset_default();
        call();
        let used = w.env.cost_estimate().resources();
        let got = (
            used.instructions,
            used.write_entries,
            used.contract_events_size_bytes,
        );
        println!(
            "{step:<18} cpu={:<9} writes={} events={}B",
            got.0, got.1, got.2
        );
        if got.0 > ceiling.0 || got.1 > ceiling.1 || got.2 > ceiling.2 {
            over.push(format!("{step}: {got:?} > {ceiling:?}"));
        }
    };
    let ready = |authority| {
        let w = world(authority);
        w.propose(AttestedOutcome::No);
        w
    };

    let w = world(Authority::Committee);
    measure(&w, "reveal", BUDGET[0], &|| {
        w.resolver.register_disputable_spec(&w.market_id, &w.spec)
    });
    let w = ready(Authority::Committee);
    measure(&w, "dispute", BUDGET[1], &|| {
        w.resolver.dispute(&w.market_id, &w.disputer, &None)
    });
    let vote = |member: usize| {
        w.resolver
            .escalation_attest(&w.market_id, &w.members[member], &Verdict::No)
    };
    measure(&w, "vote", BUDGET[2], &|| vote(0));
    measure(&w, "deciding vote", BUDGET[3], &|| vote(1));
    measure(&w, "claim", BUDGET[4], &|| {
        w.resolver.claim_dispute_bond(&w.market_id)
    });
    let w = ready(Authority::Guardian);
    w.open(None);
    measure(&w, "guardian ruling", BUDGET[5], &|| {
        w.resolver.settle_dispute(&w.market_id, &Verdict::No)
    });
    let w = ready(Authority::Guardian);
    w.open(None).at(CLOSE + TIMEOUT);
    measure(&w, "expire", BUDGET[6], &|| {
        w.resolver.expire_dispute(&w.market_id)
    });
    let w = ready(Authority::Guardian);
    w.open(None);
    measure(&w, "guardian void", BUDGET[7], &|| {
        w.resolver
            .guardian_void_market(&w.market_id, &GuardianReason::DisputeUpheld)
    });
    assert!(over.is_empty(), "over budget:\n{}", over.join("\n"));
}

/// (CPU instructions, written entries, event bytes). CPU leaves about 25%
/// headroom over the measured wasm; the other two are exact, because any
/// growth there is a footprint or event-format change to review.
const BUDGET: [(i64, u32, u32); 8] = [
    (2_350_000, 2, 656), // reveal
    (1_900_000, 5, 740), // dispute
    (1_300_000, 3, 204), // vote
    (2_300_000, 7, 908), // deciding vote
    (1_100_000, 3, 484), // claim
    (2_000_000, 5, 704), // guardian ruling
    (1_500_000, 4, 692), // expire
    (2_800_000, 5, 708), // guardian void
];
