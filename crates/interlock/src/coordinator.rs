//! Managed ownership and atomic plan lifecycle over a private reservation ledger.

use crate::graph::{Graph, GraphError};
use crate::ledger::{
    CommitError, CommitReceipt, Ledger, NewClaim, Provenance, Snapshot, SnapshotToken, Transaction,
};
use crate::multi::{
    BatchAttempt, BatchBudget, BatchBudgetKind, BatchFailure, BatchFailureCause, BatchOutcome,
    BatchProposal, BatchReceipt, BatchRequest, BatchRequestWork, BatchStats, CommittedBatchPlan,
    ProposedPlan,
};
use crate::planner::{
    self, Plan, PlanOutcome, PlanRequest, PlanValidationError, SearchBudget, SearchStats,
    SearchWorkKind,
};
use crate::time::Interval;
use crate::{ClaimId, DomainId, NodeId, OwnerId, PlanId, RequestId, Revision, Tick};
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::vec::Vec;

/// A trusted application assertion that an owner is stationary at a node.
///
/// This value is not a sensor certificate. The caller owns the truth of the
/// assertion and must reconcile unexpected movement before requesting changes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StationaryEvidence {
    /// Owner described by the assertion.
    pub owner: OwnerId,
    /// Node where the owner is asserted to be stationary.
    pub node: NodeId,
    /// Tick at which stationarity is asserted.
    pub observed_at: Tick,
}

/// Trusted assertion that an owner has cleared the modeled domain.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RetirementEvidence {
    /// Owner described by the assertion.
    pub owner: OwnerId,
    /// Tick at which the owner is asserted to have cleared all modeled resources.
    pub cleared_at: Tick,
}

/// Lifecycle state of one managed owner.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ManagedState {
    /// Owner has an indefinite stationary hold and no movement plan.
    Stationary {
        /// Held node.
        node: NodeId,
        /// Start tick of the current hold declaration.
        since: Tick,
    },
    /// Owner has one committed plan with an indefinite terminal hold.
    Planned {
        /// Managed plan identity.
        plan_id: PlanId,
        /// Canonical verified route.
        plan: Plan,
        /// Original request used to validate the route.
        request: alloc::boxed::Box<PlanRequest>,
        /// Ledger revision that installed the plan.
        revision: Revision,
    },
}

/// Public read-only record for one registered owner.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ManagedOwner {
    /// Registered owner identity.
    pub owner: OwnerId,
    /// Exact ledger claim IDs owned by the managed record.
    pub claim_ids: Vec<ClaimId>,
    /// Current stationary hold or committed plan.
    pub state: ManagedState,
}

/// A coherent immutable view of coordinator graph, reservations and registry.
#[derive(Clone, Debug)]
pub struct CoordinatorSnapshot {
    graph: Graph,
    reservations: Snapshot,
    owners: BTreeMap<OwnerId, ManagedOwner>,
}

impl CoordinatorSnapshot {
    /// Returns the exact reservation source token represented by this snapshot.
    #[must_use]
    pub const fn token(&self) -> SnapshotToken {
        self.reservations.token()
    }

    /// Returns the immutable graph used by this coordinator.
    #[must_use]
    pub const fn graph(&self) -> &Graph {
        &self.graph
    }

    /// Returns the immutable reservation view.
    #[must_use]
    pub const fn reservations(&self) -> &Snapshot {
        &self.reservations
    }

    /// Returns one registered owner, if present.
    #[must_use]
    pub fn owner(&self, owner: OwnerId) -> Option<&ManagedOwner> {
        self.owners.get(&owner)
    }

    /// Iterates registered owners in ascending owner ID order.
    pub fn owners(&self) -> impl Iterator<Item = &ManagedOwner> {
        self.owners.values()
    }

    /// Proposes a replacement plan against the snapshot with the owner's exact
    /// old managed claims removed from a private draft.
    pub fn propose(
        &self,
        request: &PlanRequest,
        evidence: StationaryEvidence,
    ) -> Result<PlanOutcome, CoordinatorError> {
        let draft = self.planning_snapshot(request, evidence)?;
        planner::plan(&self.graph, &draft, request).map_err(CoordinatorError::Planner)
    }

    /// Builds the owner's validated replacement view for another pure planner.
    pub(crate) fn planning_snapshot(
        &self,
        request: &PlanRequest,
        evidence: StationaryEvidence,
    ) -> Result<Snapshot, CoordinatorError> {
        let owner = self
            .owners
            .get(&request.owner)
            .ok_or(CoordinatorError::OwnerNotRegistered(request.owner))?;
        validate_evidence(&self.graph, owner, request, evidence)?;
        self.reservations
            .overlay(&owner.claim_ids, &[])
            .map_err(CoordinatorError::Ledger)
    }

    /// Builds one resource view with all participating managed reservations removed.
    pub(crate) fn batch_replacement_snapshot(
        &self,
        participants: &[BatchRequest],
    ) -> Result<Snapshot, CoordinatorError> {
        let mut removals = Vec::new();
        let mut owners = BTreeSet::new();
        for participant in participants {
            let request = &participant.request;
            if !owners.insert(request.owner) {
                return Err(CoordinatorError::InvalidAlternateOrder);
            }
            let owner = self
                .owners
                .get(&request.owner)
                .ok_or(CoordinatorError::OwnerNotRegistered(request.owner))?;
            validate_evidence(&self.graph, owner, request, participant.evidence)?;
            removals.extend(owner.claim_ids.iter().copied());
        }
        self.reservations
            .overlay(&removals, &[])
            .map_err(CoordinatorError::Ledger)
    }
}

/// The single mutable authority for managed owners and external blocks.
#[derive(Clone, Debug)]
pub struct Coordinator {
    graph: Graph,
    ledger: Ledger,
    owners: BTreeMap<OwnerId, ManagedOwner>,
    external_claim_ids: BTreeSet<ClaimId>,
    next_plan_id: Option<u64>,
}

impl Coordinator {
    /// Creates an empty coordinator over a graph and ledger in the same domain.
    pub fn new(graph: Graph, ledger: Ledger) -> Result<Self, CoordinatorError> {
        let reservations = ledger.snapshot();
        let token = reservations.token();
        if graph.domain() != token.domain {
            return Err(CoordinatorError::WrongDomain {
                graph: graph.domain(),
                ledger: token.domain,
            });
        }
        let mut external_claim_ids = BTreeSet::new();
        for claim in reservations.claims() {
            if matches!(
                claim.provenance,
                Provenance::Plan(_) | Provenance::ManagedHold
            ) {
                return Err(CoordinatorError::ManagedClaimViolation(claim.id));
            }
            external_claim_ids.insert(claim.id);
        }
        Ok(Self {
            graph,
            ledger,
            owners: BTreeMap::new(),
            external_claim_ids,
            next_plan_id: Some(1),
        })
    }

    /// Returns a coherent immutable snapshot of the graph, ledger and registry.
    #[must_use]
    pub fn snapshot(&self) -> CoordinatorSnapshot {
        CoordinatorSnapshot {
            graph: self.graph.clone(),
            reservations: self.ledger.snapshot(),
            owners: self.owners.clone(),
        }
    }

    /// Returns the graph held by this coordinator.
    #[must_use]
    pub const fn graph(&self) -> &Graph {
        &self.graph
    }

    /// Registers a new owner and atomically installs its indefinite node hold.
    pub fn register(
        &mut self,
        expected: SnapshotToken,
        evidence: StationaryEvidence,
    ) -> Result<CommitReceipt, CoordinatorError> {
        self.check_token(expected)?;
        if self.owners.contains_key(&evidence.owner) {
            return Err(CoordinatorError::OwnerAlreadyRegistered(evidence.owner));
        }
        let node = self
            .graph
            .node(evidence.node)
            .ok_or(CoordinatorError::InvalidStationaryEvidence)?;
        let add = hold_claims(
            evidence.owner,
            &node.hold,
            evidence.observed_at,
            Provenance::ManagedHold,
        );
        let receipt = self
            .ledger
            .try_commit(Transaction {
                expected,
                remove: Vec::new(),
                add,
            })
            .map_err(CoordinatorError::Ledger)?;
        self.owners.insert(
            evidence.owner,
            ManagedOwner {
                owner: evidence.owner,
                claim_ids: receipt.added.iter().map(|claim| claim.id).collect(),
                state: ManagedState::Stationary {
                    node: evidence.node,
                    since: evidence.observed_at,
                },
            },
        );
        Ok(receipt)
    }

