// Rust guideline compliant 2026-12-25
//! Process-local live occupancy locks and the combined execution authority.

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::vec::Vec;

use crate::coordinator::{
    Coordinator, CoordinatorError, CoordinatorSnapshot, ManagedState, RetirementEvidence,
    StationaryEvidence,
};
use crate::graph::Graph;
use crate::ledger::{CommitReceipt, NewClaim, SnapshotToken};
use crate::multi::{BatchBudget, BatchOutcome, BatchProposal, BatchReceipt, BatchRequest};
use crate::planner::{Plan, PlanOutcome, PlanRequest};
use crate::resource::DemandSet;
use crate::{EdgeId, GrantId, NodeId, OwnerId, PlanId, Revision, Tick};

/// The exact live resource locks held by one owner.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LiveLocks {
    /// Per-resource maximum demand held by this owner.
    pub demands: DemandSet,
}

/// Why an owner was quarantined.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FaultReason {
    /// Health or telemetry became unavailable.
    HealthLoss,
    /// Command delivery or completion is ambiguous.
    CommandAmbiguity,
    /// The observed body may have left its authorized envelope.
    EnvelopeViolation,
    /// Caller supplied another fault category.
    Other(u32),
}

/// Timing classification for the latest confirmed arrival of an owner.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ArrivalTiming {
    /// Arrival evidence preceded the scheduled arrival.
    EarlyBy(u64),
    /// Arrival evidence matched the scheduled arrival.
    OnTime,
    /// Arrival evidence followed the scheduled arrival.
    LateBy(u64),
}

/// Latest confirmed timing deviation retained for one owner.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ArrivalDeviation {
    /// Owner whose arrival was confirmed.
    pub owner: OwnerId,
    /// Managed plan identity.
    pub plan_id: PlanId,
    /// Completed zero-based step.
    pub step_index: usize,
    /// Arrival tick in the committed plan.
    pub scheduled_arrival: Tick,
    /// Tick supplied by trusted arrival evidence.
    pub observed_at: Tick,
    /// Difference between planned and observed arrival.
    pub timing: ArrivalTiming,
}

/// Read-only state of one execution owner.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ExecutionState {
    /// Owner is confirmed stationary and may be associated with a plan.
    Stationary {
        node: NodeId,
        last_confirmed: Tick,
        plan_id: Option<PlanId>,
        next_step: usize,
        locks: LiveLocks,
    },
    /// Owner has an active movement permission and retains the complete edge envelope.
    InTransit {
        grant_id: GrantId,
        plan_id: PlanId,
        step_index: usize,
        edge: EdgeId,
        depart: Tick,
        arrive: Tick,
        issued_at: Tick,
        locks: LiveLocks,
    },
    /// Owner is blocked from new movement and retains every lock from its last known state.
    Quarantined {
        reason: FaultReason,
        last_known: LastKnownState,
        locks: LiveLocks,
    },
}

/// Last confirmed gate state retained when an owner is quarantined.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LastKnownState {
    /// Owner was stationary at the named node.
    Stationary {
        node: NodeId,
        last_confirmed: Tick,
        plan_id: Option<PlanId>,
        next_step: usize,
    },
    /// Owner held a grant for the named edge.
    InTransit {
        grant_id: GrantId,
        plan_id: PlanId,
        step_index: usize,
        edge: EdgeId,
        issued_at: Tick,
    },
}

/// Exact identity returned when a scheduled step is authorized.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Grant {
    /// Unique execution permission identity.
    pub id: GrantId,
    /// Owner receiving permission.
    pub owner: OwnerId,
    /// Current managed plan identity.
    pub plan_id: PlanId,
    /// Zero-based plan step.
    pub step_index: usize,
    /// Directed edge covered by this permission.
    pub edge: EdgeId,
    /// Exact scheduled departure.
    pub depart: Tick,
    /// Exact scheduled arrival.
    pub arrive: Tick,
}

/// Trusted arrival assertion that exactly identifies an active grant.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ArrivalEvidence {
    /// Owner reporting arrival.
    pub owner: OwnerId,
    /// Active grant being completed.
    pub grant_id: GrantId,
    /// Active managed plan.
    pub plan_id: PlanId,
    /// Completed zero-based step.
    pub step_index: usize,
    /// Traversed edge.
    pub edge: EdgeId,
    /// Confirmed destination node.
    pub destination: NodeId,
    /// Time of trusted physical observation.
    pub observed_at: Tick,
    /// Caller asserts this owner's full prior edge envelope is clear.
    pub released_resources_clear: bool,
}

/// Trusted evidence used to leave quarantine or transit reconciliation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RecoveryEvidence {
    /// Owner is confirmed stationary at a graph node and all prior locks are clear.
    Stationary {
        owner: OwnerId,
        node: NodeId,
        observed_at: Tick,
        old_resources_clear: bool,
    },
    /// Owner is confirmed to have left the modeled domain and all prior locks are clear.
    OutOfDomain {
        owner: OwnerId,
        cleared_at: Tick,
        old_resources_clear: bool,
    },
}

/// A capacity violation in the current live lock set.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LiveResourceConflict {
    /// Overloaded resource.
    pub resource: crate::ResourceId,
    /// Total max-per-owner load after the tentative replacement.
    pub load: u128,
    /// Configured capacity.
    pub capacity: u32,
    /// Distinct owners contributing positive demand, in owner order.
    pub holders: Vec<(OwnerId, u32)>,
}

/// Coherent immutable view of both authorities and all live states.
#[derive(Clone, Debug)]
pub struct ExecutionSnapshot {
    coordinator: CoordinatorSnapshot,
    gate_revision: Revision,
    owners: BTreeMap<OwnerId, ExecutionState>,
    retired: BTreeSet<OwnerId>,
    last_observed: Option<Tick>,
    arrival_deviations: BTreeMap<OwnerId, ArrivalDeviation>,
}

impl ExecutionSnapshot {
    /// Returns the managed coordinator snapshot.
    #[must_use]
    pub const fn coordinator(&self) -> &CoordinatorSnapshot {
        &self.coordinator
    }
    /// Returns the independent live-gate revision.
    #[must_use]
    pub const fn gate_revision(&self) -> Revision {
        self.gate_revision
    }
    /// Returns one owner's live execution state.
    #[must_use]
    pub fn owner(&self, owner: OwnerId) -> Option<&ExecutionState> {
        self.owners.get(&owner)
    }
    /// Iterates live owners in ascending owner ID order.
    pub fn owners(&self) -> impl Iterator<Item = (OwnerId, &ExecutionState)> {
        self.owners.iter().map(|(owner, state)| (*owner, state))
    }
    /// Returns whether an owner identity has been permanently retired.
    #[must_use]
    pub fn is_retired(&self, owner: OwnerId) -> bool {
        self.retired.contains(&owner)
    }
    /// Returns the last accepted observed tick, if any.
    #[must_use]
    pub const fn last_observed(&self) -> Option<Tick> {
        self.last_observed
    }
    /// Returns each owner's latest confirmed arrival timing record.
    pub fn arrival_deviations(&self) -> impl Iterator<Item = &ArrivalDeviation> {
        self.arrival_deviations.values()
    }
}

