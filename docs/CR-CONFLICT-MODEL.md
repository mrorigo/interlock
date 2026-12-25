# Interlock — Change request: extensible temporal conflict models

**Change ID:** IL-CR-001
**Status:** Approved implementation contract
**Approved:** 2026-12-26
**Date:** 2026-12-25
**Target:** Interlock v0.2 (abstraction); optional Footprint bridge v0.3
**Baseline:** Interlock SPEC.md v0.1.0-draft, dated 2026-12-25
**Companion:** Footprint SPEC.md v0.1.0-draft
**Implementation plan:** [`CONFLICT_MODEL_PLAN.md`](CONFLICT_MODEL_PLAN.md)

## 1. Executive summary

Introduce a generic, deterministic temporal-constraint extension to Interlock that permits hybrid resource-based and geometric scheduling. Preserve the existing weighted resource reservation ledger and resource-only planner exactly. Introduce a model for additional constraints whose occupancies can be compiled from fixed node holds and relative-time movement templates, checked against immutable snapshots, and used to calculate safe stationary intervals and safe **departure** windows.

The first external implementation will use Footprint, an independent certified continuous spatiotemporal geometry library. Interlock MUST NOT depend on Footprint, any geometry crate, clearpath, Tempo or Swarm. Use a separate adapter crate when both implementations are ready.

A pairwise collision predicate is insufficient: capacity constraints may involve three or more consumers, and a time-shifted trajectory may collide at one departure but not another. Furthermore, geometry-backed execution authorization must retain spatial occupancy independently of a nominal schedule. This change addresses all three concerns.

### 1.1 Objective

Enable the following invariant for every committed hybrid plan set:

```text
ResourceFeasible(all resource claims)
AND
AdditionalModelCertified(all modeled occupancies)
```

For an enabled execution gate:

```text
LiveResourceFeasible(all live resource locks)
AND
AdditionalLiveModelCertified(all retained live envelopes)
```

These invariants relate only to the declared models. They do not establish physical safety, safety certification, braking ability or completeness of geometry.

### 1.2 Non-goals

- Replacing the resource ledger with pairwise conflict checks.
- Rewriting the v0.1 SIPP algorithm or changing resource-only golden fixtures.
- Supporting arbitrary state-dependent or time-dependent path generation, mid-edge splicing, acceleration-constrained search, CBS/CCBS, continuous departure times, or online robot motion control.
- Embedding a geometry engine or exposing mutable plugin access to authority state.
- Distributed transactions, crash recovery or safety certification.
- Automatically allowing a geometric model to release an exclusive named resource, reinterpret capacity or permit a previously forbidden resource overlap.

## 2. Baseline contract that MUST remain intact

The baseline specifies:

- integer Tick(u64), positive durations, half-open resource claims [s,e), explicit End::Forever;
- maximum same-owner demand per resource, summed across distinct owners, checked against immutable capacity;
- revisioned immutable snapshots, atomic strict-revision commits and deterministic conflict witnesses;
- fixed-duration directed graph edges with max-union of transit, source hold and destination hold demands for the entire movement;
- one-tick minimum dwell at nodes and indefinite terminal holds;
- SIPP over maximal node safe intervals with earliest arrival and stable tie-breaking;
- managed owner registration, stationary-only replacement, atomic prioritized batches;
- separate live locks retained until explicit trustworthy clearance evidence;
- deterministic counters, no_std + alloc, safe Rust and reproducible tests.

The baseline resource types, ledger, APIs, serialization, decision version and fixture results remain supported. No resource-only caller must construct a model, provide a new budget, accept stricter geometric boundary semantics or change source code. If implementation is still underway, land the baseline and its conformance tests first; this change is additive.

Existing resource load invariants and conflict precedence remain authoritative. If both resource and additional-model violations exist, report the baseline resource conflict first; do not run the additional component where baseline validation already fails.

## 3. Architecture

```text
Interlock core
  Ledger / Snapshot                      [unchanged]
  resource-only planner                  [unchanged public contract]
  hybrid facade
    managed plan registry + model view   [one combined revision]
    SIPP with additional windows
    full candidate validator
    hybrid execution gate
  temporal model traits                  [no geometry types]

Separate integration crate (future)
  interlock-footprint
    immutable graph/shape/motion profiles
    Footprint scene compilation
    stationary safe-cell windows
    departure-window certificates
    untimed live-envelope compatibility
```

The abstraction is an **additional constraint model**, not an alternative implementation of the resource ledger. An empty extension is conceptually the identity model (all additional checks clear) but the original resource API remains the reference path.

Recommend static generics over a concrete model type M, not a dynamic plugin registry. Keep the existing public Coordinator name/type intact; introduce HybridCoordinator<M>, HybridSnapshot<M>, HybridExecutionCoordinator<M> and pure hybrid planner. Internally share baseline code where doing so does not change semantics or deterministic accounting. Optional model feature MAY be enabled by default if dependency-free; no mandatory new external dependency.