    /// Validates a registration on a private authority copy without publishing it.
    pub(crate) fn validate_registration(
        &self,
        evidence: StationaryEvidence,
    ) -> Result<(), CoordinatorError> {
        let mut staged = self.clone();
        let token = staged.snapshot().token();
        staged.register(token, evidence).map(|_| ())
    }

    /// Validates a plan replacement on a private authority copy without publishing it.
    pub(crate) fn validate_plan(
        &self,
        request: &PlanRequest,
        evidence: StationaryEvidence,
        plan: Plan,
    ) -> Result<(), CoordinatorError> {
        let mut staged = self.clone();
        staged.commit_plan(request, evidence, plan).map(|_| ())
    }

    /// Validates a batch replacement on a private authority copy without publishing it.
    pub(crate) fn validate_batch(&self, proposal: BatchProposal) -> Result<(), CoordinatorError> {
        let mut staged = self.clone();
        staged.commit_batch(proposal).map(|_| ())
    }

    /// Plans against an immutable draft after removing this owner's managed claims.
    pub fn propose(
        &self,
        request: &PlanRequest,
        evidence: StationaryEvidence,
    ) -> Result<PlanOutcome, CoordinatorError> {
        self.snapshot().propose(request, evidence)
    }

    /// Plans a prioritized batch against private temporary holds and one shared
    /// deterministic work budget. No authority IDs or revisions are consumed.
    pub fn propose_batch(
        &self,
        requests: &[BatchRequest],
        budget: BatchBudget,
        alternate_orders: &[Vec<OwnerId>],
    ) -> Result<BatchOutcome, CoordinatorError> {
        if requests.is_empty() {
            return Err(CoordinatorError::EmptyBatch);
        }
        if requests.len() as u64 > self.graph.limits().batch_owners {
            return Err(CoordinatorError::BatchOwnerLimit);
        }
        if alternate_orders.len() as u64 > self.graph.limits().batch_owners {
            return Err(CoordinatorError::AlternateOrderLimit);
        }

        let mut participants = requests.to_vec();
        participants.sort_by_key(|item| (item.request.owner, item.request.id));
        let planning_tick = participants[0].request.start_at;
        let mut owners = BTreeSet::new();
        let mut request_ids = BTreeSet::new();
        let mut records = BTreeMap::<OwnerId, ManagedOwner>::new();
        for participant in &participants {
            let owner = participant.request.owner;
            if !owners.insert(owner) {
                return Err(CoordinatorError::DuplicateBatchOwner(owner));
            }
            if !request_ids.insert(participant.request.id) {
                return Err(CoordinatorError::DuplicateBatchRequest(
                    participant.request.id,
                ));
            }
            if participant.request.start_at != planning_tick {
                return Err(CoordinatorError::MixedPlanningTick);
            }
            let record = self
                .owners
                .get(&owner)
                .cloned()
                .ok_or(CoordinatorError::OwnerNotRegistered(owner))?;
            validate_evidence(
                &self.graph,
                &record,
                &participant.request,
                participant.evidence,
            )?;
            records.insert(owner, record);
        }

        let mut ranked = participants.iter().collect::<Vec<_>>();
        ranked.sort_by(|left, right| {
            right
                .priority
                .cmp(&left.priority)
                .then_with(|| left.request.owner.cmp(&right.request.owner))
                .then_with(|| left.request.id.cmp(&right.request.id))
        });
        let baseline = ranked
            .iter()
            .map(|item| item.request.owner)
            .collect::<Vec<_>>();
        validate_alternate_orders(
            &baseline,
            alternate_orders,
            self.graph.limits().batch_owners,
        )?;

        let base = self.ledger.snapshot();
        let removals = participants
            .iter()
            .flat_map(|item| records[&item.request.owner].claim_ids.iter().copied())
            .collect::<Vec<_>>();
        let mut temporary_claims = Vec::new();
        for participant in &participants {
            let node = self
                .graph
                .node(participant.evidence.node)
                .ok_or(CoordinatorError::InvalidStationaryEvidence)?;
            temporary_claims.extend(hold_claims(
                participant.request.owner,
                &node.hold,
                planning_tick,
                Provenance::ManagedHold,
            ));
        }
        let initial_draft = match base.overlay(&removals, &temporary_claims) {
            Ok(draft) => draft,
            Err(CommitError::CapacityConflict(conflict)) => {
                return Ok(BatchOutcome::InitialOccupancyConflict {
                    conflict,
                    stats: BatchStats::default(),
                });
            }
            Err(error) => return Err(CoordinatorError::Ledger(error)),
        };

        let mut orders = Vec::with_capacity(alternate_orders.len().saturating_add(1));
        orders.push(baseline);
        orders.extend(alternate_orders.iter().cloned());
        let by_owner = participants
            .iter()
            .map(|item| (item.request.owner, item))
            .collect::<BTreeMap<_, _>>();
        let mut stats = BatchStats::default();

        for (attempt_index, order) in orders.iter().enumerate() {
            let mut draft = initial_draft.clone();
            let mut proposed = Vec::with_capacity(participants.len());
            let mut attempt_failure = None;
            for owner in order {
                let participant = by_owner[owner];
                let temporary_ids = draft
                    .claims()
                    .filter(|claim| {
                        claim.owner == *owner && claim.provenance == Provenance::ManagedHold
                    })
                    .map(|claim| claim.id)
                    .collect::<Vec<_>>();
                let search_view = draft
                    .overlay(&temporary_ids, &[])
                    .map_err(CoordinatorError::Ledger)?;
                let request_budget = component_min(
                    participant.request.budget,
                    remaining_budget(budget, stats.total)?,
                );
                let mut request = participant.request.clone();
                request.budget = request_budget;
                let outcome = planner::plan(&self.graph, &search_view, &request)
                    .map_err(CoordinatorError::Planner)?;
                let search_stats = match &outcome {
                    PlanOutcome::Found { stats, .. }
                    | PlanOutcome::NoPlanWithinHorizon { stats }
                    | PlanOutcome::BudgetExhausted { stats } => *stats,
                };
                add_stats(&mut stats.total, search_stats)?;
                stats.requests.push(BatchRequestWork {
                    owner: *owner,
                    request_id: participant.request.id,
                    attempt_index,
                    stats: search_stats,
                });
                match outcome {
                    PlanOutcome::Found { plan, .. } => {
                        let claims =
                            planner::verify_plan(&self.graph, &search_view, &request, &plan)
                                .map_err(CoordinatorError::InvalidPlan)?;
                        draft = search_view
                            .overlay(&[], &claims)
                            .map_err(CoordinatorError::Ledger)?;
                        proposed.push(ProposedPlan {
                            participant: participant.clone(),
                            plan,
                        });
                    }
                    PlanOutcome::NoPlanWithinHorizon { .. } => {
                        attempt_failure = Some(BatchFailure {
                            request_id: participant.request.id,
                            owner: *owner,
                            cause: BatchFailureCause::NoPlanWithinHorizon,
                            exhausted_budgets: Vec::new(),
                        });
                        break;
                    }
                    PlanOutcome::BudgetExhausted {
                        stats: search_stats,
                    } => {
                        let failure = BatchFailure {
                            request_id: participant.request.id,
                            owner: *owner,
                            cause: BatchFailureCause::BudgetExhausted,
                            exhausted_budgets: search_stats
                                .exhausted_budget
                                .map(batch_budget_kind)
                                .into_iter()
                                .collect(),
                        };
                        stats.attempts.push(BatchAttempt {
                            order: order.clone(),
                            failure: Some(failure.clone()),
                        });
                        return Ok(BatchOutcome::BudgetExhausted { failure, stats });
                    }
                }
            }
            stats.attempts.push(BatchAttempt {
                order: order.clone(),
                failure: attempt_failure.clone(),
            });
            if attempt_failure.is_none() {
                return Ok(BatchOutcome::Found {
                    proposal: BatchProposal {
                        base: base.token(),
                        graph_version: self.graph.version(),
                        participants,
                        planning_order: order.clone(),
                        plans: proposed,
                    },
                    stats,
                });
            }
        }
        Ok(BatchOutcome::NoBatchFoundWithOrders { stats })
    }

    /// Advances the shared revision for an atomic model-only authority change.
    pub(crate) fn advance_model_revision(
        &mut self,
        expected: SnapshotToken,
    ) -> Result<CommitReceipt, CoordinatorError> {
        self.ledger
            .advance_revision(expected)
            .map_err(CoordinatorError::Ledger)
    }

