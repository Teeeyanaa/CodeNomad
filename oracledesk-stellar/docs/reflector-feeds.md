# Reflector Feed Catalog

This document is the **source-backed catalog** of Reflector oracle feed addresses used by OracleDesk's price-mode resolution. It records, for each supported asset and network, the feed contract address, the feed's update cadence, the timestamp at which the entry was verified, a recommended `max_staleness` bound, and the provenance (official source or on-chain metadata query) backing the entry.

> **No address is hardcoded in contracts.** OracleDesk contracts never embed Reflector addresses. Operators supply feed addresses and staleness bounds at configuration time (price-mode resolution). This catalog exists to give operators *verified, provenance-backed* values to copy from — it is documentation, not a source of truth baked into bytecode. Changing an entry here never requires a contract redeploy.

Related documents:

- [`docs/wave-issues/05-reflector-feed-discovery.md`](./wave-issues/05-reflector-feed-discovery.md) — the discovery process that produced the initial entries below.
- [`deployments/testnet.json`](../deployments/testnet.json) — the deployed testnet configuration that references these feeds.

---

## 1. How to read this catalog

| Column | Meaning |
| --- | --- |
| **Asset** | Asset symbol as reported by the Reflector feed (e.g. `BTC`, `EUR`). |
| **Network** | `testnet` or `mainnet`. |
| **Feed address** | The Reflector contract address (StrKey `C...` for Soroban) serving this asset. |
| **Cadence** | The feed's nominal update interval, as published by Reflector or observed on-chain. |
| **Verified at** | UTC timestamp at which this entry was last verified against the provenance source. |
| **Recommended `max_staleness`** | Suggested upper bound for price-mode resolution, derived from cadence (see §2). |
| **Feed expires** | When the asset's paid listing lapses, from `expires(asset)` (see §3.4). |
| **Provenance** | Link to the official Reflector source or the exact on-chain query used to verify the entry. |

### 2. Deriving `max_staleness` from cadence