## 4. Allowed extension model

### 4.1 Assumptions required by SIPP

The model may constrain extra occupancies of a single candidate relative to a fixed immutable view of other occupancies. All of these MUST hold:

1. Each node represents a fixed stationary occupancy template for an owner/profile, independent of arrival time and incoming edge.
2. Each edge represents a fixed relative-time motion template and fixed duration; choosing departure d shifts the whole template, without modifying shape, path, orientation or duration.
3. Node waiting is stationary; any continuous wait through a certified safe interval is admissible under the additional model.
4. Occupancy of a plan is entirely determined by its canonical phase list, profile and graph; no hidden global history, time-dependent dynamics or path-specific state.
5. The model's stationary-safe and departure-safe queries are sound against that exact view. A safe move plus safe node holds must suffice for additional feasibility of a candidate plan against the view.
6. Inserting a complete validated plan into a draft updates the view for subsequent agents. Model queries cannot depend on uncommitted mutable external state.
7. For v0.2 extra constraints are monotone under removal of other owners' occupancies; removal cannot create a modeled collision. Nonmonotone policies (e.g. minimum concurrent occupancy, charging dependencies or joint dynamics) are not supported by this SIPP extension.
8. The model's complete-set validation still checks the entire tentative model state. Planner query success is not a commit certificate for arbitrary modified inputs.

If a future application requires velocity-dependent node state or arrival-dependent outgoing geometry, the state space must expand; do not shoehorn it into this trait. Multiple geometric profiles for one graph allowed through explicit immutable owner→profile mapping, but all edge durations remain fixed per graph in this release. A valid profile must supply node/edge templates for all allowed graph entries. Unsupported or missing templates reject; never default to empty geometry.

Resource-only node/edge demands remain mandatory for original graph constructors. For a first hybrid proof of concept use the same graph with named resources. To admit genuine geometry-only routes, provide a separate hybrid graph builder explicitly permitting empty resource demands for nodes/effective edges where the additional model validates nonempty occupancy. No implicit empty-demand opt-in. Edge duration, endpoints, access filters and dwell still apply. The generic Ledger still rejects empty transactions; see §6.2 for coordinator-level mutation. A hybrid domain may have an empty resource catalog; no change to resource-only graph validation.

### 4.2 Profiles and ownership

Define immutable ModelIdentity (implementation kind, decision version, validated configuration identity), ModelVersion/ProfileVersion and profile IDs, bound to domain, graph version, coordinate/time-scale configuration and exact immutable model content. A caller-supplied ID alone cannot establish that two different profile definitions match. Keep immutable model data in an Arc where available or other owned immutable reference; compare exact identity/state association or canonical equality. Any hash optimization must handle collision or use trusted authority-managed generation identity, not treat arbitrary external hash equality as proof.

Model profile binds fixed node poses/shape and edge-relative motion; the model validates continuity of source and destination templates at boundaries. With Footprint, the same body/profile is used along an edge and its node holds; accepted endpoint footprint/pose equivalence must be explicit. The bridge validates shape and coordinate conventions, exact duration in ticks and motion continuity. Changing profile or geometry is a new domain/generation in initial hybrid release; no live profile mutation.

One OwnerId remains one independently coordinated body. Hybrid managed occupancies for an owner are contiguous plan phases, not independent colliding bodies. The adapter may ignore self-intersection between its own adjacent phases (closed boundaries), but must not accidentally omit an unrelated body with same ID. Reject a standalone extra occupancy using a registered managed owner ID; external blocks/obstacles use distinct identities, and duplicate identities are validated. A model may group multiple obstacle pieces under one owner only if their full union is represented. In pure hybrid planning, reject a view containing pre-existing occupancies for the candidate owner unless they have been explicitly excluded as part of a validated replacement draft; do not silently ignore unrelated geometry on the basis of equal OwnerId. Raw additional occupancy injection must go through a validated transaction; do not expose mutable scene/index handles.

## 5. Trait and data contracts

The following is conceptual Rust. Exact lifetimes, generics and trait method grouping are implementer choices. The behavior and separation of responsibilities are normative.