    /// Revalidates a provisional batch and publishes all plan replacements in
    /// one revision-checked transaction.
    pub fn commit_batch(
        &mut self,
        proposal: BatchProposal,
    ) -> Result<BatchReceipt, CoordinatorError> {
        self.check_token(proposal.base)?;
        if proposal.graph_version != self.graph.version() {
            return Err(CoordinatorError::InvalidAlternateOrder);
        }
        let owners = proposal
            .participants
            .iter()
            .map(|participant| participant.request.owner)
            .collect::<BTreeSet<_>>();
        if proposal.participants.is_empty() || owners.len() != proposal.participants.len() {
            return Err(CoordinatorError::InvalidAlternateOrder);
        }
        validate_order(&owners, &proposal.planning_order)?;
        if proposal.plans.len() != proposal.participants.len() {
            return Err(CoordinatorError::InvalidAlternateOrder);
        }
        let participants = proposal
            .participants
            .iter()
            .map(|participant| (participant.request.owner, participant))
            .collect::<BTreeMap<_, _>>();
        let planning_tick = proposal.participants[0].request.start_at;
        let mut request_ids = BTreeSet::new();
        for participant in &proposal.participants {
            if participant.request.start_at != planning_tick {
                return Err(CoordinatorError::MixedPlanningTick);
            }
            if !request_ids.insert(participant.request.id) {
                return Err(CoordinatorError::DuplicateBatchRequest(
                    participant.request.id,
                ));
            }
        }
        let proposed = proposal
            .plans
            .iter()
            .map(|plan| (plan.participant.request.owner, plan))
            .collect::<BTreeMap<_, _>>();
        if proposed.len() != proposal.plans.len()
            || proposed.keys().copied().collect::<BTreeSet<_>>() != owners
        {
            return Err(CoordinatorError::InvalidAlternateOrder);
        }

        let mut old_records = BTreeMap::new();
        for participant in &proposal.participants {
            let owner = participant.request.owner;
            let record = self
                .owners
                .get(&owner)
                .cloned()
                .ok_or(CoordinatorError::OwnerNotRegistered(owner))?;
            validate_evidence(
                &self.graph,
                &record,
                &participant.request,
                participant.evidence,
            )?;
            old_records.insert(owner, record);
        }
        let removals = proposal
            .participants
            .iter()
            .flat_map(|participant| {
                old_records[&participant.request.owner]
                    .claim_ids
                    .iter()
                    .copied()
            })
            .collect::<Vec<_>>();
        let base = self.ledger.snapshot();
        let replacement_view = base
            .overlay(&removals, &[])
            .map_err(CoordinatorError::Ledger)?;

        let first_plan_id = self.next_plan_id.ok_or(CoordinatorError::PlanIdExhausted)?;
        let last = u128::from(first_plan_id)
            .checked_add(proposal.planning_order.len() as u128 - 1)
            .ok_or(CoordinatorError::ArithmeticOverflow)?;
        if last > u128::from(u64::MAX) {
            return Err(CoordinatorError::PlanIdExhausted);
        }
        let mut claims_to_add = Vec::new();
        let mut assigned = Vec::with_capacity(proposal.plans.len());
        let mut claims_by_owner = BTreeMap::<OwnerId, Vec<ClaimId>>::new();
        for (index, owner) in proposal.planning_order.iter().enumerate() {
            let proposed_plan = proposed[owner];
            let participant = participants[owner];
            if proposed_plan.participant != *participant {
                return Err(CoordinatorError::InvalidAlternateOrder);
            }
            let claims = planner::verify_plan(
                &self.graph,
                &replacement_view,
                &participant.request,
                &proposed_plan.plan,
            )
            .map_err(CoordinatorError::InvalidPlan)?;
            let offset = u64::try_from(index).map_err(|_| CoordinatorError::ArithmeticOverflow)?;
            let plan_id = PlanId::new(
                first_plan_id
                    .checked_add(offset)
                    .ok_or(CoordinatorError::PlanIdExhausted)?,
            );
            for mut claim in claims {
                claim.provenance = Provenance::Plan(plan_id);
                claims_to_add.push(claim);
            }
            assigned.push(CommittedBatchPlan {
                owner: *owner,
                plan_id,
                plan: proposed_plan.plan.clone(),
            });
        }
        replacement_view
            .overlay(&[], &claims_to_add)
            .map_err(CoordinatorError::Ledger)?;
        let receipt = self
            .ledger
            .try_commit(Transaction {
                expected: proposal.base,
                remove: removals,
                add: claims_to_add,
            })
            .map_err(CoordinatorError::Ledger)?;
        for claim in &receipt.added {
            if let Provenance::Plan(plan_id) = claim.provenance {
                if let Some(committed) = assigned.iter().find(|item| item.plan_id == plan_id) {
                    claims_by_owner
                        .entry(committed.owner)
                        .or_default()
                        .push(claim.id);
                }
            }
        }
        for committed in &assigned {
            let proposed_plan = proposed[&committed.owner];
            self.owners.insert(
                committed.owner,
                ManagedOwner {
                    owner: committed.owner,
                    claim_ids: claims_by_owner.remove(&committed.owner).unwrap_or_default(),
                    state: ManagedState::Planned {
                        plan_id: committed.plan_id,
                        plan: committed.plan.clone(),
                        request: alloc::boxed::Box::new(proposed_plan.participant.request.clone()),
                        revision: receipt.current.revision,
                    },
                },
            );
        }
        self.next_plan_id = if last < u128::from(u64::MAX) {
            Some(last as u64 + 1)
        } else {
            None
        };
        Ok(BatchReceipt {
            commit: receipt,
            plans: assigned,
        })
    }

    /// Verifies and atomically replaces an owner's current hold or plan.
    pub fn commit_plan(
        &mut self,
        request: &PlanRequest,
        evidence: StationaryEvidence,
        plan: Plan,
    ) -> Result<PlanReceipt, CoordinatorError> {
        self.check_token(plan.source)?;
        let current = self
            .owners
            .get(&request.owner)
            .cloned()
            .ok_or(CoordinatorError::OwnerNotRegistered(request.owner))?;
        validate_evidence(&self.graph, &current, request, evidence)?;
        let base = self.ledger.snapshot();
        let draft = base
            .overlay(&current.claim_ids, &[])
            .map_err(CoordinatorError::Ledger)?;
        let claims = planner::verify_plan(&self.graph, &draft, request, &plan)
            .map_err(CoordinatorError::InvalidPlan)?;
        let raw_plan_id = self.next_plan_id.ok_or(CoordinatorError::PlanIdExhausted)?;
        let plan_id = PlanId::new(raw_plan_id);
        let add = claims
            .into_iter()
            .map(|mut claim| {
                claim.provenance = Provenance::Plan(plan_id);
                claim
            })
            .collect();
        let receipt = self
            .ledger
            .try_commit(Transaction {
                expected: plan.source,
                remove: current.claim_ids.clone(),
                add,
            })
            .map_err(CoordinatorError::Ledger)?;
        self.next_plan_id = raw_plan_id.checked_add(1);
        self.owners.insert(
            request.owner,
            ManagedOwner {
                owner: request.owner,
                claim_ids: receipt.added.iter().map(|claim| claim.id).collect(),
                state: ManagedState::Planned {
                    plan_id,
                    plan: plan.clone(),
                    request: alloc::boxed::Box::new(request.clone()),
                    revision: receipt.current.revision,
                },
            },
        );
        Ok(PlanReceipt {
            owner: request.owner,
            plan_id,
            plan,
            commit: receipt,
        })
    }

    /// Converts a registered owner to a new indefinite stationary hold.
    pub fn convert_to_hold(
        &mut self,
        expected: SnapshotToken,
        evidence: StationaryEvidence,
    ) -> Result<CommitReceipt, CoordinatorError> {
        self.check_token(expected)?;
        let old = self
            .owners
            .get(&evidence.owner)
            .cloned()
            .ok_or(CoordinatorError::OwnerNotRegistered(evidence.owner))?;
        validate_evidence_without_request(&self.graph, &old, evidence)?;
        let node = self
            .graph
            .node(evidence.node)
            .ok_or(CoordinatorError::InvalidStationaryEvidence)?;
        let add = hold_claims(
            evidence.owner,
            &node.hold,
            evidence.observed_at,
            Provenance::ManagedHold,
        );
        let receipt = self
            .ledger
            .try_commit(Transaction {
                expected,
                remove: old.claim_ids,
                add,
            })
            .map_err(CoordinatorError::Ledger)?;
        self.owners.insert(
            evidence.owner,
            ManagedOwner {
                owner: evidence.owner,
                claim_ids: receipt.added.iter().map(|claim| claim.id).collect(),
                state: ManagedState::Stationary {
                    node: evidence.node,
                    since: evidence.observed_at,
                },
            },
        );
        Ok(receipt)
    }

