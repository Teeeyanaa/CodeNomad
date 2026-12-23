/**
 * Typed decoding of OracleDesk contract events (#105, #93).
 *
 * Every event is decoded with the contract specification embedded in the
 * generated bindings (packages/bindings/*), via the SDK's `Spec.parseEvent`:
 * no XDR layouts are written by hand here. Events this module does not map
 * to a typed variant, and events that do not decode, become `Unknown`.
 *
 * Versioned decoding (#93): each contract interface version has its own
 * generated bindings package. `EventDecoder.fromBindings` loads the spec for
 * the configured version; unknown event variants and undecodable payloads are
 * retained as `Unknown` with the raw XDR so no data is dropped or fabricated.
 *
 * Event compatibility (#300): the emitted market events, their payload
 * fields and the additive-versus-breaking rules for changing them are
 * documented in `docs/market-events-compatibility.md`. Consumers distinguish
 * legacy and newer event forms by the `version` on `EventMeta` (the interface
 * version whose spec decoded the event) and by the `kind` discriminant; any
 * event form this module does not map is retained as `Unknown` with its raw
 * XDR rather than dropped.
 *
 * Trace linking (#390): indexed `TracePublished` events expose their metadata
 * and CID reference only. Content is resolved through an independent verifier
 * so the indexer never embeds or trusts verifier content directly; unavailable
 * and hash-mismatch states are reported distinctly.
 */
import type { contract, rpc } from "@stellar/stellar-sdk";

export type ContractName = "market_core" | "resolver" | "treasury" | "reasoning_registry";

/** Interface versions with generated bindings. */
export type InterfaceVersion = "v1" | "v2";

/** Binding package per contract and interface version. */
export const BINDINGS: Record<InterfaceVersion, Record<ContractName, string>> = {
  v1: {
    market_core: "@oracledesk/bindings-market-core",
    resolver: "@oracledesk/bindings-resolver",
    treasury: "@oracledesk/bindings-treasury",
    reasoning_registry: "@oracledesk/bindings-reasoning-registry",
  },
  v2: {
    market_core: "@oracledesk/bindings-market-core-v2",
    resolver: "@oracledesk/bindings-resolver-v2",
    treasury: "@oracledesk/bindings-treasury-v2",
    reasoning_registry: "@oracledesk/bindings-reasoning-registry-v2",
  },
};

export type Side = "Yes" | "No";
/** A resolver's attested outcome: Invalid voids the market. */
export type AttestedOutcome = Side | "Invalid";

export interface EventMeta {
  /** RPC event id; unique and ordered. Used for idempotency. */
  id: string;
  ledger: number;
  /** Ledger close time, unix seconds. */
  closedAt: number;
  txHash: string;
  contract: ContractName;
  contractId: string;
  /** Interface version whose spec decoded this event. */
  version: InterfaceVersion;
}

/** Raw XDR retained for events that could not be typed. */
export interface RawXdr {
  topic: string[];
  value: string;
}

/**
 * Stable identity for a persisted raw event (#383).
 *
 * Keyed by network, ledger, transaction and event identity so the same event
 * delivered twice (or replayed after a restart) maps to one row and upserts
 * idempotently. `network` isolates testnet/mainnet and `contractId` isolates
 * deployments of the same contract name.
 */
export interface EventIdentity {
  network: string;
  ledger: number;
  txHash: string;
  eventId: string;
  contractId: string;
}

/** Deterministic, collision-resistant key for an event identity. */
export function eventKey(identity: EventIdentity): string {
  return [identity.network, identity.ledger, identity.txHash, identity.eventId, identity.contractId].join(":");
}

export type OracleDeskEvent = EventMeta &
  (
    | {
        kind: "Trade";
        marketId: bigint;
        trader: string;
        outcome: Side;
        isBuy: boolean;
        collateral: bigint;
        shares: bigint;
        fee: bigint;
        reserveYes: bigint;
        reserveNo: bigint;
      }
    | { kind: "MarketCreated"; marketId: bigint; creator: string; closeTime: bigint; seedAmount: bigint; initialYesBps: number }
    /** `outcome` is null when the market resolved void (no winning side). */
    | { kind: "MarketResolved"; marketId: bigint; outcome: Side | null }
    | { kind: "ResolutionProposed"; marketId: bigint; outcome: AttestedOutcome; proposedAt: bigint }
    | { kind: "ResolutionFinalized"; marketId: bigint; outcome: AttestedOutcome; finalizedAt: bigint }
    | { kind: "PriceResolution"; marketId: bigint; price: bigint; priceTimestamp: bigint; outcome: Side; fromSnapshot: boolean }
    /**
     * A committed historical oracle snapshot (#309). Carries the committed
     * spec/evidence and the attested outcome so resolution stays replayable
     * from emitted events alone.
     */
    | {
        kind: "OracleSnapshotCommitted";
        marketId: bigint;
        feed: string;
        price: bigint;
        priceTimestamp: bigint;
        /** Ledger close time (unix seconds) at which the snapshot was taken. */
        sampledAt: bigint;
        /** Digest of the committed spec/evidence; stable across replays. */
        specHash: string;
        /** Evidence reference (e.g. CID) for the committed snapshot. */
        evidence: string;
        outcome: AttestedOutcome;
      }
    | { kind: "TracePublished"; traceId: bigint; marketId: bigint; agent: string; action: string; traceHash: string; ipfsCid: string }
    /**
     * Not a typed variant: `name` is the spec event name when it decoded.
     * `raw` always carries the original XDR so unknown variants are retained.
     */
    | { kind: "Unknown"; name?: string; data?: Record<string, unknown>; raw: RawXdr }
  );

