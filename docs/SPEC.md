# Interlock — Deterministic spatiotemporal resource coordination

**Version:** 0.1.0-draft  
**Status:** Proposed normative implementation specification  
**Date:** 2026-12-25  
**Language:** Rust  
**License:** MIT OR Apache-2.0 (proposed)  
**Audience:** Implementers, reviewers, integrators and autonomous coding agents

## 0. Implementation mandate

Build Interlock as an independently useful, deterministic library for coordinating agents that occupy shared, capacity-constrained resources over time. Its first application is multi-agent traffic planning in industrial logistics, but the library MUST NOT depend on robots, Swarm, clearpath, a simulator, a database, a network protocol or a particular coordinate system.

The central abstraction is a **reservation over a named resource during an interval of logical time**. An agent's movement plan is a sequence of resource occupancies. A proposed plan becomes authoritative within the model only after atomic validation and commitment. Execution permission is a separate concern: a future reservation is not proof that the resource is physically free when its scheduled time arrives.

This document is the implementation contract, not a description of an existing codebase. Implement the mandatory stages in §19 in order. Where this document is silent, choose the simplest documented design preserving its invariants. Do not silently relax a constraint to make a benchmark pass.

The examples use a hypothetical warehouse, but the same kernel should work for rail blocks, factory equipment, shared workcells, game navigation, discrete-event simulation and other shared-resource systems.

### 0.1 Normative language

MUST, MUST NOT, REQUIRED, SHALL and SHALL NOT express mandatory behavior. SHOULD expresses a recommendation that may be departed from with a documented reason. MAY expresses an option. Sections explicitly marked future or informative are not v0.1 release requirements.

### 0.2 Product boundary

| Interlock owns | Interlock does not own |
|---|---|
| Time intervals, resource capacities and claims | Geometry, polygon operations or collision detection |
| Atomic reservation transactions and revisioned snapshots | Path smoothing, curvature, braking, motion control |
| Graph-based single-agent temporal planning | Localization, sensing, physical obstacle detection |
| Deterministic prioritized multi-agent planning | Task allocation, mission optimization, WMS integration |
| Conflict witnesses and scheduling diagnostics | Hard real-time, certified safety or emergency stops |
| Optional process-local execution authorization kernel | Distributed consensus, remote robot command protocol |
| Replayable logical decisions | Persistent storage, transport, visualization |

A geometric integration can turn a swept volume into conservative resource claims before calling Interlock. Clearpath, Tempo, Footprint and Waypoint are possible upstream/downstream integrations; none is a dependency.

### 0.3 Safety and assurance boundary

Interlock guarantees modeled capacity feasibility of its committed reservation ledger; its optional execution gate guarantees modeled capacity feasibility of the locks it issues. These are separate invariants.

Neither guarantee implies actual collision freedom. An integration must establish that:

- resource definitions conservatively cover every possible occupied space (including turning, loaded footprint, uncertainty and stopping envelopes);
- independently moving bodies that cannot coexist compete for at least one capacity-constrained resource;
- resource quantities and capacities accurately represent permitted coexistence;
- agents honor execution permissions and report complete, trustworthy clearance evidence;
- unmodeled objects, humans, actuator failures, stale telemetry and failed communications are addressed by appropriate independent systems.

No component may advertise SIL, PL, compliance with industrial safety standards or unconditional physical safety merely because tests pass. A robot must retain independent local safety functions. A lost or late report MUST NOT automatically free an execution lock. Interlock is neither the emergency-stop system nor a real-world deployment authorization.

## 1. Design principles

1. **Explicit model:** all time, capacity, ownership, graph topology and resource demands are inputs.
2. **Propose then commit:** expensive planning occurs on immutable snapshots; mutation is centralized and atomic.
3. **Determinism:** stable IDs, integer time, canonical iteration, fully specified tie-breaking and deterministic work limits; no ordering based on wall time.
4. **Fail closed:** invalid, stale, overflowed, incomplete or unvalidated proposals never modify the ledger.
5. **No silent optimization shortcuts:** incomplete search, request infeasibility and exhausted budgets are distinct outcomes.
6. **Independent usability:** resource reservations work with no graph; graph planners work with no execution gate.
7. **Conservative defaults:** planned terminal occupancy is indefinite until replaced or explicitly removed; execution locks are not leases.
8. **Auditable:** structured conflict witnesses, plans, revision information and deterministic decision records.
9. **Performance by measurement:** implement a correctness-first reference model before optimized indices; retain differential tests.
10. **Single authority:** one mutable ledger per coordination domain. Concurrent callers serialize commits externally; no implicit distributed guarantee.

## 2. Package structure and build contract

Start with a single repository and Cargo workspace containing:

```text
interlock/
  Cargo.toml
  README.md
  SPEC.md
  LICENSE-MIT
  LICENSE-APACHE
  crates/
    interlock/         # production library, modules below
    interlock-cli/     # std-only JSON scenario runner, examples
  tests/fixtures/      # JSON scenarios and expected canonical results
  docs/
    model.md
    integration.md
    benchmarks.md
  examples/
  .github/workflows/ci.yml
```

The main crate exposes modules `time`, `resource`, `ledger`, `graph`, `planner`, `multi`, `diagnostics` and (stage 5) `execution`. Internal module arrangement may change, but conceptual boundaries are mandatory. Do not split into extra crates without demonstrated need.

- Rust edition 2024; proposed MSRV 1.85. Declare and test it; if a mandatory dependency requires a higher MSRV, document and obtain a justified change rather than silently raising it.
- Library MUST build with `default-features = false` under `no_std + alloc`; no heap-free guarantee.
- Default feature `std` enables standard error integration and conveniences. Optional `serde` enables versioned fixture/data exchange types; it MUST NOT bypass validation. No mandatory async runtime.
- `#![forbid(unsafe_code)]` in first-party production crates.
- Use checked integer arithmetic for all externally influenced arithmetic; no float in the normative reservation, graph or planner model.
- Use minimal dependencies; prefer alloc collections and explicit ordered structures. Dependency licenses MUST be compatible with dual licensing. CLI and dev dependencies are exempt from no_std.
- No wall-clock reads, random seed generation, I/O, threads or logging side effects in core algorithms. Instrumentation is returned as structured counters.
- Public API must document invariants, units, errors, complexity expectations and deterministic behavior.
- Do not use global static mutable state or expose internal index mutation.

## 3. Mathematical model

### 3.1 Time

A tick is an unsigned integer in caller-defined units. One coordination domain uses exactly one tick scale. The library treats a tick as a discrete logical instant; clients are responsible for conservative real-time quantization (round occupancy start down and end up, including uncertainty).

```rust
pub struct Tick(pub u64);
pub struct DurationTicks(NonZeroU64);
pub enum End { Finite(Tick), Forever }
pub struct Interval { /* private fields */ }
```

Finite interval `[s,e)` contains ticks `s <= t < e`, requiring `s < e`. `[s,Forever)` contains every representable tick at or above s. Forever is a distinct sentinel, NOT `u64::MAX`. `Tick(u64::MAX)` is representable for ledger queries but cannot start any positive finite movement. Overflow MUST return a typed error, never saturate or wrap into a shorter interval. `Forever` is never subtracted or converted into a duration.

Two intervals overlap iff each starts strictly before the other's end, treating Forever as greater than every finite tick. Adjacent intervals do not overlap. On a given timestamp, all ending occupancies cease before starting occupancies are counted; evaluation uses the net load at that tick, never a transient ordering artifact.

Planning uses a finite, inclusive latest-arrival tick H and a finite start tick N. Require H >= N and H < u64::MAX so an arrival can occupy at least one tick. Search may examine claims beyond H to prove terminal availability. Never truncate a terminal hold to H.

### 3.2 IDs and resource claims

Use strongly typed, ordered, opaque-by-convention u64 IDs:
`ResourceId`, `OwnerId`, `NodeId`, `EdgeId`, `ClaimId`, `PlanId`, `RequestId`, `GrantId`, `Revision`, `DomainId`, `GraphVersion`.

Compare by numerical value; no hash iteration may influence results. ID zero is valid. Caller supplies resource, owner, node, edge and request IDs. Ledger generates claim IDs monotonically from 1, never reuses IDs, allocates deterministically in canonical addition order, checks exhaustion and does not advance on failed commits. Plan IDs and grant IDs follow the same separate namespace rule. Revision starts at zero.

A resource definition is `(id, capacity: NonZeroU32)`. A demand is `(resource, units: NonZeroU32)`. A reservation claim is

```text
claim = (claim_id, owner_id, resource_id, positive_units, interval, provenance)
```

Provenance is descriptive: standalone, plan (plan ID), or externally modeled block. A block uses an explicitly dedicated owner and ordinarily demands full resource capacity; it has no privileged semantics. IDs and domain ownership are checked at the API boundary. No implicit priority, preemption, geometric intersection or direction conflict exists.

For this version, one owner represents one independently coordinated body or consumer. The load contributed by an owner to a resource at tick t is the **maximum**, not sum, of that owner's overlapping claims on that resource at t. Distinct owners' loads are summed.

```text
owner_load(o,r,t) = max({c.units | c.owner=o, c.resource=r, t in c.interval} union {0})
load(r,t) = sum_o owner_load(o,r,t)
Invariant L: for every r,t, load(r,t) <= capacity(r).
```

Max aggregation allows adjacent movement phases, multiple claims and upgrades to share the same physical occupation without double-counting. It also means two independent bodies MUST NOT share an OwnerId; model multiple additive consumers as multiple owners, or submit an explicitly combined demand. A demand set MUST contain each resource at most once (constructor rejects duplicate resource IDs); union of demand sets takes per-resource max. Empty demand sets are valid for generic queries but prohibited for graph nodes and edges after effective-demand expansion.