    pub(crate) fn recover_to_hold(
        &mut self,
        expected: SnapshotToken,
        evidence: StationaryEvidence,
    ) -> Result<CommitReceipt, CoordinatorError> {
        self.check_token(expected)?;
        let old = self
            .owners
            .get(&evidence.owner)
            .cloned()
            .ok_or(CoordinatorError::OwnerNotRegistered(evidence.owner))?;
        if self.graph.node(evidence.node).is_none() {
            return Err(CoordinatorError::InvalidStationaryEvidence);
        }
        let node = self
            .graph
            .node(evidence.node)
            .ok_or(CoordinatorError::InvalidStationaryEvidence)?;
        let add = hold_claims(
            evidence.owner,
            &node.hold,
            evidence.observed_at,
            Provenance::ManagedHold,
        );
        let receipt = self
            .ledger
            .try_commit(Transaction {
                expected,
                remove: old.claim_ids,
                add,
            })
            .map_err(CoordinatorError::Ledger)?;
        self.owners.insert(
            evidence.owner,
            ManagedOwner {
                owner: evidence.owner,
                claim_ids: receipt.added.iter().map(|claim| claim.id).collect(),
                state: ManagedState::Stationary {
                    node: evidence.node,
                    since: evidence.observed_at,
                },
            },
        );
        Ok(receipt)
    }

    /// Retires an owner only after an explicit trusted clearance assertion.
    pub fn retire(
        &mut self,
        expected: SnapshotToken,
        evidence: RetirementEvidence,
    ) -> Result<CommitReceipt, CoordinatorError> {
        self.check_token(expected)?;
        let old = self
            .owners
            .get(&evidence.owner)
            .ok_or(CoordinatorError::OwnerNotRegistered(evidence.owner))?;
        if evidence.cleared_at < state_start(old) {
            return Err(CoordinatorError::InvalidRetirementEvidence);
        }
        let receipt = self
            .ledger
            .try_commit(Transaction {
                expected,
                remove: old.claim_ids.clone(),
                add: Vec::new(),
            })
            .map_err(CoordinatorError::Ledger)?;
        self.owners.remove(&evidence.owner);
        Ok(receipt)
    }

    /// Adds external modeled blocks; callers cannot select managed provenance.
    pub fn add_external_blocks(
        &mut self,
        expected: SnapshotToken,
        mut claims: Vec<NewClaim>,
    ) -> Result<CommitReceipt, CoordinatorError> {
        self.check_token(expected)?;
        for claim in &mut claims {
            claim.provenance = Provenance::ExternalBlock;
        }
        let receipt = self
            .ledger
            .try_commit(Transaction {
                expected,
                remove: Vec::new(),
                add: claims,
            })
            .map_err(CoordinatorError::Ledger)?;
        self.external_claim_ids
            .extend(receipt.added.iter().map(|claim| claim.id));
        Ok(receipt)
    }

    /// Removes only IDs previously installed as external blocks.
    pub fn remove_external_blocks(
        &mut self,
        expected: SnapshotToken,
        claim_ids: Vec<ClaimId>,
    ) -> Result<CommitReceipt, CoordinatorError> {
        self.check_token(expected)?;
        let snapshot = self.ledger.snapshot();
        for id in &claim_ids {
            if !self.external_claim_ids.contains(id) {
                return Err(CoordinatorError::ManagedClaimViolation(*id));
            }
            let claim = snapshot
                .claim(*id)
                .ok_or(CoordinatorError::Ledger(CommitError::UnknownClaim(*id)))?;
            if matches!(
                claim.provenance,
                Provenance::Plan(_) | Provenance::ManagedHold
            ) {
                return Err(CoordinatorError::ManagedClaimViolation(*id));
            }
        }
        let receipt = self
            .ledger
            .try_commit(Transaction {
                expected,
                remove: claim_ids,
                add: Vec::new(),
            })
            .map_err(CoordinatorError::Ledger)?;
        for id in &receipt.removed {
            self.external_claim_ids.remove(id);
        }
        Ok(receipt)
    }

    fn check_token(&self, expected: SnapshotToken) -> Result<(), CoordinatorError> {
        let current = self.ledger.snapshot().token();
        if expected.domain != current.domain {
            return Err(CoordinatorError::Ledger(CommitError::WrongDomain {
                expected: current.domain,
                actual: expected.domain,
            }));
        }
        if expected.revision != current.revision {
            return Err(CoordinatorError::Ledger(CommitError::StaleRevision {
                current: current.revision,
                expected: expected.revision,
            }));
        }
        Ok(())
    }
}

/// Receipt for one atomically installed managed plan.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PlanReceipt {
    /// Registered owner.
    pub owner: OwnerId,
    /// Newly allocated managed plan identity.
    pub plan_id: PlanId,
    /// Verified canonical plan.
    pub plan: Plan,
    /// Exact atomic ledger publication.
    pub commit: CommitReceipt,
}

/// Coordinator validation, authority or managed-lifecycle failure.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CoordinatorError {
    /// The graph and ledger use different domains.
    WrongDomain { graph: DomainId, ledger: DomainId },
    /// Owner already has a managed hold or plan.
    OwnerAlreadyRegistered(OwnerId),
    /// Owner has no managed hold or plan.
    OwnerNotRegistered(OwnerId),
    /// Trusted stationary evidence does not match the request or lifecycle state.
    InvalidStationaryEvidence,
    /// Retirement evidence predates the owner's managed state.
    InvalidRetirementEvidence,
    /// A caller tried to remove a managed claim through the external-block API.
    ManagedClaimViolation(ClaimId),
    /// Managed plan ID counter cannot allocate another identity.
    PlanIdExhausted,
    /// Graph validation error.
    Graph(GraphError),
    /// Ledger transaction error.
    Ledger(CommitError),
    /// Pure planning request error.
    Planner(planner::PlannerError),
    /// Proposed route failed independent validation.
    InvalidPlan(PlanValidationError),
    /// Batch input has no participants.
    EmptyBatch,
    /// Participant count exceeds the configured batch owner limit.
    BatchOwnerLimit,
    /// An owner occurs more than once in batch input.
    DuplicateBatchOwner(OwnerId),
    /// A request ID occurs more than once in batch input.
    DuplicateBatchRequest(RequestId),
    /// Participants do not share one planning tick.
    MixedPlanningTick,
    /// A supplied alternate order is not a unique full owner permutation.
    InvalidAlternateOrder,
    /// The number of caller-supplied alternate orders exceeds the configured bound.
    AlternateOrderLimit,
    /// Aggregate work counters or ID allocation arithmetic overflowed.
    ArithmeticOverflow,
}

impl core::fmt::Display for CoordinatorError {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::WrongDomain { graph, ledger } => write!(
                formatter,
                "graph domain {} differs from ledger domain {}",
                graph.get(),
                ledger.get()
            ),
            Self::OwnerAlreadyRegistered(owner) => {
                write!(formatter, "owner {} is already registered", owner.get())
            }
            Self::OwnerNotRegistered(owner) => {
                write!(formatter, "owner {} is not registered", owner.get())
            }
            Self::InvalidStationaryEvidence => formatter
                .write_str("stationary evidence does not match the registered owner or request"),
            Self::InvalidRetirementEvidence => {
                formatter.write_str("retirement evidence predates the managed owner state")
            }
            Self::ManagedClaimViolation(id) => write!(
                formatter,
                "claim {} is managed and cannot be changed through the external-block API",
                id.get()
            ),
            Self::PlanIdExhausted => formatter.write_str("managed plan ID space exhausted"),
            Self::Graph(error) => write!(formatter, "invalid coordinator graph: {error}"),
            Self::Ledger(error) => write!(formatter, "coordinator ledger error: {error}"),
            Self::Planner(error) => write!(formatter, "coordinator planning error: {error}"),
            Self::InvalidPlan(error) => write!(formatter, "invalid proposed plan: {error}"),
            Self::EmptyBatch => formatter.write_str("batch must contain at least one request"),
            Self::BatchOwnerLimit => formatter.write_str("batch owner limit exceeded"),
            Self::DuplicateBatchOwner(owner) => {
                write!(formatter, "owner {} occurs twice in batch", owner.get())
            }
            Self::DuplicateBatchRequest(request) => {
                write!(formatter, "request {} occurs twice in batch", request.get())
            }
            Self::MixedPlanningTick => {
                formatter.write_str("all batch requests must use one planning tick")
            }
            Self::InvalidAlternateOrder => {
                formatter.write_str("alternate order must be a unique permutation of batch owners")
            }
            Self::AlternateOrderLimit => {
                formatter.write_str("alternate order count exceeds the configured bound")
            }
            Self::ArithmeticOverflow => {
                formatter.write_str("batch counter or plan ID arithmetic overflowed")
            }
        }
    }
}

