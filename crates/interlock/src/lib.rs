#![cfg_attr(not(feature = "std"), no_std)]
#![forbid(unsafe_code)]

//! Deterministic coordination of capacity-constrained resources over logical time.
//!
//! The library models reservations and planning independently of geometry, robots,
//! storage, transport, and wall-clock time. See the repository's `docs/SPEC.md`
//! for the normative contract.

extern crate alloc;

pub mod coordinator;
pub mod diagnostics;
pub mod execution;
pub mod graph;
pub mod hybrid;
pub mod hybrid_execution;
pub mod ledger;
pub mod model;
pub mod multi;
pub mod planner;
pub mod resource;
pub mod time;
pub mod types;
#[cfg(feature = "serde")]
pub mod wire;

pub use coordinator::{
    Coordinator, CoordinatorError, CoordinatorSnapshot, ManagedOwner, ManagedState, PlanReceipt,
    RetirementEvidence, StationaryEvidence,
};
pub use execution::{
    ArrivalDeviation, ArrivalEvidence, ArrivalTiming, ExecutionCoordinator, ExecutionError,
    ExecutionSnapshot, ExecutionState, FaultReason, Grant, LastKnownState, LiveLocks,
    LiveResourceConflict, RecoveryEvidence, deadlock_candidates,
};
pub use hybrid::{
    HybridCoordinator, HybridCoordinatorError, HybridSnapshot, NewExternalModelOccupancy,
};
pub use hybrid_execution::{
    HybridExecutionCoordinator, HybridExecutionError, HybridExecutionSnapshot,
};
pub use ledger::{
    Claim, CommitError, CommitReceipt, Conflict, Ledger, NewClaim, OwnerLoad, Provenance,
    SafeIntervalError, Snapshot, SnapshotToken, Transaction,
};
pub use model::{
    ConstraintModel, DeparturePartition, IdentityModel, LiveConstraintModel, ModelBudget,
    ModelEntry, ModelErrorKind, ModelIdentity, ModelOperation, ModelOutcome, ModelProvenance,
    ModelSpan, ModelWindow, ModelWork, Phase, ScriptedModel, SpanKind, StationaryPartition,
    TransitLockRequest, certified_windows, intersect_departure_windows,
    validate_departure_partition, validate_stationary_partition,
};
pub use multi::{
    BatchAttempt, BatchBudget, BatchBudgetKind, BatchFailure, BatchFailureCause, BatchOutcome,
    BatchProposal, BatchReceipt, BatchRequest, BatchRequestWork, BatchStats, CommittedBatchPlan,
    ProposedPlan,
};
pub use planner::{
    HybridPlanOutcome, HybridPlanRequest, HybridPlannerError, HybridQuality, HybridSearchStats,
    HybridVerificationError, hybrid_plan, hybrid_plan_with_view, verify_hybrid_plan,
    verify_hybrid_plan_with_view,
};
pub use resource::{Demand, DemandSet, ResourceCatalog, ResourceDefinition};
pub use time::{DurationTicks, End, Interval, TimeError};
pub use types::{
    ClaimId, ConfigurationId, DECISION_VERSION, DomainId, EdgeId, GrantId, GraphVersion, LimitKind,
    ModelEntryId, ModelError, ModelLimits, ModelVersion, NodeId, OwnerId, PlanId, ProfileId,
    RequestId, ResourceId, Revision, Tick,
};
