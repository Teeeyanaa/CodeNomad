#!/usr/bin/env bash
#
# Read-only verification of the Reflector feed catalog in
# docs/reflector-feeds.md against Reflector's own registry and the live
# contracts.
#
# For each requested catalog row it checks that:
#   - Reflector's orchestrator (the registry its own site reads) lists the
#     address on that network as a public ("oracle") feed;
#   - resolution() and decimals() match the catalog, and the base is USD;
#   - the recommended max_staleness is a whole number of ticks, at least two;
#   - lastprice() has a record no older than that bound;
#   - price(asset, tick), the read the resolver settles on, returns it.
# It warns, without failing, when the asset's paid expiry is near.
#
# Every call is a simulation (--send=no): nothing is signed or submitted.
#
# Usage:
#   ./scripts/verify-reflector-feeds.sh [--network testnet|mainnet] (--asset <SYMBOL> | --all)
#
# Environment:
#   REFLECTOR_VERIFY_STRICT=1   Fail instead of skipping when prerequisites are missing.
#   STELLAR_CLI                 stellar CLI to use (default: stellar).
#   STELLAR_RPC_URL             RPC URL for the selected network.
#   REFLECTOR_CATALOG           Catalog file (default: docs/reflector-feeds.md).
#   REFLECTOR_REGISTRY_URL      Registry URL for the selected network.
#
# Exit codes:
#   0  Every requested row verified (or skipped in non-strict mode).
#   1  A check failed.
#   2  Usage error.
#
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
CATALOG_FILE="${REFLECTOR_CATALOG:-${REPO_ROOT}/docs/reflector-feeds.md}"
STELLAR_CLI="${STELLAR_CLI:-stellar}"
STRICT="${REFLECTOR_VERIFY_STRICT:-0}"
# The all-zero account: simulations need a source, never its key.
SOURCE="GAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAWHF"
EXPIRY_WARN_DAYS=45
# Low on purpose: the public mainnet RPC answers bursts with HTTP 429.
MAX_JOBS=2

NETWORK="testnet"
ASSET=""
VERIFY_ALL=0

usage() {
  sed -n '2,/^set -/p' "${BASH_SOURCE[0]}" | sed '$d; s/^# \{0,1\}//'
  exit "$1"
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --network) NETWORK="${2:-}"; shift $(($# > 1 ? 2 : 1)) ;;
    --asset)   ASSET="${2:-}"; shift $(($# > 1 ? 2 : 1)) ;;
    --all)     VERIFY_ALL=1; shift ;;
    -h|--help) usage 0 ;;
    *) echo "error: unknown argument: $1" >&2; exit 2 ;;
  esac
done

case "${NETWORK}" in
  testnet)
    RPC_URL="${STELLAR_RPC_URL:-https://soroban-testnet.stellar.org}"
    PASSPHRASE="Test SDF Network ; September 2015"
    REGISTRY_URL="${REFLECTOR_REGISTRY_URL:-https://orchestrator-testnet.reflector.network/config}" ;;
  mainnet)
    RPC_URL="${STELLAR_RPC_URL:-https://mainnet.sorobanrpc.com}"
    PASSPHRASE="Public Global Stellar Network ; September 2015"
    REGISTRY_URL="${REFLECTOR_REGISTRY_URL:-https://orchestrator.reflector.network/config}" ;;
  *) echo "error: --network must be 'testnet' or 'mainnet' (got '${NETWORK}')" >&2; exit 2 ;;
esac

if [[ "${VERIFY_ALL}" -eq 0 && -z "${ASSET}" ]]; then
  echo "error: specify --asset <SYMBOL> or --all" >&2
  exit 2
fi

log() { printf '%s\n' "$*" >&2; }
skip() {
  log "SKIP: $*"
  if [[ "${STRICT}" == "1" ]]; then
    log "REFLECTOR_VERIFY_STRICT=1: treating the skip as a failure."
    exit 1
  fi
  exit 0
}

[[ -f "${CATALOG_FILE}" ]] || skip "catalog file not found: ${CATALOG_FILE}"
for tool in "${STELLAR_CLI}" jq curl; do
  command -v "${tool}" >/dev/null 2>&1 || skip "'${tool}' not available"
done

WORK="$(mktemp -d)"
trap 'rm -rf "${WORK}"' EXIT

passphrase="$(curl -fsS --max-time 10 --retry 4 --retry-all-errors -H 'content-type: application/json' \
  -d '{"jsonrpc":"2.0","id":1,"method":"getNetwork"}' "${RPC_URL}" 2>/dev/null \
  | jq -r '.result.passphrase' 2>/dev/null)" || skip "RPC endpoint unreachable: ${RPC_URL}"
if [[ "${passphrase}" != "${PASSPHRASE}" ]]; then
  log "FAIL: ${RPC_URL} is not a ${NETWORK} RPC (passphrase '${passphrase}')"
  exit 1
fi
curl -fsS --max-time 20 --retry 2 "${REGISTRY_URL}" -o "${WORK}/registry.json" 2>/dev/null \
  || skip "Reflector registry unreachable: ${REGISTRY_URL}"