#[cfg(feature = "std")]
impl std::error::Error for CoordinatorError {}

fn validate_evidence(
    graph: &Graph,
    owner: &ManagedOwner,
    request: &PlanRequest,
    evidence: StationaryEvidence,
) -> Result<(), CoordinatorError> {
    if evidence.owner != owner.owner
        || evidence.owner != request.owner
        || evidence.node != request.start
        || evidence.observed_at != request.start_at
        || graph.node(evidence.node).is_none()
    {
        return Err(CoordinatorError::InvalidStationaryEvidence);
    }
    validate_evidence_without_request(graph, owner, evidence)
}

fn validate_evidence_without_request(
    graph: &Graph,
    owner: &ManagedOwner,
    evidence: StationaryEvidence,
) -> Result<(), CoordinatorError> {
    if evidence.owner != owner.owner || graph.node(evidence.node).is_none() {
        return Err(CoordinatorError::InvalidStationaryEvidence);
    }
    match &owner.state {
        ManagedState::Stationary { node, since } => {
            if evidence.node != *node || evidence.observed_at < *since {
                return Err(CoordinatorError::InvalidStationaryEvidence);
            }
        }
        ManagedState::Planned { plan, request, .. } => {
            if evidence.observed_at < request.start_at
                || !plan_contains_node(graph, plan, evidence.node)
            {
                return Err(CoordinatorError::InvalidStationaryEvidence);
            }
        }
    }
    Ok(())
}

fn plan_contains_node(graph: &Graph, plan: &Plan, target: NodeId) -> bool {
    if plan.start == target {
        return true;
    }
    plan.steps.iter().any(|movement| {
        graph
            .edge(movement.edge)
            .is_some_and(|edge| edge.to == target)
    })
}

fn state_start(owner: &ManagedOwner) -> Tick {
    match &owner.state {
        ManagedState::Stationary { since, .. } => *since,
        ManagedState::Planned { request, .. } => request.start_at,
    }
}

fn hold_claims(
    owner: OwnerId,
    demands: &crate::DemandSet,
    since: Tick,
    provenance: Provenance,
) -> Vec<NewClaim> {
    let interval = Interval::forever(since);
    demands
        .as_slice()
        .iter()
        .map(|demand| NewClaim {
            owner,
            resource: demand.resource,
            units: demand.units,
            interval,
            provenance,
        })
        .collect()
}

fn validate_alternate_orders(
    baseline: &[OwnerId],
    alternates: &[Vec<OwnerId>],
    maximum: u64,
) -> Result<(), CoordinatorError> {
    if alternates.len() as u64 > maximum {
        return Err(CoordinatorError::AlternateOrderLimit);
    }
    let expected = baseline.iter().copied().collect::<BTreeSet<_>>();
    let mut previous = BTreeSet::<Vec<OwnerId>>::new();
    previous.insert(baseline.to_vec());
    for order in alternates {
        validate_order(&expected, order)?;
        if !previous.insert(order.clone()) {
            return Err(CoordinatorError::InvalidAlternateOrder);
        }
    }
    Ok(())
}

fn validate_order(expected: &BTreeSet<OwnerId>, order: &[OwnerId]) -> Result<(), CoordinatorError> {
    if order.len() != expected.len() {
        return Err(CoordinatorError::InvalidAlternateOrder);
    }
    let actual = order.iter().copied().collect::<BTreeSet<_>>();
    if &actual != expected || actual.len() != order.len() {
        return Err(CoordinatorError::InvalidAlternateOrder);
    }
    Ok(())
}

fn remaining_budget(
    budget: BatchBudget,
    total: SearchStats,
) -> Result<SearchBudget, CoordinatorError> {
    Ok(SearchBudget {
        queue_pops: budget
            .queue_pops
            .checked_sub(total.queue_pops)
            .ok_or(CoordinatorError::ArithmeticOverflow)?,
        successor_examinations: budget
            .successor_examinations
            .checked_sub(total.successor_examinations)
            .ok_or(CoordinatorError::ArithmeticOverflow)?,
        boundary_examinations: budget
            .boundary_examinations
            .checked_sub(total.boundary_examinations)
            .ok_or(CoordinatorError::ArithmeticOverflow)?,
    })
}

fn component_min(left: SearchBudget, right: SearchBudget) -> SearchBudget {
    SearchBudget {
        queue_pops: left.queue_pops.min(right.queue_pops),
        successor_examinations: left
            .successor_examinations
            .min(right.successor_examinations),
        boundary_examinations: left.boundary_examinations.min(right.boundary_examinations),
    }
}

fn add_stats(total: &mut SearchStats, next: SearchStats) -> Result<(), CoordinatorError> {
    total.queue_pops = total
        .queue_pops
        .checked_add(next.queue_pops)
        .ok_or(CoordinatorError::ArithmeticOverflow)?;
    total.successor_examinations = total
        .successor_examinations
        .checked_add(next.successor_examinations)
        .ok_or(CoordinatorError::ArithmeticOverflow)?;
    total.boundary_examinations = total
        .boundary_examinations
        .checked_add(next.boundary_examinations)
        .ok_or(CoordinatorError::ArithmeticOverflow)?;
    total.interval_queries = total
        .interval_queries
        .checked_add(next.interval_queries)
        .ok_or(CoordinatorError::ArithmeticOverflow)?;
    total.cache_hits = total
        .cache_hits
        .checked_add(next.cache_hits)
        .ok_or(CoordinatorError::ArithmeticOverflow)?;
    total.cached_intervals = total
        .cached_intervals
        .checked_add(next.cached_intervals)
        .ok_or(CoordinatorError::ArithmeticOverflow)?;
    total.expanded_states = total
        .expanded_states
        .checked_add(next.expanded_states)
        .ok_or(CoordinatorError::ArithmeticOverflow)?;
    total.generated_labels = total
        .generated_labels
        .checked_add(next.generated_labels)
        .ok_or(CoordinatorError::ArithmeticOverflow)?;
    total.peak_heap_length = total.peak_heap_length.max(next.peak_heap_length);
    Ok(())
}

