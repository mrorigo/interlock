# JSON model and CLI contract (schema version 1)

The CLI accepts one UTF-8 JSON object per scenario. Unknown fields are rejected at every object level. Input is capped at 32 MiB. Arrays may arrive in any order; the library canonicalizes resources, graph adjacency, and claims before making decisions.

## Scenario input

```json
{
  "schema_version": 1,
  "domain": "1",
  "graph_version": "1",
  "resources": [
    {"id":"10","capacity":1}, {"id":"20","capacity":1},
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

`schema_version` is the JSON integer `1`. IDs, ticks, durations and budgets are canonical unsigned decimal strings: no sign, whitespace, or leading zeroes except `"0"`. Capacities and demand units are positive JSON integers representable by `u32`. `allowed_nodes` and `allowed_edges` are `null` for unrestricted access or arrays of canonical ID strings; an empty array allows none. A claim's `end` is a canonical tick string or `null` for Forever. Claims are initial standalone reservations committed as one transaction, so the resulting source revision is zero when the array is empty and one otherwise.

The sample is intentionally small. A graph node requires a nonempty hold demand. Edge effective demand is the per-resource maximum of transit, source hold, and destination hold. Every edge duration is a positive tick count.

## `interlock validate scenario.json`

On success, stdout is one JSON object:

```json
{"schema_version":1,"decision_version":1,"result":"valid",
 "source":{"domain":"1","revision":"0","graph_version":"1"},
 "arrival":null,"steps":[],"claims":[],
 "stats":{"queue_pops":"0","successor_examinations":"0",
 "boundary_examinations":"0","interval_queries":"0","cache_hits":"0",
 "expanded_states":"0","generated_labels":"0","peak_heap_length":"0",
 "cached_intervals":"0"},"error":null}
```

## `interlock plan scenario.json`

For `result: "found"`, the result includes the exact source token, arrival, ordered edge/depart/arrive steps, the independently verified canonical claim list, and deterministic counters. Claim entries are sorted by the ledger's canonical claim order. Adjacent equal-demand claims remain distinct because they represent different route phases.

```json
{"schema_version":1,"decision_version":1,"result":"found",
 "source":{"domain":"1","revision":"0","graph_version":"1"},
 "arrival":"4","steps":[{"edge":"7","depart":"1","arrive":"4"}],
 "claims":[{"id":null,"owner":"1","resource":"10","units":1,"start":"0","end":"1"},
 {"id":null,"owner":"1","resource":"10","units":1,"start":"1","end":"4"},
 {"id":null,"owner":"1","resource":"20","units":1,"start":"1","end":"4"},
 {"id":null,"owner":"1","resource":"20","units":1,"start":"4","end":null},
 {"id":null,"owner":"1","resource":"30","units":1,"start":"1","end":"4"}],
 "stats":{"queue_pops":"2","successor_examinations":"2",
 "boundary_examinations":"5","interval_queries":"3","cache_hits":"0",
 "expanded_states":"1","generated_labels":"2","peak_heap_length":"1",
 "cached_intervals":"3","exhausted_budget":null},"error":null}