All units > capacity are rejected as invalid demands. Use u128 or equivalently checked wide arithmetic for intermediate sums; do not rely on u32 wraparound. Conflict diagnostics report actual checked load, not a clipped value.

### 3.3 Domain and immutability

A ledger is created from a unique caller-provided coordination DomainId and a validated resource catalog. Resource capacities are immutable for that instance. To change capacities or resource definitions, create a new domain/generation, revalidate imported state and coordinate an external cutover. DomainId MUST be unique across live/recreated authorities; caller owns this uniqueness. Snapshots carry domain and revision. A stale snapshot from a previous domain must never authorize a commit to a new ledger.

Revision increments exactly once per successful nonempty transaction. Empty transactions are rejected. Revision exhaustion returns an error without mutation.

### 3.4 Mapping physical space to resources (informative)

A corridor may be a capacity-1 resource. Both directional edges must claim it. An intersection may be decomposed into conflict zones; two edges that intersect must claim a common exclusive token. Larger footprints may claim multiple cells. Parking/charging areas may expose capacity > 1 only when aggregate capacity adequately models safe coexistence (e.g. interchangeable independent slots; distinct spatial slots often need distinct resources).

If intervals need asymmetric spacing, represent it conservatively in the supplied graph durations or resource demands, or construct custom padded claims via the ledger API. v0.1 does not implement hidden grace periods, arbitrary binary resource conflicts, geometric proof or time-dependent capacity.

## 4. Reservation ledger

### 4.1 API contract

Rust fragments in this document are API sketches; named behavior and data contracts are normative. Private storage, builders and exact lifetime spelling are implementer choices. Prefer fallible constructors for untrusted input. Public data transferred across boundaries MUST be validated.

```rust
pub struct Ledger { /* authority, private */ }
pub struct Snapshot { /* immutable, owned or shared immutable */ }
pub struct SnapshotToken { pub domain: DomainId, pub revision: Revision }

pub struct NewClaim {
    pub owner: OwnerId,
    pub resource: ResourceId,
    pub units: NonZeroU32,
    pub interval: Interval,
    pub provenance: Provenance,
}
pub struct Transaction {
    pub expected: SnapshotToken,
    pub remove: Vec<ClaimId>,
    pub add: Vec<NewClaim>,
}
impl Ledger {
    pub fn new(domain: DomainId, catalog: ResourceCatalog) -> Result<Self, ModelError>;
    pub fn snapshot(&self) -> Snapshot;
    pub fn try_commit(&mut self, tx: Transaction) -> Result<CommitReceipt, CommitError>;
}
```

The generic ledger does not authenticate callers; holders of mutable ledger access are trusted application authorities. Removal is by exact claim ID, not arbitrary time range. A separate managed planning facade (see §8) restricts changes to managed plan claims; do not expose mutable access to its embedded ledger.

### 4.2 Transaction semantics

Under exclusive mutable access:

1. Verify expected domain and exact revision (strict optimistic concurrency). If mismatch, return `WrongDomain` or `StaleRevision`. An otherwise compatible stale proposal is still rejected.
2. Validate all removal IDs exist exactly once; reject duplicates. Validate all new claims (resource exists, units allowed, interval valid, valid provenance for this API). Reject if no changes.
3. Normalize additions into deterministic order by resource, interval start, interval end (finite before Forever), owner, units, provenance. Exact duplicate additions are permitted and each receives a distinct ID; they are indistinguishable apart from IDs.
4. Reserve/check sufficient IDs and revision without mutating authority.
5. Build tentative state = existing claims minus removals plus all additions. Validate capacity across every affected resource for all time. Removing an interval and adding its replacement are evaluated as an atomic operation; there is no intermediate observable gap.
6. If violation, return deterministic conflict witness; no state, counters or generated IDs change.
7. Otherwise publish new state and revision once. Return previous/new token, removed IDs sorted ascending and canonical new claims (including IDs).

Claims with `Forever` remain until explicitly removed. No implicit expiration, garbage collection, owner cancellation, or priority-based eviction. A finite claim remains in history unless removed; its interval ceases contributing to planned load at its end. Archive/pruning is an explicit application operation and must not remove necessary commitment information.

Snapshots are immutable for their lifetime; new commits never modify a previously issued snapshot. Snapshot need not clone the full index in an optimized implementation, provided this isolation holds.

### 4.3 Canonical conflict witnesses

```rust
pub struct Conflict {
    pub resource: ResourceId,
    pub interval: Interval,
    pub capacity: NonZeroU32,
    pub load: u128,
    pub owners: Vec<OwnerLoad>,
}
pub struct OwnerLoad {
    pub owner: OwnerId,
    pub units: NonZeroU32,
}
```

A witness is the first violating nonempty elementary interval obtained by sweeping all claim boundaries on the smallest violating ResourceId, ordered by start tick. Elementary interval extends to the next distinct boundary or Forever. Owner loads are sorted by ID, zero loads excluded. It is not necessarily the longest violation. Active claim IDs MAY be exposed separately for committed claims; do not label provisional IDs as committed.

When validating multiple errors, precedence is domain/revision, empty transaction, removal errors in ascending ID order, invalid additions in canonical order, counter exhaustion, capacity violations. Within an invalid claim, check resource existence, units, interval, then provenance. Constructors may reject malformed inputs earlier. Tests should depend on this precedence only for inputs that reach the transaction layer.

### 4.4 Reference validation algorithm

For each affected resource collect finite starts and ends, sort/deduplicate. At every boundary compute the active claims according to half-open semantics, max by owner, then sum across owners. Emit first violating elementary interval. For a terminal finite boundary evaluate the tail up to Forever; if no active claims remain, load = 0. This brute reference algorithm is deliberately simple; retain it as an oracle in tests.

Then implement a sweep: group events by tick, maintain an ordered multiset of active units per owner, update per-owner maximum and total at grouped boundaries. End and start events at a shared tick are applied as a group. No queries evaluate intermediate event ordering. Complexity target O(m log m) for m claims on a resource, with O(m) auxiliary storage, rather than O(m²) rescans.

### 4.5 Snapshot queries

Required:
- catalog and token;
- claim by ID and claims for resource / owner, canonical ordering;
- load and per-owner contributions at a tick;
- list maximal safe intervals for a demand set within a requested interval;
- earliest feasible start for fixed duration and demand set within a finite query bound;
- conflict witness for a prospective set of additions and optional exact removals.

Safe interval queries accept a querying owner and demand set D. Existing same-owner claims remain unless explicitly excluded in a draft. At each tick/resource, the prospective load is

```text
existing_load - existing_owner_max + max(existing_owner_max, D[r])
```

Safe intervals are maximal contiguous intervals where every demand in D is feasible; intersect per-resource intervals. Bound by the query interval; no gratuitous segmentation at claim boundaries where feasibility remains unchanged. Empty demand set returns the entire query interval. Adjacent feasible spans merge. Unbounded results retain Forever, not a large finite surrogate.

Earliest-start query finds the minimum d >= lower such that [d,d+duration) lies in a safe interval and ends <= finite upper bound; checked arithmetic. If no such d exists return None (not an arithmetic error unless an operation on valid requested bounds overflows). Can implement with interval scan, never tick-by-tick enumeration over large unused time ranges.

## 5. Graph model

### 5.1 Directed topology

The graph is immutable and validated against a resource catalog; carries its own caller-supplied GraphVersion and domain.

```rust
pub struct Node {
    pub id: NodeId,
    pub hold: DemandSet,
}
pub struct Edge {
    pub id: EdgeId,
    pub from: NodeId,
    pub to: NodeId,
    pub duration: DurationTicks,
    pub transit: DemandSet,
}
```

- Unique IDs; endpoints must exist.
- Directed parallel edges allowed; self-loops rejected in v0.1 (waiting is explicit).
- Every node must have a nonempty hold demand set.
- An edge's **effective** demand set is max-union of transit, source hold and destination hold.
- Effective edge demands are occupied for the ENTIRE transit interval. This deliberately conservative default protects both endpoints and the intervening resources; it may reduce throughput. A later model can allow time-offset claims only with explicit specification and new tests.
- Clients choose a graph profile per agent class if durations or footprints differ. The managed v0.1 coordinator uses one validated graph per instance; heterogeneous agents can be modeled with a shared superset graph plus per-request allowed node/edge IDs. Varying per-agent geometry/durations requires separate graph profiles on the same ledger in a future extension or conservative common graph.
- Static access restrictions are request-level allowed node/edge sets. Missing set = all; present empty set = none. Start and goal must be allowed, edges must be allowed and both endpoints allowed. Restrictions affect route feasibility, never bypass demand validation.

Outgoing edges are iterated in ascending EdgeId. Graph enumeration is canonical by IDs. Build graph from arbitrary input order; behavior must be invariant to permutation.

### 5.2 Movement and waiting semantics

Plan starts at node S at tick N. Arrival at any node (including initial node) requires at least one tick of stationary occupancy before departure on another edge. A transition departing at d > arrival a, of duration l, reaches destination at b = d+l.

Claims:
- hold source node in [a,d);
- hold effective edge resources in [d,b);
- hold destination node from b, via next wait [b,d2) or terminal hold [b,Forever).

Destination node resources are thus reserved throughout the incoming movement as well as thereafter. There is no instantaneous `teleport` transition. Waiting is valid at every graph node in v0.1; integrations must use only nodes where waiting is operationally permitted. Model a non-waitable segment as part of an edge. No stopping inside an edge in the planner.

The goal is occupied indefinitely, not just for the planning horizon. A start==goal plan is valid only when the node can be held from N forever. All committed managed plans have a terminal hold. A separate caller-mediated transfer/replan/removal is needed to free that location.

### 5.3 Example

