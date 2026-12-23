-------------------------- MODULE bonded_dispute --------------------------
(***************************************************************************)
(* Bonded dispute lifecycle of one `SignersDisputable` market, from the    *)
(* recorded proposal to the bond leaving escrow.                           *)
(*                                                                         *)
(* Source of truth: contracts/resolver/src/lib.rs (dispute,                *)
(* finalize_signers, settle_dispute, escalation_attest, expire_dispute,    *)
(* guardian_void_market, cancel_proposal, claim_dispute_bond). Every       *)
(* action below names its entrypoint; the contract tests in                *)
(* contracts/resolver/tests/bonded_dispute.rs drive the same transitions.  *)
(*                                                                         *)
(* Soroban reverts a failing invocation as a whole, so a rejected call is  *)
(* an action that is not enabled. `log` is the resolver's event stream;    *)
(* `Replayable` states that folding it reproduces the contract state.      *)
(***************************************************************************)
EXTENDS Naturals, Sequences, FiniteSets

CONSTANTS
    Members,    \* escalation committee; {} selects guardian escalation
    K,          \* committee threshold
    W,          \* dispute_window
    E,          \* escalation_timeout
    MaxTime     \* model horizon

Outcomes == {"Yes", "No", "Invalid"}
None == "None"

ASSUME /\ W > 0 /\ E > 0
       /\ Members = {} \/ (K > 0 /\ K <= Cardinality(Members))
       /\ MaxTime >= W + E

VARIABLES
    now,        \* time since the proposal was recorded
    state,      \* "Proposed", "Disputed" or "Finalized"
    proposal,   \* proposed outcome, None after cancel_proposal
    openedAt,   \* time the dispute opened
    votes,      \* committee votes: Members -> Outcomes \cup {None}
    market,     \* market-core: "Open" or the final outcome (Invalid = Void)
    payee,      \* None, "disputer" or "treasury"
    escrow,     \* bonds held by the resolver (0 or 1)
    paid,       \* bonds paid out, per payee
    log         \* emitted events

vars == <<now, state, proposal, openedAt, votes, market, payee, escrow, paid, log>>

Init ==
    /\ now = 0
    /\ state = "Proposed"
    /\ proposal \in Outcomes
    /\ openedAt = 0
    /\ votes = [m \in Members |-> None]
    /\ market = "Open"
    /\ payee = None
    /\ escrow = 0
    /\ paid = [p \in {"disputer", "treasury"} |-> 0]
    /\ log = <<[e |-> "Proposed", outcome |-> proposal]>>

Tick ==
    /\ now < MaxTime
    /\ now' = now + 1
    /\ UNCHANGED <<state, proposal, openedAt, votes, market, payee, escrow, paid, log>>

WindowOpen == now < W
EscalationOpen == now < openedAt + E

\* dispute: freezes the proposal and moves the bond into escrow.
Dispute ==
    /\ state = "Proposed" /\ proposal # None /\ WindowOpen
    /\ state' = "Disputed"
    /\ openedAt' = now
    /\ escrow' = escrow + 1
    /\ log' = Append(log, [e |-> "Opened", deadline |-> now + E])
    /\ UNCHANGED <<now, proposal, votes, market, payee, paid>>

\* finalize_signers: only an undisputed proposal, only after the window.
Finalize ==
    /\ state = "Proposed" /\ proposal # None /\ ~WindowOpen
    /\ state' = "Finalized"
    /\ market' = proposal
    /\ log' = Append(log, [e |-> "Finalized", outcome |-> proposal])
    /\ UNCHANGED <<now, proposal, openedAt, votes, payee, escrow, paid>>

\* close_dispute: the only way an open dispute becomes a settled one.
Close(result, outcome, to) ==
    /\ state' = "Finalized"
    /\ market' = outcome
    /\ payee' = to
    /\ log' = Append(log, [e |-> "Closed", result |-> result,
                           outcome |-> outcome, payee |-> to])
    /\ UNCHANGED <<now, proposal, openedAt, escrow, paid>>

ApplyVerdict(v) ==
    IF v = proposal THEN Close("Upheld", v, "treasury")
                    ELSE Close("Overturned", v, "disputer")

\* settle_dispute
GuardianRules(v) ==
    /\ state = "Disputed" /\ Members = {} /\ EscalationOpen
    /\ ApplyVerdict(v)
    /\ UNCHANGED votes