```rust
pub trait TemporalConstraintModel {
    type Profile;
    type Template;
    type Occupancy;
    type View;
    type Witness;
    type Error;

    fn identity(&self) -> ModelIdentity;

    // Fixed templates supplied by validated immutable profile.
    fn validate_profile(&self, graph: &Graph, profile: &Self::Profile)
        -> Result<(), Self::Error>;
    fn node_template(&self, profile: &Self::Profile, node: NodeId)
        -> Result<Self::Template, Self::Error>;
    fn edge_template(&self, profile: &Self::Profile, edge: EdgeId)
        -> Result<Self::Template, Self::Error>;

    // Phase -> immutable time-bound occupancy; Forever allowed for holds.
    fn compile_phase(&self, template: &Self::Template, phase: Phase)
        -> Result<Self::Occupancy, Self::Error>;

    // Fully constructed candidate from exact previous entries minus removals
    // plus new entries. View is immutable and cannot mutate authority.
    fn build_view(&self, entries: &[ModelEntry<Self::Occupancy>],
                  budget: &mut ModelBudget)
        -> Result<Self::View, Self::Error>;

    fn validate_view(&self, view: &Self::View, budget: &mut ModelBudget)
        -> Result<ModelValidation<Self::Witness>, Self::Error>;

    fn stationary_windows(
        &self, view: &Self::View, owner: OwnerId,
        template: &Self::Template, query: Interval,
        budget: &mut ModelBudget,
    ) -> Result<WindowPartition<Self::Witness>, Self::Error>;

    fn departure_windows(
        &self, view: &Self::View, owner: OwnerId,
        template: &Self::Template, duration: DurationTicks,
        starts: TickRange, budget: &mut ModelBudget,
    ) -> Result<DeparturePartition<Self::Witness>, Self::Error>;
}
```

`Phase` carries role (hold/move/terminal), owner, canonical phase index, node or edge ID, start and end. The additional-model occupancy mapping for a phase may differ from the resource interval interpretation (e.g. continuous closed time). It must document this and enforce boundary semantics. Terminal hold MUST represent indefinite stationary occupancy; a model without support for this cannot participate in managed planning.

ModelEntry binds a coordinator-issued stable entry key (plan/hold/external identity and phase), owner and immutable occupancy payload. Canonical order by owner, provenance, phase index and stable entry key; draft entries have deterministic provisional identity and never consume authoritative IDs. The view and its caches borrow or own immutable data; no side effects on the authoritative ledger. Build_view may be optimized incrementally, but the abstract result is always the exact full candidate set.

Validation results:
- Certified: all constraints proved compatible under model.
- Conflict(witness): established modeled conflict.
- Undetermined(reason, affected range/pair if available): insufficient proof, including numeric limits and work limits.
- Error: malformed/unsupported model, invalid identity or internal fault.

A conservative additional model may rule out occupancy on the basis of proved envelope overlap rather than witnessed body contact. Label this separately as ConservativeBlock if supported; it is a modeled prohibition, not proof of actual body collision. Never authorize a result classified other than Certified.

### 5.1 Window partitions

`stationary_windows` returns sorted disjoint complete partition of integer tick cells of query, with finite half-open intervals or explicit Forever, each CertifiedClear, Conflict/ConservativeBlock or Undetermined. A certified [s,e) guarantees continuous stationary occupancy throughout [s,e] for finite e in the Footprint adapter; generic contract guarantees wait/dwell across adjacent safe cells and every required phase boundary. A certified Forever component guarantees indefinite compatibility, not just till H. Unknown tails must remain unknown.

`departure_windows` returns complete partition of finite integer start-instant range [lo,hi) using same statuses. A certified start means the complete shifted edge occupancy is admissible against the view. A range of starts is not an interval of occupied time. A model with only point collision queries can implement bounded exhaustive singleton fallback for development, but production Footprint bridge MUST use interval certification for sparse large ranges. Unsupported / budget-limited starts explicitly unknown; no silent drop.

The distinction between sound and complete results is essential. A partition can be sound while leaving unknowns. Each typed model error MUST expose a stable category so host distinguishes invalid configuration, numeric or work exhaustion, and internal defects; a build_view failure cannot be treated as an empty view. When model is exact for a query, it may certify every span clear or prohibited. Every budget-limited or conservative incompleteness status must propagate to the planner result. A model may supply an optional completeness declaration only with documented proof obligations; no promise of general geometric completeness.

Partition structure is independently checked by core: exact bounds, sorted nonempty contiguous spans, no gaps/overlaps, merge adjacent compatible classes, Forever only at final unbounded span. Reject malformed partitions as model contract violation. Structural verification cannot prove a third-party geometry predicate mathematically correct; model implementation and version are part of trusted computation.

### 5.2 Model work budgets

Resource-only SearchBudget unchanged. HybridSearchBudget adds a deterministic model-budget vector with stable counter names/units/version (e.g. scene candidate visits, numeric operations, part predicates, cells/slabs). Prefer typed common counters plus model-defined but schema-versioned bounded fields. Model budgets must be passed explicitly for build_view, search and commit/gate validation; no unlimited fallback hidden in commit.

The host passes mutable budget scoped to operation. A batch sums all model work across draft builds, attempts and searches. Cache hits documented and deterministic; unknown cells are retained, not later silently recalculated with implicit budget. Counter exhaustion returned distinctly; may retain valid certified windows for partial advisory queries, but a failed authoritative verification cannot publish. No wall-time dependence. Bound model input sizes and cache storage independently of work limits. Exact accounting for adapter calls is part of the model decision version; commit and live budgets are separate caller inputs from planning budgets.