```text
A hold {10:1}, B hold {20:1}, edge A->B duration 3 transit {30:1}
start N=0, depart d=1, arrive b=4

resource 10: [0,1) and [1,4)
resource 20: [1,4) and [4,Forever)
resource 30: [1,4)
```

These claims intentionally include endpoint occupation during traversal. A verifier may coalesce claims for presentation but canonical plan compilation emits claims for each phase and each required resource, including adjacent equal claims. This fixes claim ID ordering and replay behavior.

## 6. Planner API and plan validation

```rust
pub struct PlanRequest {
    pub id: RequestId,
    pub owner: OwnerId,
    pub start: NodeId,
    pub goal: NodeId,
    pub start_at: Tick,
    pub latest_arrival: Tick,
    pub allowed: AccessFilter,
    pub budget: SearchBudget,
}
pub struct Plan {
    pub request_id: RequestId,
    pub owner: OwnerId,
    pub source: SnapshotToken,
    pub graph_version: GraphVersion,
    pub start: NodeId,
    pub start_at: Tick,
    pub goal: NodeId,
    pub arrival: Tick,
    pub steps: Vec<Move>,
}
pub struct Move {
    pub edge: EdgeId,
    pub depart: Tick,
    pub arrive: Tick,
}
pub enum PlanOutcome {
    Found { plan: Plan, stats: SearchStats },
    NoPlanWithinHorizon { stats: SearchStats },
    BudgetExhausted { stats: SearchStats },
    // ModelError / ArithmeticOverflow via Result
}
```

A single-agent planner is pure: given a validated graph, immutable reservation view and request, return an outcome with no ledger mutation. Require request start/goal nodes to exist; check N <= H, H < MAX, and validate allowed IDs (unknown IDs are invalid input). A reservation view is either a snapshot or a private validated draft overlay with removed/added claims. It exposes the same safe interval semantics. A draft is not independently committable; a plan from it is usable only with the exact base token and the managed transaction that revalidates the final result.

The verifier MUST be independent of search internals. Reconstruct node sequence from start and edge IDs; check exact base snapshot token, graph version, request identity, owner, start node, access filters, start time, checked durations, minimum dwell, strictly increasing arrivals, goal, deadline, and mandatory terminal hold. Compile exact canonical claims. Verify candidate ledger capacity including all additions together (not only per move), using the transaction validator. Reject forged plans, wrong versions, omitted resources and stale plans. Never accept caller-provided precomputed claims as proof of route validity.

For raw planning against a snapshot, same-owner claims remain and use max aggregation. For managed replacement, remove exact old managed claims in an overlay before planning; §8 defines the atomic replacement contract.

### 6.1 Objective and deterministic tie-breaking

Single-agent objective is earliest arrival at goal among feasible plans with indefinite terminal occupancy and declared access constraints. No energy, smoothness or fairness objective in v0.1. A fixed deterministic tie rule selects one of equally early plans; not a promise of lexicographically minimal whole route.

Use Dijkstra ordering over SIPP states (heuristic zero) initially. A heap entry is ordered ascending by (arrival, NodeId, interval_start, interval_end [Forever last], insertion_sequence). Implement reversed ordering if using a max-heap. Successors: ascending EdgeId, then ascending destination safe interval start. Only strictly earlier arrival updates a state's label; equal arrival retains first discovered predecessor. Queue insertion sequence starts at zero per search and is checked. Stale queue entries skipped. Terminate on popping a current goal label whose interval extends to Forever. Optional admissible reverse shortest-duration heuristic is future/opt-in and may select a different tie-equivalent plan; never change default golden outputs without a decision version change.

### 6.2 Work budgets and statistics

Require explicit deterministic limits: maximum queue pops, successor interval examinations, and total safe-interval boundary examinations. Each limit is u64; zero means no operations of that kind permitted, not unlimited. A boundary examination is one distinct sorted boundary visited in constructing a per-resource safe-interval list (including query start and finite query end if visited); count cached reuse as zero. For a query beginning after existing claims, also count visited earlier boundaries used to initialize active loads; never hide a full historical scan in initialization. A boundary processed for two distinct resources counts twice. Count every heap pop including stale entries; count each candidate edge/destination interval examined and every edge-safe interval visited during its scan (§7.2), even if subsequently rejected. Increment/check BEFORE the operation; if doing the next operation exceeds limit, return BudgetExhausted with counters reflecting completed operations. Goal checks on a popped label need no additional pop budget.

Count stats for queries, cache hits, expanded states, generated labels, peak heap length, and outcome; keep saturating behavior out of normative counters (check overflow). Any preflight work such as graph validation, sort and memory allocation is not bounded by the above counters; document this limitation. Add configurable maximum graph size, claims per snapshot/draft and cached intervals through validated input limits; reject exceeding configured limits, do not claim hard real-time or OOM recovery. Benchmarks report these limits.

No wall-clock timeout or thread racing determines the result. An application can cancel an entire worker externally, but no partial plan may be committed.

## 7. Safe Interval Path Planning (SIPP)

### 7.1 State space

For the request owner, compute maximal node-hold safe intervals over [N,Forever). A state is (NodeId, safe interval). Its label is the earliest reachable arrival tick within that interval. Compute effective-edge safe intervals over [N,Forever) lazily and cache per request. All caches are scoped to one immutable reservation view, owner and graph; they MUST NOT leak between revisions or draft mutations.

The start state is the interval containing N, if any. Require [N,N+1) contained in it. If absent, return NoPlanWithinHorizon. Do not silently delay start or spawn the owner at a later time. Waiting can occur only within its current safe interval.

### 7.2 Successor computation

Suppose current state is at node u with arrival a in source safe interval I=[is,ie). For each permitted outgoing edge e=(u,v) of duration l and destination safe interval J=[js,je), find the earliest feasible departure d:

```text
d >= a + 1
d <= ie                           (if ie finite)
b = d + l <= H
[d,b) contained in an edge safe interval E
[b,b+1) contained in J
```

Source waiting [a,d) is feasible by I; the edge effective demand includes the source and destination, so E enforces both throughout movement. An arrival exactly at J's end is infeasible. A departure exactly at I's finite end cannot satisfy a positive-duration edge demand including the source hold, and will therefore fail the edge containment check; do not special-case it as safe.

Compute by interval arithmetic, not by incrementing ticks. For each sorted edge interval E=[es,ee), candidate lower bound is max(a+1,es,js.saturating_sub(l)); here saturating subtraction is explicitly mathematical max(0,js-l), not overflow recovery. Reject candidates outside source wait, edge, destination dwell and horizon bounds. When computing b or b+1, first ensure d <= H-l (using checked subtraction; if l > H then no candidate). Since H < u64::MAX, b+1 is representable. If no E yields feasibility, there is no successor for J. Scan sorted intervals (or a monotone two-pointer optimization); choose the minimum d, yielding label b.

To keep budget accounting exact, each edge/destination-interval candidate consumes one successor examination; each edge interval visited during its scan consumes an additional successor examination. Bound all loops by counters, including rejected windows.

For a fixed state interval, an earlier arrival dominates any later arrival because the earlier agent can remain in the same interval until the later departure. Therefore only the minimum arrival per (node, interval) is necessary. A goal with a finite safe interval is not terminal; it may be expanded normally. Do not stop at the first finite goal visit.

### 7.3 Pseudocode

```text
validate request, graph, view
I0 = interval at start containing N and N+1 dwell
if absent: NoPlanWithinHorizon
label[start,I0] = N; push(start,I0,N)
while queue not empty:
    consume pop budget; state, t = pop()
    if stale: continue
    if state.node == goal and state.interval.end == Forever:
        reconstruct via predecessors
        independently validate and compile plan
        return Found
    for permitted edge in ascending ID:
        get cached sorted destination intervals and edge intervals
        for J in ascending start:
            consume candidate budget
            if admissible lower bounds exceed horizon: continue
            find earliest feasible departure by interval scan
            if found and b < previous arrival at (edge.to,J):
                set label and predecessor (state,edge,d,b)
                push with deterministic insertion sequence
return NoPlanWithinHorizon
```

Safe interval computations can consume the boundary budget before expansion. An internal mismatch between a search-generated route and independent verification is an InternalInvariantViolation, not NoPlan.

### 7.4 Completeness statement

Given the validated fixed graph, finite latest arrival, stationary start, fixed per-edge positive durations, positive node dwell, conservative effective demands, capacity model, no budget exhaustion, and no changing reservations during a query, the algorithm MUST return the earliest feasible arrival among modeled routes (including arbitrary waits), or NoPlanWithinHorizon.

This is single-agent completeness only. It is not completeness for continuous geometry, physical robots, unbounded horizons, arbitrary overlapping resources or the multi-agent planning problem.

The implementation MUST include an independent bounded time-expanded Dijkstra/BFS oracle (small integer horizons only) in tests. It explores explicitly every tick of wait and every legal move, with a state flag or departure time enforcing one-tick minimum dwell after arrival. Goal checking also verifies infinite terminal hold using ledger queries or brute boundary enumeration. Differential tests compare existence and earliest arrival, not necessarily tied path.

## 8. Managed plans and coordinator

A `Coordinator` encapsulates the ledger, validated graph, managed-plan registry and lifecycle state. It is the recommended API for graph applications. The generic Ledger remains independently available.

### 8.1 State

One managed plan per OwnerId; record immutable PlanId, canonical Plan, exact committed claim IDs, request and plan revision. A stationary owner without a movement plan is represented by a managed hold: node and [since,Forever) occupancy. Holding owner identities MUST be unique. External standalone modeled blocks are stored separately and cannot be removed by plan replacement.