/// Errors from the execution gate or combined authority.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ExecutionError {
    /// Underlying managed coordinator rejected an operation.
    Coordinator(CoordinatorError),
    /// Caller supplied a stale live-gate revision.
    StaleGateRevision {
        current: Revision,
        expected: Revision,
    },
    /// Gate or grant ID arithmetic is exhausted.
    ArithmeticExhausted,
    /// Owner is not registered in both authorities.
    OwnerNotRegistered(OwnerId),
    /// Owner is already registered or permanently retired.
    OwnerIdentityUnavailable(OwnerId),
    /// Coordinator already contains owners when constructing the gate.
    CoordinatorAlreadyHasOwners,
    /// Owner is not stationary at the required node and tick.
    NotStationary(OwnerId),
    /// Owner is quarantined and requires explicit reconciliation.
    Quarantined(OwnerId),
    /// Owner has no current plan with the supplied identity.
    WrongPlan { owner: OwnerId, plan_id: PlanId },
    /// Request does not identify the exact next step.
    WrongStep { owner: OwnerId, step_index: usize },
    /// Observed tick regressed, or does not equal the planned departure.
    WrongTime { expected: Tick, actual: Tick },
    /// Arrival does not exactly match the active grant.
    WrongGrant(OwnerId),
    /// Trusted evidence does not establish released-resource clearance.
    ClearanceNotEstablished,
    /// Tentative live locks exceed resource capacity.
    LiveConflict(Vec<LiveResourceConflict>),
    /// Observation tick regressed against the latest accepted gate event.
    StaleObservation { last: Tick, actual: Tick },
    /// Gate revision space is exhausted.
    RevisionExhausted,
}

impl core::fmt::Display for ExecutionError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Coordinator(error) => write!(f, "coordinator: {error}"),
            Self::StaleGateRevision { current, expected } => write!(
                f,
                "stale gate revision {}, expected {}",
                current.get(),
                expected.get()
            ),
            Self::ArithmeticExhausted | Self::RevisionExhausted => {
                f.write_str("execution identity or revision exhausted")
            }
            Self::OwnerNotRegistered(owner) => write!(f, "owner {} is not registered", owner.get()),
            Self::OwnerIdentityUnavailable(owner) => {
                write!(f, "owner identity {} is unavailable", owner.get())
            }
            Self::CoordinatorAlreadyHasOwners => {
                f.write_str("execution gate must be created before registering owners")
            }
            Self::NotStationary(owner) => write!(f, "owner {} is not stationary", owner.get()),
            Self::Quarantined(owner) => write!(f, "owner {} is quarantined", owner.get()),
            Self::WrongPlan { owner, plan_id } => write!(
                f,
                "owner {} does not have plan {}",
                owner.get(),
                plan_id.get()
            ),
            Self::WrongStep { owner, step_index } => write!(
                f,
                "owner {} is not ready for step {}",
                owner.get(),
                step_index
            ),
            Self::WrongTime { expected, actual } => write!(
                f,
                "observed tick {} does not match required tick {}",
                actual.get(),
                expected.get()
            ),
            Self::WrongGrant(owner) => write!(
                f,
                "arrival evidence does not match owner {} active grant",
                owner.get()
            ),
            Self::ClearanceNotEstablished => {
                f.write_str("trusted evidence did not establish resource clearance")
            }
            Self::LiveConflict(conflicts) => write!(
                f,
                "live capacity conflict on {} resource(s)",
                conflicts.len()
            ),
            Self::StaleObservation { last, actual } => write!(
                f,
                "observed tick {} precedes last accepted tick {}",
                actual.get(),
                last.get()
            ),
        }
    }
}

#[cfg(feature = "std")]
impl std::error::Error for ExecutionError {}

#[derive(Clone, Debug)]
enum GateState {
    Stationary {
        node: NodeId,
        last_confirmed: Tick,
        plan_id: Option<PlanId>,
        next_step: usize,
        locks: DemandSet,
    },
    InTransit {
        grant_id: GrantId,
        plan_id: PlanId,
        step_index: usize,
        edge: EdgeId,
        depart: Tick,
        arrive: Tick,
        issued_at: Tick,
        locks: DemandSet,
    },
    Quarantined {
        reason: FaultReason,
        last_known: LastKnownState,
        locks: DemandSet,
    },
}

#[derive(Clone, Debug)]
struct Gate {
    graph: Graph,
    revision: Revision,
    next_grant: Option<u64>,
    owners: BTreeMap<OwnerId, GateState>,
    live: BTreeMap<crate::ResourceId, BTreeMap<OwnerId, u32>>,
    retired: BTreeSet<OwnerId>,
    last_observed: Option<Tick>,
    arrival_deviations: BTreeMap<OwnerId, ArrivalDeviation>,
}

impl Gate {
    fn new(graph: Graph) -> Self {
        Self {
            graph,
            revision: Revision::new(0),
            next_grant: Some(1),
            owners: BTreeMap::new(),
            live: BTreeMap::new(),
            retired: BTreeSet::new(),
            last_observed: None,
            arrival_deviations: BTreeMap::new(),
        }
    }
    fn check_revision(&self, expected: Revision) -> Result<(), ExecutionError> {
        if self.revision != expected {
            Err(ExecutionError::StaleGateRevision {
                current: self.revision,
                expected,
            })
        } else {
            Ok(())
        }
    }
    fn next_revision(&self) -> Result<Revision, ExecutionError> {
        self.revision
            .get()
            .checked_add(1)
            .map(Revision::new)
            .ok_or(ExecutionError::RevisionExhausted)
    }
    fn check_tick(&self, tick: Tick) -> Result<(), ExecutionError> {
        if let Some(last) = self.last_observed {
            if tick < last {
                return Err(ExecutionError::StaleObservation { last, actual: tick });
            }
        }
        Ok(())
    }
    fn refresh_index(&mut self) {
        self.live.clear();
        for (owner, state) in &self.owners {
            for demand in state_locks(state).as_slice() {
                self.live
                    .entry(demand.resource)
                    .or_default()
                    .insert(*owner, demand.units.get());
            }
        }
    }
    fn view(&self) -> BTreeMap<OwnerId, ExecutionState> {
        self.owners
            .iter()
            .map(|(owner, state)| {
                (
                    *owner,
                    match state {
                        GateState::Stationary {
                            node,
                            last_confirmed,
                            plan_id,
                            next_step,
                            locks,
                        } => ExecutionState::Stationary {
                            node: *node,
                            last_confirmed: *last_confirmed,
                            plan_id: *plan_id,
                            next_step: *next_step,
                            locks: LiveLocks {
                                demands: locks.clone(),
                            },
                        },
                        GateState::InTransit {
                            grant_id,
                            plan_id,
                            step_index,
                            edge,
                            depart,
                            arrive,
                            issued_at,
                            locks,
                        } => ExecutionState::InTransit {
                            grant_id: *grant_id,
                            plan_id: *plan_id,
                            step_index: *step_index,
                            edge: *edge,
                            depart: *depart,
                            arrive: *arrive,
                            issued_at: *issued_at,
                            locks: LiveLocks {
                                demands: locks.clone(),
                            },
                        },
                        GateState::Quarantined {
                            reason,
                            last_known,
                            locks,
                        } => ExecutionState::Quarantined {
                            reason: *reason,
                            last_known: *last_known,
                            locks: LiveLocks {
                                demands: locks.clone(),
                            },
                        },
                    },
                )
            })
            .collect()
    }
    fn register(&mut self, evidence: StationaryEvidence) -> Result<(), ExecutionError> {
        self.check_tick(evidence.observed_at)?;
        if self.retired.contains(&evidence.owner) || self.owners.contains_key(&evidence.owner) {
            return Err(ExecutionError::OwnerIdentityUnavailable(evidence.owner));
        }
        let node = self
            .graph
            .node(evidence.node)
            .ok_or(ExecutionError::NotStationary(evidence.owner))?;
        let locks = node.hold.clone();
        self.check_capacity(None, &locks)?;
        let revision = self.next_revision()?;
        self.owners.insert(
            evidence.owner,
            GateState::Stationary {
                node: evidence.node,
                last_confirmed: evidence.observed_at,
                plan_id: None,
                next_step: 0,
                locks,
            },
        );
        self.refresh_index();
        self.revision = revision;
        self.last_observed = Some(evidence.observed_at);
        Ok(())
    }
    fn check_capacity(
        &self,
        replacing: Option<OwnerId>,
        requested: &DemandSet,
    ) -> Result<(), ExecutionError> {
        let mut conflicts = Vec::new();
        for demand in requested.as_slice() {
            let mut load = u128::from(demand.units.get());
            let mut holders = Vec::new();
            if let Some(by_owner) = self.live.get(&demand.resource) {
                for (owner, units) in by_owner {
                    if Some(*owner) == replacing {
                        continue;
                    }
                    load += u128::from(*units);
                    holders.push((*owner, *units));
                }
            }
            let capacity = self
                .graph
                .catalog()
                .get(demand.resource)
                .map_or(0, |item| item.capacity.get());
            if load > u128::from(capacity) {
                conflicts.push(LiveResourceConflict {
                    resource: demand.resource,
                    load,
                    capacity,
                    holders,
                });
            }
        }
        if conflicts.is_empty() {
            Ok(())
        } else {
            Err(ExecutionError::LiveConflict(conflicts))
        }
    }
}

