# Migrating to the v0.2 conflict-model API

## Resource-only callers

Resource-only callers keep the v0.1 API and schema. Continue constructing
graphs with `Graph::new`, planning with `planner::plan`, and managing state with
`Coordinator` or `ExecutionCoordinator`. No temporal model or model budget is
required. Schema-v1 records retain their existing interpretation and decision
version.

## Hybrid callers

Hybrid callers bind an implementation to a `ModelIdentity` containing the
domain, graph version, profile, configuration, and model version. Use
`Graph::new_hybrid` when graph phases may have empty resource demand sets. A
`ConstraintModel` must return validated stationary partitions and edge
departure partitions. Build a `HybridPlanRequest` with explicit model budgets,
then call `hybrid_plan`. `verify_hybrid_plan` repeats resource and model checks
against the exact route phases.

For dynamic occupancy-aware planning, implement `stationary_with_view` and
`departures_with_view`. `HybridCoordinator::propose` supplies other owners'
published model entries and omits the requesting owner's replaceable entries.
The defaults call the original methods, preserving static-model behavior;
full-view commit validation still rejects any conflicting candidate.

Only `CertifiedClear` spans are usable. Conservative and undetermined spans
remain blocked and lower the result quality. A model must explicitly declare
its partitions complete before a hybrid search can report exact-model
optimality. The scripted implementation is for deterministic conformance and
does not make a physical-safety claim.

For authority-managed state, use `HybridCoordinator<M>` to stage model entries
with resource commits. A model-only external occupancy mutation advances the
same source revision. For execution authorization, the model must also
implement `LiveConstraintModel`; `HybridExecutionCoordinator<M>` retains
stationary and transit locks and binds a transit lock to its exact grant. A
scheduled arrival does not release that lock. The caller must provide accepted
arrival or recovery evidence.

## Wire data

Hybrid interchange uses schema version 2 and a `scenario_kind` of `hybrid`.
The v2 DTOs carry model identity, stationary and departure partitions, and
explicit model budgets. `replay` accepts a schema-v2 envelope with a nested
hybrid scenario, expected decision, and ordered authority operations. It checks
the planning result, quality, route, and work counters, then replays managed
registration and external occupancy add/remove operations against expected
shared revisions and model-entry count. A v1 parser must reject v2 input. A v2
parser must reject unknown versions and unknown fields instead of treating
them as a resource-only scenario.

## Current release boundary

The hybrid Rust APIs and v2 DTO contract are additive. Replay does not model
the full live execution-gate lifecycle. Both crate archives verify locally;
the CLI package check patches its unpublished core dependency to the workspace
crate. Publish the core crate before publishing the CLI crate. No tag or
publication is part of this implementation. The Footprint adapter remains a
separate v0.3 integration.
