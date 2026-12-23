# Changelog

## 0.1.1

- Bonded disputes: events `DisputableSpecRevealed`, `DisputeOpened`,
  `EscalationVoted`, `DisputeClosed` and `DisputeBondClaimed`, and the type
  `DisputeResult`. Existing events are unchanged.
- Errors 44 to 47: `MarketCoreCallFailed`, `RegistryCallFailed`,
  `OraclePolicyViolation`, `BondTransferFailed`.
- Catches up with the contract: `register_scaled_price_spec`,
  `register_twap_spec`, `resolve_twap`, `preview_price` and their types and
  events.

## 0.1.0

Initial versioned interface manifest and semantic compatibility baseline.