## 6. Atomic hybrid authority

### 6.1 Snapshot and proposal

HybridSnapshot includes the existing resource snapshot, immutable exact model entries/view, registry, graph/model/profile versions and shared authoritative token. Proposals bind all of those identities and same base DomainId + Revision. Do not rely on separate independently updated resource and model revision numbers. View cache keys include exact snapshot/draft generation, profile, owner, query bounds, model/config version and budget policy; never reuse stale draft intervals.

Managed plan compilation produces resource claims from baseline canonical phases and additional entries from the same phases. Canonical route/request is the source of truth. User-provided cached entries, claims, certificates and views are not trusted as committed state. Commit reconstructs and validates phase coverage, identities, access, times, dwell, terminal occupancy and every required model template.

### 6.2 Commit transaction

Single mutation point under exclusive authority:
1. Check domain/revision, graph/model/profile identities and baseline inputs/evidence.
2. Compile exact replacements; stage IDs, registry, resource removals/additions and model removals/additions. Remove only exact authoritative managed entries for affected owners. External blocks remain unless explicitly targeted.
3. Build resource tentative state and validate baseline capacity; if violation, reject with original witness.
4. Build immutable proposed additional view and verify complete candidate compatibility, including interactions among all newly proposed plans and retained occupancies. An optimization validating only affected pairs requires a proof that unaffected prior states are valid under unchanged model identity.
5. If any additional result conflict, conservative prohibition, unknown, model error or exhausted validation budget: reject. No partial addition, registry change, ID consumption, index update visible to snapshots or revision bump.
6. Stage live checks when operation touches live state (§9).
7. Publish the entire combined state and receipt atomically; increment authoritative revision exactly once.

For geometry-only operations that change logical registry/model entries but have zero resource claim additions/removals, coordinator must still advance the unified revision. Provide internal staged ledger revision-only mutation tied to successful nonempty hybrid transaction; original public Ledger::try_commit continues rejecting empty transactions. Old resource snapshot token must be stale after any hybrid logical change. No synthetic artificial resource or fake claim solely to bump revision. Reject completely empty hybrid mutation.

Do not sequentially commit resource ledger then call model validator and attempt compensation. Stage all allocations/checked counters needed for publication first. On ordinary errors no change in either state. OOM/process failure outside in-process atomicity guarantees, as baseline.

Managed provenance fencing applies to both claim families. Hybrid facade never exposes mutable access to underlying Ledger or model authority. Pure resource blocks remain allowed and can intentionally forbid movement independently of geometry. External additional-model occupancies use validated explicit owner/block and a lifecycle operation, no inferred time expiry for live locks.

### 6.3 Registration, retirement and replacement

All existing stationary evidence checks preserved. Registration creates indefinite node resource hold (if used) and additional stationary occupancy for both planning and, when enabled, live gate. Removing or replacing an old plan removes all its additional entries in the same staged operation, including historical portions, consistent with baseline current/future ledger. Do not implicitly erase external occupancies. Explicit retirement requires trusted evidence that body has left domain; no automatic removal at arrival or horizon. Recovery to a node outside previous plan is only allowed via explicit baseline reconciliation.

For a geometry-only owner require nonempty additional hold; no agent may have both empty resource and absent additional occupancy. Model must ensure edge endpoints and whole traversals represented. For an identity extension, retain baseline nonempty resource obligations.

## 7. Hybrid SIPP

### 7.1 Safe node intervals

For owner/profile node n, obtain baseline per-resource safe intervals over [N,Forever) (empty resource demand means entire query). Obtain model's stationary-safe partition for same immutable view and bounds. Intersect baseline safe intervals with CertifiedClear components of model windows. Merge adjacent certified cells only under model's composability contract. Never merge across an unknown or prohibited cell. Preserve exact Forever.

These are certified stationary intervals, possibly stricter than physically feasible. State remains (node, interval), label earliest reachable arrival. Initial [N,N+1) must lie in certified stationary interval; cannot spawn later. Goal succeeds only in certified interval ending Forever. Finite goal interval can be traversed but cannot be terminal.

### 7.2 Edge departure windows

For fixed duration l, compute baseline effective edge resource windows E=[es,ee). Translate each to permissible integer departures:

```text
d >= es
d + l <= ee (if finite)
d + l <= H
```

Do not confuse edge safe occupancy windows with valid departure instants; e.g. [5,10) resource interval with duration3 permits d=5,6,7, hence [5,8) departure range. All checked arithmetic. Query model departure partition on canonical full finite candidate start range [N,H-l+1) if H>=l and N<=H-l; else empty. H<MAX in baseline ensures exclusive upper representable. Independent model may return narrower certified starts due to geometry. Intersect the two departure sets, using only CertifiedClear spans. Cache by edge/profile/view/request bounds, not mutable current arrival; this fixes partition semantics across states.