# Prints "asset address cadence staleness" (tab-separated) for each wanted
# row of the tables that have those columns. Columns are found by header name.
catalog_rows() {
  awk -F'|' -v net="${NETWORK}" -v want="${ASSET}" -v all="${VERIFY_ALL}" '
    function cell(i,  v) { v = $i; gsub(/[` \t]/, "", v); return v }
    !/^\|/ { split("", col); next }
    !("asset" in col) {
      for (i = 2; i < NF; i++) {
        h = tolower(cell(i))
        if (h == "asset") col["asset"] = i
        if (h == "network") col["net"] = i
        if (h == "feedaddress") col["addr"] = i
        if (h == "cadence") col["cad"] = i
        if (h == "recommendedmax_staleness") col["stale"] = i
      }
      if (!(("asset" in col) && ("net" in col) && ("addr" in col) &&
            ("cad" in col) && ("stale" in col))) split("", col)
      next
    }
    cell(col["net"]) == net && (all == 1 || cell(col["asset"]) == want) {
      cad = cell(col["cad"]); stale = cell(col["stale"])
      sub(/s$/, "", cad); sub(/s$/, "", stale)
      print cell(col["asset"]) "\t" cell(col["addr"]) "\t" cad "\t" stale
    }
  ' "${CATALOG_FILE}"
}

# view <contract> <function> [args...]: simulate a call, print its JSON result.
# Public RPCs rate-limit, so failures are retried.
view() {
  local address="$1" attempt err; shift
  err="$(mktemp "${WORK}/err.XXXXXX")"
  for attempt in 1 2 3 4 5; do
    if "${STELLAR_CLI}" contract invoke --id "${address}" --rpc-url "${RPC_URL}" \
      --network-passphrase "${PASSPHRASE}" --source-account "${SOURCE}" --send=no \
      -- "$@" 2>"${err}"; then
      return 0
    fi
    sleep "${attempt}"
  done
  log "    $*: $(grep -m1 -i error "${err}" || echo 'call failed')"
  return 1
}

fail() { log "    FAIL: $*"; return 1; }

verify_entry() {
  local asset="$1" address="$2" cadence="$3" staleness="$4"
  local arg="{\"Other\":\"${asset}\"}" type resolution decimals base last ts age expires days read

  log "==> ${asset}/${NETWORK} ${address}"
  [[ "${address}" =~ ^C[A-Z2-7]{55}$ ]] || { fail "not a contract address"; return 1; }
  [[ "${cadence}" =~ ^[1-9][0-9]*$ && "${staleness}" =~ ^[1-9][0-9]*$ ]] \
    || { fail "cadence and staleness must be in seconds"; return 1; }
  (( staleness % cadence == 0 && staleness >= 2 * cadence )) \
    || { fail "max_staleness ${staleness}s is not a multiple (>= 2) of the cadence"; return 1; }

  type="$(jq -r --arg id "${address}" \
    'first(.. | objects | .contracts? | objects | .[$id]? | objects | .type) // empty' \
    "${WORK}/registry.json")"
  [[ "${type}" == "oracle" ]] \
    || { fail "Reflector's registry lists it as '${type:-absent}', not a public oracle"; return 1; }

  resolution="$(view "${address}" resolution)" && decimals="$(view "${address}" decimals)" \
    && base="$(view "${address}" base)" && last="$(view "${address}" lastprice --asset "${arg}")" \
    || { fail "read-only query failed"; return 1; }
  [[ "${resolution}" == "${cadence}" ]] \
    || { fail "cadence: catalog ${cadence}s, feed ${resolution}s"; return 1; }
  [[ "${decimals}" == "14" ]] || { fail "decimals: catalog 14, feed ${decimals}"; return 1; }
  [[ "$(jq -r '.Other // empty' <<<"${base}")" == "USD" ]] \
    || { fail "base is ${base}, not USD"; return 1; }

  ts="$(jq -r '.timestamp // empty' <<<"${last}")"
  [[ -n "${ts}" ]] || { fail "listed but unpriced (expired?)"; return 1; }
  age=$(( $(date +%s) - ts ))
  (( age <= staleness )) || { fail "stale: last record is ${age}s old (> ${staleness}s)"; return 1; }
  read="$(view "${address}" price --asset "${arg}" --timestamp "${ts}")" \
    || { fail "price() query failed"; return 1; }
  [[ "$(jq -r '.timestamp // empty' <<<"${read}")" == "${ts}" ]] \
    || { fail "price(${ts}) returned ${read}"; return 1; }
  log "    OK: cadence ${resolution}s, 14 decimals, age ${age}s, price $(jq -r .price <<<"${read}")"

  expires="$(view "${address}" expires --asset "${arg}" | tr -d '"')" || expires=""
  if [[ -z "${expires}" ]]; then
    log "    WARN: could not read the expiry"
  elif [[ "${expires}" =~ ^[0-9]{1,10}$ ]]; then
    days=$(( (expires - $(date +%s)) / 86400 ))
    if (( days < EXPIRY_WARN_DAYS )); then
      log "    WARN: feed for ${asset} expires in ${days} days ($(jq -rn "${expires} | todate"))"
    fi
  else
    log "    WARN: expiry '${expires}' is not a plausible timestamp"
  fi
}

mapfile -t rows < <(catalog_rows)
[[ "${#rows[@]}" -gt 0 ]] || skip "no catalog entry for ${ASSET:-any asset} on ${NETWORK}"

for i in "${!rows[@]}"; do
  while (( $(jobs -rp | wc -l) >= MAX_JOBS )); do sleep 0.1; done
  IFS=$'\t' read -r asset address cadence staleness <<<"${rows[$i]}"
  { verify_entry "${asset}" "${address}" "${cadence}" "${staleness}" \
      && touch "${WORK}/${i}.ok"; } 2>"${WORK}/${i}.log" &
done
wait || true
failures=0
for i in "${!rows[@]}"; do
  cat "${WORK}/${i}.log" >&2
  [[ -e "${WORK}/${i}.ok" ]] || failures=$((failures + 1))
done

log ""
log "Verified $((${#rows[@]} - failures)) of ${#rows[@]} entries on ${NETWORK}; ${failures} failure(s)."
(( failures == 0 ))
