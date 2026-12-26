//! Execution authority gated by retained locks from a live temporal model.

use alloc::collections::BTreeSet;
use alloc::vec::Vec;

use crate::coordinator::{PlanReceipt, RetirementEvidence, StationaryEvidence};
use crate::execution::{
    ArrivalEvidence, ExecutionCoordinator, ExecutionError, ExecutionSnapshot, FaultReason, Grant,
    RecoveryEvidence,
};
use crate::model::{
    LiveConstraintModel, ModelBudget, ModelEntry, ModelErrorKind, ModelIdentity, ModelOutcome,
    ModelProvenance, Phase, TransitLockRequest,
};
use crate::multi::{BatchProposal, BatchReceipt};
use crate::planner::{
    self, HybridPlanOutcome, HybridPlanRequest, HybridVerificationError, Plan, PlanRequest,
};
use crate::{ModelEntryId, OwnerId, PlanId, Revision, Tick};

/// Immutable view of execution, planned model occupancy, and retained model locks.
#[derive(Clone, Debug)]
pub struct HybridExecutionSnapshot {
    execution: ExecutionSnapshot,
    identity: ModelIdentity,
    planned: Vec<ModelEntry>,
    live_locks: Vec<ModelEntry>,
}

impl HybridExecutionSnapshot {
    /// Returns the resource and live execution snapshot.
    #[must_use]
    pub const fn execution(&self) -> &ExecutionSnapshot {
        &self.execution
    }
    /// Returns the exact immutable model identity.
    #[must_use]
    pub const fn model_identity(&self) -> ModelIdentity {
        self.identity
    }
    /// Returns all scheduled model occupancies.
    #[must_use]
    pub fn planned_entries(&self) -> &[ModelEntry] {
        &self.planned
    }
    /// Returns untimed retained live locks.
    #[must_use]
    pub fn live_locks(&self) -> &[ModelEntry] {
        &self.live_locks
    }
}

/// Failure from a hybrid execution operation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum HybridExecutionError {
    /// Resource or live gate rejected the operation.
    Execution(ExecutionError),
    /// Model identity differs from the execution graph or domain.
    IdentityMismatch {
        expected: ModelIdentity,
        actual: ModelIdentity,
    },
    /// Model operation failed or exhausted its explicit budget.
    Model(ModelErrorKind),
    /// Model did not certify the complete planned and live view.
    Rejected(ModelOutcome),
    /// Hybrid route verification rejected a plan.
    InvalidHybridPlan(HybridVerificationError),
    /// Pure hybrid planner validation failed.
    Planner(planner::HybridPlannerError),
    /// Model entry identity allocation was exhausted.
    EntryIdExhausted,
}

/// Execution authority that requires a live temporal lock capability.
#[derive(Clone, Debug)]
pub struct HybridExecutionCoordinator<M: LiveConstraintModel> {
    execution: ExecutionCoordinator,
    model: M,
    planned: Vec<ModelEntry>,
    live_locks: Vec<ModelEntry>,
    next_entry_id: Option<u64>,
}

impl<M: LiveConstraintModel> HybridExecutionCoordinator<M> {
    /// Wraps an empty execution coordinator with an exact live model identity.
    pub fn new(execution: ExecutionCoordinator, model: M) -> Result<Self, HybridExecutionError> {
        let actual = model.identity();
        let snapshot = execution.snapshot();
        let graph = snapshot.coordinator().graph();
        let expected = ModelIdentity {
            domain: graph.domain(),
            graph: graph.version(),
            ..actual
        };
        if actual.domain != expected.domain || actual.graph != expected.graph {
            return Err(HybridExecutionError::IdentityMismatch { expected, actual });
        }
        Ok(Self {
            execution,
            model,
            planned: Vec::new(),
            live_locks: Vec::new(),
            next_entry_id: Some(1),
        })
    }

    /// Returns a coherent immutable combined snapshot.
    #[must_use]
    pub fn snapshot(&self) -> HybridExecutionSnapshot {
        HybridExecutionSnapshot {
            execution: self.execution.snapshot(),
            identity: self.model.identity(),
            planned: self.planned.clone(),
            live_locks: self.live_locks.clone(),
        }
    }