For arrival a in source certified interval I, candidate destination interval J=[js,je), choose earliest d from intersected departure ranges satisfying:

```text
d >= a + 1
d <= I.end (if finite; edge model covers departure boundary)
b = d + l <= H
b >= js
[b,b+1) within J
```

Resource edge includes source/destination holds exactly as baseline; additional geometric trajectory instead must match correct endpoint pose and cover full motion. Additional stationary query includes the departure boundary even when d equals finite I.end, by its tick-cell coverage contract. If a geometric boundary at departure is prohibited, neither certified wait nor certified edge can prove it. Do not introduce +epsilon/-epsilon. Use integer span arithmetic, no per-tick scanning in main planner.

Same deterministic Dijkstra queue, tie ordering (arrival, node, interval bounds, insertion sequence), edge and destination interval order. Earliest arrival dominates later arrival **within the same certified interval** because waiting between the two is certified and edge template depends only on departure. This proof fails for incoming-edge-dependent geometry, velocity states or dynamically changing view; excluded in §4.

### 7.3 Outcomes and completeness

Keep PlanOutcome semantics for resource-only planner.

HybridPlanOutcome includes:
- FoundCertified { plan, stats, quality }: plan independently validated against exact draft, with additional proof. Quality distinguishes EarliestInExactModel (all required queries complete/exact and no conservative shortcut) from EarliestInCertifiedWindows (conservative partitions). Never present as globally earliest feasible physical route.
- NoPlanWithinHorizon: only when all relevant possible alternatives were examined and the model documents complete exact windows and exact conflict classification for this query. ConservativeBlock may establish infeasibility in a separately defined conservative model, not actual geometry.
- NoCertifiedPlanWithinHorizon: search exhausted certified graph but unresolved/conservative windows prevent completeness claim. Report unknown reasons and ranges.
- BudgetExhausted: core or model budget prevented completion; distinguish a valid certified plan already found from an optimization search truncated before proof of best certified arrival. For initial release, if any work budget exhausts before a successful independently verified result, return BudgetExhausted rather than committing.
- InvalidModel / InternalInvariantViolation errors.

Even if some certified route is found despite refinement-limited or numeric-limit unknown alternatives (not budget exhausted), it may be committed after full independent validation; quality EarliestInCertifiedWindows only. Geometric tangency/insufficient evidence is not silently reported as impossible. Report counts and total spans per status separately. Exact identity model must produce original resource paths and objective; no change to default decision version.

### 7.4 Independent verification

Reconstruct phase list and compare canonical request/graph/model identity; compile resource and additional occupancies independent of search windows. Verify complete view with all entries. A found plan failing structural checks or yielding a previously excluded conflict is internal invariant failure; a final validation budget/refinement limit is unverified, not commit success. Do not assume a cached departure partition is a complete-set proof for a modified draft. Verification may use model's exact proof checker with same model/query identity; not unchecked cache data.

## 8. Prioritized multi-agent planning

Reuse baseline order: descending priority, ascending owner and request IDs. Initial private draft removes all participating old managed claims and occupancies, installs all temporary indefinite stationary holds in both models, validates entire draft. If temporary holds conflict with retained future occupancies, return InitialOccupancyConflict (conservative draft failure, not necessarily invalid instantaneous physical arrangement). For each owner remove only its own temporary hold, run hybrid SIPP, install verified full plan in draft. All later requests see all earlier plans and unplanned holds. No partial authoritative commit.

Bounded caller-supplied alternative orders reuse the exact original base and aggregate both budget families. Final batch commit verifies all staged claims, all model entries and gate requirements atomically. No global MAPF completeness, optimization/fairness guarantee. Additional geometric conflicts include witness/prohibited spans and owner IDs, not fabricated ResourceIds. Priorities never override hard constraints.

## 9. Hybrid execution gate

### 9.1 Separate model interface

Some scheduling-only models cannot supply robust live locks; such models may run in pure simulation/planning mode but MUST NOT be used with an enabled execution gate. Introduce a separate extension capability.

```rust
pub trait LiveConstraintModel: TemporalConstraintModel {
    type LiveOccupancy;
    type LiveView;
    type LiveWitness;
    // Derived from validated stationary template or entire authorized edge
    // (with integration-supplied conservative stop/deviation coverage).
    fn stationary_lock(/* immutable profile/node */) -> Result<Self::LiveOccupancy, Self::Error>;
    fn transit_lock(/* immutable profile/edge/envelope config */) -> Result<Self::LiveOccupancy, Self::Error>;
    fn validate_live(/* full candidate live entries, explicit budget */)
        -> Result<ModelValidation<Self::LiveWitness>, Self::Error>;
}
```