Coordinator supports:
- register a new stationary owner at (node, since), with indefinite hold;
- inspect snapshot, plans and hold registry;
- plan on a snapshot/draft;
- atomically replace a stationary owner's hold or previous plan with a verified new plan;
- atomically install a verified batch;
- explicitly retire an owner or convert a plan to a stationary hold with trusted stationary evidence;
- add/remove standalone external claims via a restricted transaction that cannot mutate managed claims.

Every committed registry mutation affecting reservation state increments the same ledger revision once, even if a replacement would otherwise have identical demands (new claim IDs). Plan ID allocation is staged and rolled back on failure. Plan registry and ledger changes are one atomic operation. Never publish a registry change before capacity validation.

### 8.2 Replacement and historical scope

v0.1 does not perform mid-edge replanning or splice executing trajectories. A trusted application declares an owner is stationary at a specified node at N; in simulation this comes from simulated state, and in live integrations from the execution gate or external evidence. A new request must have that start node and start_at N. Require N >= the previous plan's start/hold time. For a registered stationary hold, require matching node. For an existing plan, the declared node must be a node on that plan; timing may differ due to actual execution delays. The coordinator cannot independently prove this declaration; the caller owns the truth and must reconcile deviation before granting further movement.

Replacement removes ALL old managed claims for that owner, including historical portions, and adds a full newly validated plan or hold beginning at N. This ledger models current/future commitments, not immutable history. Applications needing audit history must retain commit receipts and observations externally. Other owners' claims are never implicitly removed. A new plan is valid only against the resulting candidate ledger. Retirement explicitly removes all managed claims, requires external evidence that the owner no longer occupies modeled resources, and is never triggered by approaching a horizon, lease expiry or a deadline.

If the execution gate is enabled, retirement or replacement is permitted only with a corresponding gate state (§11); an active transit grant disallows replacement. Old plan IDs are fenced and cannot obtain new grants.

### 8.3 API sketch

```rust
pub struct Coordinator { /* private */ }
pub struct StationaryEvidence {
    pub owner: OwnerId,
    pub node: NodeId,
    pub observed_at: Tick,
    // a trusted assertion, not a sensor certificate
}
impl Coordinator {
    pub fn snapshot(&self) -> CoordinatorSnapshot;
    pub fn register(&mut self, token: SnapshotToken, at: StationaryEvidence)
        -> Result<CommitReceipt, CoordinatorError>;
    pub fn propose(&self, req: &PlanRequest, at: &StationaryEvidence)
        -> Result<PlanOutcome, CoordinatorError>;
    pub fn commit_plan(&mut self, req: &PlanRequest, at: &StationaryEvidence, plan: Plan)
        -> Result<PlanReceipt, CoordinatorError>;
    pub fn commit_batch(&mut self, proposal: BatchProposal)
        -> Result<BatchReceipt, CoordinatorError>;
}
```

Use request snapshot token and plan graph version for commitment. Proposal planning may be done off-thread on immutable coordinator snapshots through a pure helper with the same semantics; `propose(&self)` is shorthand. Validation of the route and full claims is mandatory on commit even if the plan originated in this library.

Generic transaction APIs must not allow forged managed provenance to alter plan registry. The managed facade is the sole creator/remover of its plan and hold claims.

## 9. Multi-agent coordination

### 9.1 Mandatory baseline: prioritized planning

Multi-agent input is a set of unique owner requests with common planning tick N, caller-provided integer priority i64 (larger means earlier), stationary evidence for each owner, and per-search budgets. RequestIds must be unique within the batch. All participants must already be registered in the coordinator; no implicit spawn. Out-of-batch plans and external blocks remain unchanged.

Sort requests by descending priority, ascending OwnerId, ascending RequestId. Use deterministic sequential planning. No randomization, racing or implicit priority aging.

Create a private draft from the base snapshot:
1. Validate all requests/evidence and remove all participating managed plans'/holds' claims.
2. Install temporary stationary holds from N to Forever for ALL participants. Validate this draft atomically. If the tentative indefinite stationary holds conflict with each other or any retained commitments (even at a future tick), return InitialOccupancyConflict with the first witness. This means the conservative initial draft cannot be constructed, not necessarily that the presently occupied physical configuration is incompatible.
3. For each request, remove only that owner's temporary hold, run single-agent SIPP, and on Found add that owner's full plan claims. Other unplanned participants remain indefinitely held at their starts. Validate every tentative overlay; check stats and work budget.
4. If any request fails, return a failure identifying its RequestId, OwnerId, cause, attempted order and stats. No prefix is committed and no authoritative IDs consumed.
5. On success return a batch proposal including base token, graph version, requests/evidence and plans. All plan IDs remain provisional until commit.
6. Commit revalidates stationary evidence requirements, all managed replacements, all plan structure and final candidate ledger in one transaction. Recompute plan claims independently. Install registry and return receipts. No partial success.

Temporary holds deliberately prevent early-planned agents from relying on an unplanned agent moving away. This handles many simple traffic patterns but can reject feasible coordinated solutions (e.g. rotation among occupied start nodes or paths that require an unplanned agent to vacate first). A failed prioritized batch is not evidence that no joint solution exists. Do not expose a status named globally infeasible for this planner.

Add a global batch work budget (same three counters as single-agent totals, summed checked). A search receives componentwise minimum of remaining batch and request budget. Report which budget was exhausted (both if tied). Include planning order and total per-owner work; no hidden retries.

### 9.2 Deterministic bounded alternative ordering

Stage 4 SHOULD support a caller-configured bounded sequence of explicit alternate priority orders, each a validated permutation of owners. Default = one baseline order. Try sequentially from the same base snapshot; first complete solution is returned. Consume shared batch budget across all attempts. No implicit combinatorial permutation generator. Report each attempted order and failure witness. On exhaustion return NoBatchFoundWithOrders or BudgetExhausted distinctly.

Repeated trials MUST NOT allocate authoritative IDs or change revisions. A single batch is committed only once.

### 9.3 Rolling horizon (application policy in v0.1)

A higher layer can repeatedly plan from stationary decision points using new requests and observations. Each newly committed plan still has an indefinite terminal hold. If a desired mission goal is beyond H, callers must explicitly choose a safe intermediate goal and replan later; the planner never returns an unrequested partial route.

No automatic rolling-horizon truncation, moving-agent splice, advance-on-time-only, global fleet freeze or optimistic terminal release. A failed replacement leaves the old committed state unchanged; the application must not assume the old plan is operationally usable after unexpected delay. Execution fencing and reconciliation remain mandatory.

### 9.4 Deadlock, starvation and priority

Distinguish:
- reservation conflict: proposed modeled load exceeds capacity;
- planner failure: no path in this model/horizon or current budget/order;
- live blockage: an execution grant cannot be acquired because existing locks occupy a resource;
- deadlock candidate: cycle in a diagnostic wait-for graph;
- starvation: prolonged failure to make progress.

Provide deterministic wait-for diagnostics for the execution gate (§11): a blocked grant request identifies overloaded resources, conflicting holders, requested demands and active holder IDs. Build directed edges from each blocked requester to all other owners contributing positive load on each blocked resource; stable strongly connected components yield candidate cyclic dependencies. For capacity > 1, alternative routes, external changes and scheduled waits, this graph can overapproximate; name cycles "deadlock candidates", not proofs. No automatic preemption or eviction. A higher layer may replan stationary owners, alter priorities, route via a passing bay or intervene.

Priority is only planning order, not an ownership override. v0.1 does not guarantee fairness or starvation freedom. An application can compute aging externally and pass new explicit priorities; no wall-time-based scoring in the library.

## 10. Decision records and replay

A library decision record is a structured value, not logging side effects. Include schema version, algorithm decision version (initially 1), base token, graph version, request identity, selected policy/order, explicit budgets, result class, canonical plan/claims or diagnostic, and deterministic counters. Exclude timestamps derived from host clocks, memory addresses, elapsed durations, thread IDs and random values.

Determinism is defined for identical validated model, input events, algorithm version, limits and canonicalization rules. Integer-only results and stable ordering SHOULD match across supported platforms; validate native and WASM fixture outputs before claiming cross-target reproducibility. Allocation failures, process interruption, compiler bugs and externally ordered concurrent commits are outside the guarantee.

Replayer consumes explicit ordered inputs and checks each result; no implicit dependence on environment. The stable comparison format in §14 is semantic JSON; do not claim cryptographic audit log integrity or canonical byte encoding across arbitrary serializers. Host-specific performance measurements are separate from logical records.

## 11. Execution gate — process-local kernel (required implementation; optional use)

### 11.1 Why a schedule is not an execution permission

Finite claims cease contributing to the **planned** load at their end. If a robot is delayed or disconnected, the actual body may still occupy the corridor. A scheduler must not infer clearance from planned time alone.

Maintain a second model, the live lock ledger, indexed by ResourceId and OwnerId, with no expiry. Its invariant is

```text
live_load(r) = sum_o max(demand of each active lock of o on r, default 0)
live_load(r) <= capacity(r).
```

An issued permission locks the entire effective edge demand (including both endpoints). A stationary owner locks its node hold. Unknown or faulted owners retain every previously locked resource. The gate is conservative; it does not ensure throughput or safe braking in a real environment.

### 11.2 State machine

Each owner has exactly one gate state:
- Stationary { node, last_confirmed_tick, registered plan ID or none, next step index };
- InTransit { grant_id, plan_id, step_index, edge, intended interval, full locks, issued_at };
- Quarantined { last known state, retained locks, reason }.

Retired is absence plus a permanent owner-identity tombstone in the gate; require a fresh OwnerId for a new independent body. No grant token reuse, no idempotency based solely on timestamp. A registration requires verified current node occupancy and atomic lock acquisition. If live initial configuration is incompatible, return conflict and do not register; the operator must address the physical situation independently.

