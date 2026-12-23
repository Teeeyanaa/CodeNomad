# OracleDesk Stellar — reproducible release bundle generation and verification
#
# Targets:
#   make release-bundle   Build WASM + bindings and emit checksums, interface
#                         manifests, source revision and build metadata.
#   make verify-bundle    Rebuild from the current checkout and verify a
#                         downloaded bundle against the reproducible output.
#
# The bundle is deterministic: artifacts are built from the current source
# revision, checksums are sorted, and metadata records the exact revision.

SHELL := /bin/bash

# --- Configuration ---------------------------------------------------------

RELEASE_DIR      ?= release
BUNDLE_NAME      ?= oracledesk-stellar-bundle
WASM_DIR         ?= target/wasm32-unknown-unknown/release
WASM_ARTIFACT    ?= oracledesk_stellar.wasm
BINDINGS_DIR     ?= bindings

# Source revision: prefer an explicit override, else git, else "unknown".
SOURCE_REVISION  ?= $(shell git rev-parse --verify HEAD 2>/dev/null || echo unknown)
SOURCE_DIRTY     ?= $(shell git diff --quiet 2>/dev/null && echo false || echo true)
BUILD_TIMESTAMP  ?= $(shell date -u +%Y-%m-%dT%H:%M:%SZ)

BUNDLE_DIR       := $(RELEASE_DIR)/$(BUNDLE_NAME)
CHECKSUMS_FILE   := $(BUNDLE_DIR)/SHA256SUMS
MANIFEST_FILE    := $(BUNDLE_DIR)/interface-manifest.json
METADATA_FILE    := $(BUNDLE_DIR)/build-metadata.json

# Resource benchmark baseline (issue #302). The reviewed baseline records the
# worst-case CPU/memory/read-write usage for every market-core public
# entrypoint; `make bench-check` fails when a run regresses beyond the
# documented threshold.
BENCH_BASELINE   ?= contracts/market-core/bench-baseline.json
BENCH_THRESHOLD  ?= 10

.PHONY: release-bundle verify-bundle clean-release _build-artifacts _write-metadata bench bench-check

# --- Build -----------------------------------------------------------------

# Build the WASM artifact and bindings from the current checkout.
_build-artifacts:
	@echo ">> Building WASM artifact"
	cargo build --release --target wasm32-unknown-unknown
	@echo ">> Generating bindings"
	mkdir -p $(BINDINGS_DIR)
	@if [ -f scripts/generate-bindings.sh ]; then \
		bash scripts/generate-bindings.sh; \
	else \
		echo ">> No scripts/generate-bindings.sh found; using existing bindings in $(BINDINGS_DIR)"; \
	fi

# Multisig admin-rotation runbook validation (issue #339). Runs the full
# least-privilege rotation procedure documented in
# docs/runbooks/admin-rotation.md against a hermetic localnet: signer
# verification, pending-transfer monitoring, delay/quorum edges, cancellation,
# expiry, replay and unauthorized-execution checks, plus atomic/restartable
# state transitions and manifest/event evidence for independent verification.
# Requires `make build` first.
ADMIN_ROTATION_RUNBOOK_CONTRACT ?=
admin-rotation-runbook: build
	./scripts/admin-rotation-smoke.sh --runbook $(if $(ADMIN_ROTATION_RUNBOOK_CONTRACT),--contract $(ADMIN_ROTATION_RUNBOOK_CONTRACT),)

seed-market:
	./scripts/seed-market.sh

# --- Resource benchmarks (issue #302) --------------------------------------

# Run the market-core resource benchmarks, which exercise every public
# entrypoint with representative and maximum bounded inputs (YES/NO paths,
# integer boundaries, rounding, pause/finality, insufficient liquidity) and
# record CPU/memory/read-write usage.
bench:
	cargo test -p budget-tests -- --nocapture

# Fail when a benchmarked entrypoint regresses beyond BENCH_THRESHOLD percent
# of the reviewed baseline in $(BENCH_BASELINE).
bench-check: bench
	@echo ">> Checking resource usage against baseline $(BENCH_BASELINE) (threshold $(BENCH_THRESHOLD)%)"
	@test -f $(BENCH_BASELINE) || { echo "ERROR: missing baseline $(BENCH_BASELINE)"; exit 1; }
	@python3 - "$(BENCH_BASELINE)" "$(BENCH_THRESHOLD)" <<'PY'
import json, sys
baseline_path, threshold = sys.argv[1], float(sys.argv[2])
with open(baseline_path) as f:
    baseline = json.load(f)
current_path = baseline.get("current", "target/bench-current.json")
try:
    with open(current_path) as f:
        current = json.load(f)
except FileNotFoundError:
    print(f"ERROR: missing benchmark output {current_path}")
    sys.exit(1)