`max_staleness` bounds **`close_time − price.timestamp`**: how far before the market's close the settling record may be. It is *not* the record's age when `resolve_price` is called, so resolving late never makes a good record stale. (What resolving late does risk is the record leaving the feed's history; see §3.4.)

```
recommended_max_staleness = cadence × STALENESS_MULTIPLIER      (3 by default)
```

- For the 300 s feeds below that is **900 s**. The resolver walks back one tick at a time from the tick at or before `close_time`; with 900 s it accepts up to **two consecutive missed ticks** at any alignment, and rejects with `StalePrice` after that.
- Lower it toward 2 × for high-value markets. Below one cadence, a single missed tick makes the market unresolvable.
- Raising it settles markets on older prices. Past `MAX_LOOKBACK_RECORDS` (12) ticks, i.e. 3 600 s here, it has no further effect.
- Reflector publishes no numeric staleness recommendation. Its [docs](https://reflector.network/docs) only tell consumers to check the timestamp, so the multiplier is this project's choice. If Reflector ever publishes one, that value wins and is recorded under Provenance.

> The multiplier is a *recommendation*. The contract enforces only the bound committed in the market's spec.

---

## 3. Catalog

Every row was checked against Reflector's own registry, the Stellar docs page that Reflector's site names as the authoritative address registry, and the live contract. Re-check them with `scripts/verify-reflector-feeds.sh` (§4.1). A row marked `UNVERIFIED` must **not** be used.

All rows are Reflector **Pulse** contracts: SEP-40, base `USD`, 14 decimals (so a threshold of $100 000 is `100000 × 10^14`), contract version 7. Pass the asset as `{"Other":"BTC"}`.

### 3.1 Testnet

| Asset | Network | Feed address | Cadence | Verified at (UTC) | Recommended `max_staleness` | Feed expires | Provenance |
| --- | --- | --- | --- | --- | --- | --- | --- |
| BTC | testnet | `CCYOZJCOPG34LLQQ7N24YXBM7LL62R7ONMZ3G6WZAAYPB5OYKOMJRN63` | 300 s | 2026-12-29 11:29 | 900 s | see note | [registry][reg-testnet], [Stellar docs][providers], on-chain |
| ETH | testnet | `CCYOZJCOPG34LLQQ7N24YXBM7LL62R7ONMZ3G6WZAAYPB5OYKOMJRN63` | 300 s | 2026-12-29 11:29 | 900 s | see note | [registry][reg-testnet], [Stellar docs][providers], on-chain |
| XLM | testnet | `CCYOZJCOPG34LLQQ7N24YXBM7LL62R7ONMZ3G6WZAAYPB5OYKOMJRN63` | 300 s | 2026-12-29 11:29 | 900 s | see note | [registry][reg-testnet], [Stellar docs][providers], on-chain |
| EUR | testnet | `CCSSOHTBL3LEWUCBBEB5NJFC2OKFRC74OWEIJIZLRJBGAAU4VMU5NV4W` | 300 s | 2026-12-29 11:29 | 900 s | 2027-12-17 | [registry][reg-testnet], [Stellar docs][providers], on-chain |
| GBP | testnet | `CCSSOHTBL3LEWUCBBEB5NJFC2OKFRC74OWEIJIZLRJBGAAU4VMU5NV4W` | 300 s | 2026-12-29 11:29 | 900 s | 2027-12-03 | [registry][reg-testnet], [Stellar docs][providers], on-chain |

Note: the testnet crypto feed's `expires()` returns values around `1.04 × 10^14`, which is not a plausible timestamp in seconds, so no expiry is recorded for its assets.

### 3.2 Mainnet

| Asset | Network | Feed address | Cadence | Verified at (UTC) | Recommended `max_staleness` | Feed expires | Provenance |
| --- | --- | --- | --- | --- | --- | --- | --- |
| BTC | mainnet | `CAFJZQWSED6YAWZU3GWRTOCNPPCGBN32L7QV43XX5LZLFTK6JLN34DLN` | 300 s | 2026-12-29 11:29 | 900 s | 2027-01-27 | [registry][reg-mainnet], [Stellar docs][providers], on-chain |
| ETH | mainnet | `CAFJZQWSED6YAWZU3GWRTOCNPPCGBN32L7QV43XX5LZLFTK6JLN34DLN` | 300 s | 2026-12-29 11:29 | 900 s | 2027-01-27 | [registry][reg-mainnet], [Stellar docs][providers], on-chain |
| XLM | mainnet | `CAFJZQWSED6YAWZU3GWRTOCNPPCGBN32L7QV43XX5LZLFTK6JLN34DLN` | 300 s | 2026-12-29 11:29 | 900 s | 2027-01-27 | [registry][reg-mainnet], [Stellar docs][providers], on-chain |
| EUR | mainnet | `CBKGPWGKSKZF52CFHMTRR23TBWTPMRDIYZ4O2P5VS65BMHYH4DXMCJZC` | 300 s | 2026-12-29 11:29 | 900 s | 2027-01-27 | [registry][reg-mainnet], [Stellar docs][providers], on-chain |
| GBP | mainnet | `CBKGPWGKSKZF52CFHMTRR23TBWTPMRDIYZ4O2P5VS65BMHYH4DXMCJZC` | 300 s | 2026-12-29 11:29 | 900 s | 2027-01-27 | [registry][reg-mainnet], [Stellar docs][providers], on-chain |

**Mainnet feeds expire on 2027-01-27** unless someone extends them; see §3.4 before opening a market that closes after that date.

### 3.3 Feed contracts

| Network | Feed address | Prices from | Base | Admin | Other priced symbols | Listed but unpriced |
| --- | --- | --- | --- | --- | --- | --- |
| testnet | `CCYOZJCOPG34LLQQ7N24YXBM7LL62R7ONMZ3G6WZAAYPB5OYKOMJRN63` | external CEX/DEX | USD | `GBUVCM6XH3ZXP66L6YFF7OVIGXSQ5JB2SLNC45Q2GBFCGDIGVBMZ5HQI` | USDT XRP SOL USDC ADA AVAX DOT LINK ATOM UNI EURC | MATIC DAI |
| testnet | `CCSSOHTBL3LEWUCBBEB5NJFC2OKFRC74OWEIJIZLRJBGAAU4VMU5NV4W` | fiat rates | USD | `GDXAMD42PZV5MN67U6LLXLTVD53VB3LLB2KN54ROWLDAHYAEVIAVO22Y` | CHF CAD MXN ARS BRL THB XAU | none |
| testnet | `CAVLP5DH2GJPZMVO7IJY4CVOD5MWEFTJFVPD2YY2FQXOQHRGHK4D6HLP` | Stellar DEX | USDC | `GCLA2E3LQDPAPJLHYDMB5R65ASGLNXWGJCX4TX7XA75C7VTJ7Y2OTZXA` | by token address | 3 of 9 |
| mainnet | `CAFJZQWSED6YAWZU3GWRTOCNPPCGBN32L7QV43XX5LZLFTK6JLN34DLN` | external CEX/DEX | USD | `GCJ2RDQLOVNOYBD2LELEGEVIDZ3LRLPHGANVOFJZXTUQHKHVZX2LMRFB` | USDT XRP SOL USDC ADA AVAX LINK UNI EURC | DOT MATIC DAI ATOM |
| mainnet | `CBKGPWGKSKZF52CFHMTRR23TBWTPMRDIYZ4O2P5VS65BMHYH4DXMCJZC` | fiat rates | USD | `GCSJ7NZKNRP2NXUOOPHGNNPGOEMUKGUNPLQ4NOW2B2L4X7WEO6NQFXRF` | CAD BRL JPY CNY MXN KRW TRY ARS PEN VES CLP CRC CDF COP HKD INR NGN PHP RUB ZAR XAU KES | none |
| mainnet | `CALI2BYU2JE6WVRUFYTS6MSBNEHGJ35P4AVCZYF3B6QOE3QKOB2PLE6M` | Stellar DEX | USDC | `GC2M2UTZ57GSENZBTPMLPB6QSAL2USIPHMXSUCT2I3V24GYWF3EI6RFA` | by token address | 27 of 52 |

- "Priced" means `lastprice` returned the current tick at verification time. An asset in `assets()` is **not** necessarily priced.
- The Stellar DEX feeds quote in USDC and identify assets as `{"Stellar":"<token contract>"}`. They share the cadence, decimals and history limits below but have no per-asset rows here.
- **Reflector Beam (1-minute, paid) feeds do not work with OracleDesk.** Their `price()` takes an extra `caller` argument that must authorize and hold paid access, so the resolver's SEP-40 call fails and the market can only report `PriceUnavailable`.

### 3.4 Behaviour to plan for

Observed on both networks on 2026-12-29 and, where noted, confirmed in Reflector's [contract source][source] at `b006d29`.

| Property | Value | What it means for a price market |
| --- | --- | --- |
| Usable history | **76 500 s (21 h 15 m)**: the newest tick and the 255 before it | `history_retention_period()` answers 86 400 s, but `price()` returns `None` beyond 255 ticks (`oracle/src/prices.rs`), and all six feeds do so. Resolve or call `snapshot_price` within 76 500 s of the tick being settled. |
| Publication delay | 21–32 s after the tick (150 updates per feed) | **Never set `close_time` on or just after a multiple of 300.** Until that tick is published, `resolve_price` and `snapshot_price` settle on the *previous* one, so the caller's timing picks the price. Close at least 60 s after a tick; mid-tick (`t % 300 == 150`) is simplest. |
| Asset expiry | `expires(asset)`; paid extensions through `extend_asset_ttl` | Expired assets stay listed but stop being priced: mainnet DOT, MATIC, DAI and ATOM expired on 2026-09-07 and return `None`. Do not open a market closing after its feed expires. |
| Fiat timestamps | A tick every 300 s even if the rate did not move | A fresh timestamp does not prove the forex market was open. Weekend behaviour has not been checked. |

**The guardian's grace period is longer than the feed's history.** `OracleUnavailable` voids open 24 h after close, when an unsnapshotted record has already aged out. A market with a perfectly good close price can therefore be voided by then, and `expire_market` will void it after 30 days. A snapshot prevents both.

[reg-testnet]: https://orchestrator-testnet.reflector.network/config
[reg-mainnet]: https://orchestrator.reflector.network/config
[providers]: https://developers.stellar.org/docs/data/oracles/oracle-providers
[source]: https://github.com/reflector-network/reflector-contract

---

## 4. Refresh procedure

Feed addresses and cadences can change (contract upgrades, new deployments, deprecations). Re-verify this catalog on a fixed schedule and whenever a feed is suspected stale.

### 4.1 Re-verifying an address and cadence

1. **Run the verifier** (needs the `stellar` CLI, `jq` and `curl`; simulates only, signs nothing):

   ```bash
   REFLECTOR_VERIFY_STRICT=1 ./scripts/verify-reflector-feeds.sh --network testnet --all
   REFLECTOR_VERIFY_STRICT=1 ./scripts/verify-reflector-feeds.sh --network mainnet --all
   ```

   It checks each row against Reflector's [registry][reg-mainnet] and the live contract: address, cadence, decimals, base, freshness, and the exact `price()` read the resolver makes. It warns when a feed expires within 45 days. Without `REFLECTOR_VERIFY_STRICT=1` it *skips* with exit 0 when a tool or the network is missing, which is not a verification.
2. **Compare the addresses with the [Stellar docs][providers]** by hand. If the two sources disagree, mark the row `UNVERIFIED` and ask Reflector.
3. **For a new or changed row**, also read `history_retention_period()`, `expires(asset)` and `version()`, and probe `price()` at 255 and 256 ticks back. If the version changed, re-read `oracle/src/prices.rs` and revisit §3.4. For example:

   ```bash
   stellar contract invoke --id <FEED> --send=no \
     --rpc-url https://soroban-testnet.stellar.org \
     --network-passphrase 'Test SDF Network ; September 2015' \
     --source-account GAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAWHF \
     -- price --asset '{"Other":"BTC"}' --timestamp <UNIX_SECONDS>
   ```
4. **Compute `max_staleness`** using §2.
5. **Record the verification timestamp** (`Verified at`) as the UTC time the check completed.

### 4.2 Updating this document

1. Edit the relevant row(s) in §3. Update **Feed address**, **Cadence**, **Verified at**, **Recommended `max_staleness`**, and **Provenance** together — never update one without the others.
2. If an address changed, note the change in the changelog (§5) with old → new and the reason.
3. If an asset is no longer served, mark the row `NOT SERVED` and link the confirming source.
4. Open a PR titled `docs(reflector): refresh feed catalog (<date>)`.

### 4.3 Sign-off

- **Reviewer:** a maintainer with oracle/price-mode context must review the PR and confirm each changed row's Provenance link resolves and matches the recorded address.
- **Approver:** the release/ops owner signs off before the refreshed values are used in any production price-mode configuration.
- Record the sign-off (reviewer + approver handles) in the PR description.

### 4.4 Refresh cadence

- **Scheduled:** re-verify at least **quarterly**, and always before a mainnet release that changes price-mode configuration.
- **Before expiry:** re-verify before the earliest "Feed expires" date of any asset in use. For mainnet that is **2027-01-27**.
- **Event-driven:** re-verify immediately on any report of stale or mispriced resolution, or on notice from Reflector of a deployment change.

---

## 5. Changelog

| Date (UTC) | Change | Verified by | Sign-off |
| --- | --- | --- | --- |
| — | Initial catalog scaffold created; entries pending verification per §4. | — | — |
| 2026-12-29 | Filled BTC, ETH, XLM, EUR and GBP on both networks; recorded history, publication delay and expiry. | Verifier run + on-chain probes | pending |

---

## 6. Historical oracle snapshots (operator guidance)

> **Not automated yet.** The snapshot service described here is not in this repository. Until it is, an operator or agent must call `snapshot_price` for each market; see "Oracle history retention" in [`architecture.md`](./architecture.md).

Price-mode resolution can outlive a Reflector feed's bounded history: a market may close at `T_close` while the resolution dispute window extends past the point where the feed still retains the price at `T_close`. To keep such markets resolvable, a **historical snapshot service** samples the committed feed *before* retention expires, stores the contract snapshot, and records missed or stale feeds for operator action.

### 6.1 Retention windows and snapshot deadlines

- **Retention window (`R`).** How far back `price()` still answers. Use **`R = 76 500 s`** for every feed in §3, not the 86 400 s from `history_retention_period()` (§3.4).
- **Snapshot deadline.** For a market closing at `T_close`, with `tick = floor(T_close / 300) × 300`, commit the snapshot no later than `tick + R - SAFETY_MARGIN`. `SAFETY_MARGIN` absorbs RPC lag, ledger close jitter and inclusion delay; the default is `max(60s, cadence)`, i.e. 300 s here. If the closing tick was missed, the record used is up to `max_staleness` older and ages out that much sooner. In practice, snapshot right after close.
- **Sampling cadence.** The service should sample at least once per `cadence` while any open market's `T_close` falls inside the retention window, and must sample at least once inside `[T_close, T_close + SAFETY_MARGIN]` so the committed price is the one the feed reported at close.
- **Snapshot content.** A snapshot records the feed address, asset, the sampled price and decimals, the feed's own update timestamp, the ledger/time of the sampling transaction, and the market/close time it is bound to. The snapshot is the evidence resolution replays; it is not a substitute for the feed's `max_staleness` bound at sample time.

### 6.2 Interaction with feed configuration

- **Feed address and `max_staleness` still come from operator configuration.** The snapshot service reads the same price-mode configuration the contract uses (feed address + staleness bound). It never hardcodes addresses and never overrides the configured bound.
- **Staleness is evaluated at sample time.** A sample whose feed update timestamp is older than the configured `max_staleness` relative to the sample time is recorded as **stale** and is *not* stored as a usable snapshot.
- **Changing a feed address invalidates pending snapshots.** If an operator rotates a feed address (see §4.2), snapshots already committed for the old address remain valid evidence for the markets they were bound to, but no new snapshots are taken against the old address. Re-run the service against the new address for markets that have not yet reached their snapshot deadline.
- **No contract changes implied.** Snapshot storage and replay use the existing price-mode resolution interface; this section documents operational behavior only.

### 6.3 Missed or stale feeds — operator actions

The service emits an event for every market it could not snapshot, and records the reason. Operators must treat these as actionable:

| Condition | Meaning | Operator action |
| --- | --- | --- |
| **Missed deadline** | `T_close + R - SAFETY_MARGIN` passed with no committed snapshot. | Check service liveness and RPC health; if the feed still retains `T_close`, take a manual snapshot immediately and record it. If retention has expired, the market cannot be price-resolved from the feed — escalate per the resolution runbook. |
| **Stale feed** | Feed's last update at sample time exceeded the configured `max_staleness`. | Confirm with Reflector whether the feed is halted or the cadence changed; re-verify the catalog entry (§4.1). Do not lower `max_staleness` to force a snapshot through. |
| **Feed unavailable** | RPC or feed contract returned an error / no data. | Retry with backoff; if the outage outlasts the safety margin, follow the missed-deadline path. |
| **Duplicate submission** | A snapshot for the same market and close time already exists. | No action; the service treats this as idempotent and does not overwrite committed evidence. |

- **Restartability.** The service is safe to restart at any time: it re-derives pending markets from on-chain state, skips markets that already have a committed snapshot, and resumes sampling. A restart must never produce a second, conflicting snapshot for the same market and close time.
- **Replayability.** Every committed snapshot and every missed/stale record is emitted as an event carrying the market id, close time, feed address, sampled price/decimals, feed update timestamp, and outcome. Resolution outcomes must remain replayable from these events alone.

---

## 7. Compatibility & behavior notes

- **No contract, spec or event changes.** This catalog is documentation. Contracts still accept operator-supplied addresses and bounds, nothing here is compiled into bytecode, and `PriceConfig` hashes are unchanged.
- **Replaying a price market.** `PriceSnapshotted`, `PriceResolution` and `PriceResolutionV2` carry the price, its timestamp and the outcome. The rule does not appear in any event: `register_price_spec` emits nothing and `MarketCreated` omits the commitment. A replayer needs the revealed `PriceConfig` (from the transaction arguments or the published spec), checked against `get_market(id).resolution_hash`. Emitting a price-spec event would be an additive event-version change and needs its own issue.
- **Event-version implications:** the snapshot service's events (committed snapshot, missed deadline, stale feed, feed unavailable) are additive. Consumers that ignore unknown event types remain compatible; consumers that replay resolution must handle the snapshot event type described in §6.1.

---

## 8. Validation

- **Documentation review:** a maintainer confirms §4 can be followed and that every row's Provenance links resolve.
- **Read-only feed query:** `scripts/verify-reflector-feeds.sh`, as in §4.1.
- **Contract tests:** `cargo test -p resolver --test reflector_profile` runs the resolver against a deterministic feed with the profile in §3. It covers close time, freshness, availability, history, authorization, duplicates, competing transitions, replay and the lookback's resource cost, and checks that rejected calls leave the ledger unchanged. If a refresh changes §3.4, update the constants at the top of that file.
- **Resource cost:** set `RESOLVER_WASM` to the built resolver to measure the real contract. The table lists CPU instructions for `resolve_price`, with the fixture feed; each live `price()` adds up to about 0.9 M. The network limit is 400 M.

  | Ticks inspected | When | CPU (built wasm) |
  | --- | --- | --- |
  | 1 | closing tick present | 2.05 M |
  | 3 | two missed ticks, the most 900 s allows mid-tick | 2.13 M |
  | 12 | `MAX_LOOKBACK_RECORDS`, needs `max_staleness` ≥ 3 600 s | 2.49 M |