Use an explicit monotonic caller-supplied observed logical tick for gate operations. Reject regressions relative to the gate's last accepted observation tick; equal ticks allowed with externally serialized input order. Rejected operations do not change lock state, counters or observed clock. Caller must not reorder late sensor observations as current evidence. Include unique grant ID and plan ID in evidence, exact owner, edge and step index; validate all. Authentication, remote ordering and freshness assessment are outside the kernel.

### 11.3 Authorization

```rust
pub fn authorize_step(
    &mut self,
    owner: OwnerId,
    plan_id: PlanId,
    step_index: usize,
    now: Tick,
) -> Result<Grant, GateError>;
```

Require coordinator's current plan ID, verified next step, stationary at edge source, matching graph/domain, not quarantined, and strictly valid schedule: now == planned depart. A later departure must be replanned (strict v0.1 policy); early requests rejected. Check full effective edge demands against live locks, replacing this owner's stationary lock atomically. If conflict, no grant, no lock mutation, no grant ID consumed. Return witness sorted by resource/holders. If successful, move state to InTransit and assign a unique grant ID in the same atomic transition. The gate issues no transport command; caller must never send a command until grant is accepted. A grant may be delayed or not acted on by caller; locks still remain until valid reconciliation.

Gate uses coordinator's trusted registry, not user-supplied arbitrary plans. A standalone reservation block represents a planned constraint, not confirmation of real-world presence or clearance. For v0.1, physical external occupancies must be modeled as explicitly registered stationary owners with appropriate graph node demands, or handled by an independent prohibitive control layer; arbitrary live external occupancy injection is out of scope. A reservation commitment does not itself issue a grant. Physical motion outside the issued envelope invalidates assumptions and requires independent intervention.

### 11.4 Completion, delay and quarantine

```rust
pub fn confirm_arrival(&mut self, evidence: ArrivalEvidence)
    -> Result<(), GateError>;
pub fn quarantine(&mut self, owner: OwnerId, now: Tick, reason: FaultReason)
    -> Result<(), GateError>;
pub fn reconcile(&mut self, evidence: RecoveryEvidence)
    -> Result<(), GateError>;
```

Arrival requires exact matching active grant, owner, plan, step, destination and trustworthy assertion that the body is stationary inside destination footprint and every released resource is physically clear of that body (including payload). Require observed tick >= issued_at. Early arrival is permissible only as physical confirmation, not permission to start the next step before its schedule. Replace full edge locks with destination hold atomically; advance next step index. A repeated/stale arrival confirmation is rejected without releasing anything.

If arrival is late, locks remain until valid evidence. Subsequent grants still require exact scheduled departure; if missed, replan from confirmed station. Do not silently slip time or extend planned claims and call it a valid plan. Gate is allowed to hold an occupied resource beyond its planned interval and thereby block another owner's grant. Store deviations for diagnostics.

Health loss, command ambiguity or suspected envelope violation transitions to Quarantined, retaining all locks. It cannot retroactively represent a body observed outside the locked envelope: escalate as an unmodeled occupancy incident and require external safety intervention; do not claim the live invariant covers it. Quarantined owners obtain no new grants.

Recovery only with trusted explicit evidence that owner is stationary at an identified node and old resources are clear, or has left the modeled domain entirely. Recovery may identify a graph node not on the old plan; unlike ordinary plan replacement, this is an explicit reconciliation operation. Atomically replace/release locks, check new load and fence old plan/grant; recovery may require replacing a managed plan in the same coordinator operation or leaving owner at a managed stationary hold. If new lock demand conflicts, reject and retain prior locks; external operators must reconcile unsafe physical conditions. Clear evidence must not be inferred from TTL, missing telemetry, process shutdown or plan revocation.

### 11.5 Coupling, authority and restart

Implement a combined std-independent `ExecutionCoordinator` or private gated facade that owns both Coordinator and live gate; it must not expose a mutable bypass to either. Registration, retirement, recovery and plan replacement touching both sides MUST stage and validate both before modifying either. A replacement is allowed only for confirmed Stationary state (matching node and last accepted evidence tick; request start >= evidence tick and equal to declared planning tick; caller attests continued stationarity), not during InTransit/Quarantined. Old plan fenced as soon as replacement commits. Reset next step index to zero. A completed plan continues to hold goal; no automatic removal.

Gate operations that only affect live lock state have a separate checked gate revision. Plan commit validates current gate state at time of commitment, regardless of earlier snapshot; optionally require expected gate revision in a combined proposal. Require exact gate revision for combined proposals to rule out ABA/reordered evidence. Gate revision increments once per successful gate mutation. Failed operations leave both authorities unchanged.

The optional gate is process-local, not a distributed lease service. v0.1 has no crash-consistent persistence or failover. On process loss, orchestration must stop issuing new permissions and reconstruct all potentially occupied resources using trusted external evidence before resuming; never boot with an empty lock ledger and assume space is empty. A production integration needs durable command/grant fencing, recovery protocols and independent safety controls beyond this spec.

## 12. Error taxonomy

Use typed non-panicking Results for malformed or untrusted inputs. Avoid string parsing in applications. Exact enum nesting is negotiable, semantic categories mandatory.

| Category | Examples | Retry semantics |
|---|---|---|
| ModelError | UnknownResource, DuplicateId, InvalidInterval, UnitsExceedCapacity, InvalidGraph, InvalidRequest, LimitExceeded | Fix input |
| ArithmeticError | Overflow, IdExhausted, RevisionExhausted | Fix input/domain; no wrap |
| CommitError | WrongDomain, StaleRevision, UnknownClaim, DuplicateRemoval, CapacityConflict | Refresh/replan or fix |
| PlanOutcome | Found, NoPlanWithinHorizon, BudgetExhausted | Increase horizon/budget or change inputs |
| MultiOutcome | Found, InitialOccupancyConflict, NoBatchFoundWithOrders, BudgetExhausted | Change order/plan/model; no joint infeasibility claim |
| CoordinatorError | OwnerNotRegistered, InvalidStationaryEvidence, ManagedClaimViolation, InvalidPlan, WrongGraphVersion | Reconcile/fix |
| GateError | NotStationary, Quarantined, WrongPlan/Grant/Step, WrongTime, StaleObservation, LiveConflict | Reconcile, retry only at valid time |
| InternalInvariantViolation | Planner result fails verifier, state-index disagreement | Fail closed; defect |

Unknown enum variants in external input reject explicitly. Do not use assertions for ordinary user-facing validation. Arithmetic or internal issues are not NoPlan results. A rejected operation must not weaken reservations or execution locks.

## 13. Performance, resource limits and concurrency

### 13.1 Baseline data structures

Start with ordered maps for resources, owners and claim IDs; per-resource sorted boundary events; graph adjacency sorted by EdgeId; interval vectors; BinaryHeap with total ordering; sparse labels keyed by node and interval index. Snapshot may initially clone state. Optimize only against recorded workloads.

Required optimization after correctness:
- maintain resource-to-claim and owner-to-claim indices;
- grouped-event sweep for resource validation;
- safe-interval intersection by sorted two-pointer passes;
- lazy per-search caches for graph nodes/effective edges;
- avoid rebuilding whole ledger indices for unrelated resources;
- private draft overlays may share immutable base data.

With k resource demands and m total relevant claim boundaries, safe-window computation should be near O(m log m) plus interval intersection output size; no iteration proportional to maximum tick value. SIPP complexity relates to reachable node-safe-interval states and feasible successor scans, not horizon tick count. Do not promise worst-case low latency under adversarial fragmentation.

### 13.2 Concurrency

Pure planning operates on immutable snapshots. A host may parallelize independent scenarios or proposals. A single mutable authority serializes commits; Rust borrowing enforces exclusive mutable access in process. Application mutex/actor may serialize access; no lock is held during long off-thread searches. Exact revision checks reject stale proposals even if disjoint. No automatic optimistic merge, distributed transactions or thread-dependent results. Gate is also a single authority; combined operations serialize together.

### 13.3 Limits

Expose configurable finite limits for resources, nodes, edges, claims, demands per set, maximum intervals per cache and batch size. Default conservative values documented in code; proposed defaults: 100,000 resources, 100,000 nodes, 500,000 edges, 1,000,000 claims, 256 demands per set, 1,000,000 total cached intervals per search, 1,000 batch owners. These are input limits, not performance or memory guarantees. Budget must be explicitly supplied per query. Check integer conversions for 32-bit targets; reject malformed counts before costly allocation where feasible. CLI caps input bytes (default 32 MiB), with override explicit.

## 14. Exchange format and CLI

Feature serde supplies versioned wire DTOs and validated conversion into domain types. Use JSON fixture schema version 1. IDs, ticks, durations, revisions, limits and u128 loads are canonical unsigned decimal strings (no leading zeros except "0") to avoid JavaScript precision loss. Capacities/units u32 are JSON integers. Signed priority i64 is canonical decimal string. Forever is JSON null only in an interval end. Do not permit unknown fields in version 1. Arrays accepted in arbitrary order for catalogs/graphs/claims, canonical output sorted per normative rules.

Example standalone scenario (minimal; no external schemas needed):

```json
{
  "schema_version": 1,
  "domain": "1",
  "graph_version": "1",
  "resources": [
    {"id":"10","capacity":1},
    {"id":"20","capacity":1},
    {"id":"30","capacity":1}
  ],
  "nodes": [
    {"id":"1","hold":[{"resource":"10","units":1}]},
    {"id":"2","hold":[{"resource":"20","units":1}]}
  ],
  "edges": [
    {"id":"7","from":"1","to":"2","duration":"3",
     "transit":[{"resource":"30","units":1}]}
  ],
  "claims": [],
  "request": {
    "id":"1","owner":"1","start":"1","goal":"2",
    "start_at":"0","latest_arrival":"20",
    "allowed_nodes":null,"allowed_edges":null,
    "budget":{"queue_pops":"1000","successor_examinations":"10000",
              "boundary_examinations":"10000"}
  }
}
```