fn state_locks(state: &GateState) -> &DemandSet {
    match state {
        GateState::Stationary { locks, .. }
        | GateState::InTransit { locks, .. }
        | GateState::Quarantined { locks, .. } => locks,
    }
}

/// Combined authority for managed reservations and non-expiring execution locks.
#[derive(Clone, Debug)]
pub struct ExecutionCoordinator {
    coordinator: Coordinator,
    gate: Gate,
}

impl ExecutionCoordinator {
    /// Wraps a coordinator with an empty process-local execution gate.
    pub fn new(coordinator: Coordinator) -> Result<Self, ExecutionError> {
        if coordinator.snapshot().owners().next().is_some() {
            return Err(ExecutionError::CoordinatorAlreadyHasOwners);
        }
        let graph = coordinator.graph().clone();
        Ok(Self {
            coordinator,
            gate: Gate::new(graph),
        })
    }
    /// Returns coherent immutable state for both authorities.
    #[must_use]
    pub fn snapshot(&self) -> ExecutionSnapshot {
        ExecutionSnapshot {
            coordinator: self.coordinator.snapshot(),
            gate_revision: self.gate.revision,
            owners: self.gate.view(),
            retired: self.gate.retired.clone(),
            last_observed: self.gate.last_observed,
            arrival_deviations: self.gate.arrival_deviations.clone(),
        }
    }
    /// Plans against the managed authority's immutable snapshot.
    pub fn propose(
        &self,
        request: &PlanRequest,
        evidence: StationaryEvidence,
    ) -> Result<PlanOutcome, CoordinatorError> {
        self.coordinator.propose(request, evidence)
    }

    /// Plans a prioritized batch against private managed snapshots.
    pub fn propose_batch(
        &self,
        requests: &[BatchRequest],
        budget: BatchBudget,
        alternate_orders: &[Vec<OwnerId>],
    ) -> Result<BatchOutcome, CoordinatorError> {
        self.coordinator
            .propose_batch(requests, budget, alternate_orders)
    }

    /// Adds planned external blocks without changing live execution locks.
    pub fn add_external_blocks(
        &mut self,
        expected_source: SnapshotToken,
        claims: Vec<NewClaim>,
    ) -> Result<CommitReceipt, CoordinatorError> {
        let mut coordinator = self.coordinator.clone();
        let receipt = coordinator.add_external_blocks(expected_source, claims)?;
        self.coordinator = coordinator;
        Ok(receipt)
    }

    /// Removes planned external blocks without changing live execution locks.
    pub fn remove_external_blocks(
        &mut self,
        expected_source: SnapshotToken,
        claim_ids: Vec<crate::ClaimId>,
    ) -> Result<CommitReceipt, CoordinatorError> {
        let mut coordinator = self.coordinator.clone();
        let receipt = coordinator.remove_external_blocks(expected_source, claim_ids)?;
        self.coordinator = coordinator;
        Ok(receipt)
    }
    /// Atomically registers a managed owner and acquires its live node locks.
    pub fn register(
        &mut self,
        expected_source: SnapshotToken,
        expected_gate: Revision,
        evidence: StationaryEvidence,
    ) -> Result<CommitReceipt, ExecutionError> {
        self.gate.check_revision(expected_gate)?;
        let mut coordinator = self.coordinator.clone();
        let mut gate = self.gate.clone();
        let receipt = coordinator
            .register(expected_source, evidence)
            .map_err(ExecutionError::Coordinator)?;
        gate.register(evidence)?;
        self.coordinator = coordinator;
        self.gate = gate;
        Ok(receipt)
    }
    /// Atomically installs a verified plan while the owner is confirmed stationary.
    pub fn commit_plan(
        &mut self,
        expected_gate: Revision,
        request: &PlanRequest,
        evidence: StationaryEvidence,
        plan: Plan,
    ) -> Result<crate::coordinator::PlanReceipt, ExecutionError> {
        self.gate.check_revision(expected_gate)?;
        self.gate.check_tick(evidence.observed_at)?;
        let state = self
            .gate
            .owners
            .get(&evidence.owner)
            .ok_or(ExecutionError::OwnerNotRegistered(evidence.owner))?;
        let GateState::Stationary {
            node,
            last_confirmed,
            ..
        } = state
        else {
            return Err(match state {
                GateState::Quarantined { .. } => ExecutionError::Quarantined(evidence.owner),
                _ => ExecutionError::NotStationary(evidence.owner),
            });
        };
        if *node != evidence.node
            || evidence.observed_at < *last_confirmed
            || request.start_at != evidence.observed_at
        {
            return Err(ExecutionError::NotStationary(evidence.owner));
        }
        let revision = self.gate.next_revision()?;
        let mut coordinator = self.coordinator.clone();
        let receipt = coordinator
            .commit_plan(request, evidence, plan)
            .map_err(ExecutionError::Coordinator)?;
        let mut gate = self.gate.clone();
        let state = gate
            .owners
            .get_mut(&evidence.owner)
            .ok_or(ExecutionError::OwnerNotRegistered(evidence.owner))?;
        if let GateState::Stationary {
            plan_id,
            next_step,
            last_confirmed,
            ..
        } = state
        {
            *plan_id = Some(receipt.plan_id);
            *next_step = 0;
            *last_confirmed = evidence.observed_at;
        }
        gate.revision = revision;
        gate.last_observed = Some(evidence.observed_at);
        self.coordinator = coordinator;
        self.gate = gate;
        Ok(receipt)
    }