    /// Proposes a model-certified route against the managed resource replacement view.
    pub fn propose(
        &self,
        request: &PlanRequest,
        evidence: StationaryEvidence,
        model_budget: ModelBudget,
    ) -> Result<HybridPlanOutcome, HybridExecutionError> {
        let snapshot = self.execution.snapshot();
        let draft = snapshot
            .coordinator()
            .planning_snapshot(request, evidence)
            .map_err(|error| HybridExecutionError::Execution(ExecutionError::Coordinator(error)))?;
        let hybrid = HybridPlanRequest {
            route: request.clone(),
            model_budget,
        };
        let model_view: Vec<_> = self
            .planned
            .iter()
            .chain(&self.live_locks)
            .filter(|entry| entry.owner != request.owner)
            .cloned()
            .collect();
        planner::hybrid_plan_with_view(
            snapshot.coordinator().graph(),
            &draft,
            &hybrid,
            &self.model,
            &model_view,
        )
        .map_err(HybridExecutionError::Planner)
    }

    /// Registers an owner only after stationary-lock validation succeeds.
    pub fn register(
        &mut self,
        source: crate::SnapshotToken,
        gate: Revision,
        evidence: StationaryEvidence,
        budget: ModelBudget,
    ) -> Result<crate::CommitReceipt, HybridExecutionError> {
        let mut staged_execution = self.execution.clone();
        let receipt = staged_execution
            .register(source, gate, evidence)
            .map_err(HybridExecutionError::Execution)?;
        let (lock, next) = self.stationary_lock(
            evidence.owner,
            evidence.node,
            evidence.observed_at,
            self.next_entry_id,
            budget,
        )?;
        let live = replace_owner(&self.live_locks, evidence.owner, lock);
        self.validate(&self.planned, &live, budget)?;
        self.execution = staged_execution;
        self.live_locks = live;
        self.next_entry_id = next;
        Ok(receipt)
    }

    /// Commits a verified plan and its model schedule as one staged publication.
    pub fn commit_plan(
        &mut self,
        gate: Revision,
        request: &PlanRequest,
        evidence: StationaryEvidence,
        plan: Plan,
        budget: ModelBudget,
    ) -> Result<PlanReceipt, HybridExecutionError> {
        let hybrid = HybridPlanRequest {
            route: request.clone(),
            model_budget: budget,
        };
        let model_view: Vec<_> = self
            .planned
            .iter()
            .chain(&self.live_locks)
            .filter(|entry| entry.owner != request.owner)
            .cloned()
            .collect();
        planner::verify_hybrid_plan_with_view(
            self.execution.snapshot().coordinator().graph(),
            self.execution.snapshot().coordinator().reservations(),
            &hybrid,
            &plan,
            &self.model,
            budget,
            &model_view,
        )
        .map_err(HybridExecutionError::InvalidHybridPlan)?;
        let mut staged_execution = self.execution.clone();
        let receipt = staged_execution
            .commit_plan(gate, request, evidence, plan.clone())
            .map_err(HybridExecutionError::Execution)?;
        let mut next = self.next_entry_id;
        let replacement = planned_entries(
            self.execution.snapshot().coordinator().graph(),
            request.owner,
            receipt.plan_id,
            &plan,
            &mut next,
        )?;
        let mut planned: Vec<_> = self
            .planned
            .iter()
            .filter(|entry| entry.owner != request.owner)
            .cloned()
            .collect();
        planned.extend(replacement);
        self.validate(&planned, &self.live_locks, budget)?;
        self.execution = staged_execution;
        self.planned = planned;
        self.next_entry_id = next;
        Ok(receipt)
    }

    /// Authorizes a movement only after installing its indefinite model transit lock.
    pub fn authorize_step(
        &mut self,
        owner: OwnerId,
        plan_id: PlanId,
        step_index: usize,
        now: Tick,
        budget: ModelBudget,
    ) -> Result<Grant, HybridExecutionError> {
        let mut staged_execution = self.execution.clone();
        let grant = staged_execution
            .authorize_step(owner, plan_id, step_index, now)
            .map_err(HybridExecutionError::Execution)?;
        let (lock, next) = self.transit_lock(grant, self.next_entry_id, budget)?;
        let live = replace_owner(&self.live_locks, owner, lock);
        self.validate(&self.planned, &live, budget)?;
        self.execution = staged_execution;
        self.live_locks = live;
        self.next_entry_id = next;
        Ok(grant)
    }