Claim DTO fields: owner, resource, units, start, end; fixture claims are initial standalone claims assigned canonical IDs in a single transaction if nonempty. The example produces revision 0 source token, arrival "4", step edge "7", depart "1", arrive "4". Exact output DTO shapes to be documented with tests; must include source token, sorted result claims, counters, result category and decision version. For batch scenarios extend the schema using a separately tagged scenario kind, with stationary owners, request array and orders, rather than guessing fields. Publish the exact DTO formats and examples in docs/model.md before claiming external API stability.

CLI commands:
- `interlock plan scenario.json`: validate and run single-agent scenario, emit JSON result;
- `interlock batch scenario.json`: validate, plan, verify and simulate atomic commit against an in-memory authority; emit receipt/result;
- `interlock replay trace.json`: apply ordered scenario operations and compare expected decisions;
- `interlock validate scenario.json`: validate inputs without search.

CLI exits 0 for Found or valid input/replay, 2 for modeled no-plan/conflict, 3 for budget exhaustion, 4 for invalid input or I/O, 5 for invariant/replay mismatch. Diagnostic text to stderr; structured result to stdout (including errors where inputs can be parsed); document command usage. No network services, UI or database in release requirements.

## 15. Normative conformance vectors

All vectors below use independent fresh domains with revision zero unless specified. Resource capacity defaults to 1; units default to 1; intervals are half-open; F = Forever. Use decimal integers in this notation. In JSON convert according to §14. Request owner is distinct from existing claim owners unless stated. All budgets sufficiently large unless explicitly bounded. Check both outcomes and unchanged state on rejected operations.

### 15.1 Ledger vectors

**L01 — adjacency and half-open boundary**

Resource 10 cap 1. Commit owner A=1 [0,5), owner B=2 [5,10) together. Success, revision 1. At t=4 load=1 by A; t=5 load=1 by B; t=10 load=0. No conflict. A third owner [4,6) conflicts first at [4,5), load 2, owners A and 3.

**L02 — owner-max, not sum**

Resource 10 cap 3. A [0,10) units 2; A [2,8) units 3; B [8,12) units 1. Success. Loads at t=1,2,7,8,9,10,12 are 2,3,3,3,3,1,0. Add C [1,9) units 1: first conflict [2,8), load 4, owners A:3 and C:1. State and counters unchanged. Remove A's units-3 claim; retry against current revision adding C: at [8,9) load 4 (A:2 B:1 C:1), still conflict.

**L03 — atomic replacement**

Resource 10 cap1. Commit A [0,10), receipt claim 1, revision1. Transaction at revision1 remove claim1, add B [0,10): success, receipt claim2, revision2. A stale revision1 transaction fails. Attempt removing claim2 and adding A [0,10), B [9,20): conflict [9,10); claim2 remains, revision2. Next valid replacement receives claim3 (failed transaction did not consume IDs).

**L04 — Forever and boundary at maximum tick**

Cap1, A [5,F). B [0,5) succeeds; B [5,6) fails. Safe intervals for distinct owner B demand1 in [0,F), with A alone, are [0,5). An interval [u64::MAX,F) is valid; [u64::MAX,u64::MAX) invalid. Check overlap and load at max tick. Finite movement ending beyond max tick is rejected, not wrapped.

**L05 — intersect safe sets and same-owner semantics**

Resource 10 cap2: A [2,5) units2, B [5,7) units1. Resource 20 cap1: C [4,6). D requests {10:1,20:1} in [0,10): safe windows [0,2), [6,10); duration2 earliest start0; duration3 earliest start6; duration5 none. For A on resource10 alone requesting 2 units, safe windows [0,5), [7,10) (its overlapping own claims merge by max). Empty demand set returns [0,10).

**L06 — deterministic conflict order**

Resources 10,20 cap1. Base A [3,9) on10 and [0,9) on20. Add B [4,6) on10 and [0,1) on20: witness resource10 [4,6), not earlier wall-time conflict on20. Reverse input order yields identical witness.

**L07 — snapshot isolation and invalid inputs**

Take snapshot revision0, commit valid claim to authority, snapshot still reports load0. Commit with wrong domain and otherwise equal revision fails. Duplicate removal, unknown claim, unknown resource, units exceeding capacity, empty transaction, malformed interval all fail with no mutation. Compare full canonical ledger dump and ID counters via next successful commit.

**L08 — input-order independence**

For a multiset of valid new claims (including exact duplicates), every permutation produces same canonical claims/IDs and receipt. Resource catalog permutation also yields identical output. Two exact duplicates receive consecutive IDs relative to canonical ordering.

### 15.2 Common graph fixture G

Resource 10 (A), 20 (B), 30 (C), 40 (AB corridor), 50 (BC corridor), 60 (AC corridor), each cap1. Nodes A=1, B=2, C=3 hold their respectively named resource. Edges:

| ID | Direction | Duration | Explicit transit |
|---|---|---:|---|
| 7 | A→B | 3 | 40 |
| 8 | B→A | 3 | 40 |
| 9 | B→C | 2 | 50 |
| 10 | C→B | 2 | 50 |
| 11 | A→C | 8 | 60 |

Effective edge resources include both endpoint holds. N=0, H=20 by default.

**P01 — earliest route**: A→C, empty ledger. Choose edges 7 (depart1 arrive4), 9 (depart5 arrive7). Arrival7 earlier than edge11 depart1 arrive9. Final C hold [7,F).

**P02 — wait for corridor**: A→B, external owner blocks 40 [0,6). Depart6 arrive9, hold A [0,6), effective edge [6,9), B terminal [9,F).

**P03 — endpoint blocking and later safe interval**: A→B, B resource20 blocked [5,10). An arrival4 into B's early interval is not terminal; with indefinite hold needed, choose depart10 arrive13. A route may explore other nodes but cannot do better. Restrict allowed edges to {7} for this vector.

**P04 — infeasible start**: A resource10 blocked [0,1), A→B. NoPlanWithinHorizon, not a plan starting at1.

**P05 — inaccessible goal**: A→C, allow only edges {7,8}; no plan. Allow only nodes {A,B} while goal C excluded: InvalidRequest.

**P06 — horizon**: A→B, allowed edge {7}, H=3: NoPlanWithinHorizon; H=4: Found arrival4, terminal hold [4,F). H is inclusive, not a terminal release.

**P07 — start==goal**: A→A with no claims: arrival0, zero moves, hold A [0,F). With A blocked [4,5) and allowed edges {7,8}, A→A can leave on edge7 depart1 arrive4, wait at B, return on edge8 depart5 arrive8. Arrival8, not 0. No edges allowed in second case: NoPlanWithinHorizon.

**P08 — tie-breaking**: Add parallel edge6 A→B duration3 with same transit as edge7. A→B, empty ledger, choose edge6, depart1 arrive4. Permuting nodes, edges and insertion order of initial claims must not change this result.

**P09 — sparse time**: Resource40 blocked [0,1000000000000), allowed edge {7}, H=1000000000003. Found depart1000000000000, arrive1000000000003. Boundary work must be independent of trillion-tick gap. With H one tick smaller: no plan.

**P10 — overflow boundary**: N=u64::MAX-5, H=u64::MAX-1, A→B edge7, depart MAX-4, arrive MAX-1, valid terminal hold. N=MAX-4, H=MAX-1: no feasible move by H. H=MAX: InvalidRequest. Direct duration addition overflow returns Overflow via time arithmetic API.

**P11 — work bounds**: empty graph G ledger, A→B, queue_pops=0, other budgets ample: BudgetExhausted with zero pops, no Found. Boundary budget=0 with nonempty demand: BudgetExhausted before first boundary examination. Exact limit tests at one less than the recorded deterministic work and equal to it. Equal limits reproduce result, one less exhausts if that operation is required. Zero successor budget can still return a valid start==goal when pop and boundary budgets suffice; a goal requiring movement exhausts.

**P12 — forged plan**: Start from P01 valid output. Independently mutate edge ID, departure equal to preceding arrival, arrival off by one, terminal goal, graph version, owner, request ID, deadline or source revision. Each relevant verifier/commit path rejects. Add a conflicting block via a valid commit after plan generation; stale token rejects without mutation. Fresh forged plan that traverses a blocked interval fails capacity validation.

**P13 — safe intervals and departure at a boundary**: A→B edge7, resource40 blocked [4,6), allowed edge {7}. Earliest [1,4) transit valid, arrival4. Change block to [3,6): earliest depart6, arrive9. Adjacent reservations are not conflicts.

### 15.3 Managed and multi-agent cases

**M01 — stationary registration and replacement**: Coordinator G. Register owner1 at A N=0; indefinite A hold. Register owner2 at C N=0; indefinite C hold. Plan owner1 A→B with edge7: private replacement succeeds and commits one revision, removes all old owner1 managed claims, installs hold/transit/terminal claims, preserves owner2. Attempt owner2 C→B with goal hold while owner1 holds B forever: no plan; owner2 remains registered at C.

**M02 — order-dependent incomplete planner**: Three nodes A,B,C; edges A→B and B→C, duration1, distinct endpoint and corridor resources. Initially owner1 at A, owner2 at B. Goals owner1→B, owner2→C. Order [1,2] fails because owner2 temporary B hold is indefinite. No authority mutation. Order [2,1] succeeds: owner2 depart1 arrive2; occupies B until 2; owner1 depart2 arrive3. One atomic batch commit. No conflict under half-open semantics.

**M03 — all-or-nothing**: On M02 request order [2,1], reserve C indefinitely by external owner before planning. Owner2 cannot reach terminal goal; batch fails with no removal of initial holds. In another instance choose order [2,1] feasible and inject a stale revision between proposal and commit: rejection leaves the updated authoritative state exactly as it was.