\* escalation_attest: one vote per member; the K-th equal vote settles.
Vote(m, v) ==
    /\ state = "Disputed" /\ EscalationOpen /\ votes[m] = None
    /\ votes' = [votes EXCEPT ![m] = v]
    /\ IF Cardinality({x \in Members : votes'[x] = v}) >= K
       THEN ApplyVerdict(v)
       ELSE UNCHANGED <<now, state, proposal, openedAt, market, payee, escrow, paid, log>>

\* expire_dispute: permissionless, from the deadline on.
Expire ==
    /\ state = "Disputed" /\ ~EscalationOpen
    /\ Close("TimedOut", "Invalid", "disputer")
    /\ UNCHANGED votes

\* guardian_void_market(DisputeUpheld): inside the dispute window only.
GuardianVoidsDispute ==
    /\ state = "Disputed" /\ WindowOpen
    /\ Close("GuardianVoided", "Invalid", "disputer")
    /\ UNCHANGED votes

GuardianVoidsProposal ==
    /\ state = "Proposed" /\ proposal # None /\ WindowOpen
    /\ state' = "Finalized"
    /\ market' = "Invalid"
    /\ log' = Append(log, [e |-> "Voided", outcome |-> "Invalid"])
    /\ UNCHANGED <<now, proposal, openedAt, votes, payee, escrow, paid>>

\* cancel_proposal: refused while disputed. Re-proposal restarts the lifecycle
\* and is covered by resolver.tla, so the cancelled run simply ends here.
Cancel ==
    /\ state = "Proposed" /\ proposal # None /\ WindowOpen
    /\ proposal' = None
    /\ log' = Append(log, [e |-> "Cancelled"])
    /\ UNCHANGED <<now, state, openedAt, votes, market, payee, escrow, paid>>

\* claim_dispute_bond: permissionless; removes the entry, so it pays once.
Claim ==
    /\ payee # None /\ escrow = 1
    /\ escrow' = 0
    /\ paid' = [paid EXCEPT ![payee] = @ + 1]
    /\ log' = Append(log, [e |-> "Claimed", payee |-> payee])
    /\ UNCHANGED <<now, state, proposal, openedAt, votes, market, payee>>

Next ==
    \/ Tick \/ Dispute \/ Finalize \/ Expire \/ Cancel \/ Claim
    \/ GuardianVoidsDispute \/ GuardianVoidsProposal
    \/ \E v \in Outcomes : GuardianRules(v) \/ \E m \in Members : Vote(m, v)

\* Only permissionless steps are assumed to happen eventually: no guardian,
\* committee or disputer cooperation is needed for termination.
Fairness == WF_vars(Tick) /\ WF_vars(Finalize) /\ WF_vars(Expire) /\ WF_vars(Claim)

Spec == Init /\ [][Next]_vars /\ Fairness

---------------------------------------------------------------------------
Has(name) == \E i \in 1..Len(log) : log[i].e = name
The(name) == log[CHOOSE i \in 1..Len(log) : log[i].e = name]
Disputed == Has("Opened")

TypeOK ==
    /\ now \in 0..MaxTime
    /\ state \in {"Proposed", "Disputed", "Finalized"}
    /\ proposal \in Outcomes \cup {None}
    /\ votes \in [Members -> Outcomes \cup {None}]
    /\ market \in Outcomes \cup {"Open"}
    /\ payee \in {None, "disputer", "treasury"}
    /\ escrow \in 0..1

\* Every bond ever posted is either still in escrow or paid out exactly once.
BondConserved ==
    escrow + paid["disputer"] + paid["treasury"] = (IF Disputed THEN 1 ELSE 0)

\* The bond is slashed iff an authority ruled for the challenged proposal.
SlashOnlyWhenUpheld ==
    /\ paid["treasury"] = 1 => payee = "treasury"
    /\ payee = "treasury" <=> (Has("Closed") /\ The("Closed").result = "Upheld")
    /\ payee = "treasury" => market = proposal

\* A disputed market is not final, and a final one has a settled bond.
DisputeFreezes == state = "Disputed" => (market = "Open" /\ payee = None /\ escrow = 1)
FinalIsSettled == state = "Finalized" => (market # "Open" /\ (Disputed <=> payee # None))

\* A committee outcome other than a void needed K matching votes.
CommitteeQuorum ==
    (Members # {} /\ Has("Closed") /\ The("Closed").result \in {"Upheld", "Overturned"})
        => Cardinality({m \in Members : votes[m] = market}) >= K

\* Folding the event log reproduces outcome, entitlement and escrow.
Replayable ==
    /\ market = IF Has("Closed") THEN The("Closed").outcome
                ELSE IF Has("Finalized") THEN The("Finalized").outcome
                ELSE IF Has("Voided") THEN The("Voided").outcome
                ELSE "Open"
    /\ payee = IF Has("Closed") THEN The("Closed").payee ELSE None
    /\ escrow = IF Has("Opened") /\ ~Has("Claimed") THEN 1 ELSE 0

\* Once final, the outcome and the entitlement never change.
TerminalIsFinal ==
    [][state = "Finalized" => (state' = state /\ market' = market /\ payee' = payee)]_vars

\* Rulings and expiry never compete: one is refused whenever the other is not.
RulingBeforeDeadline ==
    [][(state = "Disputed" /\ state' = "Finalized") =>
        LET result == log'[Len(log')].result IN
        /\ result \in {"Upheld", "Overturned"} => now < openedAt + E
        /\ result = "TimedOut" => now >= openedAt + E]_vars

\* Without any authority acting, a dispute still ends and its bond is paid out.
DisputeTerminates == (state = "Disputed") ~> (state = "Finalized" /\ escrow = 0)
===========================================================================