    /// Replaces the transit lock only after trusted arrival and model validation.
    pub fn confirm_arrival(
        &mut self,
        evidence: ArrivalEvidence,
        budget: ModelBudget,
    ) -> Result<(), HybridExecutionError> {
        let mut staged_execution = self.execution.clone();
        staged_execution
            .confirm_arrival(evidence)
            .map_err(HybridExecutionError::Execution)?;
        let (lock, next) = self.stationary_lock(
            evidence.owner,
            evidence.destination,
            evidence.observed_at,
            self.next_entry_id,
            budget,
        )?;
        let live = replace_owner(&self.live_locks, evidence.owner, lock);
        self.validate(&self.planned, &live, budget)?;
        self.execution = staged_execution;
        self.live_locks = live;
        self.next_entry_id = next;
        Ok(())
    }

    /// Quarantines an owner while retaining every model and resource lock.
    pub fn quarantine(
        &mut self,
        owner: OwnerId,
        now: Tick,
        reason: FaultReason,
        budget: ModelBudget,
    ) -> Result<(), HybridExecutionError> {
        let mut staged_execution = self.execution.clone();
        staged_execution
            .quarantine(owner, now, reason)
            .map_err(HybridExecutionError::Execution)?;
        self.validate(&self.planned, &self.live_locks, budget)?;
        self.execution = staged_execution;
        Ok(())
    }

    /// Converts a confirmed owner to a stationary hold in both lock families.
    pub fn convert_to_hold(
        &mut self,
        source: crate::SnapshotToken,
        gate: Revision,
        evidence: StationaryEvidence,
        budget: ModelBudget,
    ) -> Result<crate::CommitReceipt, HybridExecutionError> {
        let mut staged_execution = self.execution.clone();
        let receipt = staged_execution
            .convert_to_hold(source, gate, evidence)
            .map_err(HybridExecutionError::Execution)?;
        let (lock, next) = self.stationary_lock(
            evidence.owner,
            evidence.node,
            evidence.observed_at,
            self.next_entry_id,
            budget,
        )?;
        let planned: Vec<_> = self
            .planned
            .iter()
            .filter(|entry| entry.owner != evidence.owner)
            .cloned()
            .collect();
        let live = replace_owner(&self.live_locks, evidence.owner, lock);
        self.validate(&planned, &live, budget)?;
        self.execution = staged_execution;
        self.planned = planned;
        self.live_locks = live;
        self.next_entry_id = next;
        Ok(receipt)
    }

    /// Reconciles a quarantined or in-transit owner with exact model-lock evidence.
    pub fn recover(
        &mut self,
        source: crate::SnapshotToken,
        gate: Revision,
        evidence: RecoveryEvidence,
        budget: ModelBudget,
    ) -> Result<Option<crate::CommitReceipt>, HybridExecutionError> {
        let mut staged_execution = self.execution.clone();
        let receipt = staged_execution
            .recover(source, gate, evidence)
            .map_err(HybridExecutionError::Execution)?;
        let owner = match evidence {
            RecoveryEvidence::Stationary { owner, .. }
            | RecoveryEvidence::OutOfDomain { owner, .. } => owner,
        };
        let planned: Vec<_> = self
            .planned
            .iter()
            .filter(|entry| entry.owner != owner)
            .cloned()
            .collect();
        let (live, next) = match evidence {
            RecoveryEvidence::Stationary {
                owner,
                node,
                observed_at,
                ..
            } => {
                let (lock, next) =
                    self.stationary_lock(owner, node, observed_at, self.next_entry_id, budget)?;
                (replace_owner(&self.live_locks, owner, lock), next)
            }
            RecoveryEvidence::OutOfDomain { .. } => (
                self.live_locks
                    .iter()
                    .filter(|entry| entry.owner != owner)
                    .cloned()
                    .collect(),
                self.next_entry_id,
            ),
        };
        self.validate(&planned, &live, budget)?;
        self.execution = staged_execution;
        self.planned = planned;
        self.live_locks = live;
        self.next_entry_id = next;
        Ok(receipt)
    }

