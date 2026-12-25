// Rust guideline compliant 2026-12-25
//! Deterministic prioritized batch planning and provisional commit records.

use alloc::vec::Vec;

use crate::coordinator::StationaryEvidence;
use crate::ledger::{Conflict, SnapshotToken};
use crate::planner::{Plan, PlanRequest, SearchStats};
use crate::{OwnerId, PlanId, RequestId};

/// Deterministic work limits shared across every request and attempted order.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct BatchBudget {
    /// Maximum total heap pops across the entire batch query.
    pub queue_pops: u64,
    /// Maximum total successor examinations across the entire batch query.
    pub successor_examinations: u64,
    /// Maximum total safe-interval boundary examinations across the query.
    pub boundary_examinations: u64,
}

/// One registered participant and its explicit planning priority.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BatchRequest {
    /// Single-owner planning request.
    pub request: PlanRequest,
    /// Larger values are planned earlier.
    pub priority: i64,
    /// Trusted assertion of the participant's stationary start state.
    pub evidence: StationaryEvidence,
}

/// One participant's work in one attempted order.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BatchRequestWork {
    /// Participant owner.
    pub owner: OwnerId,
    /// Request identity.
    pub request_id: RequestId,
    /// Zero-based attempted-order index.
    pub attempt_index: usize,
    /// Work reported by the single-agent search.
    pub stats: SearchStats,
}

/// Why one prioritized order failed.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum BatchFailureCause {
    /// This request had no modeled route in the current draft and horizon.
    NoPlanWithinHorizon,
    /// Shared work limit stopped this request before a complete answer.
    BudgetExhausted,
}

/// Failure attributed to one participant in one attempted order.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BatchFailure {
    /// Failed request.
    pub request_id: RequestId,
    /// Failed owner.
    pub owner: OwnerId,
    /// Search-level cause.
    pub cause: BatchFailureCause,
    /// Shared budget dimensions that blocked the next operation, if exhausted.
    pub exhausted_budgets: Vec<BatchBudgetKind>,
}

/// One component of the shared batch work budget.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum BatchBudgetKind {
    /// Heap pop work limit.
    QueuePops,
    /// Successor interval examination work limit.
    SuccessorExaminations,
    /// Safe interval boundary examination work limit.
    BoundaryExaminations,
}

/// Result metadata for one tried owner order.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BatchAttempt {
    /// Exact sequence used for this attempt.
    pub order: Vec<OwnerId>,
    /// First request failure, or `None` when the whole order succeeded.
    pub failure: Option<BatchFailure>,
}

/// Aggregate search work and auditable attempt history.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct BatchStats {
    /// Checked sum of all single-agent work counters.
    pub total: SearchStats,
    /// Orders attempted in sequence.
    pub attempts: Vec<BatchAttempt>,
    /// Per-request work in execution order.
    pub requests: Vec<BatchRequestWork>,
}

/// A provisional plan tied to one participant's evidence and request.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProposedPlan {
    /// Original batch request and priority.
    pub participant: BatchRequest,
    /// Independently verified route, still uncommitted.
    pub plan: Plan,
}

/// A successful batch proposal. It owns no plan IDs, claim IDs or revisions.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BatchProposal {
    /// Exact immutable authority state used by all attempts.
    pub base: SnapshotToken,
    /// Graph version used by every route.
    pub graph_version: crate::GraphVersion,
    /// Complete participant input.
    pub participants: Vec<BatchRequest>,
    /// Winning order.
    pub planning_order: Vec<OwnerId>,
    /// Verified plans in winning planning order.
    pub plans: Vec<ProposedPlan>,
}

/// Outcome of prioritized batch planning.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum BatchOutcome {
    /// One complete order produced verified plans for all participants.
    Found {
        /// Provisional, non-authoritative proposal.
        proposal: BatchProposal,
        /// Aggregate work and earlier failed orders.
        stats: BatchStats,
    },
    /// Conservative indefinite initial holds conflict before any order is tried.
    InitialOccupancyConflict {
        /// First deterministic capacity witness.
        conflict: Conflict,
        /// Counters and empty attempt list.
        stats: BatchStats,
    },
    /// Every supplied order failed by modeled no-plan outcome.
    NoBatchFoundWithOrders {
        /// All attempted orders and the final failure attribution.
        stats: BatchStats,
    },
    /// Shared work limits prevented completing an order.
    BudgetExhausted {
        /// Request that reached a shared limit.
        failure: BatchFailure,
        /// Aggregate work up to and including completed operations.
        stats: BatchStats,
    },
}

/// Committed plan IDs and one atomic authority transaction.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CommittedBatchPlan {
    /// Participant owner.
    pub owner: OwnerId,
    /// Newly assigned managed identity.
    pub plan_id: PlanId,
    /// Verified committed route.
    pub plan: Plan,
}

/// Receipt for one all-or-nothing batch publication.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BatchReceipt {
    /// One ledger revision change containing every participant replacement.
    pub commit: crate::CommitReceipt,
    /// New managed plans in deterministic winning order.
    pub plans: Vec<CommittedBatchPlan>,
}
