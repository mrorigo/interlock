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
 "claims":[{"owner":"1","resource":"10","units":1,"start":"0","end":"1"},
 {"owner":"1","resource":"10","units":1,"start":"1","end":"4"},
 {"owner":"1","resource":"20","units":1,"start":"1","end":"4"},
 {"owner":"1","resource":"20","units":1,"start":"4","end":null},
 {"owner":"1","resource":"30","units":1,"start":"1","end":"4"}],
 "stats":{"queue_pops":"2","successor_examinations":"2",
 "boundary_examinations":"5","interval_queries":"3","cache_hits":"0",
 "expanded_states":"1","generated_labels":"2","peak_heap_length":"1",
 "cached_intervals":"3"},"error":null}
```

The exact counter values depend on the input graph and reservation boundaries. The example's route semantics are normative; use the checked-in fixture output to pin the canonical ordering and counters for a concrete executable example.

For no route, `result` is `"no_plan"`; for deterministic work exhaustion it is `"budget_exhausted"`. Both contain empty steps/claims and the counters completed before termination. Invalid modeled input is written as `result: "invalid_input"` when JSON was parsed and exits with status 4. Search invariant failures exit 5.

## Commands and exit codes

- `interlock validate scenario.json`: 0 valid input, 4 malformed input or I/O.
- `interlock plan scenario.json`: 0 found, 2 no plan, 3 budget exhausted, 4 malformed input or I/O, 5 invariant failure.

Human-readable command-line and I/O diagnostics go to stderr. Parsed scenarios that fail domain validation also emit the structured `invalid_input` result on stdout. Batch and replay are later-stage commands and are not part of this schema's current CLI surface.