No scheduled timestamps in compatibility of retained live envelopes. Known external stationary obstacles must be represented in live state, or an independently enforced external prohibitive safety layer; pure planned external occupancies do not establish live absence/clearance. Model locks cannot be time leases. Model must bind live envelope to exact profile/edge, source/destination and assumptions. A caller-supplied stopping envelope may only enlarge occupancy, never replace required conservative swept coverage with a smaller bound. If complete coverage cannot be established, no grant.

### 9.2 Footprint mapping

At registration reserve body footprint at confirmed node pose (conservative untimed boxes). An edge grant reserves complete **untimed swept spatial envelope** of the whole authorized movement, source/destination and integration-supplied stopping/tracking uncertainty bounds. To allow simultaneous grants, every box of the candidate envelope must be strictly disjoint from every box in each other owner's active envelope. Closed touch counts blocked. AABB overlap is conservative envelope conflict, not proof actual body collision. No removal based on nominal time alignment.

A future tighter geometric envelope/lock compatibility proof is possible, but continuous timed noncollision alone is insufficient for asynchronous authorization. This deliberately sacrifices some throughput if two planned trajectories share space at different times.

### 9.3 Atomic authorization/lifecycle

Combined authority retains baseline exact departure time, plan/grant fencing, monotonic evidence tick and gate revision. On authorize_step:
- require current verified plan, correct next edge, stationary source, exact scheduled depart, valid model identity;
- stage replacement of owner's stationary resource and model locks with entire transit locks;
- check resource load and model live compatibility against all other retained locks;
- if unknown/conflict/error, reject atomically, don't consume GrantId or change revisions/locks;
- otherwise issue one grant, record both families of locks, publish together.

Arrival confirmation requires exact grant/plan/owner/step/destination identity and trusted evidence of stationarity and clearance of every released envelope/resource. Replace both lock families atomically with stationary locks, advance step. Early arrival doesn't authorize early departure; late arrival retains envelope until confirmation. Quarantine retains both families; recovery explicitly fences old grants, obtains trusted evidence and checks both candidate states. No automatic release on missing telemetry, timeout, plan revocation, restart, or unexpected deviation. A report outside existing envelope is an unmodeled occupancy incident requiring independent intervention; cannot be retrospectively made safe by synthetically expanding a conflicting lock.

HybridExecutionCoordinator owns whole hybrid planned authority and live state. Any operation touching both stages and validates both before publication. Combined proposals carry expected planned and gate revisions. Model-view identity is unchanged until commit. No mutable bypass.

The live model is process-local and assumes all authorized agents abide by bounds and trusted evidence. On process loss stop new permissions and reconstruct all potential live occupancy before resuming; no crash-consistency or remote fencing in this change.

## 10. Footprint bridge contract (separate crate, target v0.3)

Do not add this dependency to Interlock itself. Use Footprint public types via adapter:
- Node template: stationary Footprint shape and exact pose; profile has fixed shape and uncertainty parameters.
- Edge template: Footprint finite motion [0,L], duration exactly edge duration in ticks, source/destination matching node poses, fixed body, no discontinuity.
- Compile phase: shift finite motion to absolute depart; stationary hold uses closed [start,end] or [start,Forever). Resource claims remain half-open.
- Build view: canonical scene of immutable occupancies, preserve owner/phase IDs. If adjacent closed phases from same owner share endpoints, don't count self collision; distinct owners checked even at exact simultaneous boundary.
- Stationary windows: Footprint closed [k,k+1] certification, finite prefix and indefinite tail proof. Unknown tail not terminal.
- Departure windows: Footprint integer starts, continuous collision time. Map CertifiedClear, CertifiedConflict and Indeterminate without losing status.
- Validate_view: all distinct-owner overlapping active phases, exact scene broad-phase candidate enumeration, continuous proof. Conservative/unknown cannot pass commit.
- Live: Footprint complete swept boxes/envelope disjointness with supplied conservative additions, no time expiry. Gate authorization requires complete proof of modeled spatial disjointness regardless of scheduling.

Time units and frame validated; Footprint exact rational tick durations represent Interlock integers without rounding. Adapter MUST NOT replace continuous geometry with collision samples, infer collision from mere swept overlap in planned queries, or incorrectly treat boundary touching as harmless. No conversion of arbitrary cubic centerline to time-parametrized motion without validated interpolation/error contract.

Diagnostics map geometric conflicts to owner/profile/phase IDs and rational witness time or conservative interval. Do not round rational witness into a claim of exact integer conflict time; if integer blocking interval needed, use outward conservative conversion documented separately. Unknown vs witnessed contact preserved.

## 11. Diagnostics, versioning and wire formats

Preserve baseline resource conflict struct. Hybrid diagnostic union: ResourceConflict(original), ModelConflict { model ID, owner/entry identities, typed witness }, ConservativeBlock, ModelUndetermined, ModelError, LiveModelConflict. Resource violation precedence baseline; model ties stable by owner/phase/interval and model's canonical witness rules. Live wait-for diagnostics combine named resource blockers and additional-model envelope blockers where supplied; cyclic SCCs are deadlock candidates only.

