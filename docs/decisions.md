# Implementation decisions

This log records choices needed to implement `SPEC.md`. Normative requirements
remain in that file. New decisions must include scope, reason, and any change to
observable behavior; decisions that change public semantics require review and
a specification/conformance update.

## D001 — workspace crate boundaries

- **Status:** Accepted for Stage 0
- **Decision:** Use one workspace with a production library package named
  `interlock` and a separate `interlock-cli` binary package. Move the current
  root package implementation into `crates/interlock`; the root manifest becomes
  a virtual workspace manifest.
- **Reason:** This matches the specified library/CLI separation while preserving
  the library package name.
- **Impact:** Consumers building the former root binary path must use the CLI
  workspace package. The existing binary is only a placeholder.

## D002 — initial configured limits

- **Status:** Accepted for Stage 0
- **Decision:** `ModelLimits::DEFAULT` uses the proposed finite counts in
  `SPEC.md` §13.3: resources 100,000; nodes 100,000; edges 500,000; claims
  1,000,000; demands per set 256; cached intervals per search 1,000,000; batch
  owners 1,000.
- **Reason:** These are explicit initial defaults from the specification.
- **Impact:** Counts are input limits, not performance or memory guarantees.

## D003 — optional serde foundation

- **Status:** Accepted for Stage 0
- **Decision:** Keep serde optional in the library, with allocation and derive
  support but without default features. Enable its `std` integration only when
  the library `std` feature is enabled. The CLI may use `serde_json` because it
  is a `std` application.
- **Reason:** Data exchange is optional for the core and required for the CLI
  scenario format described in the specification.
- **Impact:** DTOs and validation conversions are deferred until their
  implementation stages; enabling serde alone does not provide a wire format.

## Open implementation notes

- Exact DTO shapes and CLI output fields are intentionally deferred until the
  Stage 2/4 scenario types are implemented, as required by `SPEC.md` §14.
- Stage 0 records the shared ID/time scalar wrappers, limit configuration, and
  decision version. Arithmetic, interval, and domain validation behavior is
  implemented in Stage 1.