**M04 — initial occupancy conflict**: Existing plans, trusted declarations that two participants simultaneously start at capacity1 A. Temporary-hold overlay conflicts. Reject with InitialOccupancyConflict; don't treat it as a valid starting arrangement.

**M05 — no guarantee of swapping**: A and B cap1, bidirectional shared corridor, stationary at both nodes, request simultaneous exchange. Both prioritized orders fail. Return NoBatchFoundWithOrders; never declare general MAPF infeasibility (different graph models or passing locations may solve other instances).

**M06 — batch budget**: Use M02 first failed order then second valid order. With enough budget independently, result Found; bound total budget below total operations across attempts, result BudgetExhausted. No per-attempt reset of global counters.

**M07 — registry consistency**: Reject removal of managed claims via external block API. Stale replacement leaves old plan and claim IDs unchanged. Successful retirement removes managed claims and registry entry only with required trusted declaration. Rejected registration of an already registered owner leaves state untouched.

### 15.4 Execution gate cases

**E01 — late occupancy blocks a later valid reservation**: Four nodes A,B,C,D distinct resources, edges A→B and C→D duration2 both claim corridor X cap1. Owner1 at A, owner2 at C. Plan owner1 depart1 arrive3; owner2 depart3 arrive5; terminal holds different. Both planned claims compatible. Authorize owner1 at1. No arrival evidence by3. Owner2 authorization at3 returns LiveConflict on X; its stationary lock remains. At4 valid owner1 arrival releases X, retains B. Owner2 cannot use missed departure3 at4; replan from C at4, earliest departure5. Verify X did not expire automatically.

**E02 — stale grant and revision**: Authorize valid grant, confirm valid arrival, then replay identical confirmation; reject without changing locks or indexes. Wrong grant/plan/owner/destination/step rejected. After replacing stationary owner's plan, old plan ID cannot authorize. Combined proposal based on preceding gate revision rejected.

**E03 — quarantine**: During transit quarantine owner, retain source/corridor/destination locks. No authorization while quarantined. Incorrect or conflicting recovery evidence cannot release locks. Explicit stationary recovery with clearance evidence transitions to destination hold, fences old plan and grant; coordinator ledger and gate are updated atomically.

**E04 — unknown state and restart**: Simulate losing a report after granted transit. No time-based releases, even after horizon. A fresh process cannot claim the reconstructed physical domain empty; example/documentation requires external reconciliation before allowing live authorization. Test modeled reconstruction through explicit registrations/holds; do not claim crash recovery implemented.

**E05 — early arrival**: Owner1 departs at1 for duration3, reports stationary at destination at3 with matching clearance evidence; release transit lock and retain destination. Next scheduled departure5 cannot be issued at3 or4. At5 valid if live locks and current plan permit.

**E06 — deadlock diagnostics**: Build a synthetic diagnostic wait-for graph with A→B, B→A, C→B, D isolated. Report exactly one cyclic SCC [A,B], members sorted; no claim that C or D is deadlocked. Validate deterministic results under input permutation. For a live gate grant failure the witness includes all contributing distinct other owners; no SCC triggers automatic lock removal.

## 16. Test and verification strategy

### 16.1 Required suites

- Unit: interval endpoints, max tick, Forever, owner aggregation, sparse boundaries, canonical ordering, malformed data, checked arithmetic and counters.
- Ledger property tests: random small catalogs/claims; compare optimized sweep/load/safe intervals against brute reference at all event boundaries; assess transaction atomicity by full state equality on error; compare input permutations.
- SIPP differential: generate small directed multigraphs with positive durations, resource overlaps, capacities, same-owner claims, finite and indefinite blocks, restrictions and small horizons. Compare against independent time-expanded oracle for at least 10,000 seeded cases in extended CI; shrink/store every discovered regression.
- Plan verifier: independently mutate valid plans, arbitrary invalid plans, stale revisions and forged provenance; no unverifiable path commits.
- Batch: explicit priorities, temporary holds, mixed unreachable requests, order-dependent results, shared counter exhaustion, stale atomic commit; every successful batch satisfies full invariant L.
- Gate state-machine tests: enumerate short sequences of registration, commit, authorization, duplicate evidence, quarantine, late/early arrival, recovery and retirement. After every accepted transition independently recompute live load; on rejection compare full states including counters. Test lost/late evidence; never infer clearance.
- Fuzz: validated DTO conversion, interval and graph constructors, transactions, planner and replay. No panics from bounded malformed inputs. Exclude allocator/OS process termination from recoverability claims.
- Replay: canonical fixture results under permutations and repeated executions; store fixed fixture output and algorithm decision version. Tests on native Linux and another target (WASM where toolchain available).
- no_std: compile core without default features and with serde where supported; test on representative no_std target where feasible. Document target and allocation requirements.
- Concurrency integration: use two proposals from one snapshot; first commits, second stale; check registry and live gate atomicity under externally serialized authority.

### 16.2 Independent validation

Reference implementations must not reuse optimized event sweep, SIPP successor calculation or authoritative incremental index update. It is acceptable to reuse validated scalar types and graph construction; the purpose is to detect algorithmic mistakes rather than compare two wrappers around the same code. A second check of the committed ledger using full boundary enumeration runs during randomized tests. The CLI examples should validate results even in release mode.

### 16.3 CI and quality gates

At minimum:
```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace --all-features
cargo test -p interlock --no-default-features
cargo check -p interlock --no-default-features --features serde
cargo doc --workspace --all-features --no-deps
```
Also MSRV check, release-mode tests, selected WASM compilation and extended property tests. No unexplained lint suppression, disabled tests or known invariant violations at release. Maintain a documented seed and reproducible commands. If target unavailable in CI, disclose rather than claiming tested support.

## 17. Benchmarks and evaluation

Benchmark with release builds, report CPU/OS/compiler/target, features, seed, graph and claim sizes, time unit, input distribution, allocator, repetitions and budget. Separate model construction, snapshot, planning, verification, commit, gate and end-to-end measurements. Output machine-readable CSV/JSON; report p50/p95/p99 and max latency, throughput, success and budget-exhaustion rates, operations, memory/allocation data where measurable. No target is an existing result.

### 17.1 Workloads

1. **Ledger sweep:** 1k/10k/100k claims over 1/100/1k resources; both uniformly spaced and heavily overlapping same-owner claims, capacities1 and >1; adversarial boundary fragmentation. Measure validation + one-claim replacement and query.
2. **Sparse versus dense time:** hold claim count constant, scale horizon and tick gaps from 10³ to 10¹²; demonstrate no linear dependence on numeric horizon.
3. **Single-agent graph:** directed grids, branching warehouses, long corridors, one-way paths, high/low reservation density. Compare reference time-expanded search on small cases; larger cases compare unoptimized SIPP and indexed SIPP.
4. **Warehouse batch:** 20/100/500/1,000 owners over generated layouts, disjoint starting holds, valid terminal locations or explicit intermediate stopping nodes; vary congestion, corridor topology, priority orders and fleet density. Include intentionally unsolvable/blocked cases. Report batch success and cost jointly, not just fastest successful runs.
5. **Dynamic scenario:** repeated stationary replans, delayed arrivals and blocked corridors, deterministic virtual clock, measure completed missions/time, wait distributions, lock contention, deadlock candidates, plan/actual deviation, budget failures. No physical robot required.
6. **Adversarial:** narrow safe intervals, many parallel edges, high-degree nodes, all claims on one resource, huge time gaps, no terminal availability. Limits lead to typed errors or budget exhaustion, not unbounded tick loops.

A proposed initial target (non-release-blocking until reference hardware baselines exist): P99 local single-agent replan below 10 ms for a documented graph of up to 1,000 nodes, 4,000 edges and 10,000 claims with at most 50,000 successor examinations; publish actual success fraction and budget-exhaustion rate. Separately demonstrate 1,000 virtual owners in a generated scenario, not necessarily a single jointly solved batch. Neither target guarantees fleet throughput or hardware real-time response.

### 17.2 External benchmarks (informative)

Add adapters for common discrete MAPF grid datasets for comparative experiments only. Interlock's positive dwell, both-endpoint transit occupation and terminal occupancy model may differ from conventional grid MAPF assumptions; either match assumptions explicitly via a later compatible model or label results as non-equivalent. Do not compare raw solver latency while ignoring differing constraints and solution success.

## 18. Future extensions (not v0.1 requirements)

### Approved v0.2 temporal model contract

The v0.2 extension is additive. It may add temporal constraints alongside the
resource ledger, but it does not change resource capacity, max-per-owner load,
interval endpoint, edge-demand, or terminal-hold semantics. A hybrid operation
is approved only when both the resource authority and the additional model
certify the complete candidate occupancy set.

Model identities bind a domain, graph version, immutable profile and
configuration, and model implementation version. A model returns exact,
ordered, gap-free partitions for stationary windows and edge-departure windows.
Only `CertifiedClear` spans may be searched or committed. Conflict,
conservative block, undetermined, budget exhaustion, malformed output, and
internal errors remain distinct outcomes. A departure window is a set of
integer departure ticks; it is not an edge occupancy interval. Resource-safe
edge intervals are converted to departures whose full transit occupancy fits,
then intersected with certified model departures. Authority-backed queries
also receive the immutable published model occupancy view, excluding the
requesting owner's replaceable entries. Model implementations can use this
view to return partitions that avoid other owners' managed and external
occupancies. Complete candidate-view validation remains mandatory at commit.

Hybrid snapshots bind resource claims and additional model entries to one
revision. Commits rebuild canonical phases and validate the full candidate
model view before publication. External model occupancies retain explicit
provenance and cannot reuse a registered managed owner. Model-only occupancy
changes advance the shared revision without adding synthetic resource claims.
Live execution requires a separate live-model capability; stationary and
transit locks are retained until exact trusted evidence or explicit recovery
releases them. Scheduled time alone never releases a live lock.