Decision records include graph/model/profile identity, model decision version, exact validated inputs or stable bound references, resource and model budget limits/counters, classified spans (optional bounded diagnostics), outcome quality and proof validation status. Record no wall-time or hash-map iteration. Model adapter must provide semantic canonical replay data under feature serde; no opaque serialized pointer identity. Existing schema v1 and original resource-only decision records unchanged. Use separate tagged hybrid schema v2 with versioned model-specific payloads and validated conversion. Unsupported version rejected; no fallback to resource-only mode when additional model fails to deserialize.

## 12. Conformance vectors and acceptance tests

All existing v0.1 tests MUST continue passing, including owner-max capacity, revision isolation, deterministic SIPP, atomic batches, late grants and no time expiry.

### 12.1 Core abstraction fixtures (no Footprint needed)

Implement a deterministic small test model `ScriptedTemporalModel` with predeclared node-safe partitions and shifted edge restrictions against an immutable set of entries. It must not be a production stub. Fixture model can compute exact additional feasibility via independent small tick/cell semantics.

**A01 identity:** run all baseline planning/transaction fixtures through identity adapter where applicable; identical plan choices/resource claims and baseline diagnostics. Baseline direct API outputs bit/semantic identical (decision version unchanged).

**A02 capacity cannot be reduced to pairs:** resource cap2, three distinct owners unit1 overlap; model certifies all extra constraints. Pairwise resource load fits but total3 violates capacity. Commit rejects baseline capacity witness, no extra-model bypass.

**A03 departure alternative:** no resource blockage, A→B duration3, N=0, H=20. Model node windows all Forever, departure starts [1,4) prohibited, [4,18) certified. Earliest depart4 arrival7, not first time edge occupancy is free. Query partition must cover full [0,18) including d0 (minimum dwell independently rejects d0). Test resource safe E=[5,10) translates to d=5,6,7 before intersecting model windows.

**A04 waiting and terminal:** node B stationary model permits [0,5), [10,Forever), edge duration3, departures all certified. A→B with N=0 cannot finish at early arrival4; choose departure7 arrival10 if movement template and resource constraints permit. If model denies departure7 due to endpoint conflict, wait for next certified departure. Verify start==goal finite safe interval not terminal.

**A05 unknown:** model denies/proves nothing for departure [1,4), certifies [4,18). If caused by refinement limits, valid depart4 can be FoundCertified with EarliestInCertifiedWindows, not exact optimal. If model gives unknown all starts and no certified route, result NoCertifiedPlanWithinHorizon unless independent resource-only infeasibility proves all alternatives; if budget exhausted, distinct BudgetExhausted. Never approve unknown final verification.

**A06 full-set validation:** individually valid two plans conflict when combined. Atomic batch rejection; previous resource/model state, registry and counters unchanged. Malformed extra windows (gap, overlap, Forever in bounded departure, wrong model identity) reject.

**A07 stale after geometry-only change:** no named claims affected; additional-model external block commits, one combined revision increment. Older proposals rejected even if original resource state unchanged. Public empty Ledger transaction still rejected.

**A08 forged / mixed profile:** modify model version, profile, relative duration, source pose mapping, plan phase or draft identity; verification rejects. Unknown/missing template never empty additional occupancy.

**A09 alternative orders:** baseline prioritized order failure due to temporary additional holds, reversed explicit order succeeds. Verify budget accumulated across attempts and no partial authoritative changes.

**A10 live lifecycle mock:** two valid scheduled movements with common extra-model live region at disjoint times. First grant late, second conflicts; release only explicit matching evidence; stale grant, quarantine and recovery preserve/fence both lock families. Capacity and additional live failure independently exercised.

**A11 atomicity/fault injection:** model build/validate error, budget exhaustion, numeric error and output limit at every staged mutation point; compare full state and next IDs against pre-state. Stale revision rejects even if validation would succeed.

**A12 exhaustive oracle:** generate small graphs with exact scripted stationary and departure constraints, compare hybrid SIPP earliest arrival against independent time-expanded oracle (for complete exact partitions). With unknown windows verify all FoundCertified routes; no claim exact optimality across unknowns. At least 10,000 seeded cases extended CI.

### 12.2 Footprint bridge fixtures (v0.3)

**F01 asynchronous crossing:** two circle movers share swept space but no simultaneous geometric contact. Resource model permits (no shared exclusive token); hybrid planned commit succeeds with continuous clearance. Concurrent live grants using overlapping untimed boxes block conservatively.

**F02 crossing same time:** align trajectories so both centres intersect at the same instant; Footprint returns witnessed conflict and hybrid commit rejects. A geometric-only corridor may be admitted by delaying one agent through certified departure spans.

**F03 shared endpoint:** resource reservations adjacent at tick t, different owners' geometric footprints touch at same t. Resource-only baseline permits; hybrid rejects. Closed time semantics preserved.