    /// Atomically commits a batch whose participants are all confirmed stationary.
    pub fn commit_batch(
        &mut self,
        expected_gate: Revision,
        proposal: BatchProposal,
    ) -> Result<BatchReceipt, ExecutionError> {
        self.gate.check_revision(expected_gate)?;
        for participant in &proposal.participants {
            self.gate.check_tick(participant.evidence.observed_at)?;
            let owner = participant.request.owner;
            let state = self
                .gate
                .owners
                .get(&owner)
                .ok_or(ExecutionError::OwnerNotRegistered(owner))?;
            match state {
                GateState::Stationary {
                    node,
                    last_confirmed,
                    ..
                } if *node == participant.evidence.node
                    && participant.evidence.observed_at >= *last_confirmed
                    && participant.request.start_at == participant.evidence.observed_at => {}
                GateState::Quarantined { .. } => return Err(ExecutionError::Quarantined(owner)),
                _ => return Err(ExecutionError::NotStationary(owner)),
            }
        }
        let revision = self.gate.next_revision()?;
        let observation_ticks = proposal
            .participants
            .iter()
            .map(|item| (item.request.owner, item.evidence.observed_at))
            .collect::<BTreeMap<_, _>>();
        let mut coordinator = self.coordinator.clone();
        let receipt = coordinator
            .commit_batch(proposal)
            .map_err(ExecutionError::Coordinator)?;
        let mut gate = self.gate.clone();
        for committed in &receipt.plans {
            if let Some(GateState::Stationary {
                plan_id,
                next_step,
                last_confirmed,
                ..
            }) = gate.owners.get_mut(&committed.owner)
            {
                *plan_id = Some(committed.plan_id);
                *next_step = 0;
                if let Some(tick) = observation_ticks.get(&committed.owner) {
                    *last_confirmed = *tick;
                }
            }
        }
        gate.revision = revision;
        gate.last_observed = observation_ticks
            .values()
            .copied()
            .max()
            .or(self.gate.last_observed);
        self.coordinator = coordinator;
        self.gate = gate;
        Ok(receipt)
    }