failed = False
for name, base in baseline.get("entrypoints", {}).items():
    cur = current.get("entrypoints", {}).get(name)
    if cur is None:
        print(f"ERROR: benchmark missing entrypoint {name}")
        failed = True
        continue
    for metric in ("cpu", "memory", "readWrite"):
        b, c = base.get(metric), cur.get(metric)
        if b is None or c is None:
            continue
        limit = b * (1.0 + threshold / 100.0)
        if c > limit:
            print(f"REGRESSION: {name}.{metric} {c} > {limit:.0f} (baseline {b}, +{threshold}%)")
            failed = True
if failed:
    sys.exit(1)
print(">> Resource benchmark check passed")
PY

release-bundle: _build-artifacts
	@echo ">> Assembling release bundle in $(BUNDLE_DIR)"
	mkdir -p $(BUNDLE_DIR)/wasm $(BUNDLE_DIR)/bindings
	cp $(WASM_DIR)/$(WASM_ARTIFACT) $(BUNDLE_DIR)/wasm/$(WASM_ARTIFACT)
	@if [ -d $(BINDINGS_DIR) ] && [ -n "$$(ls -A $(BINDINGS_DIR) 2>/dev/null)" ]; then \
		cp -R $(BINDINGS_DIR)/. $(BUNDLE_DIR)/bindings/; \
	else \
		echo ">> WARNING: no bindings found in $(BINDINGS_DIR)"; \
	fi
	@$(MAKE) --no-print-directory _write-metadata
	@echo ">> Writing checksums"
	cd $(BUNDLE_DIR) && find wasm bindings -type f -print0 2>/dev/null | sort -z | xargs -0 -r sha256sum > SHA256SUMS
	@echo ">> Release bundle ready: $(BUNDLE_DIR)"

# Emit interface manifest and build metadata for the bundle.
_write-metadata:
	@echo ">> Writing interface manifest and build metadata"
	@printf '{\n  "artifact": "%s",\n  "wasm": "wasm/%s",\n  "bindingsDir": "bindings",\n  "sourceRevision": "%s"\n}\n' \
		"$(BUNDLE_NAME)" "$(WASM_ARTIFACT)" "$(SOURCE_REVISION)" > $(MANIFEST_FILE)
	@printf '{\n  "bundle": "%s",\n  "sourceRevision": "%s",\n  "sourceDirty": %s,\n  "buildTimestamp": "%s",\n  "wasmArtifact": "%s"\n}\n' \
		"$(BUNDLE_NAME)" "$(SOURCE_REVISION)" "$(SOURCE_DIRTY)" "$(BUILD_TIMESTAMP)" "$(WASM_ARTIFACT)" > $(METADATA_FILE)

# --- Verification ----------------------------------------------------------

# Rebuild from the current checkout and verify a downloaded bundle against it.
# Fails on stale (checksum mismatch), incompatible (revision mismatch), or
# insecure (missing/extra files) conditions.
verify-bundle: _build-artifacts
	@echo ">> Verifying bundle in $(BUNDLE_DIR) against reproducible build output"
	@test -f $(CHECKSUMS_FILE) || { echo "ERROR: missing $(CHECKSUMS_FILE)"; exit 1; }
	@test -f $(MANIFEST_FILE)  || { echo "ERROR: missing $(MANIFEST_FILE)"; exit 1; }
	@test -f $(METADATA_FILE)  || { echo "ERROR: missing $(METADATA_FILE)"; exit 1; }
	@echo ">> Checking checksums (stale detection)"
	cd $(BUNDLE_DIR) && sha256sum -c SHA256SUMS
	@echo ">> Checking source revision (incompatibility detection)"
	@bundle_rev=$$(sed -n 's/.*"sourceRevision": *"\([^"]*\)".*/\1/p' $(METADATA_FILE)); \
	if [ "$$bundle_rev" != "$(SOURCE_REVISION)" ]; then \
		echo "ERROR: bundle revision '$$bundle_rev' does not match checkout '$(SOURCE_REVISION)'"; \
		exit 1; \
	fi
	@echo ">> Checking WASM matches reproducible build output"
	@cmp -s $(WASM_DIR)/$(WASM_ARTIFACT) $(BUNDLE_DIR)/wasm/$(WASM_ARTIFACT) || { \
		echo "ERROR: bundled WASM does not match reproducible build output"; exit 1; }
	@echo ">> Checking for unexpected files (integrity)"
	@expected=$$(cd $(BUNDLE_DIR) && find wasm bindings -type f 2>/dev/null | sort); \
	listed=$$(cd $(BUNDLE_DIR) && awk '{print $$2}' SHA256SUMS | sort); \
	if [ "$$expected" != "$$listed" ]; then \
		echo "ERROR: bundle contents do not match SHA256SUMS"; \
		exit 1; \
	fi
	@echo ">> Bundle verification passed"

# --- Cleanup ---------------------------------------------------------------

clean-release:
	rm -rf $(RELEASE_DIR)
