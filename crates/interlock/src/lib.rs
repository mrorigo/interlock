// Rust guideline compliant 2026-12-25
#![cfg_attr(not(feature = "std"), no_std)]
#![forbid(unsafe_code)]

//! Deterministic coordination of capacity-constrained resources over logical time.
//!
//! The library models reservations and planning independently of geometry, robots,
//! storage, transport, and wall-clock time. The public model is being built in
//! stages; see the repository's `docs/SPEC.md` for the normative contract.

extern crate alloc;

pub mod coordinator;
pub mod diagnostics;
pub mod execution;
pub mod graph;
pub mod ledger;
pub mod multi;
pub mod planner;
pub mod resource;
pub mod time;
pub mod types;

pub use coordinator::{
    Coordinator, CoordinatorError, CoordinatorSnapshot, ManagedOwner, ManagedState, PlanReceipt,
    RetirementEvidence, StationaryEvidence,
};
pub use execution::{
    ArrivalDeviation, ArrivalEvidence, ArrivalTiming, ExecutionCoordinator, ExecutionError,
    ExecutionSnapshot, ExecutionState, FaultReason, Grant, LastKnownState, LiveLocks,
    LiveResourceConflict, RecoveryEvidence, deadlock_candidates,
};
pub use ledger::{
    Claim, CommitError, CommitReceipt, Conflict, Ledger, NewClaim, OwnerLoad, Provenance,
    SafeIntervalError, Snapshot, SnapshotToken, Transaction,
};
pub use multi::{
    BatchAttempt, BatchBudget, BatchBudgetKind, BatchFailure, BatchFailureCause, BatchOutcome,
    BatchProposal, BatchReceipt, BatchRequest, BatchRequestWork, BatchStats, CommittedBatchPlan,
    ProposedPlan,
};
pub use resource::{Demand, DemandSet, ResourceCatalog, ResourceDefinition};
pub use time::{DurationTicks, End, Interval, TimeError};
pub use types::{
    ClaimId, DECISION_VERSION, DomainId, EdgeId, GrantId, GraphVersion, LimitKind, ModelError,
    ModelLimits, NodeId, OwnerId, PlanId, RequestId, ResourceId, Revision, Tick,
};