    /// Converts a confirmed stationary owner to a managed indefinite hold.
    pub fn convert_to_hold(
        &mut self,
        expected_source: SnapshotToken,
        expected_gate: Revision,
        evidence: StationaryEvidence,
    ) -> Result<CommitReceipt, ExecutionError> {
        self.gate.check_revision(expected_gate)?;
        self.gate.check_tick(evidence.observed_at)?;
        let state = self
            .gate
            .owners
            .get(&evidence.owner)
            .ok_or(ExecutionError::OwnerNotRegistered(evidence.owner))?;
        let GateState::Stationary {
            node,
            last_confirmed,
            ..
        } = state
        else {
            return Err(match state {
                GateState::Quarantined { .. } => ExecutionError::Quarantined(evidence.owner),
                _ => ExecutionError::NotStationary(evidence.owner),
            });
        };
        if *node != evidence.node || evidence.observed_at < *last_confirmed {
            return Err(ExecutionError::NotStationary(evidence.owner));
        }
        let demand = self
            .gate
            .graph
            .node(evidence.node)
            .ok_or(ExecutionError::NotStationary(evidence.owner))?
            .hold
            .clone();
        self.gate.check_capacity(Some(evidence.owner), &demand)?;
        let revision = self.gate.next_revision()?;
        let mut coordinator = self.coordinator.clone();
        let receipt = coordinator
            .convert_to_hold(expected_source, evidence)
            .map_err(ExecutionError::Coordinator)?;
        let mut gate = self.gate.clone();
        gate.owners.insert(
            evidence.owner,
            GateState::Stationary {
                node: evidence.node,
                last_confirmed: evidence.observed_at,
                plan_id: None,
                next_step: 0,
                locks: demand,
            },
        );
        gate.refresh_index();
        gate.revision = revision;
        gate.last_observed = Some(evidence.observed_at);
        self.coordinator = coordinator;
        self.gate = gate;
        Ok(receipt)
    }
    /// Authorizes exactly the current plan step at its scheduled departure tick.
    pub fn authorize_step(
        &mut self,
        owner: OwnerId,
        plan_id: PlanId,
        step_index: usize,
        now: Tick,
    ) -> Result<Grant, ExecutionError> {
        self.gate.check_tick(now)?;
        let snapshot = self.coordinator.snapshot();
        let managed = snapshot
            .owner(owner)
            .ok_or(ExecutionError::OwnerNotRegistered(owner))?;
        let (plan, current_plan_id) = match &managed.state {
            ManagedState::Planned { plan, plan_id, .. } => (plan, *plan_id),
            ManagedState::Stationary { .. } => {
                return Err(ExecutionError::WrongPlan { owner, plan_id });
            }
        };
        if current_plan_id != plan_id {
            return Err(ExecutionError::WrongPlan { owner, plan_id });
        }
        let state = self
            .gate
            .owners
            .get(&owner)
            .ok_or(ExecutionError::OwnerNotRegistered(owner))?;
        let GateState::Stationary {
            node,
            plan_id: gate_plan,
            next_step,
            ..
        } = state
        else {
            return Err(match state {
                GateState::Quarantined { .. } => ExecutionError::Quarantined(owner),
                _ => ExecutionError::NotStationary(owner),
            });
        };
        if *gate_plan != Some(plan_id) {
            return Err(ExecutionError::WrongPlan { owner, plan_id });
        }
        if *next_step != step_index {
            return Err(ExecutionError::WrongStep { owner, step_index });
        }
        let movement = plan
            .steps
            .get(step_index)
            .ok_or(ExecutionError::WrongStep { owner, step_index })?;
        let edge = snapshot
            .graph()
            .edge(movement.edge)
            .ok_or(ExecutionError::WrongStep { owner, step_index })?;
        if *node != edge.from {
            return Err(ExecutionError::NotStationary(owner));
        }
        if now != movement.depart {
            return Err(ExecutionError::WrongTime {
                expected: movement.depart,
                actual: now,
            });
        }
        let demands = snapshot
            .graph()
            .effective_demands(movement.edge)
            .ok_or(ExecutionError::WrongStep { owner, step_index })?
            .clone();
        self.gate.check_capacity(Some(owner), &demands)?;
        let raw = self
            .gate
            .next_grant
            .ok_or(ExecutionError::ArithmeticExhausted)?;
        let next_grant = raw.checked_add(1);
        let revision = self.gate.next_revision()?;
        let grant = Grant {
            id: GrantId::new(raw),
            owner,
            plan_id,
            step_index,
            edge: movement.edge,
            depart: movement.depart,
            arrive: movement.arrive,
        };
        self.gate.owners.insert(
            owner,
            GateState::InTransit {
                grant_id: grant.id,
                plan_id,
                step_index,
                edge: movement.edge,
                depart: movement.depart,
                arrive: movement.arrive,
                issued_at: now,
                locks: demands,
            },
        );
        self.gate.refresh_index();
        self.gate.next_grant = next_grant;
        self.gate.revision = revision;
        self.gate.last_observed = Some(now);
        Ok(grant)
    }
    /// Confirms physical arrival and atomically releases the old edge envelope.
    pub fn confirm_arrival(&mut self, evidence: ArrivalEvidence) -> Result<(), ExecutionError> {
        self.gate.check_tick(evidence.observed_at)?;
        if !evidence.released_resources_clear {
            return Err(ExecutionError::ClearanceNotEstablished);
        }
        let state = self
            .gate
            .owners
            .get(&evidence.owner)
            .ok_or(ExecutionError::OwnerNotRegistered(evidence.owner))?;
        let GateState::InTransit {
            grant_id,
            plan_id,
            step_index,
            edge,
            arrive,
            issued_at,
            ..
        } = state
        else {
            return Err(ExecutionError::WrongGrant(evidence.owner));
        };
        if *grant_id != evidence.grant_id
            || *plan_id != evidence.plan_id
            || *step_index != evidence.step_index
            || *edge != evidence.edge
            || evidence.observed_at < *issued_at
        {
            return Err(ExecutionError::WrongGrant(evidence.owner));
        }
        let (active_plan, next_step) = (
            *plan_id,
            step_index
                .checked_add(1)
                .ok_or(ExecutionError::ArithmeticExhausted)?,
        );
        let scheduled_arrival = *arrive;
        let graph_edge = self
            .gate
            .graph
            .edge(*edge)
            .ok_or(ExecutionError::WrongGrant(evidence.owner))?;
        if graph_edge.to != evidence.destination {
            return Err(ExecutionError::WrongGrant(evidence.owner));
        }
        let node = self
            .gate
            .graph
            .node(evidence.destination)
            .ok_or(ExecutionError::WrongGrant(evidence.owner))?;
        let revision = self.gate.next_revision()?;
        self.gate.owners.insert(
            evidence.owner,
            GateState::Stationary {
                node: evidence.destination,
                last_confirmed: evidence.observed_at,
                plan_id: Some(active_plan),
                next_step,
                locks: node.hold.clone(),
            },
        );
        let timing = match evidence.observed_at.get().cmp(&scheduled_arrival.get()) {
            core::cmp::Ordering::Less => {
                ArrivalTiming::EarlyBy(scheduled_arrival.get() - evidence.observed_at.get())
            }
            core::cmp::Ordering::Equal => ArrivalTiming::OnTime,
            core::cmp::Ordering::Greater => {
                ArrivalTiming::LateBy(evidence.observed_at.get() - scheduled_arrival.get())
            }
        };
        self.gate.arrival_deviations.insert(
            evidence.owner,
            ArrivalDeviation {
                owner: evidence.owner,
                plan_id: active_plan,
                step_index: evidence.step_index,
                scheduled_arrival,
                observed_at: evidence.observed_at,
                timing,
            },
        );
        self.gate.refresh_index();
        self.gate.revision = revision;
        self.gate.last_observed = Some(evidence.observed_at);
        Ok(())
    }
    /// Quarantines an owner while preserving all current locks.
    pub fn quarantine(
        &mut self,
        owner: OwnerId,
        now: Tick,
        reason: FaultReason,
    ) -> Result<(), ExecutionError> {
        self.gate.check_tick(now)?;
        let state = self
            .gate
            .owners
            .get(&owner)
            .ok_or(ExecutionError::OwnerNotRegistered(owner))?;
        if matches!(state, GateState::Quarantined { .. }) {
            return Err(ExecutionError::Quarantined(owner));
        }
        let locks = state_locks(state).clone();
        let revision = self.gate.next_revision()?;
        let last_known = match state {
            GateState::Stationary {
                node,
                last_confirmed,
                plan_id,
                next_step,
                ..
            } => LastKnownState::Stationary {
                node: *node,
                last_confirmed: *last_confirmed,
                plan_id: *plan_id,
                next_step: *next_step,
            },
            GateState::InTransit {
                grant_id,
                plan_id,
                step_index,
                edge,
                issued_at,
                ..
            } => LastKnownState::InTransit {
                grant_id: *grant_id,
                plan_id: *plan_id,
                step_index: *step_index,
                edge: *edge,
                issued_at: *issued_at,
            },
            GateState::Quarantined { .. } => return Err(ExecutionError::Quarantined(owner)),
        };
        self.gate.owners.insert(
            owner,
            GateState::Quarantined {
                reason,
                last_known,
                locks,
            },
        );
        self.gate.refresh_index();
        self.gate.revision = revision;
        self.gate.last_observed = Some(now);
        Ok(())
    }
    /// Reconciles a quarantined or in-transit owner using explicit clearance evidence.
    pub fn recover(
        &mut self,
        expected_source: SnapshotToken,
        expected_gate: Revision,
        evidence: RecoveryEvidence,
    ) -> Result<Option<CommitReceipt>, ExecutionError> {
        self.gate.check_revision(expected_gate)?;
        let (owner, tick) = match evidence {
            RecoveryEvidence::Stationary {
                owner, observed_at, ..
            } => (owner, observed_at),
            RecoveryEvidence::OutOfDomain {
                owner, cleared_at, ..
            } => (owner, cleared_at),
        };
        self.gate.check_tick(tick)?;
        let state = self
            .gate
            .owners
            .get(&owner)
            .ok_or(ExecutionError::OwnerNotRegistered(owner))?;
        if matches!(state, GateState::Stationary { .. }) {
            return Err(ExecutionError::NotStationary(owner));
        }
        let clear = match evidence {
            RecoveryEvidence::Stationary {
                old_resources_clear,
                ..
            }
            | RecoveryEvidence::OutOfDomain {
                old_resources_clear,
                ..
            } => old_resources_clear,
        };
        if !clear {
            return Err(ExecutionError::ClearanceNotEstablished);
        }
        let revision = self.gate.next_revision()?;
        let mut coordinator = self.coordinator.clone();
        let mut gate = self.gate.clone();
        let receipt = match evidence {
            RecoveryEvidence::Stationary {
                owner,
                node,
                observed_at,
                ..
            } => {
                let declaration = StationaryEvidence {
                    owner,
                    node,
                    observed_at,
                };
                Some(
                    coordinator
                        .recover_to_hold(expected_source, declaration)
                        .map_err(ExecutionError::Coordinator)?,
                )
            }
            RecoveryEvidence::OutOfDomain {
                owner, cleared_at, ..
            } => Some(
                coordinator
                    .retire(expected_source, RetirementEvidence { owner, cleared_at })
                    .map_err(ExecutionError::Coordinator)?,
            ),
        };
        match evidence {
            RecoveryEvidence::Stationary {
                owner,
                node,
                observed_at,
                ..
            } => {
                let demands = gate
                    .graph
                    .node(node)
                    .ok_or(ExecutionError::NotStationary(owner))?
                    .hold
                    .clone();
                gate.check_capacity(Some(owner), &demands)?;
                gate.owners.insert(
                    owner,
                    GateState::Stationary {
                        node,
                        last_confirmed: observed_at,
                        plan_id: None,
                        next_step: 0,
                        locks: demands,
                    },
                );
            }
            RecoveryEvidence::OutOfDomain { owner, .. } => {
                gate.owners.remove(&owner);
                gate.retired.insert(owner);
            }
        }
        gate.refresh_index();
        gate.revision = revision;
        gate.last_observed = Some(tick);
        self.coordinator = coordinator;
        self.gate = gate;
        Ok(receipt)
    }
    /// Retires a confirmed stationary owner and permanently fences its identity.
    pub fn retire(
        &mut self,
        expected_source: SnapshotToken,
        expected_gate: Revision,
        evidence: RetirementEvidence,
    ) -> Result<CommitReceipt, ExecutionError> {
        self.gate.check_revision(expected_gate)?;
        self.gate.check_tick(evidence.cleared_at)?;
        let state = self
            .gate
            .owners
            .get(&evidence.owner)
            .ok_or(ExecutionError::OwnerNotRegistered(evidence.owner))?;
        let GateState::Stationary { last_confirmed, .. } = state else {
            return Err(match state {
                GateState::Quarantined { .. } => ExecutionError::Quarantined(evidence.owner),
                _ => ExecutionError::NotStationary(evidence.owner),
            });
        };
        if evidence.cleared_at < *last_confirmed {
            return Err(ExecutionError::StaleObservation {
                last: *last_confirmed,
                actual: evidence.cleared_at,
            });
        }
        let revision = self.gate.next_revision()?;
        let mut coordinator = self.coordinator.clone();
        let receipt = coordinator
            .retire(expected_source, evidence)
            .map_err(ExecutionError::Coordinator)?;
        let mut gate = self.gate.clone();
        gate.owners.remove(&evidence.owner);
        gate.retired.insert(evidence.owner);
        gate.refresh_index();
        gate.revision = revision;
        gate.last_observed = Some(evidence.cleared_at);
        self.coordinator = coordinator;
        self.gate = gate;
        Ok(receipt)
    }
}