export type EventKind = OracleDeskEvent["kind"];

/**
 * Emitted market event inventory (#300).
 *
 * Lists every market event this decoder maps to a typed variant, in the order
 * they are documented in `docs/market-events-compatibility.md`. Consumers can
 * use this to assert that a bindings version still emits only known forms;
 * any event not listed here decodes to `Unknown` and must be treated as a
 * newer (or legacy) form rather than an error.
 */
export const MARKET_EVENT_KINDS = [
  "Trade",
  "MarketCreated",
  "MarketResolved",
  "ResolutionProposed",
  "ResolutionFinalized",
  "PriceResolution",
  "OracleSnapshotCommitted",
  "TracePublished",
] as const satisfies readonly EventKind[];

/**
 * True when `e` is a typed market event form known to this decoder (#300).
 * `Unknown` events (legacy or newer forms) return false so consumers can
 * branch on compatibility without inspecting raw XDR.
 */
export function isKnownMarketEvent(e: OracleDeskEvent): boolean {
  return (MARKET_EVENT_KINDS as readonly string[]).includes(e.kind);
}

/** The market an event concerns, if any; drives per-market ordering. */
export function marketOf(e: OracleDeskEvent): bigint | undefined {
  return "marketId" in e ? e.marketId : undefined;
}

/**
 * Independent verifier contract for trace content (#390).
 * The indexer only holds a CID reference; content is fetched and verified
 * elsewhere so the indexer never embeds or trusts verifier content directly.
 */
export interface TraceContentVerifier {
  /** Resolves the content for `cid` and verifies it against `expectedHash`. */
  verify(cid: string, expectedHash: string): Promise<TraceContentVerification>;
}

/** Distinct outcomes of resolving a trace CID through the verifier. */
export type TraceContentVerification =
  | { status: "verified"; cid: string; hash: string; content: string }
  | { status: "unavailable"; cid: string; reason?: string }
  | { status: "hash-mismatch"; cid: string; expectedHash: string; actualHash: string };

/** Metadata and CID reference exposed for an indexed trace event. */
export interface TraceLink {
  eventId: string;
  traceId: bigint;
  marketId: bigint;
  agent: string;
  action: string;
  traceHash: string;
  ipfsCid: string;
}

/** Extracts the trace link metadata from a `TracePublished` event, if any. */
export function traceLinkOf(e: OracleDeskEvent): TraceLink | undefined {
  if (e.kind !== "TracePublished") return undefined;
  return {
    eventId: e.id,
    traceId: e.traceId,
    marketId: e.marketId,
    agent: e.agent,
    action: e.action,
    traceHash: e.traceHash,
    ipfsCid: e.ipfsCid,
  };
}

/**
 * Resolves a trace link's content through the independent verifier.
 * Reports unavailable and hash-mismatch states distinctly; never fabricates
 * content when the verifier cannot confirm it.
 */
export async function resolveTraceContent(
  link: TraceLink,
  verifier: TraceContentVerifier,
): Promise<TraceContentVerification> {
  try {
    return await verifier.verify(link.ipfsCid, link.traceHash);
  } catch (err) {
    return {
      status: "unavailable",
      cid: link.ipfsCid,
      reason: err instanceof Error ? err.message : String(err),
    };
  }
}

type Tagged = { tag: string };
const tag = (v: unknown): string => (v as Tagged).tag;
const side = (v: unknown): Side => tag(v) as Side;

/** Serializes an XDR value to its base64 string form for retention. */
const xdrString = (v: unknown): string => {
  const s = v as { toXDR?: (format?: string) => string };
  return typeof s.toXDR === "function" ? s.toXDR("base64") : String(v);
};

/**
 * A governance action decoded from a timelock proposal (#340).
 *
 * `target` is the contract the action will invoke, `fn` the function name and
 * `args` the decoded arguments. `argHash` is a stable digest of the decoded