    /// Commits a resource batch and all model schedules at one publication boundary.
    pub fn commit_batch(
        &mut self,
        expected_gate: Revision,
        proposal: BatchProposal,
        budget: ModelBudget,
    ) -> Result<BatchReceipt, HybridExecutionError> {
        let mut staged_execution = self.execution.clone();
        let receipt = staged_execution
            .commit_batch(expected_gate, proposal)
            .map_err(HybridExecutionError::Execution)?;
        let snapshot = self.execution.snapshot();
        let graph = snapshot.coordinator().graph();
        let mut next = self.next_entry_id;
        let owners: BTreeSet<_> = receipt.plans.iter().map(|plan| plan.owner).collect();
        let mut planned: Vec<_> = self
            .planned
            .iter()
            .filter(|entry| !owners.contains(&entry.owner))
            .cloned()
            .collect();
        for committed in &receipt.plans {
            planned.extend(planned_entries(
                graph,
                committed.owner,
                committed.plan_id,
                &committed.plan,
                &mut next,
            )?);
        }
        self.validate(&planned, &self.live_locks, budget)?;
        self.execution = staged_execution;
        self.planned = planned;
        self.next_entry_id = next;
        Ok(receipt)
    }

    /// Removes planned and live entries only after the underlying authority accepts retirement.
    pub fn retire(
        &mut self,
        source: crate::SnapshotToken,
        gate: Revision,
        evidence: RetirementEvidence,
        budget: ModelBudget,
    ) -> Result<crate::CommitReceipt, HybridExecutionError> {
        let mut staged_execution = self.execution.clone();
        let receipt = staged_execution
            .retire(source, gate, evidence)
            .map_err(HybridExecutionError::Execution)?;
        let planned: Vec<_> = self
            .planned
            .iter()
            .filter(|entry| entry.owner != evidence.owner)
            .cloned()
            .collect();
        let live: Vec<_> = self
            .live_locks
            .iter()
            .filter(|entry| entry.owner != evidence.owner)
            .cloned()
            .collect();
        self.validate(&planned, &live, budget)?;
        self.execution = staged_execution;
        self.planned = planned;
        self.live_locks = live;
        Ok(receipt)
    }

    fn validate(
        &self,
        planned: &[ModelEntry],
        live: &[ModelEntry],
        budget: ModelBudget,
    ) -> Result<(), HybridExecutionError> {
        let mut work = crate::ModelWork::default();
        let outcome = self
            .model
            .validate_live_view(planned, live, &mut work, budget)
            .map_err(HybridExecutionError::Model)?;
        if outcome == ModelOutcome::Certified {
            Ok(())
        } else {
            Err(HybridExecutionError::Rejected(outcome))
        }
    }

    fn stationary_lock(
        &self,
        owner: OwnerId,
        node: crate::NodeId,
        at: Tick,
        id: Option<u64>,
        budget: ModelBudget,
    ) -> Result<(ModelEntry, Option<u64>), HybridExecutionError> {
        let raw = id.ok_or(HybridExecutionError::EntryIdExhausted)?;
        let mut work = crate::ModelWork::default();
        let lock = self
            .model
            .stationary_lock(ModelEntryId::new(raw), owner, node, at, &mut work, budget)
            .map_err(HybridExecutionError::Model)?;
        if lock.id != ModelEntryId::new(raw)
            || lock.owner != owner
            || lock.phase != (Phase::NodeHold { node })
            || lock.interval != crate::Interval::forever(at)
            || lock.provenance != ModelProvenance::Managed
            || lock.plan_id.is_some()
            || lock.grant_id.is_some()
        {
            return Err(HybridExecutionError::Model(ModelErrorKind::Malformed));
        }
        Ok((lock, raw.checked_add(1)))
    }