**F04 rotating vehicle:** a thin rectangular body rotates into another stationary footprint between clear endpoints; midpoint/body conflict not missed. Missing orientation or mismatched profile fails validation rather than assuming point robot.

**F05 Forever:** stationary geometrical goal contaminated by future or indefinite external occupancy. No terminal acceptance on finite safe prefix; clear infinite stationary tail only when proved. Unknown tail blocks goal.

**F06 uncertain/tangent:** Footprint returns Indeterminate for isolated contact or exhausted numeric/refinement budget; no authorization, distinguish from exact witness. Previously certified unrelated span remains valid advisory result.

**F07 delayed live occupancy:** first mover retains whole swept box union after intended end. Second nominally clear time schedule cannot acquire overlapping live envelope. Explicit clearance then permits a newly scheduled valid grant.

**F08 independent index:** brute pairwise CCD compared to indexed bridge validation on generated scenes; every committed pair certified. Version mismatch and missing candidate proof fail closed. Cross-target replay of rational times and model metadata.

## 13. Implementation plan

### Phase 0 — baseline prerequisite

Inspect repository and baseline spec/version. Implement or verify Interlock v0.1 first (ledger, SIPP, coordinator, multi, gate). Add immutable golden fixtures and record current API/decision outputs. No speculative refactor. If baseline incomplete, prepare this CR in docs and stage dependent work after correctness.

### Phase 1 — model contract and pure planner

Add typed model traits, model identity, budgets, validated partitions, immutable view/phase compilation, hybrid graph validation. Implement identity and scripted models, resource interval→departure set conversion, hybrid SIPP and independent oracle. Preserve resource-only API. A01–A05, A08, A12.

### Phase 2 — atomic hybrid coordinator

Implement staged combined transactions, strict unified revision (including geometry-only state), external/model provenance, registration/replacement/retirement, complete validation, snapshot isolation and atomic batch. A02, A06–A09, A11. Expose diagnostics and versioned hybrid replay.

### Phase 3 — additional live-lock capability

Add separate live trait and combined facade, atomic authorization/lifecycle, retained envelope semantics, gate revisions and fencing. A10–A11 and all baseline gate tests. A scheduling-only model cannot instantiate gated hybrid coordinator. Compile-time capability where possible.

### Phase 4 — hardening (v0.2 release)

Benchmark resource-only regression, scripted hybrid solver, sparse departure range and large owner batches. Record p50/p95/p99, operation counts, success/unknown rates and memory. Run baseline/full/no_std/serde/MSRV/WASM CI, fuzz partitions/DTOs/transactions and fault injection. Update normative SPEC with accepted extension; preserve baseline scope/version and migration guide. No Footprint dependency.

### Phase 5 — separate bridge (v0.3)

Once Footprint conforms to its own SPEC, create interlock-footprint (independent integration repo/crate or workspace chosen by maintainer), bind immutable profile/scene identities, motion templates, certified windows and live envelopes. F01–F08, warehouse simulation example and benchmark resource-only vs hybrid success/throughput under explicitly comparable assumptions. Do not use prototype to control real robots.

## 14. Definition of done

- [ ] Existing resource-only API, semantics, golden outputs, no_std and performance baseline preserved; deviations explicitly reviewed.
- [ ] No mandatory dependency on geometry/robotics or async runtime.
- [ ] Additional model cannot bypass capacity or mutate authority.
- [ ] Safe stationary intervals and departure ranges both explicit; conservative/unknown status never lost.
- [ ] Hybrid SIPP matches independent oracle for exact supported models and honestly labels conservative results.
- [ ] Unified revision and staged atomic commits, including geometry-only mutations and rollback tests.
- [ ] Full-candidate verification independent of search; stale, malformed, conflict, unknown and budget failures leave old state unchanged.
- [ ] Live locks separate from timed occupancy, never expire, with atomic combined authority and capability requirement.
- [ ] All A fixtures executable, extended tests and benchmark results reproducible; bridge F fixtures required only for v0.3.
- [ ] Documentation includes proof assumptions, adapter contract, error taxonomy, finite/Forever semantics, migration, known limitations and no physical safety claims.

## 15. Codex handoff

Read existing Interlock SPEC and this CR in full; do not reinterpret baseline to accommodate geometry. Treat proposed APIs as semantic sketches and mandatory invariants as normative. Implement staged phases with tests before optimization. Document decisions, deviations, dependency licensing, version changes, reproducible benchmark environments and limitations. Any change affecting capacity semantics, closure of time boundaries, terminal occupancy or authorization evidence requires explicit review rather than silently relaxing constraints. Do not edit Footprint to fit a convenient but unsound Interlock shortcut.

The result should be an extensible scheduling kernel, not a generic physics engine. Resource models and geometric models are complementary, and every committed hybrid action must satisfy both.