fn batch_budget_kind(kind: SearchWorkKind) -> BatchBudgetKind {
    match kind {
        SearchWorkKind::QueuePops => BatchBudgetKind::QueuePops,
        SearchWorkKind::SuccessorExaminations => BatchBudgetKind::SuccessorExaminations,
        SearchWorkKind::BoundaryExaminations => BatchBudgetKind::BoundaryExaminations,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graph::{AccessFilter, Edge, Node};
    use crate::{
        Demand, DemandSet, DurationTicks, EdgeId, GraphVersion, ModelLimits, ResourceCatalog,
        ResourceDefinition, ResourceId,
    };
    use alloc::vec;
    use core::num::NonZeroU32;

    fn setup() -> (Graph, Ledger) {
        let limits = ModelLimits::default();
        let catalog = ResourceCatalog::new(
            [10, 20, 30, 40, 50, 60]
                .into_iter()
                .map(|id| ResourceDefinition {
                    id: ResourceId::new(id),
                    capacity: NonZeroU32::new(1).expect("one"),
                }),
            limits,
        )
        .expect("catalog");
        let demands = |id| {
            DemandSet::new(
                vec![Demand {
                    resource: ResourceId::new(id),
                    units: NonZeroU32::new(1).expect("one"),
                }],
                &catalog,
                limits,
            )
            .expect("demands")
        };
        let nodes = vec![
            Node {
                id: NodeId::new(1),
                hold: demands(10),
            },
            Node {
                id: NodeId::new(2),
                hold: demands(20),
            },
            Node {
                id: NodeId::new(3),
                hold: demands(30),
            },
        ];
        let edges = vec![
            Edge {
                id: EdgeId::new(7),
                from: NodeId::new(1),
                to: NodeId::new(2),
                duration: DurationTicks::new(3).expect("duration"),
                transit: demands(40),
            },
            Edge {
                id: EdgeId::new(8),
                from: NodeId::new(2),
                to: NodeId::new(1),
                duration: DurationTicks::new(3).expect("duration"),
                transit: demands(40),
            },
            Edge {
                id: EdgeId::new(9),
                from: NodeId::new(2),
                to: NodeId::new(3),
                duration: DurationTicks::new(2).expect("duration"),
                transit: demands(50),
            },
            Edge {
                id: EdgeId::new(10),
                from: NodeId::new(3),
                to: NodeId::new(2),
                duration: DurationTicks::new(2).expect("duration"),
                transit: demands(50),
            },
            Edge {
                id: EdgeId::new(11),
                from: NodeId::new(1),
                to: NodeId::new(3),
                duration: DurationTicks::new(8).expect("duration"),
                transit: demands(60),
            },
        ];
        let graph = Graph::new(
            DomainId::new(1),
            GraphVersion::new(1),
            &catalog,
            nodes,
            edges,
            limits,
        )
        .expect("graph");
        (graph, Ledger::new(DomainId::new(1), catalog))
    }

    fn setup_m02() -> (Graph, Ledger) {
        let limits = ModelLimits::default();
        let catalog = ResourceCatalog::new(
            [10, 20, 30, 40, 50]
                .into_iter()
                .map(|id| ResourceDefinition {
                    id: ResourceId::new(id),
                    capacity: NonZeroU32::new(1).expect("one"),
                }),
            limits,
        )
        .expect("catalog");
        let demands = |id| {
            DemandSet::new(
                vec![Demand {
                    resource: ResourceId::new(id),
                    units: NonZeroU32::new(1).expect("one"),
                }],
                &catalog,
                limits,
            )
            .expect("demands")
        };
        let nodes = vec![
            Node {
                id: NodeId::new(1),
                hold: demands(10),
            },
            Node {
                id: NodeId::new(2),
                hold: demands(20),
            },
            Node {
                id: NodeId::new(3),
                hold: demands(30),
            },
        ];
        let edges = vec![
            Edge {
                id: EdgeId::new(7),
                from: NodeId::new(1),
                to: NodeId::new(2),
                duration: DurationTicks::new(1).expect("duration"),
                transit: demands(40),
            },
            Edge {
                id: EdgeId::new(8),
                from: NodeId::new(2),
                to: NodeId::new(1),
                duration: DurationTicks::new(1).expect("duration"),
                transit: demands(40),
            },
            Edge {
                id: EdgeId::new(9),
                from: NodeId::new(2),
                to: NodeId::new(3),
                duration: DurationTicks::new(1).expect("duration"),
                transit: demands(50),
            },
        ];
        let graph = Graph::new(
            DomainId::new(1),
            GraphVersion::new(1),
            &catalog,
            nodes,
            edges,
            limits,
        )
        .expect("graph");
        (graph, Ledger::new(DomainId::new(1), catalog))
    }

    fn batch_request(owner: u64, start: u64, goal: u64, edge: u64, priority: i64) -> BatchRequest {
        BatchRequest {
            request: request(owner, start, goal, edge, 0),
            priority,
            evidence: StationaryEvidence {
                owner: OwnerId::new(owner),
                node: NodeId::new(start),
                observed_at: Tick::new(0),
            },
        }
    }

    fn batch_budget() -> BatchBudget {
        BatchBudget {
            queue_pops: 1_000,
            successor_examinations: 10_000,
            boundary_examinations: 10_000,
        }
    }

    fn request(owner: u64, start: u64, goal: u64, edge: u64, at: u64) -> PlanRequest {
        PlanRequest {
            id: crate::RequestId::new(owner + 100),
            owner: OwnerId::new(owner),
            start: NodeId::new(start),
            goal: NodeId::new(goal),
            start_at: Tick::new(at),
            latest_arrival: Tick::new(20),
            allowed: AccessFilter {
                allowed_nodes: None,
                allowed_edges: Some([EdgeId::new(edge)].into_iter().collect()),
            },
            budget: planner::SearchBudget {
                queue_pops: 100,
                successor_examinations: 100,
                boundary_examinations: 100,
            },
        }
    }

    fn external(owner: u64, resource: u64, start: u64, end: Option<u64>) -> NewClaim {
        NewClaim {
            owner: OwnerId::new(owner),
            resource: ResourceId::new(resource),
            units: NonZeroU32::new(1).expect("one"),
            interval: match end {
                Some(end) => Interval::finite(Tick::new(start), Tick::new(end)).expect("interval"),
                None => Interval::forever(Tick::new(start)),
            },
            provenance: Provenance::Plan(PlanId::new(999)),
        }
    }

    #[test]
    fn m01_registration_replacement_and_other_owner_preservation() {
        let (graph, ledger) = setup();
        let mut coordinator = Coordinator::new(graph, ledger).expect("coordinator");
        let first = coordinator.snapshot();
        coordinator
            .register(
                first.token(),
                StationaryEvidence {
                    owner: OwnerId::new(1),
                    node: NodeId::new(1),
                    observed_at: Tick::new(0),
                },
            )
            .expect("register A");
        let second = coordinator.snapshot();
        coordinator
            .register(
                second.token(),
                StationaryEvidence {
                    owner: OwnerId::new(2),
                    node: NodeId::new(3),
                    observed_at: Tick::new(0),
                },
            )
            .expect("register C");

        let request_a = request(1, 1, 2, 7, 0);
        let evidence_a = StationaryEvidence {
            owner: OwnerId::new(1),
            node: NodeId::new(1),
            observed_at: Tick::new(0),
        };
        let proposal = coordinator
            .propose(&request_a, evidence_a)
            .expect("proposal");
        let PlanOutcome::Found { plan, .. } = proposal else {
            panic!("expected a plan")
        };
        let receipt = coordinator
            .commit_plan(&request_a, evidence_a, plan)
            .expect("replace hold");
        assert_eq!(receipt.commit.current.revision.get(), 3);
        assert_eq!(receipt.plan_id, PlanId::new(1));
        let snapshot = coordinator.snapshot();
        assert!(matches!(
            snapshot.owner(OwnerId::new(1)).expect("owner").state,
            ManagedState::Planned { .. }
        ));
        assert!(matches!(
            snapshot.owner(OwnerId::new(2)).expect("owner").state,
            ManagedState::Stationary { node, .. } if node == NodeId::new(3)
        ));

        let request_b = request(2, 3, 2, 10, 0);
        let evidence_b = StationaryEvidence {
            owner: OwnerId::new(2),
            node: NodeId::new(3),
            observed_at: Tick::new(0),
        };
        assert!(matches!(
            coordinator.propose(&request_b, evidence_b),
            Ok(PlanOutcome::NoPlanWithinHorizon { .. })
        ));
        assert!(matches!(
            coordinator
                .snapshot()
                .owner(OwnerId::new(2))
                .expect("owner")
                .state,
            ManagedState::Stationary { node, .. } if node == NodeId::new(3)
        ));
    }

    #[test]
    fn m07_external_api_fences_managed_claims_and_stale_replacement_is_atomic() {
        let (graph, ledger) = setup();
        let mut coordinator = Coordinator::new(graph, ledger).expect("coordinator");
        let token = coordinator.snapshot().token();
        coordinator
            .register(
                token,
                StationaryEvidence {
                    owner: OwnerId::new(1),
                    node: NodeId::new(1),
                    observed_at: Tick::new(0),
                },
            )
            .expect("register");
        let managed_id = coordinator
            .snapshot()
            .owner(OwnerId::new(1))
            .expect("owner")
            .claim_ids[0];

        let unchanged = coordinator.snapshot();
        assert_eq!(
            coordinator.register(
                unchanged.token(),
                StationaryEvidence {
                    owner: OwnerId::new(1),
                    node: NodeId::new(1),
                    observed_at: Tick::new(0),
                }
            ),
            Err(CoordinatorError::OwnerAlreadyRegistered(OwnerId::new(1)))
        );
        assert_eq!(coordinator.snapshot().token(), unchanged.token());

        let token = coordinator.snapshot().token();
        let external_receipt = coordinator
            .add_external_blocks(token, vec![external(99, 50, 0, Some(1))])
            .expect("external block");
        let external_id = external_receipt.added[0].id;
        assert_eq!(
            external_receipt.added[0].provenance,
            Provenance::ExternalBlock
        );
        let snapshot = coordinator.snapshot();
        assert_eq!(
            coordinator.remove_external_blocks(snapshot.token(), vec![managed_id]),
            Err(CoordinatorError::ManagedClaimViolation(managed_id))
        );
        assert_eq!(coordinator.snapshot().token(), snapshot.token());

        let req = request(1, 1, 2, 7, 0);
        let evidence = StationaryEvidence {
            owner: OwnerId::new(1),
            node: NodeId::new(1),
            observed_at: Tick::new(0),
        };
        let stale_proposal = coordinator.propose(&req, evidence).expect("proposal");
        let PlanOutcome::Found { plan, .. } = stale_proposal else {
            panic!("expected a plan")
        };
        let token = coordinator.snapshot().token();
        coordinator
            .add_external_blocks(token, vec![external(98, 60, 0, Some(1))])
            .expect("advance revision");
        let before = coordinator.snapshot();
        assert!(matches!(
            coordinator.commit_plan(&req, evidence, plan),
            Err(CoordinatorError::Ledger(CommitError::StaleRevision { .. }))
        ));
        let after = coordinator.snapshot();
        assert_eq!(before.token(), after.token());
        assert_eq!(before.owner(OwnerId::new(1)), after.owner(OwnerId::new(1)));

        let PlanOutcome::Found { plan, .. } =
            coordinator.propose(&req, evidence).expect("fresh proposal")
        else {
            panic!("expected plan")
        };
        let committed = coordinator
            .commit_plan(&req, evidence, plan)
            .expect("fresh commit");
        assert_eq!(committed.plan_id, PlanId::new(1));
        let managed_plan_claim = coordinator
            .snapshot()
            .owner(OwnerId::new(1))
            .expect("owner")
            .claim_ids[0];
        let token = coordinator.snapshot().token();
        assert!(matches!(
            coordinator.remove_external_blocks(token, vec![managed_plan_claim]),
            Err(CoordinatorError::ManagedClaimViolation(_))
        ));

        let token = coordinator.snapshot().token();
        let removal = coordinator
            .remove_external_blocks(token, vec![external_id])
            .expect("remove external");
        assert_eq!(removal.current.revision.get(), token.revision.get() + 1);
    }

    #[test]
    fn convert_to_hold_and_retire_require_explicit_evidence() {
        let (graph, ledger) = setup();
        let mut coordinator = Coordinator::new(graph, ledger).expect("coordinator");
        let token = coordinator.snapshot().token();
        coordinator
            .register(
                token,
                StationaryEvidence {
                    owner: OwnerId::new(1),
                    node: NodeId::new(1),
                    observed_at: Tick::new(0),
                },
            )
            .expect("register");
        let request = request(1, 1, 2, 7, 0);
        let evidence = StationaryEvidence {
            owner: OwnerId::new(1),
            node: NodeId::new(1),
            observed_at: Tick::new(0),
        };
        let PlanOutcome::Found { plan, .. } =
            coordinator.propose(&request, evidence).expect("proposal")
        else {
            panic!("plan")
        };
        let receipt = coordinator
            .commit_plan(&request, evidence, plan)
            .expect("commit");
        let conversion_evidence = StationaryEvidence {
            owner: OwnerId::new(1),
            node: NodeId::new(2),
            observed_at: Tick::new(receipt.plan.arrival.get()),
        };
        let token = coordinator.snapshot().token();
        let hold_receipt = coordinator
            .convert_to_hold(token, conversion_evidence)
            .expect("convert");
        assert_eq!(
            hold_receipt.current.revision.get(),
            token.revision.get() + 1
        );
        assert!(matches!(
            coordinator
                .snapshot()
                .owner(OwnerId::new(1))
                .expect("owner")
                .state,
            ManagedState::Stationary { node, .. } if node == NodeId::new(2)
        ));
        let token = coordinator.snapshot().token();
        coordinator
            .retire(
                token,
                RetirementEvidence {
                    owner: OwnerId::new(1),
                    cleared_at: Tick::new(4),
                },
            )
            .expect("retire");
        assert!(coordinator.snapshot().owner(OwnerId::new(1)).is_none());
    }

    #[test]
    fn forged_capacity_conflict_does_not_change_registry_or_ledger() {
        let (graph, ledger) = setup();
        let mut coordinator = Coordinator::new(graph, ledger).expect("coordinator");
        let token = coordinator.snapshot().token();
        coordinator
            .register(
                token,
                StationaryEvidence {
                    owner: OwnerId::new(1),
                    node: NodeId::new(1),
                    observed_at: Tick::new(0),
                },
            )
            .expect("register");
        let token = coordinator.snapshot().token();
        coordinator
            .add_external_blocks(token, vec![external(99, 20, 4, None)])
            .expect("block destination forever");
        let before = coordinator.snapshot();
        let request = request(1, 1, 2, 7, 0);
        let forged = Plan {
            request_id: request.id,
            owner: request.owner,
            source: before.token(),
            graph_version: before.graph().version(),
            start: request.start,
            start_at: request.start_at,
            goal: request.goal,
            arrival: Tick::new(4),
            steps: vec![planner::Move {
                edge: EdgeId::new(7),
                depart: Tick::new(1),
                arrive: Tick::new(4),
            }],
        };
        let evidence = StationaryEvidence {
            owner: OwnerId::new(1),
            node: NodeId::new(1),
            observed_at: Tick::new(0),
        };
        assert!(matches!(
            coordinator.commit_plan(&request, evidence, forged),
            Err(CoordinatorError::InvalidPlan(
                PlanValidationError::CapacityConflict(_)
            ))
        ));
        let after = coordinator.snapshot();
        assert_eq!(after.token(), before.token());
        assert_eq!(after.owner(OwnerId::new(1)), before.owner(OwnerId::new(1)));
    }

    #[test]
    fn coordinator_rejects_unregistered_managed_provenance_at_construction() {
        let (graph, mut ledger) = setup();
        let token = ledger.snapshot().token();
        let receipt = ledger
            .try_commit(Transaction {
                expected: token,
                remove: Vec::new(),
                add: vec![external(1, 60, 0, Some(1))],
            })
            .expect("seed managed provenance");
        assert_eq!(
            Coordinator::new(graph, ledger).err(),
            Some(CoordinatorError::ManagedClaimViolation(receipt.added[0].id))
        );
    }

    #[test]
    fn m02_alternate_order_succeeds_and_commits_once() {
        let (graph, ledger) = setup_m02();
        let mut coordinator = Coordinator::new(graph, ledger).expect("coordinator");
        let token = coordinator.snapshot().token();
        coordinator
            .register(token, batch_request(1, 1, 1, 7, 0).evidence)
            .expect("register A");
        let token = coordinator.snapshot().token();
        coordinator
            .register(token, batch_request(2, 2, 2, 9, 0).evidence)
            .expect("register B");
        let participants = vec![batch_request(1, 1, 2, 7, 10), batch_request(2, 2, 3, 9, 0)];
        let before = coordinator.snapshot();
        let outcome = coordinator
            .propose_batch(
                &participants,
                batch_budget(),
                &[vec![OwnerId::new(2), OwnerId::new(1)]],
            )
            .expect("batch proposal");
        let BatchOutcome::Found { proposal, stats } = outcome else {
            panic!("expected a complete alternate order")
        };
        assert_eq!(stats.attempts.len(), 2);
        assert!(stats.attempts[0].failure.is_some());
        assert_eq!(
            proposal.planning_order,
            vec![OwnerId::new(2), OwnerId::new(1)]
        );
        assert_eq!(before.token(), coordinator.snapshot().token());
        assert_eq!(proposal.plans[0].plan.steps[0].depart, Tick::new(1));
        assert_eq!(proposal.plans[0].plan.arrival, Tick::new(2));
        assert_eq!(proposal.plans[1].plan.steps[0].depart, Tick::new(2));
        assert_eq!(proposal.plans[1].plan.arrival, Tick::new(3));
        let reversed = coordinator
            .propose_batch(
                &participants.iter().cloned().rev().collect::<Vec<_>>(),
                batch_budget(),
                &[vec![OwnerId::new(2), OwnerId::new(1)]],
            )
            .expect("permuted input");
        let BatchOutcome::Found {
            proposal: reversed_proposal,
            stats: reversed_stats,
        } = reversed
        else {
            panic!("expected permuted proposal")
        };
        assert_eq!(proposal, reversed_proposal);
        assert_eq!(stats, reversed_stats);

        let receipt = coordinator.commit_batch(proposal).expect("atomic commit");
        assert_eq!(
            receipt.commit.current.revision.get(),
            before.token().revision.get() + 1
        );
        assert_eq!(receipt.plans[0].owner, OwnerId::new(2));
        assert_eq!(receipt.plans[0].plan_id, PlanId::new(1));
        assert_eq!(receipt.plans[1].owner, OwnerId::new(1));
        assert_eq!(receipt.plans[1].plan_id, PlanId::new(2));
        assert_eq!(receipt.commit.removed.len(), 2);
        assert!(!receipt.commit.added.is_empty());
    }

    #[test]
    fn m03_failed_batch_and_stale_commit_preserve_authority() {
        let (graph, ledger) = setup_m02();
        let mut coordinator = Coordinator::new(graph, ledger).expect("coordinator");
        let token = coordinator.snapshot().token();
        coordinator
            .register(token, batch_request(1, 1, 1, 7, 0).evidence)
            .expect("A");
        let token = coordinator.snapshot().token();
        coordinator
            .register(token, batch_request(2, 2, 2, 9, 0).evidence)
            .expect("B");
        let token = coordinator.snapshot().token();
        coordinator
            .add_external_blocks(token, vec![external(99, 30, 0, None)])
            .expect("block C");
        let participants = vec![batch_request(1, 1, 2, 7, 10), batch_request(2, 2, 3, 9, 0)];
        let before = coordinator.snapshot();
        let result = coordinator
            .propose_batch(
                &participants,
                batch_budget(),
                &[vec![OwnerId::new(2), OwnerId::new(1)]],
            )
            .expect("no plan");
        assert!(matches!(
            result,
            BatchOutcome::NoBatchFoundWithOrders { .. }
        ));
        assert_eq!(coordinator.snapshot().token(), before.token());
        assert_eq!(
            coordinator.snapshot().owners().collect::<Vec<_>>(),
            before.owners().collect::<Vec<_>>()
        );

        let (graph, ledger) = setup_m02();
        let mut coordinator = Coordinator::new(graph, ledger).expect("coordinator");
        let token = coordinator.snapshot().token();
        coordinator
            .register(token, batch_request(1, 1, 1, 7, 0).evidence)
            .expect("A");
        let token = coordinator.snapshot().token();
        coordinator
            .register(token, batch_request(2, 2, 2, 9, 0).evidence)
            .expect("B");
        let outcome = coordinator
            .propose_batch(
                &participants,
                batch_budget(),
                &[vec![OwnerId::new(2), OwnerId::new(1)]],
            )
            .expect("proposal");
        let BatchOutcome::Found { proposal, .. } = outcome else {
            panic!("expected batch")
        };
        let token = coordinator.snapshot().token();
        coordinator
            .add_external_blocks(token, vec![external(98, 40, 10, Some(11))])
            .expect("advance revision");
        let before_commit = coordinator.snapshot();
        assert!(matches!(
            coordinator.commit_batch(proposal),
            Err(CoordinatorError::Ledger(CommitError::StaleRevision { .. }))
        ));
        let after_commit = coordinator.snapshot();
        assert_eq!(before_commit.token(), after_commit.token());
        assert_eq!(
            before_commit.owners().collect::<Vec<_>>(),
            after_commit.owners().collect::<Vec<_>>()
        );
    }

    #[test]
    fn m04_initial_occupancy_conflict_and_m05_swap_are_not_global_claims() {
        let (graph, ledger) = setup();
        let mut coordinator = Coordinator::new(graph, ledger).expect("coordinator");
        let token = coordinator.snapshot().token();
        coordinator
            .register(token, batch_request(1, 1, 1, 7, 0).evidence)
            .expect("A");
        let owner1_request = request(1, 1, 2, 7, 0);
        let owner1_evidence = StationaryEvidence {
            owner: OwnerId::new(1),
            node: NodeId::new(1),
            observed_at: Tick::new(0),
        };
        let PlanOutcome::Found { plan, .. } = coordinator
            .propose(&owner1_request, owner1_evidence)
            .expect("plan")
        else {
            panic!("plan")
        };
        coordinator
            .commit_plan(&owner1_request, owner1_evidence, plan)
            .expect("commit plan");
        let token = coordinator.snapshot().token();
        coordinator
            .add_external_blocks(token, vec![external(90, 10, 5, None)])
            .expect("block node A after old plan leaves");
        let owner2_evidence = StationaryEvidence {
            owner: OwnerId::new(2),
            node: NodeId::new(3),
            observed_at: Tick::new(5),
        };
        let token = coordinator.snapshot().token();
        coordinator
            .register(
                token,
                StationaryEvidence {
                    owner: OwnerId::new(2),
                    node: NodeId::new(3),
                    observed_at: Tick::new(0),
                },
            )
            .expect("register C");
        let requests = vec![
            BatchRequest {
                request: request(1, 1, 2, 7, 5),
                priority: 1,
                evidence: StationaryEvidence {
                    owner: OwnerId::new(1),
                    node: NodeId::new(1),
                    observed_at: Tick::new(5),
                },
            },
            BatchRequest {
                request: request(2, 3, 3, 10, 5),
                priority: 0,
                evidence: owner2_evidence,
            },
        ];
        assert!(matches!(
            coordinator.propose_batch(&requests, batch_budget(), &[]),
            Ok(BatchOutcome::InitialOccupancyConflict { .. })
        ));

        let (graph, ledger) = setup_m02();
        let mut coordinator = Coordinator::new(graph, ledger).expect("coordinator");
        let token = coordinator.snapshot().token();
        coordinator
            .register(token, batch_request(1, 1, 1, 7, 0).evidence)
            .expect("A");
        let token = coordinator.snapshot().token();
        coordinator
            .register(token, batch_request(2, 2, 2, 9, 0).evidence)
            .expect("B");
        let swap = vec![batch_request(1, 1, 2, 7, 0), batch_request(2, 2, 1, 8, 0)];
        let outcome = coordinator
            .propose_batch(
                &swap,
                batch_budget(),
                &[vec![OwnerId::new(2), OwnerId::new(1)]],
            )
            .expect("bounded orders");
        let BatchOutcome::NoBatchFoundWithOrders { stats } = outcome else {
            panic!("expected both orders to fail")
        };
        assert_eq!(stats.attempts.len(), 2);
        assert!(stats.attempts.iter().all(|attempt| {
            attempt
                .failure
                .as_ref()
                .is_some_and(|failure| failure.cause == BatchFailureCause::NoPlanWithinHorizon)
        }));
        assert_eq!(coordinator.snapshot().token().revision.get(), 2);
    }

    #[test]
    fn m06_alternate_orders_share_one_global_budget() {
        let (graph, ledger) = setup_m02();
        let mut coordinator = Coordinator::new(graph, ledger).expect("coordinator");
        let token = coordinator.snapshot().token();
        coordinator
            .register(token, batch_request(1, 1, 1, 7, 0).evidence)
            .expect("A");
        let token = coordinator.snapshot().token();
        coordinator
            .register(token, batch_request(2, 2, 2, 9, 0).evidence)
            .expect("B");
        let participants = vec![batch_request(1, 1, 2, 7, 10), batch_request(2, 2, 3, 9, 0)];
        let alternate = [vec![OwnerId::new(2), OwnerId::new(1)]];
        let complete = coordinator
            .propose_batch(&participants, batch_budget(), &alternate)
            .expect("complete query");
        let BatchOutcome::Found {
            stats: complete_stats,
            ..
        } = complete
        else {
            panic!("expected one successful ordering")
        };
        let bounded = BatchBudget {
            queue_pops: complete_stats.total.queue_pops.saturating_sub(1),
            successor_examinations: complete_stats.total.successor_examinations,
            boundary_examinations: complete_stats.total.boundary_examinations,
        };
        let before = coordinator.snapshot();
        let result = coordinator
            .propose_batch(&participants, bounded, &alternate)
            .expect("bounded query");
        let BatchOutcome::BudgetExhausted { failure, stats } = result else {
            unreachable!()
        };
        assert_eq!(failure.exhausted_budgets, vec![BatchBudgetKind::QueuePops]);
        assert_eq!(stats.attempts.len(), 2);
        assert_eq!(before.token(), coordinator.snapshot().token());
    }
}
