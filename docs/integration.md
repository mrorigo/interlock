# Integration guide

Interlock models capacity-constrained resources over caller-defined integer
logical time. It does not own a wall clock, transport, sensor, database, or
physical safety system. The application supplies a graph and trusted evidence,
then serializes mutations to one authority.

## Build and run

```sh
cargo run -p interlock-cli -- plan tests/fixtures/minimal_plan.json
cargo run -p interlock-cli --bin interlock-warehouse -- 8 12 6 > warehouse.json
cargo run -p interlock-cli -- batch warehouse.json
cargo run -p interlock-cli -- replay tests/fixtures/batch_replay.json
```

The JSON contract, canonical decimal strings, result classes, and exit codes
are specified in [`model.md`](model.md).

## Construct a model

Create a `ResourceCatalog` with a positive capacity for each resource. Give
each node a nonempty hold demand. Each edge has a positive duration and transit
demand. `Graph::new` expands the edge's effective demand to the per-resource
maximum of transit and both endpoint hold demands. Model each shared aisle,
intersection, or exclusive zone with a resource shared by all edges that
conflict there.

Construct a `Ledger` in the same `DomainId`, then a `Coordinator`. Standalone
external claims represent planned blocks. They do not prove physical
occupancy. Keep domain and graph version changes explicit; old plans cannot be
committed against a changed source token.

## Plan and commit one owner

Register each owner at a confirmed node through `Coordinator::register` or,
when execution authorization is enabled, `ExecutionCoordinator::register`.
`StationaryEvidence` is a trusted application assertion. The API does not
verify sensors or authenticate the caller.

Build a `PlanRequest` with an exact `start_at`, goal, access filter, inclusive
latest arrival, and explicit queue, successor, and boundary budgets. Call
`propose` and handle all three outcomes: `Found`, `NoPlanWithinHorizon`, and
`BudgetExhausted`. Commit only a found plan. Commit revalidates the route and
candidate ledger. A failed or stale commit leaves the old plan and claim IDs
intact.

The owner must remain stationary at the declared start until a later request
is committed. Every movement has at least one tick of source dwell. The final
goal hold is indefinite. A missed departure requires a new plan from confirmed
stationary evidence; do not shift times in an existing plan.

## Coordinate a batch

Use `propose_batch` with distinct registered owners, unique request IDs, a
common planning tick, integer priorities, per-request budgets, a global budget,
and optional explicit owner-order permutations. The baseline priority order
is tried first. The global budget is shared across all attempts. A proposal is
private until one `commit_batch` transaction succeeds.

Prioritized planning is incomplete. `NoBatchFoundWithOrders` means only that
the supplied orders failed within this model and budget; it does not establish
joint infeasibility. Temporary holds intentionally keep unplanned participants
at their starts.

## Authorize live movement

Create `ExecutionCoordinator` before registering owners. It owns both the
managed coordinator and a separate live lock gate and exposes no mutable
bypass. For a registered stationary owner:

1. Propose a plan and commit it with the current gate revision.
2. Call `authorize_step` with the current plan ID, exact next step index, and
   exact scheduled departure tick.
3. Send a transport command only after a grant is returned.
4. Confirm arrival with the exact grant, plan, owner, step, edge, destination,
   observation tick, and a trusted assertion that the full prior edge envelope
   is clear.

A grant locks the complete effective edge demand, including both endpoint
holds. A late or missing arrival report does not release a lock. A blocked
grant returns the overloaded resource, capacity, current holders, and load.
Early arrival evidence can release edge locks, but it does not authorize the
next step before that step's scheduled departure. The snapshot exposes each
owner's latest confirmed early, on-time, or late arrival timing.

Health loss, command ambiguity, or envelope uncertainty should quarantine the
owner. Quarantine retains all current locks and grants no movement. Recover only
from explicit stationary or out-of-domain evidence, including explicit
clearance of old locks. Recovery, plan replacement, registration, and retirement
through `ExecutionCoordinator` stage the coordinator and gate updates together.
Retired owner IDs are tombstoned for the lifetime of that in-memory gate.

## Serialize mutations and handle restart

Use one externally serialized mutable authority. Pure proposals may be made
from immutable snapshots, but commit checks source and gate revisions. If a
revision is stale, take a fresh snapshot and replan or reconcile; do not merge
stale authority changes.

The execution gate is process-local and has no crash-consistent persistence or
distributed grant fencing. After process loss, stop issuing grants. Reconstruct
all potentially occupied resources from trusted external evidence before
resuming; never start with an empty live ledger and infer that the environment
is clear. Keep independent physical safety controls in the application.

## Example and limits

`examples/resource_schedule.rs` demonstrates half-open capacity scheduling.
`examples/delayed_execution.rs` demonstrates a late arrival retaining live
locks until evidence. The deterministic warehouse generator emits batch JSON
for repeatable scenarios. None of these examples establish physical safety,
real-time performance, durable recovery, or global multi-agent optimality.
