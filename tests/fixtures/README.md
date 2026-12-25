# Fixture conventions

Fixtures use the versioned JSON schema described in `docs/SPEC.md` §14. Keep
input arrays free to appear in arbitrary order; expected outputs use canonical
ordering. Add the scenario kind, schema version, and expected result alongside
each fixture. Store deterministic seeds and minimized regressions for generated
tests here or in the adjacent test module, with a clear link between them.

No executable scenario fixtures are present at Stage 0. Do not treat this
directory as evidence that CLI parsing or planning is implemented.
