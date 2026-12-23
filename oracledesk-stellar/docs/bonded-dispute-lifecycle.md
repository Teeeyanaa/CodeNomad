# Bonded dispute lifecycle

Market authors opt in by committing to a `SignersDisputable` rule and
revealing it with `register_disputable_spec` (or `register_spec_v2`). Every
other specification keeps its behavior, events and storage. The resolver holds
the configured positive bond in the market collateral token. Each market has
at most one dispute.

## Transitions

| From | Trigger | Allowed when | Market result | Bond goes to |
| --- | --- | --- | --- | --- |
| Proposed | `finalize_signers` | `now >= proposed_at + dispute_window`, no dispute | Proposal | No bond |
| Proposed | `dispute`, signed by the disputer | `now < proposed_at + dispute_window`, claim differs from the proposal | Frozen | Escrow |
| Disputed | Ruling upholds the proposal | `now < escalation_deadline` | Proposal | market-core treasury (slashed) |
| Disputed | Ruling changes the outcome | `now < escalation_deadline` | New outcome or void | Disputer |
| Disputed | `expire_dispute`, by anyone | `now >= escalation_deadline` | Void | Disputer |
| Disputed | `guardian_void_market(DisputeUpheld)` | `now < proposed_at + dispute_window` | Void | Disputer |
| Settled | `claim_dispute_bond`, by anyone | Once | Unchanged | Recorded payee |

A ruling is `settle_dispute` by the resolver admin, or the `k`-th equal
`escalation_attest` vote of the committee, whichever the spec committed to.
`escalation_deadline` is the opening time plus `escalation_timeout`, with
saturating addition. At each deadline exactly one side is allowed, so two
transitions never compete for the same ledger time.

While a dispute is open, `attest`, `finalize_signers`, `cancel_proposal`,
`expire_market` and a second `dispute` fail with `DisputeActive`.

This mode reads no price feed. Oracle freshness or availability therefore
never affects it, and `OracleUnavailable` is never a valid void reason.

## Custody

- Settlement records who is owed the bond. Only `claim_dispute_bond` moves it,
  so a payee that cannot receive the token never blocks the market.
- A failed transfer in either direction returns `BondTransferFailed` and
  changes nothing. An unfunded dispute does not freeze the market, and a failed
  payout can be retried.
- The token and amount are stored when the dispute opens. The treasury address
  for a slash is read when the ruling is made.

## Replaying from events

All rows are resolver events with `market_id` as the first topic.

| Event | New | What it establishes |
| --- | --- | --- |
| `disputable_spec_revealed` | yes | Rule, `resolution_hash` and V2 `salt` |
| `attested` | | Vote and, through `trace_id`, its evidence in the reasoning registry |
| `resolution_proposed_v2` | | Proposal and start of the dispute window |
| `disputed` | | Disputer, bond and claimed alternative |
| `dispute_opened` | yes | Challenged proposal, token, `escalation_deadline` |
| `escalation_voted` | yes | Each committee vote and the running count |
| `dispute_settled` | | Unchanged summary of a ruling or timeout |
| `dispute_closed` | yes | Result, final outcome, payee, amount; once per dispute |
| `dispute_bond_claimed` | yes | Bond left escrow |
| `resolution_finalized_v2` | | Final outcome of an unchallenged proposal |

To check the commitment, hash the revealed rule: with `salt` absent, as a bare
`ResolutionSpec`; otherwise as a `ResolutionSpecV2` with this network and
market-core. The result must equal `resolution_hash`. For a rule with more than
128 signers plus committee members, `spec` is absent to keep the event within
the network's size limit; take it from the reveal transaction's arguments and
check it the same way.

Use `dispute_closed` for the bond's destination. `dispute_settled` reports
`Invalid, disputer_won: false` both for a timeout (refund) and for an upheld
`Invalid` proposal (slash), and a guardian void does not emit it at all.

## Versions and upgrades

The resolver has no upgrade entrypoint: this version reaches a network as a new
deployment, and markets on an existing resolver finish under its code. The
storage and event notes below also hold if an in-place upgrade is added later.

- **Spec**: unchanged. No committed hash changes and no spec version bump.
- **Events**: the five new events are separate types, so existing decoders are
  unaffected. They are emitted only for `SignersDisputable` markets. Disputes
  carried over by an in-place upgrade would have no
  `dispute_opened` or `disputable_spec_revealed`; they would still emit
  `dispute_closed` and `dispute_bond_claimed`.
- **Storage**: unchanged. Open disputes, votes and unpaid bonds from the
  previous code need no migration. Archived entries must be restored first.
- **Errors**: codes 1 to 43 are unchanged; 44 to 47 are new. A failed bond
  transfer used to surface the token's own code, which decoded as an unrelated
  resolver error such as `InvalidPrice`.
- **Bindings**: additive, `@oracledesk/bindings-resolver` 0.1.1.

## Limits to know before choosing parameters

- `escalation_timeout` has no upper bound. If the authority never rules, funds
  stay locked until it passes, because `expire_market` is refused meanwhile.
- Only the disputer posts a bond. Signers are not slashed, and a successful
  disputer gets the bond back but no reward.
- Inside the dispute window the guardian can void a market even when a
  committee is the escalation authority. The bond is refunded in that case.

## Verification

- `docs/formal/bonded_dispute.tla` models the table above for guardian and
  committee escalation: bond conservation, slash only when upheld, finality,
  replay from the event log, and termination without any authority acting.
  Run it with `scripts/formal.sh`.
- `contracts/resolver/tests/bonded_dispute.rs` drives every terminal outcome,
  both sides of each deadline, competing and duplicate calls, and missing
  authorization. Each rejected call is checked to leave every ledger entry
  unchanged and emit nothing, and each outcome is rebuilt from events alone.

```bash
cargo test -p resolver --test bonded_dispute
# Resource ceilings against the built contract instead of native code:
stellar contract build --package resolver
RESOLVER_WASM=$PWD/target/wasm32v1-none/release/resolver.wasm \
  cargo test -p resolver --test bonded_dispute budget -- --show-output
```