    fn transit_lock(
        &self,
        grant: Grant,
        id: Option<u64>,
        budget: ModelBudget,
    ) -> Result<(ModelEntry, Option<u64>), HybridExecutionError> {
        let raw = id.ok_or(HybridExecutionError::EntryIdExhausted)?;
        let mut work = crate::ModelWork::default();
        let lock = self
            .model
            .transit_lock(
                TransitLockRequest {
                    id: ModelEntryId::new(raw),
                    owner: grant.owner,
                    plan_id: grant.plan_id,
                    grant_id: grant.id,
                    edge: grant.edge,
                    depart: grant.depart,
                },
                &mut work,
                budget,
            )
            .map_err(HybridExecutionError::Model)?;
        if lock.id != ModelEntryId::new(raw)
            || lock.owner != grant.owner
            || lock.phase != (Phase::EdgeMotion { edge: grant.edge })
            || lock.interval != crate::Interval::forever(grant.depart)
            || lock.provenance != ModelProvenance::Managed
            || lock.plan_id != Some(grant.plan_id)
            || lock.grant_id != Some(grant.id)
        {
            return Err(HybridExecutionError::Model(ModelErrorKind::Malformed));
        }
        Ok((lock, raw.checked_add(1)))
    }
}

fn replace_owner(
    entries: &[ModelEntry],
    owner: OwnerId,
    replacement: ModelEntry,
) -> Vec<ModelEntry> {
    let mut result: Vec<_> = entries
        .iter()
        .filter(|entry| entry.owner != owner)
        .cloned()
        .collect();
    result.push(replacement);
    result
}

fn planned_entries(
    graph: &crate::graph::Graph,
    owner: OwnerId,
    plan_id: PlanId,
    plan: &Plan,
    next: &mut Option<u64>,
) -> Result<Vec<ModelEntry>, HybridExecutionError> {
    let mut result = Vec::new();
    let mut node = plan.start;
    let mut arrival = plan.start_at;
    for movement in &plan.steps {
        result.push(allocate_planned(
            owner,
            plan_id,
            Phase::NodeHold { node },
            crate::Interval::finite(arrival, movement.depart)
                .map_err(|_| HybridExecutionError::Model(ModelErrorKind::Malformed))?,
            next,
        )?);
        result.push(allocate_planned(
            owner,
            plan_id,
            Phase::EdgeMotion {
                edge: movement.edge,
            },
            crate::Interval::finite(movement.depart, movement.arrive)
                .map_err(|_| HybridExecutionError::Model(ModelErrorKind::Malformed))?,
            next,
        )?);
        node = graph
            .edge(movement.edge)
            .ok_or(HybridExecutionError::Model(ModelErrorKind::Malformed))?
            .to;
        arrival = movement.arrive;
    }
    result.push(allocate_planned(
        owner,
        plan_id,
        Phase::TerminalHold { node: plan.goal },
        crate::Interval::forever(plan.arrival),
        next,
    )?);
    Ok(result)
}