```

The exact counter values depend on the input graph and reservation boundaries. The example's route semantics are normative; use the checked-in fixture output to pin the canonical ordering and counters for a concrete executable example.

For no route, `result` is `"no_plan"`; for deterministic work exhaustion it is `"budget_exhausted"`. Both contain empty steps/claims and the counters completed before termination. Invalid modeled input is written as `result: "invalid_input"` when JSON was parsed and exits with status 4. Search invariant failures exit 5.

## Commands and exit codes

- `interlock validate scenario.json`: 0 valid input, 4 malformed input or I/O.
- `interlock plan scenario.json`: 0 found, 2 no plan, 3 budget exhausted, 4 malformed input or I/O, 5 invariant failure.
- `interlock batch scenario.json`: 0 atomically committed batch, 2 initial conflict or no attempted order found a batch, 3 shared budget exhausted, 4 malformed input, 5 commit invariant failure.
- `interlock replay trace.json`: 0 every expected semantic decision matched, 4 invalid trace, 5 decision or revision mismatch.

Human-readable command-line and I/O diagnostics go to stderr. Parsed scenarios
that fail domain validation also emit structured `invalid_input` JSON on stdout.

## Batch scenario version 1

`interlock batch` requires `"scenario_kind":"batch"` and the common graph,
resource, and `claims` fields above. Its remaining fields are:

```json
{
  "stationary":[{"owner":"1","node":"1","since":"0"}],
  "requests":[{
    "priority":"10",
    "request": {"id":"101","owner":"1","start":"1","goal":"2",
      "start_at":"0","latest_arrival":"20","allowed_nodes":null,
      "allowed_edges":null,
      "budget":{"queue_pops":"1000","successor_examinations":"10000",
                 "boundary_examinations":"10000"}},
    "evidence":{"owner":"1","node":"1","observed_at":"0"}
  }],
  "budget":{"queue_pops":"10000","successor_examinations":"100000",
             "boundary_examinations":"100000"},
  "alternate_orders":null
}
```

`stationary` declares the initial managed holds. The CLI registers entries in
ascending owner ID order, then requires each request's evidence to match its
registered owner, node, and planning tick. Requests have unique owners and IDs
and share one `start_at`. Priority is a canonical signed decimal string; higher
values run first, then owner and request IDs break ties. The global budget is
shared across all requests and alternate orders. `alternate_orders` is null or
an ordered list of complete owner permutations; the baseline priority order is
always attempted first. The checked-in `tests/fixtures/prioritized_batch.json`
shows the order-dependent M02 example.

A successful batch result contains its base token, committed token, winning
order, managed plan IDs, timed routes, canonical installed claims with assigned
claim IDs, attempts, and aggregate work counters. The CLI uses an in-memory coordinator; it does not
persist authority state between invocations. `no_batch_found_with_orders` is
limited to the supplied orders and model. It does not claim joint infeasibility.

## Deterministic warehouse scenario generator

`interlock-warehouse ROWS COLUMNS AGENTS` writes a version 1 batch scenario to
stdout. For example:

```sh
cargo run -p interlock-cli --bin interlock-warehouse -- 8 12 6 > warehouse.json
cargo run -p interlock-cli -- batch warehouse.json
```

The generator is deterministic for the same dimensions. It creates a
rectangular four-neighbor directed grid, gives each node a capacity-1 hold
resource, and gives each undirected corridor a shared capacity-1 resource for
both directions. Agents start in distinct cells along the first row and target
the corresponding cells in the last row. Priorities decrease by column index.
Rows and columns must each be at least two; the grid is capped at 10,000 nodes,
and the agent count must be between one and the number of columns (maximum
1,000). The output uses no random seed or host-dependent data.

## Replay trace version 1

`interlock replay` requires `"scenario_kind":"replay"` and the common graph,
resource, and initial `claims` fields. `operations` is an explicit ordered
array. Version 1 accepts:

- `{"kind":"register","owner":"1","node":"1","since":"0",
  "expected_revision":"1"}` to register a stationary owner.
- `{"kind":"external_block","claim":{...claim fields...},
  "expected_revision":"2"}` to install one external reservation.
- `{"kind":"batch","requests":[...],"budget":{...},
  "alternate_orders":[...],"expected":{...}}` to run and commit a batch.

The batch expectation records `result`, `revision`, `planning_order`, `arrivals`,
the exact canonical `claims`, and every `stats` counter including
`exhausted_budget`. The replay runner rebuilds one in-memory coordinator,
applies operations in order, and compares each expected revision and batch
decision. A mismatch exits 5. `tests/fixtures/batch_replay.json` is the golden
trace for the alternate-order batch example.

## In-process execution authority

The Rust API exposes `ExecutionCoordinator`, which owns a `Coordinator` and a
separate live lock gate. It does not expose mutable access to either authority.
Register owners through the combined authority so the managed indefinite hold
and live node lock are installed together. Use `snapshot()` for the source
token and gate revision required by mutating operations.

`authorize_step(owner, plan_id, step_index, now)` accepts only the current
managed plan's exact next step at its scheduled departure tick. It replaces the
owner's stationary lock with the graph's complete effective edge demand,
including both endpoint holds. A conflict reports overloaded resources and
the distinct contributing owners. Failed authorization consumes neither a
grant ID nor a gate revision.

`confirm_arrival` requires exact owner, grant, plan, step, edge and destination
identity, an observation at or after grant issuance, and an explicit assertion
that the prior edge envelope is clear. It replaces edge locks with the
destination hold. The observation can precede the planned arrival tick when
physical arrival is confirmed early; the next step still requires its exact
scheduled departure. Late arrival keeps all locks until valid evidence arrives.
The execution snapshot retains each owner's latest confirmed arrival timing as
`EarlyBy`, `OnTime`, or `LateBy`, measured against the plan's arrival tick.

Quarantine keeps the current locks and blocks grants. `recover` requires
explicit clearance plus either a stationary node assertion or an out-of-domain
assertion. Recovery updates the coordinator and gate atomically and fences old
plan and grant identities. Retirement permanently tombstones the owner ID.
`deadlock_candidates` reports sorted cyclic strongly connected components; a
cycle is a diagnostic candidate, not proof of deadlock, and does not remove
locks.

This authority is process-local and in-memory. On process loss, stop issuing
grants and reconstruct potentially occupied resources from trusted external
evidence before resuming. It does not provide persistence, distributed grant
fencing, authenticated evidence, physical safety, or crash recovery. See
`cargo run -p interlock --example delayed_execution` for a delayed-arrival
walkthrough.
