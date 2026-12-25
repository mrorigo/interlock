# Fixture conventions

Fixtures use the versioned JSON schema documented in `docs/model.md` and
specified in `docs/SPEC.md` §14. Keep
input arrays free to appear in arbitrary order; expected outputs use canonical
ordering. Add the scenario kind, schema version, and expected result alongside
each fixture. Store deterministic seeds and minimized regressions for generated
tests here or in the adjacent test module, with a clear link between them.

`minimal_plan.json` is the canonical single-plan CLI smoke fixture. Its
expected route, claim order, counters, and exit status are asserted by
`crates/interlock-cli/tests/cli.rs`. Generated SIPP/oracle cases use a fixed
seed in `crates/interlock/src/planner.rs` and assert earliest arrival.

`prioritized_batch.json` is the prioritized M02 scenario and verifies the
explicit alternate order plus one atomic commit. `batch_replay.json` records the same
decision as ordered register and batch operations and checks the route claims,
counters, and revision.