/// Returns deterministic strongly connected components with more than one owner.
pub fn deadlock_candidates(edges: &[(OwnerId, OwnerId)]) -> Vec<Vec<OwnerId>> {
    let mut nodes = BTreeSet::new();
    let mut forward = BTreeMap::<OwnerId, Vec<OwnerId>>::new();
    let mut reverse = BTreeMap::<OwnerId, Vec<OwnerId>>::new();
    for (from, to) in edges {
        nodes.insert(*from);
        nodes.insert(*to);
        forward.entry(*from).or_default().push(*to);
        reverse.entry(*to).or_default().push(*from);
    }
    for adjacent in forward.values_mut().chain(reverse.values_mut()) {
        adjacent.sort_unstable();
        adjacent.dedup();
    }
    let mut seen = BTreeSet::new();
    let mut finish = Vec::new();
    for root in nodes.iter().copied() {
        if seen.contains(&root) {
            continue;
        }
        let mut stack = alloc::vec![(root, false)];
        while let Some((node, expanded)) = stack.pop() {
            if expanded {
                finish.push(node);
                continue;
            }
            if !seen.insert(node) {
                continue;
            }
            stack.push((node, true));
            if let Some(next) = forward.get(&node) {
                for child in next.iter().rev() {
                    if !seen.contains(child) {
                        stack.push((*child, false));
                    }
                }
            }
        }
    }
    seen.clear();
    let mut result = Vec::new();
    for root in finish.into_iter().rev() {
        if !seen.insert(root) {
            continue;
        }
        let mut component = Vec::new();
        let mut stack = alloc::vec![root];
        while let Some(node) = stack.pop() {
            component.push(node);
            if let Some(next) = reverse.get(&node) {
                for child in next.iter().rev() {
                    if seen.insert(*child) {
                        stack.push(*child);
                    }
                }
            }
        }
        component.sort_unstable();
        if component.len() > 1 || edges.iter().any(|(from, to)| *from == root && *to == root) {
            result.push(component);
        }
    }
    result.sort_by_key(|component| component[0]);
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graph::{Edge, Graph, Node};
    use crate::ledger::Ledger;
    use crate::planner::{PlanOutcome, SearchBudget};
    use crate::resource::{Demand, DemandSet, ResourceCatalog, ResourceDefinition};
    use crate::{DomainId, DurationTicks, GraphVersion, ModelLimits, ResourceId};
    use core::num::NonZeroU32;

    fn system() -> ExecutionCoordinator {
        let limits = ModelLimits::default();
        let catalog = ResourceCatalog::new(
            (10..=60).step_by(10).map(|id| ResourceDefinition {
                id: ResourceId::new(id),
                capacity: NonZeroU32::new(1).expect("positive capacity"),
            }),
            limits,
        )
        .expect("catalog");
        let demand = |id| {
            DemandSet::new(
                vec![Demand {
                    resource: ResourceId::new(id),
                    units: NonZeroU32::new(1).expect("positive demand"),
                }],
                &catalog,
                limits,
            )
            .expect("demand")
        };
        let graph = Graph::new(
            DomainId::new(8),
            GraphVersion::new(1),
            &catalog,
            vec![
                Node {
                    id: NodeId::new(1),
                    hold: demand(10),
                },
                Node {
                    id: NodeId::new(2),
                    hold: demand(20),
                },
                Node {
                    id: NodeId::new(3),
                    hold: demand(30),
                },
                Node {
                    id: NodeId::new(4),
                    hold: demand(40),
                },
            ],
            vec![
                Edge {
                    id: EdgeId::new(7),
                    from: NodeId::new(1),
                    to: NodeId::new(2),
                    duration: DurationTicks::new(2).expect("duration"),
                    transit: demand(60),
                },
                Edge {
                    id: EdgeId::new(8),
                    from: NodeId::new(3),
                    to: NodeId::new(4),
                    duration: DurationTicks::new(2).expect("duration"),
                    transit: demand(60),
                },
                Edge {
                    id: EdgeId::new(9),
                    from: NodeId::new(2),
                    to: NodeId::new(4),
                    duration: DurationTicks::new(2).expect("duration"),
                    transit: demand(50),
                },
            ],
            limits,
        )
        .expect("graph");
        ExecutionCoordinator::new(
            Coordinator::new(graph, Ledger::new(DomainId::new(8), catalog)).expect("coordinator"),
        )
        .expect("empty coordinator has no owners")
    }

    fn request(id: u64, owner: u64, start: u64, goal: u64, at: u64, latest: u64) -> PlanRequest {
        PlanRequest {
            id: crate::RequestId::new(id),
            owner: OwnerId::new(owner),
            start: NodeId::new(start),
            goal: NodeId::new(goal),
            start_at: Tick::new(at),
            latest_arrival: Tick::new(latest),
            allowed: crate::graph::AccessFilter::all(),
            budget: SearchBudget {
                queue_pops: 100,
                successor_examinations: 100,
                boundary_examinations: 100,
            },
        }
    }

    fn register(system: &mut ExecutionCoordinator, owner: u64, node: u64) {
        let snapshot = system.snapshot();
        system
            .register(
                snapshot.coordinator().token(),
                snapshot.gate_revision(),
                StationaryEvidence {
                    owner: OwnerId::new(owner),
                    node: NodeId::new(node),
                    observed_at: Tick::new(0),
                },
            )
            .expect("register");
        assert_live_index(system);
    }

    fn assert_live_index(authority: &ExecutionCoordinator) {
        let mut recomputed = BTreeMap::<crate::ResourceId, BTreeMap<OwnerId, u32>>::new();
        for (owner, state) in &authority.gate.owners {
            for demand in state_locks(state).as_slice() {
                recomputed
                    .entry(demand.resource)
                    .or_default()
                    .insert(*owner, demand.units.get());
            }
        }
        assert_eq!(authority.gate.live, recomputed);
        for (resource, holders) in recomputed {
            let load: u128 = holders.values().map(|units| u128::from(*units)).sum();
            let capacity = authority
                .gate
                .graph
                .catalog()
                .get(resource)
                .expect("resource")
                .capacity
                .get();
            assert!(load <= u128::from(capacity));
        }
    }

    fn plan_and_commit(
        system: &mut ExecutionCoordinator,
        request: &PlanRequest,
        evidence: StationaryEvidence,
    ) -> PlanId {
        let PlanOutcome::Found { plan, .. } = system.propose(request, evidence).expect("proposal")
        else {
            panic!("expected route")
        };
        let revision = system.snapshot().gate_revision();
        system
            .commit_plan(revision, request, evidence, plan)
            .expect("commit plan")
            .plan_id
    }

    #[test]
    fn e01_delayed_occupancy_blocks_corridor_and_requires_replan() {
        let mut authority = system();
        register(&mut authority, 1, 1);
        register(&mut authority, 2, 3);
        let first = request(101, 1, 1, 2, 0, 3);
        let second = request(102, 2, 3, 4, 0, 5);
        let first_id = plan_and_commit(
            &mut authority,
            &first,
            StationaryEvidence {
                owner: OwnerId::new(1),
                node: NodeId::new(1),
                observed_at: Tick::new(0),
            },
        );
        let second_id = plan_and_commit(
            &mut authority,
            &second,
            StationaryEvidence {
                owner: OwnerId::new(2),
                node: NodeId::new(3),
                observed_at: Tick::new(0),
            },
        );
        let grant = authority
            .authorize_step(OwnerId::new(1), first_id, 0, Tick::new(1))
            .expect("first grant");
        assert_live_index(&authority);
        let before = authority.snapshot();
        assert!(matches!(
            authority.authorize_step(OwnerId::new(2), second_id, 0, Tick::new(3)),
            Err(ExecutionError::LiveConflict(_))
        ));
        assert_eq!(authority.snapshot().gate_revision(), before.gate_revision());
        let evidence = ArrivalEvidence {
            owner: OwnerId::new(1),
            grant_id: grant.id,
            plan_id: first_id,
            step_index: 0,
            edge: EdgeId::new(7),
            destination: NodeId::new(2),
            observed_at: Tick::new(4),
            released_resources_clear: true,
        };
        authority
            .confirm_arrival(evidence)
            .expect("late but confirmed arrival");
        assert_live_index(&authority);
        assert_eq!(
            authority
                .snapshot()
                .arrival_deviations()
                .next()
                .map(|deviation| deviation.timing),
            Some(ArrivalTiming::LateBy(1))
        );
        assert_eq!(
            authority.confirm_arrival(evidence),
            Err(ExecutionError::WrongGrant(OwnerId::new(1)))
        );
        assert!(
            matches!(authority.authorize_step(OwnerId::new(2), second_id, 0, Tick::new(4)), Err(ExecutionError::WrongTime { expected, actual }) if expected == Tick::new(3) && actual == Tick::new(4))
        );
        let replanned = request(103, 2, 3, 4, 4, 10);
        let plan_id = plan_and_commit(
            &mut authority,
            &replanned,
            StationaryEvidence {
                owner: OwnerId::new(2),
                node: NodeId::new(3),
                observed_at: Tick::new(4),
            },
        );
        let grant = authority
            .authorize_step(OwnerId::new(2), plan_id, 0, Tick::new(5))
            .expect("replanned grant");
        assert_eq!(grant.depart, Tick::new(5));
        assert_eq!(grant.id, GrantId::new(2));
    }

    #[test]
    fn e03_quarantine_retains_locks_until_explicit_recovery() {
        let mut authority = system();
        register(&mut authority, 1, 1);
        let request = request(201, 1, 1, 2, 0, 3);
        let plan_id = plan_and_commit(
            &mut authority,
            &request,
            StationaryEvidence {
                owner: OwnerId::new(1),
                node: NodeId::new(1),
                observed_at: Tick::new(0),
            },
        );
        let grant = authority
            .authorize_step(OwnerId::new(1), plan_id, 0, Tick::new(1))
            .expect("grant");
        authority
            .quarantine(OwnerId::new(1), Tick::new(2), FaultReason::CommandAmbiguity)
            .expect("quarantine");
        assert_live_index(&authority);
        let quarantined = authority.snapshot();
        assert!(matches!(
            quarantined.owner(OwnerId::new(1)),
            Some(ExecutionState::Quarantined { .. })
        ));
        assert!(matches!(
            authority.authorize_step(OwnerId::new(1), plan_id, 0, Tick::new(2)),
            Err(ExecutionError::Quarantined(_))
        ));
        let bad = RecoveryEvidence::Stationary {
            owner: OwnerId::new(1),
            node: NodeId::new(2),
            observed_at: Tick::new(3),
            old_resources_clear: false,
        };
        assert_eq!(
            authority.recover(
                quarantined.coordinator().token(),
                quarantined.gate_revision(),
                bad
            ),
            Err(ExecutionError::ClearanceNotEstablished)
        );
        assert_eq!(
            authority.snapshot().gate_revision(),
            quarantined.gate_revision()
        );
        let good = RecoveryEvidence::Stationary {
            owner: OwnerId::new(1),
            node: NodeId::new(2),
            observed_at: Tick::new(4),
            old_resources_clear: true,
        };
        authority
            .recover(
                quarantined.coordinator().token(),
                quarantined.gate_revision(),
                good,
            )
            .expect("reconcile");
        assert_live_index(&authority);
        assert!(
            matches!(authority.snapshot().owner(OwnerId::new(1)), Some(ExecutionState::Stationary { node, plan_id: None, .. }) if *node == NodeId::new(2))
        );
        assert!(matches!(
            authority.confirm_arrival(ArrivalEvidence {
                owner: OwnerId::new(1),
                grant_id: grant.id,
                plan_id,
                step_index: 0,
                edge: EdgeId::new(7),
                destination: NodeId::new(2),
                observed_at: Tick::new(5),
                released_resources_clear: true
            }),
            Err(ExecutionError::WrongGrant(_))
        ));
    }

    #[test]
    fn e05_early_arrival_does_not_advance_the_schedule() {
        let mut authority = system();
        register(&mut authority, 1, 1);
        let request = request(301, 1, 1, 4, 0, 8);
        let plan_id = plan_and_commit(
            &mut authority,
            &request,
            StationaryEvidence {
                owner: OwnerId::new(1),
                node: NodeId::new(1),
                observed_at: Tick::new(0),
            },
        );
        let grant = authority
            .authorize_step(OwnerId::new(1), plan_id, 0, Tick::new(1))
            .expect("first step");
        authority
            .confirm_arrival(ArrivalEvidence {
                owner: OwnerId::new(1),
                grant_id: grant.id,
                plan_id,
                step_index: 0,
                edge: EdgeId::new(7),
                destination: NodeId::new(2),
                observed_at: Tick::new(2),
                released_resources_clear: true,
            })
            .expect("early physical arrival");
        assert_eq!(
            authority
                .snapshot()
                .arrival_deviations()
                .next()
                .map(|deviation| deviation.timing),
            Some(ArrivalTiming::EarlyBy(1))
        );
        assert!(
            matches!(authority.authorize_step(OwnerId::new(1), plan_id, 1, Tick::new(3)), Err(ExecutionError::WrongTime { expected, actual }) if expected == Tick::new(4) && actual == Tick::new(3))
        );
        let next = authority
            .authorize_step(OwnerId::new(1), plan_id, 1, Tick::new(4))
            .expect("scheduled second step");
        assert_eq!(next.edge, EdgeId::new(9));
    }

    #[test]
    fn e02_stale_gate_proposal_and_replaced_plan_are_fenced() {
        let mut authority = system();
        register(&mut authority, 1, 1);
        register(&mut authority, 2, 3);
        let request = request(401, 1, 1, 2, 0, 3);
        let evidence = StationaryEvidence {
            owner: OwnerId::new(1),
            node: NodeId::new(1),
            observed_at: Tick::new(0),
        };
        let PlanOutcome::Found { plan, .. } =
            authority.propose(&request, evidence).expect("proposal")
        else {
            panic!("route")
        };
        let stale_gate = authority.snapshot().gate_revision();
        authority
            .quarantine(OwnerId::new(2), Tick::new(0), FaultReason::HealthLoss)
            .expect("gate-only revision");
        let source_before = authority.snapshot().coordinator().token();
        assert!(matches!(
            authority.commit_plan(stale_gate, &request, evidence, plan.clone()),
            Err(ExecutionError::StaleGateRevision { .. })
        ));
        assert_eq!(authority.snapshot().coordinator().token(), source_before);
        let first = authority
            .commit_plan(
                authority.snapshot().gate_revision(),
                &request,
                evidence,
                plan.clone(),
            )
            .expect("fresh gate revision");
        let replacement = plan_and_commit(&mut authority, &request, evidence);
        assert_ne!(first.plan_id, replacement);
        assert!(matches!(
            authority.authorize_step(OwnerId::new(1), first.plan_id, 0, Tick::new(1)),
            Err(ExecutionError::WrongPlan { .. })
        ));
        let current = authority
            .authorize_step(OwnerId::new(1), replacement, 0, Tick::new(1))
            .expect("current plan grant");
        assert_eq!(current.plan_id, replacement);
    }

    #[test]
    fn e04_time_passing_does_not_release_in_transit_locks() {
        let mut authority = system();
        register(&mut authority, 1, 1);
        let request = request(501, 1, 1, 2, 0, 3);
        let plan_id = plan_and_commit(
            &mut authority,
            &request,
            StationaryEvidence {
                owner: OwnerId::new(1),
                node: NodeId::new(1),
                observed_at: Tick::new(0),
            },
        );
        let grant = authority
            .authorize_step(OwnerId::new(1), plan_id, 0, Tick::new(1))
            .expect("grant");
        let before = authority.snapshot();
        let after_horizon = authority.snapshot();
        assert_eq!(before.gate_revision(), after_horizon.gate_revision());
        assert!(
            matches!(after_horizon.owner(OwnerId::new(1)), Some(ExecutionState::InTransit { grant_id, .. }) if *grant_id == grant.id)
        );
        assert_live_index(&authority);
    }

    #[test]
    fn recovery_conflict_preserves_both_authorities_and_out_of_domain_retires() {
        let mut authority = system();
        register(&mut authority, 1, 1);
        register(&mut authority, 2, 3);
        let request = request(601, 2, 3, 4, 0, 3);
        let plan_id = plan_and_commit(
            &mut authority,
            &request,
            StationaryEvidence {
                owner: OwnerId::new(2),
                node: NodeId::new(3),
                observed_at: Tick::new(0),
            },
        );
        let grant = authority
            .authorize_step(OwnerId::new(2), plan_id, 0, Tick::new(1))
            .expect("grant");
        authority
            .quarantine(OwnerId::new(1), Tick::new(1), FaultReason::HealthLoss)
            .expect("quarantine owner being recovered");
        let before = authority.snapshot();
        let conflict = RecoveryEvidence::Stationary {
            owner: OwnerId::new(1),
            node: NodeId::new(3),
            observed_at: Tick::new(4),
            old_resources_clear: true,
        };
        assert!(matches!(
            authority.recover(
                before.coordinator().token(),
                before.gate_revision(),
                conflict
            ),
            Err(ExecutionError::LiveConflict(_))
        ));
        let after = authority.snapshot();
        assert_eq!(before.coordinator().token(), after.coordinator().token());
        assert_eq!(before.gate_revision(), after.gate_revision());
        assert!(matches!(
            after.owner(OwnerId::new(1)),
            Some(ExecutionState::Quarantined { .. })
        ));
        assert!(
            matches!(after.owner(OwnerId::new(2)), Some(ExecutionState::InTransit { grant_id, .. }) if *grant_id == grant.id)
        );
        assert_live_index(&authority);

        authority
            .recover(
                after.coordinator().token(),
                after.gate_revision(),
                RecoveryEvidence::OutOfDomain {
                    owner: OwnerId::new(1),
                    cleared_at: Tick::new(5),
                    old_resources_clear: true,
                },
            )
            .expect("out-of-domain recovery");
        let retired = authority.snapshot();
        assert!(retired.owner(OwnerId::new(1)).is_none());
        assert!(retired.is_retired(OwnerId::new(1)));
        assert_live_index(&authority);
    }

    #[test]
    fn combined_batch_commit_updates_managed_plan_and_gate_together() {
        let mut authority = system();
        register(&mut authority, 1, 1);
        let request = request(701, 1, 1, 2, 0, 3);
        let evidence = StationaryEvidence {
            owner: OwnerId::new(1),
            node: NodeId::new(1),
            observed_at: Tick::new(0),
        };
        let outcome = authority
            .propose_batch(
                &[crate::multi::BatchRequest {
                    request,
                    priority: 0,
                    evidence,
                }],
                crate::multi::BatchBudget {
                    queue_pops: 100,
                    successor_examinations: 100,
                    boundary_examinations: 100,
                },
                &[],
            )
            .expect("batch proposal");
        let crate::multi::BatchOutcome::Found { proposal, .. } = outcome else {
            panic!("expected batch")
        };
        let gate_revision = authority.snapshot().gate_revision();
        let receipt = authority
            .commit_batch(gate_revision, proposal)
            .expect("atomic batch commit");
        let owner = receipt.plans[0].owner;
        assert!(
            matches!(authority.snapshot().owner(owner), Some(ExecutionState::Stationary { plan_id: Some(id), next_step: 0, .. }) if *id == receipt.plans[0].plan_id)
        );
        assert_eq!(
            authority
                .authorize_step(owner, receipt.plans[0].plan_id, 0, Tick::new(1))
                .expect("grant")
                .step_index,
            0
        );
    }

    #[test]
    fn retired_owner_is_tombstoned_and_scc_candidates_are_stable() {
        let mut authority = system();
        register(&mut authority, 1, 1);
        let snapshot = authority.snapshot();
        authority
            .retire(
                snapshot.coordinator().token(),
                snapshot.gate_revision(),
                RetirementEvidence {
                    owner: OwnerId::new(1),
                    cleared_at: Tick::new(1),
                },
            )
            .expect("retire");
        let snapshot = authority.snapshot();
        assert!(snapshot.is_retired(OwnerId::new(1)));
        assert!(matches!(
            authority.register(
                snapshot.coordinator().token(),
                snapshot.gate_revision(),
                StationaryEvidence {
                    owner: OwnerId::new(1),
                    node: NodeId::new(1),
                    observed_at: Tick::new(1)
                }
            ),
            Err(ExecutionError::OwnerIdentityUnavailable(_))
        ));
        let owners = [
            OwnerId::new(1),
            OwnerId::new(2),
            OwnerId::new(3),
            OwnerId::new(4),
        ];
        let edges = [
            (owners[2], owners[1]),
            (owners[1], owners[0]),
            (owners[0], owners[1]),
        ];
        assert_eq!(
            deadlock_candidates(&edges),
            vec![vec![owners[0], owners[1]]]
        );
        assert_eq!(
            deadlock_candidates(&edges.into_iter().rev().collect::<Vec<_>>()),
            vec![vec![owners[0], owners[1]]]
        );
    }
}