The scripted model is a deterministic conformance implementation, not a
geometry engine. Model certification is only as complete as the model's
declared assumptions. These rules make no physical-safety, collision-freedom,
real-time, or distributed-authority claim. The Footprint bridge and continuous
geometry implementation remain outside Interlock core and are v0.3 work.

### Migration guidance

Existing resource-only callers continue to use `Graph::new`, `plan`,
`Coordinator`, and schema v1. They do not need a model or model budget. Hybrid
callers use the explicit hybrid graph builder when resource demands may be
empty, bind a temporal model identity, and use hybrid planning and authority
types. Hybrid wire data uses schema v2 and must be rejected by v1 readers;
unknown schema versions must never fall back to resource-only interpretation.
The v2 CLI replay envelope checks a scripted hybrid planning decision against
its recorded outcome, route, quality, and operation counters. Authority and
execution-gate replay remain outside the current v2 replay implementation.

Implement only after correctness and independent demand are established. Each extension requires a new normative model and fixtures.

- Offset occupancy profiles within an edge, route segments generated from upstream timed-trajectory envelopes, asymmetric temporal guard bands and vehicle-specific footprints.
- Multiple graph profiles per coordination domain, including per-agent durations and dynamic access constraints.
- Bounded-horizon coordination with explicit persistent terminal refuge and safe plan splicing at execution boundaries.
- Safe-interval A* with admissible heuristic; incremental replanning and invalidation on revision changes.
- Deterministic PIBT-style local priority inheritance/backtracking under clearly defined graph and vacancy assumptions.
- CBS for localized multi-agent conflicts with capacity- and resource-aware constraints; CCBS only after continuous collision model and solver semantics are specified. Classical MAPF completeness claims do not automatically transfer.
- Rolling horizon policies, congestion pricing, explicit fairness and starvation metrics, joint task scheduling; no silent priority preemption.
- Dynamic capacity schedules, conditional exclusivity, composite jobs, external resource locks and operational calendar integration.
- Durable event log/checkpoints, crash recovery with grant fencing, replicated authority (requires actual consensus and physical execution fencing), protocol adapters.
- Continuous geometric resource generation integration with clearpath and other tools. This library never assumes a centerline route is sufficient proof of clearance.

## 19. Implementation roadmap and release acceptance

### Stage 0 — scaffold and decisions

Create workspace, README, license files, CI, module structure and this unchanged baseline; record implementation decisions in docs/decisions.md. Define scalar types, errors, inputs, limits, test fixtures and deterministic decision version. Confirm no dependency on Swarm or robotics-specific types. Set up fmt/clippy/tests/no_std immediately.

### Stage 1 — reservation kernel

Deliver resource catalog, intervals, claim model, reference and optimized sweep, snapshots, query APIs, atomic transactions. Implement L01–L08, randomized differential checks and indexed data structures. No planner until ledger invariants hold. Publish standalone resource scheduling example.

**Exit gate:** all relevant tests pass; no transaction can leave partial changes; measured sparse-time behavior; no_std build.

### Stage 2 — graph, SIPP and verifier

Implement graph validation, demand expansion, access filters, safe interval caches, deterministic budgets, SIPP and independent plan verifier. Add time-expanded oracle, P01–P13 and generated differential checks. CLI plan/validate.

**Exit gate:** all fixtures, exact earliest arrival against oracle, deterministic outputs, valid terminal holds, no tick-by-tick production loops.

### Stage 3 — managed coordinator

Implement registered stationary holds, exact claim ownership, immutable coordinator snapshot, managed-plan replace/retire, plan IDs and revision checks. Include stationary evidence, external block API and registry/ledger atomicity. Add M01, M07 and stale/forged commit tests. Document current/future ledger vs historical audit distinction.

**Exit gate:** no bypass for managed claims; failed replacements preserve previous plans; evidence is explicitly trusted, not sensor verification.

### Stage 4 — prioritized multi-agent coordination

Implement private draft overlay, temporary holds, deterministic priority order, global counters, atomic batch, diagnostics, optional explicit alternative orders (implement for v0.1 full release unless a documented reason prevents it), M02–M06. CLI batch and replay. Warehouse scenario generator and benchmarks. No advanced MAPF algorithm necessary yet.

**Exit gate:** atomic all-or-nothing batches, incomplete search honestly reported, deterministic benchmark scenario replay, report the failure envelope of prioritized planning.

### Stage 5 — execution authorization

Implement gate state machine and combined authority, indefinite live locks, exact scheduled departure, confirmation, quarantine, recovery and diagnostics. E01–E06 and sequence-property tests. Document explicit trust/physical safety/restart boundary. Provide an in-memory delayed-agent example.

**Exit gate:** live lock never released on time alone, rejected operations do not alter locks, old grants fenced, both authorities updated atomically, no implied production safety claim.

### Stage 6 — hardening and publication

Complete extended CI, fuzzing, cross-platform tests, benchmark results, API docs, README quick start and integration cookbook. Add examples for capacity scheduling, warehouse traffic, delayed execution, and replay. Run clean build/test from repository checkout, verify publishable package (include license/docs), and produce an implementation report.

**Full v0.1 acceptance checklist:**
- [ ] All mandatory stages completed; deviations explicitly documented.
- [ ] Every listed normative vector exists as executable test or, where explicitly indicated, a documented integration procedure.
- [ ] No invariant failures in oracle comparisons and state-machine tests.
- [ ] All invalid/stale/exhausted paths leave authoritative state unchanged.
- [ ] Determinism across repeated runs and input permutations verified; platform scope disclosed.
- [ ] no_std + alloc supported, no first-party unsafe code, no hidden runtime dependencies.
- [ ] Benchmark results reproducible; targets distinguished from measured numbers.
- [ ] No claims of certified safety, physical collision freedom, real-time guarantees or globally optimal multi-agent solutions.
- [ ] User-facing README explains max-per-owner semantics, endpoint-conservative edges, mandatory positive dwell, persistent terminal holds and execution gates.
- [ ] Documentation includes typed errors, DTOs, algorithms, example traces, extension points and known limitations.
- [ ] No empty placeholder modules or unimplemented functions in mandatory code paths.

## 20. Handoff instructions for Codex

Treat this file as the source of truth. Read it in full before coding.

1. Inspect any existing repository state and preserve existing legitimate work. If starting from an empty repository, scaffold the proposed Cargo workspace.
2. Create a small staged implementation plan using §19; each stage must have its exit gate. Work incrementally; do not jump to a visualization or sophisticated MAPF solver before establishing the ledger and verifier.
3. Implement conformance vectors as executable tests early. Write independent reference/oracle code before optimizations. Keep fixtures and seeds in version control.
4. Make small coherent commits if the environment permits, with clear messages. Never commit generated build files, credentials or benchmark results presented without environment metadata.
5. If a specification ambiguity appears, prefer a conservative deterministic interpretation, write it in docs/decisions.md and add regression tests. If the ambiguity changes a core invariant or public semantics, stop that part, document alternatives and request review rather than silently choosing a weaker invariant.
6. Do not claim completion based on a demo. Run all available quality gates, record commands and outcomes, and distinguish implemented behavior from future work.
7. For every stage report files changed, tests run, unresolved risks, benchmark evidence and next stage. If a performance target is missed, retain correctness and report why.
8. Final handoff: working source, README, docs/model.md, integration guide, benchmark report, conformance fixtures, CI configuration and a summary of intentional deviations from this specification.

## Appendix A — integration walkthrough (informative)

Swarm can maintain a semantic map graph with resources such as aisles, intersections, docking bays and lifts. An upstream planner determines continuous geometric paths and time estimates; an occupancy compiler assigns resource demands conservatively. Interlock plans graph movement and commits reservations. An external operator/run loop dispatches commands only after the execution gate authorizes each step, then reconciles observed state before the next grant.

```text
Task scheduler -> select owner / goal
Map compiler -> graph / resource catalog
Interlock snapshot -> plan or batch -> verify -> atomic commit
Execution loop -> request grant -> send order -> confirm / quarantine
Simulator -> explicit clock / evidence -> replay records
```

For simulation, clocks and evidence originate in deterministic virtual-world state. For physical operation, the integration must additionally establish trustworthy evidence, local safety, complete modeled occupancy, durable authority/fencing, transport reliability and risk assessment.

## Appendix B — deliberate v0.1 tradeoffs

| Choice | Reason | Cost |
|---|---|---|
| Integer logical time | Exact boundaries, deterministic comparison | Conservative rounding required at integration |
| Shared named resources | General-purpose, no geometry dependency | Caller must conservatively compile conflicts |
| Max per owner/resource | No duplicate counting of one body | Separate owners required for additive bodies |
| Both endpoints locked during movement | Simple conservative edge semantics | Lower traffic throughput than phase-sensitive models |
| Minimum one-tick node dwell | Explicit arrival occupancy | Cannot model zero-dwell continuous pass-through |
| Indefinite goal hold | No disappearing agents | May reject feasible coordination with planned future departures |
| Exact revision commit | Simple atomic authority | Unrelated writes cause replanning |
| Prioritized planning | Fast deterministic baseline | Incomplete, no fairness or joint optimality guarantee |
| Stationary-only replacement | Avoid ambiguous mid-movement splicing | Delayed motion must reconcile before replanning |
| Separate live locks | Reservations never imply physical clearance | Requires evidence and can block scheduled grants |
| No persistence/consensus | Small auditable library | Host owns crash recovery and distributed fencing |

These are intentional starting design choices, not claims about existing Interlock implementations. Revisit them only through versioned specifications and conformance tests.