fn allocate_planned(
    owner: OwnerId,
    plan_id: PlanId,
    phase: Phase,
    interval: crate::Interval,
    next: &mut Option<u64>,
) -> Result<ModelEntry, HybridExecutionError> {
    let raw = next.ok_or(HybridExecutionError::EntryIdExhausted)?;
    *next = raw.checked_add(1);
    Ok(ModelEntry {
        id: ModelEntryId::new(raw),
        owner,
        phase,
        interval,
        provenance: ModelProvenance::Managed,
        plan_id: Some(plan_id),
        grant_id: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::coordinator::Coordinator;
    use crate::execution::{ArrivalEvidence, ExecutionCoordinator};
    use crate::graph::{AccessFilter, Edge, Graph, Node};
    use crate::planner::{HybridPlanOutcome, SearchBudget};
    use crate::{
        Demand, DemandSet, DomainId, DurationTicks, EdgeId, GraphVersion, Ledger, ModelLimits,
        ResourceCatalog, ResourceDefinition, ResourceId,
    };
    use core::num::NonZeroU32;

    #[test]
    fn transit_model_lock_is_bound_to_grant_and_retained_until_arrival() {
        let limits = ModelLimits::default();
        let catalog = ResourceCatalog::new(
            (1..=3).map(|id| ResourceDefinition {
                id: ResourceId::new(id),
                capacity: NonZeroU32::new(1).unwrap(),
            }),
            limits,
        )
        .unwrap();
        let demand = |id| {
            DemandSet::new(
                alloc::vec![Demand {
                    resource: ResourceId::new(id),
                    units: NonZeroU32::new(1).unwrap()
                }],
                &catalog,
                limits,
            )
            .unwrap()
        };
        let graph = Graph::new(
            DomainId::new(7),
            crate::GraphVersion::new(7),
            &catalog,
            alloc::vec![
                Node {
                    id: crate::NodeId::new(1),
                    hold: demand(1)
                },
                Node {
                    id: crate::NodeId::new(2),
                    hold: demand(2)
                }
            ],
            alloc::vec![Edge {
                id: EdgeId::new(7),
                from: crate::NodeId::new(1),
                to: crate::NodeId::new(2),
                duration: DurationTicks::new(1).unwrap(),
                transit: demand(3)
            }],
            limits,
        )
        .unwrap();
        let identity = ModelIdentity {
            domain: DomainId::new(7),
            graph: GraphVersion::new(7),
            profile: crate::ProfileId::new(7),
            configuration: crate::ConfigurationId::new(7),
            model: crate::ModelVersion::new(7),
        };
        let execution = ExecutionCoordinator::new(
            Coordinator::new(graph, Ledger::new(DomainId::new(7), catalog)).unwrap(),
        )
        .unwrap();
        let mut authority =
            HybridExecutionCoordinator::new(execution, crate::IdentityModel::new(identity))
                .unwrap();
        let model_budget = ModelBudget {
            stationary_queries: 20,
            departure_queries: 20,
            validations: 20,
            ..ModelBudget::default()
        };
        let evidence = StationaryEvidence {
            owner: OwnerId::new(7),
            node: crate::NodeId::new(1),
            observed_at: Tick::new(0),
        };
        let initial = authority.snapshot();
        authority
            .register(
                initial.execution().coordinator().token(),
                initial.execution().gate_revision(),
                evidence,
                model_budget,
            )
            .unwrap();
        let request = PlanRequest {
            id: crate::RequestId::new(7),
            owner: OwnerId::new(7),
            start: crate::NodeId::new(1),
            goal: crate::NodeId::new(2),
            start_at: Tick::new(0),
            latest_arrival: Tick::new(8),
            allowed: AccessFilter::all(),
            budget: SearchBudget {
                queue_pops: 100,
                successor_examinations: 100,
                boundary_examinations: 100,
            },
        };
        let HybridPlanOutcome::Found { plan, .. } =
            authority.propose(&request, evidence, model_budget).unwrap()
        else {
            panic!("expected a plan")
        };
        let gate = authority.snapshot().execution().gate_revision();
        let plan_receipt = authority
            .commit_plan(gate, &request, evidence, plan, model_budget)
            .unwrap();
        let grant = authority
            .authorize_step(
                OwnerId::new(7),
                plan_receipt.plan_id,
                0,
                Tick::new(1),
                model_budget,
            )
            .unwrap();
        let moving = authority.snapshot();
        let lock = moving
            .live_locks()
            .iter()
            .find(|lock| lock.owner == OwnerId::new(7))
            .unwrap();
        assert_eq!(lock.interval, crate::Interval::forever(Tick::new(1)));
        assert_eq!(lock.plan_id, Some(plan_receipt.plan_id));
        assert_eq!(lock.grant_id, Some(grant.id));
        authority
            .confirm_arrival(
                ArrivalEvidence {
                    owner: OwnerId::new(7),
                    grant_id: grant.id,
                    plan_id: grant.plan_id,
                    step_index: grant.step_index,
                    edge: grant.edge,
                    destination: crate::NodeId::new(2),
                    observed_at: Tick::new(2),
                    released_resources_clear: true,
                },
                model_budget,
            )
            .unwrap();
        let arrived = authority.snapshot();
        let lock = arrived
            .live_locks()
            .iter()
            .find(|lock| lock.owner == OwnerId::new(7))
            .unwrap();
        assert_eq!(
            lock.phase,
            Phase::NodeHold {
                node: crate::NodeId::new(2)
            }
        );
        assert_eq!(lock.interval, crate::Interval::forever(Tick::new(2)));
    }

    #[test]
    fn rejected_model_transit_lock_does_not_consume_a_grant_or_change_locks() {
        use crate::model::{ModelSpan, ScriptedModel, SpanKind};
        let limits = ModelLimits::default();
        let catalog = ResourceCatalog::new(
            (1..=3).map(|id| ResourceDefinition {
                id: ResourceId::new(id),
                capacity: NonZeroU32::new(1).unwrap(),
            }),
            limits,
        )
        .unwrap();
        let demand = |id| {
            DemandSet::new(
                alloc::vec![Demand {
                    resource: ResourceId::new(id),
                    units: NonZeroU32::new(1).unwrap()
                }],
                &catalog,
                limits,
            )
            .unwrap()
        };
        let graph = Graph::new(
            DomainId::new(8),
            GraphVersion::new(8),
            &catalog,
            alloc::vec![
                Node {
                    id: crate::NodeId::new(1),
                    hold: demand(1)
                },
                Node {
                    id: crate::NodeId::new(2),
                    hold: demand(2)
                }
            ],
            alloc::vec![Edge {
                id: EdgeId::new(8),
                from: crate::NodeId::new(1),
                to: crate::NodeId::new(2),
                duration: DurationTicks::new(1).unwrap(),
                transit: demand(3)
            }],
            limits,
        )
        .unwrap();
        let identity = ModelIdentity {
            domain: DomainId::new(8),
            graph: GraphVersion::new(8),
            profile: crate::ProfileId::new(8),
            configuration: crate::ConfigurationId::new(8),
            model: crate::ModelVersion::new(8),
        };
        let stationary = [1, 2]
            .into_iter()
            .map(|node| {
                (
                    crate::NodeId::new(node),
                    alloc::vec![ModelSpan {
                        start: Tick::new(0),
                        end: crate::End::Forever,
                        kind: SpanKind::CertifiedClear
                    }],
                )
            })
            .collect();
        let departures = [(
            EdgeId::new(8),
            alloc::vec![ModelSpan {
                start: Tick::new(0),
                end: crate::End::Finite(Tick::new(9)),
                kind: SpanKind::CertifiedClear
            }],
        )]
        .into_iter()
        .collect();
        let model = ScriptedModel::new_complete(identity, stationary, departures)
            .with_conflicting_pairs([(ModelEntryId::new(2), ModelEntryId::new(5))]);
        let execution = ExecutionCoordinator::new(
            Coordinator::new(graph, Ledger::new(DomainId::new(8), catalog)).unwrap(),
        )
        .unwrap();
        let mut authority = HybridExecutionCoordinator::new(execution, model).unwrap();
        let budget = ModelBudget {
            stationary_queries: 20,
            departure_queries: 20,
            validations: 20,
            ..ModelBudget::default()
        };
        let evidence = StationaryEvidence {
            owner: OwnerId::new(8),
            node: crate::NodeId::new(1),
            observed_at: Tick::new(0),
        };
        let initial = authority.snapshot();
        authority
            .register(
                initial.execution().coordinator().token(),
                initial.execution().gate_revision(),
                evidence,
                budget,
            )
            .unwrap();
        let request = PlanRequest {
            id: crate::RequestId::new(8),
            owner: OwnerId::new(8),
            start: crate::NodeId::new(1),
            goal: crate::NodeId::new(2),
            start_at: Tick::new(0),
            latest_arrival: Tick::new(8),
            allowed: AccessFilter::all(),
            budget: SearchBudget {
                queue_pops: 100,
                successor_examinations: 100,
                boundary_examinations: 100,
            },
        };
        let HybridPlanOutcome::Found { plan, .. } =
            authority.propose(&request, evidence, budget).unwrap()
        else {
            panic!("expected a plan")
        };
        let gate = authority.snapshot().execution().gate_revision();
        let receipt = authority
            .commit_plan(gate, &request, evidence, plan, budget)
            .unwrap();
        let before = authority.snapshot();
        let rejected =
            authority.authorize_step(OwnerId::new(8), receipt.plan_id, 0, Tick::new(1), budget);
        assert_eq!(
            rejected,
            Err(HybridExecutionError::Rejected(ModelOutcome::Conflict))
        );
        let after = authority.snapshot();
        assert_eq!(
            after.execution().gate_revision(),
            before.execution().gate_revision()
        );
        assert_eq!(after.live_locks(), before.live_locks());
        assert!(matches!(
            after.execution().owner(OwnerId::new(8)),
            Some(crate::ExecutionState::Stationary { .. })
        ));
    }
}
