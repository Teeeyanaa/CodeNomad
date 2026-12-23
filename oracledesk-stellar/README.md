# OracleDesk Stellar

## Market-core resource benchmarks

`contracts/market-core` ships reproducible worst-case resource benchmarks for every public entrypoint. They live in `contracts/market-core/src/bench.rs` and are executed through the `budget-tests` crate:

```sh
make build && cargo test -p budget-tests
```

Each benchmark drives a public entrypoint with representative and maximum bounded inputs (including YES and NO paths, integer-boundary, rounding, pause/finality, and insufficient-liquidity cases) and records the Soroban CPU instructions, memory bytes, and ledger read/write counts consumed by the invocation.

### Baselines and regression threshold

Reviewed baselines are stored in `contracts/market-core/bench-baselines.json`. The `budget-tests` suite compares every measured entrypoint against its recorded baseline and fails when usage regresses beyond the documented threshold:

- CPU instructions: **+10%** over baseline
- Memory bytes: **+10%** over baseline
- Ledger reads/writes: **+10%** over baseline

When a change intentionally alters resource usage, update the affected baseline in `bench-baselines.json` in the same PR and note the reason in the PR description. Any regression outside the threshold without an updated, reviewed baseline fails the check.
