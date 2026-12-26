//! Hybrid authority coordinating resource reservations with temporal model entries.

use alloc::vec::Vec;

use crate::coordinator::{
    Coordinator, CoordinatorError, CoordinatorSnapshot, PlanReceipt, StationaryEvidence,
};
use crate::graph::Graph;
use crate::model::{
    ConstraintModel, ModelBudget, ModelEntry, ModelErrorKind, ModelIdentity, ModelOutcome,
    ModelProvenance, Phase,
};
use crate::multi::{BatchProposal, BatchReceipt};
use crate::planner::{
    self, HybridPlanOutcome, HybridPlanRequest, HybridPlannerError, HybridVerificationError, Plan,
    PlanRequest,
};
use crate::{ModelEntryId, OwnerId, Revision};

/// Immutable view of resource authority and model occupancy at one shared revision.
#[derive(Clone, Debug)]
pub struct HybridSnapshot {
    coordinator: CoordinatorSnapshot,
    identity: ModelIdentity,
    entries: Vec<ModelEntry>,
}

/// Caller-described occupancy inserted through the external model authority.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NewExternalModelOccupancy {
    /// External owner identity.
    pub owner: OwnerId,
    /// Stationary, transit, terminal or general external phase.
    pub phase: Phase,
    /// Exact occupied interval.
    pub interval: crate::Interval,
}

impl HybridSnapshot {
    /// Returns the shared published revision.
    #[must_use]
    pub fn revision(&self) -> Revision {
        self.coordinator.token().revision
    }

    /// Returns the immutable model identity bound to this snapshot.
    #[must_use]
    pub const fn model_identity(&self) -> ModelIdentity {
        self.identity
    }

    /// Returns all canonical model occupancy entries.
    #[must_use]
    pub fn model_entries(&self) -> &[ModelEntry] {
        &self.entries
    }

    /// Returns the resource and managed-owner snapshot.
    #[must_use]
    pub const fn coordinator(&self) -> &CoordinatorSnapshot {
        &self.coordinator
    }
}

/// Authority error preserving the reason a combined operation was rejected.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum HybridCoordinatorError {
    /// The model is bound to another graph or coordination domain.
    IdentityMismatch {
        expected: ModelIdentity,
        actual: ModelIdentity,
    },
    /// Resource coordinator rejected the operation.
    Coordinator(CoordinatorError),
    /// Model validation failed or exhausted its explicit budget.
    Model(ModelErrorKind),
    /// The model did not certify the complete candidate occupancy set.
    Rejected(ModelOutcome),
    /// The hybrid plan did not pass complete independent validation.
    InvalidHybridPlan(HybridVerificationError),
    /// Pure hybrid planner validation failed.
    Planner(HybridPlannerError),
    /// Model entry identity allocation was exhausted.
    EntryIdExhausted,
    /// An external occupancy attempted to use a managed owner identity.
    ManagedOwnerExternalOccupancy(OwnerId),
    /// An external removal referenced a missing or managed entry.
    InvalidExternalEntry(ModelEntryId),
}

/// Atomic managed authority for resource claims and additional model entries.
#[derive(Clone, Debug)]
pub struct HybridCoordinator<M> {
    coordinator: Coordinator,
    model: M,
    entries: Vec<ModelEntry>,
    next_entry_id: Option<u64>,
}

impl<M: ConstraintModel> HybridCoordinator<M> {
    /// Creates an empty authority bound to the exact model, graph and domain.
    pub fn new(coordinator: Coordinator, model: M) -> Result<Self, HybridCoordinatorError> {
        let actual = model.identity();
        let expected = ModelIdentity {
            domain: coordinator.graph().domain(),
            graph: coordinator.graph().version(),
            ..actual
        };
        if expected.domain != actual.domain || expected.graph != actual.graph {
            return Err(HybridCoordinatorError::IdentityMismatch { expected, actual });
        }
        Ok(Self {
            coordinator,
            model,
            entries: Vec::new(),
            next_entry_id: Some(1),
        })
    }

    /// Returns a coherent immutable hybrid snapshot.
    #[must_use]
    pub fn snapshot(&self) -> HybridSnapshot {
        HybridSnapshot {
            coordinator: self.coordinator.snapshot(),
            identity: self.model.identity(),
            entries: self.entries.clone(),
        }
    }

    /// Produces a bounded hybrid proposal against the owner's replacement draft.
    pub fn propose(
        &self,
        request: &PlanRequest,
        evidence: StationaryEvidence,
        model_budget: ModelBudget,
    ) -> Result<HybridPlanOutcome, HybridCoordinatorError> {
        let snapshot = self.coordinator.snapshot();
        let draft = snapshot
            .planning_snapshot(request, evidence)
            .map_err(HybridCoordinatorError::Coordinator)?;
        let hybrid_request = HybridPlanRequest {
            route: request.clone(),
            model_budget,
        };
        let model_view: Vec<_> = self
            .entries
            .iter()
            .filter(|entry| entry.owner != request.owner)
            .cloned()
            .collect();
        planner::hybrid_plan_with_view(
            self.coordinator.graph(),
            &draft,
            &hybrid_request,
            &self.model,
            &model_view,
        )
        .map_err(HybridCoordinatorError::Planner)
    }

    /// Registers an owner only after the complete model view accepts its hold.
    pub fn register(
        &mut self,
        evidence: StationaryEvidence,
        budget: ModelBudget,
    ) -> Result<crate::CommitReceipt, HybridCoordinatorError> {
        self.coordinator
            .validate_registration(evidence)
            .map_err(HybridCoordinatorError::Coordinator)?;
        if self.entries.iter().any(|entry| {
            entry.owner == evidence.owner && entry.provenance == ModelProvenance::External
        }) {
            return Err(HybridCoordinatorError::ManagedOwnerExternalOccupancy(
                evidence.owner,
            ));
        }
        let (entry, next_id) = self.allocate_entry(
            evidence.owner,
            Phase::NodeHold {
                node: evidence.node,
            },
            crate::Interval::forever(evidence.observed_at),
        )?;
        let mut candidate = self.entries.clone();
        candidate.push(entry);
        self.validate_candidate(&candidate, budget)?;
        let receipt = self
            .coordinator
            .register(self.coordinator.snapshot().token(), evidence)
            .map_err(HybridCoordinatorError::Coordinator)?;
        self.entries = candidate;
        self.next_entry_id = next_id;
        Ok(receipt)
    }

    /// Commits a proposal after rechecking model phases and the complete candidate view.
    pub fn commit_plan(
        &mut self,
        request: &PlanRequest,
        evidence: StationaryEvidence,
        plan: Plan,
        budget: ModelBudget,
    ) -> Result<PlanReceipt, HybridCoordinatorError> {
        self.coordinator
            .validate_plan(request, evidence, plan.clone())
            .map_err(HybridCoordinatorError::Coordinator)?;
        let hybrid_request = HybridPlanRequest {
            route: request.clone(),
            model_budget: budget,
        };
        let model_view: Vec<_> = self
            .entries
            .iter()
            .filter(|entry| entry.owner != request.owner)
            .cloned()
            .collect();
        planner::verify_hybrid_plan_with_view(
            self.coordinator.graph(),
            self.coordinator.snapshot().reservations(),
            &hybrid_request,
            &plan,
            &self.model,
            budget,
            &model_view,
        )
        .map_err(HybridCoordinatorError::InvalidHybridPlan)?;
        let mut next = self.next_entry_id;
        let replacements =
            entries_for_plan(self.coordinator.graph(), request.owner, &plan, &mut next)?;
        let mut candidate: Vec<_> = self
            .entries
            .iter()
            .filter(|entry| {
                entry.owner != request.owner || entry.provenance == ModelProvenance::External
            })
            .cloned()
            .collect();
        candidate.extend(replacements);
        self.validate_candidate(&candidate, budget)?;
        let receipt = self
            .coordinator
            .commit_plan(request, evidence, plan)
            .map_err(HybridCoordinatorError::Coordinator)?;
        self.entries = candidate;
        self.next_entry_id = next;
        Ok(receipt)
    }

    /// Commits every participant in a batch with one staged model view and revision.
    pub fn commit_batch(
        &mut self,
        proposal: BatchProposal,
        budget: ModelBudget,
    ) -> Result<BatchReceipt, HybridCoordinatorError> {
        self.coordinator
            .validate_batch(proposal.clone())
            .map_err(HybridCoordinatorError::Coordinator)?;
        let current = self.coordinator.snapshot();
        if proposal.base != current.token() {
            return Err(HybridCoordinatorError::Coordinator(
                CoordinatorError::Ledger(crate::CommitError::StaleRevision {
                    current: current.token().revision,
                    expected: proposal.base.revision,
                }),
            ));
        }
        if proposal.graph_version != self.coordinator.graph().version() {
            return Err(HybridCoordinatorError::Coordinator(
                CoordinatorError::InvalidAlternateOrder,
            ));
        }
        let draft = current
            .batch_replacement_snapshot(&proposal.participants)
            .map_err(HybridCoordinatorError::Coordinator)?;
        let participant_owners: alloc::collections::BTreeSet<_> = proposal
            .participants
            .iter()
            .map(|participant| participant.request.owner)
            .collect();
        let plan_owners: alloc::collections::BTreeSet<_> = proposal
            .plans
            .iter()
            .map(|participant| participant.participant.request.owner)
            .collect();
        if participant_owners != plan_owners || proposal.plans.len() != participant_owners.len() {
            return Err(HybridCoordinatorError::Coordinator(
                CoordinatorError::InvalidAlternateOrder,
            ));
        }
        let mut candidate: Vec<_> = self
            .entries
            .iter()
            .filter(|entry| {
                !participant_owners.contains(&entry.owner)
                    || entry.provenance == ModelProvenance::External
            })
            .cloned()
            .collect();
        let model_view = candidate.clone();
        let mut next = self.next_entry_id;
        let mut used = crate::ModelWork::default();
        for proposed in &proposal.plans {
            let participant = proposal
                .participants
                .iter()
                .find(|participant| participant.request.owner == proposed.participant.request.owner)
                .ok_or(HybridCoordinatorError::Coordinator(
                    CoordinatorError::InvalidAlternateOrder,
                ))?;
            let request = HybridPlanRequest {
                route: participant.request.clone(),
                model_budget: subtract_model_budget(budget, used),
            };
            let work = planner::verify_hybrid_plan_with_view(
                self.coordinator.graph(),
                &draft,
                &request,
                &proposed.plan,
                &self.model,
                request.model_budget,
                &model_view,
            )
            .map_err(HybridCoordinatorError::InvalidHybridPlan)?;
            used = add_model_work(used, work)
                .ok_or(HybridCoordinatorError::Model(ModelErrorKind::Internal))?;
            candidate.extend(entries_for_plan(
                self.coordinator.graph(),
                proposed.participant.request.owner,
                &proposed.plan,
                &mut next,
            )?);
        }
        self.validate_candidate(&candidate, subtract_model_budget(budget, used))?;
        let receipt = self
            .coordinator
            .commit_batch(proposal)
            .map_err(HybridCoordinatorError::Coordinator)?;
        self.entries = candidate;
        self.next_entry_id = next;
        Ok(receipt)
    }

    /// Adds external model occupancy and publishes one shared revision.
    pub fn add_external_occupancies(
        &mut self,
        expected: crate::SnapshotToken,
        additions: &[NewExternalModelOccupancy],
        budget: ModelBudget,
    ) -> Result<crate::CommitReceipt, HybridCoordinatorError> {
        if additions.is_empty() {
            return Err(HybridCoordinatorError::Model(ModelErrorKind::Malformed));
        }
        let current = self.coordinator.snapshot();
        for addition in additions {
            if current.owner(addition.owner).is_some() {
                return Err(HybridCoordinatorError::ManagedOwnerExternalOccupancy(
                    addition.owner,
                ));
            }
        }
        let mut next = self.next_entry_id;
        let mut candidate = self.entries.clone();
        for addition in additions {
            let raw = next.ok_or(HybridCoordinatorError::EntryIdExhausted)?;
            next = raw.checked_add(1);
            candidate.push(ModelEntry {
                id: ModelEntryId::new(raw),
                owner: addition.owner,
                phase: addition.phase,
                interval: addition.interval,
                provenance: ModelProvenance::External,
                plan_id: None,
                grant_id: None,
            });
        }
        self.validate_candidate(&candidate, budget)?;
        let receipt = self
            .coordinator
            .advance_model_revision(expected)
            .map_err(HybridCoordinatorError::Coordinator)?;
        self.entries = candidate;
        self.next_entry_id = next;
        Ok(receipt)
    }

    /// Removes only explicitly identified external model occupancy entries.
    pub fn remove_external_occupancies(
        &mut self,
        expected: crate::SnapshotToken,
        removals: &[ModelEntryId],
        budget: ModelBudget,
    ) -> Result<crate::CommitReceipt, HybridCoordinatorError> {
        if removals.is_empty() {
            return Err(HybridCoordinatorError::Model(ModelErrorKind::Malformed));
        }
        let mut ids = alloc::collections::BTreeSet::new();
        for id in removals {
            if !ids.insert(*id)
                || !self
                    .entries
                    .iter()
                    .any(|entry| entry.id == *id && entry.provenance == ModelProvenance::External)
            {
                return Err(HybridCoordinatorError::InvalidExternalEntry(*id));
            }
        }
        let candidate: Vec<_> = self
            .entries
            .iter()
            .filter(|entry| !ids.contains(&entry.id))
            .cloned()
            .collect();
        self.validate_candidate(&candidate, budget)?;
        let receipt = self
            .coordinator
            .advance_model_revision(expected)
            .map_err(HybridCoordinatorError::Coordinator)?;
        self.entries = candidate;
        Ok(receipt)
    }

    fn validate_candidate(
        &self,
        entries: &[ModelEntry],
        budget: ModelBudget,
    ) -> Result<(), HybridCoordinatorError> {
        let mut work = crate::ModelWork::default();
        let outcome = self
            .model
            .validate_view(entries, &mut work, budget)
            .map_err(HybridCoordinatorError::Model)?;
        if outcome == ModelOutcome::Certified {
            Ok(())
        } else {
            Err(HybridCoordinatorError::Rejected(outcome))
        }
    }

    fn allocate_entry(
        &self,
        owner: OwnerId,
        phase: Phase,
        interval: crate::Interval,
    ) -> Result<(ModelEntry, Option<u64>), HybridCoordinatorError> {
        let raw_id = self
            .next_entry_id
            .ok_or(HybridCoordinatorError::EntryIdExhausted)?;
        let next = raw_id.checked_add(1);
        Ok((
            ModelEntry {
                id: ModelEntryId::new(raw_id),
                owner,
                phase,
                interval,
                provenance: ModelProvenance::Managed,
                plan_id: None,
                grant_id: None,
            },
            next,
        ))
    }
}

fn subtract_model_budget(budget: ModelBudget, used: crate::ModelWork) -> ModelBudget {
    ModelBudget {
        view_builds: budget.view_builds.saturating_sub(used.view_builds),
        stationary_queries: budget
            .stationary_queries
            .saturating_sub(used.stationary_queries),
        departure_queries: budget
            .departure_queries
            .saturating_sub(used.departure_queries),
        validations: budget.validations.saturating_sub(used.validations),
    }
}

fn add_model_work(left: crate::ModelWork, right: crate::ModelWork) -> Option<crate::ModelWork> {
    Some(crate::ModelWork {
        view_builds: left.view_builds.checked_add(right.view_builds)?,
        stationary_queries: left
            .stationary_queries
            .checked_add(right.stationary_queries)?,
        departure_queries: left
            .departure_queries
            .checked_add(right.departure_queries)?,
        validations: left.validations.checked_add(right.validations)?,
    })
}

fn entries_for_plan(
    graph: &Graph,
    owner: OwnerId,
    plan: &Plan,
    next: &mut Option<u64>,
) -> Result<Vec<ModelEntry>, HybridCoordinatorError> {
    let mut entries = Vec::new();
    let mut node = plan.start;
    let mut arrival = plan.start_at;
    for movement in &plan.steps {
        let hold = crate::Interval::finite(arrival, movement.depart)
            .map_err(|_| HybridCoordinatorError::Model(ModelErrorKind::Malformed))?;
        entries.push(allocate(owner, Phase::NodeHold { node }, hold, next)?);
        let transit = crate::Interval::finite(movement.depart, movement.arrive)
            .map_err(|_| HybridCoordinatorError::Model(ModelErrorKind::Malformed))?;
        entries.push(allocate(
            owner,
            Phase::EdgeMotion {
                edge: movement.edge,
            },
            transit,
            next,
        )?);
        arrival = movement.arrive;
        node = graph
            .edge(movement.edge)
            .ok_or(HybridCoordinatorError::Model(ModelErrorKind::Malformed))?
            .to;
    }
    entries.push(allocate(
        owner,
        Phase::TerminalHold { node: plan.goal },
        crate::Interval::forever(plan.arrival),
        next,
    )?);
    Ok(entries)
}

fn allocate(
    owner: OwnerId,
    phase: Phase,
    interval: crate::Interval,
    next: &mut Option<u64>,
) -> Result<ModelEntry, HybridCoordinatorError> {
    let raw = next.ok_or(HybridCoordinatorError::EntryIdExhausted)?;
    *next = raw.checked_add(1);
    Ok(ModelEntry {
        id: ModelEntryId::new(raw),
        owner,
        phase,
        interval,
        provenance: ModelProvenance::Managed,
        plan_id: None,
        grant_id: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graph::{AccessFilter, Edge, Node};
    use crate::model::{
        ConstraintModel, DeparturePartition, ModelOperation, ModelSpan, ModelWork, SpanKind,
        StationaryPartition,
    };
    use crate::planner::{HybridPlanOutcome, PlanRequest, SearchBudget, hybrid_plan};
    use crate::{
        Demand, DemandSet, DomainId, DurationTicks, GraphVersion, Ledger, ModelLimits,
        ResourceCatalog, ResourceDefinition, ResourceId, Tick,
    };
    use core::num::NonZeroU32;

    #[derive(Clone)]
    struct OccupiedNodeModel {
        identity: ModelIdentity,
    }

    impl ConstraintModel for OccupiedNodeModel {
        fn identity(&self) -> ModelIdentity {
            self.identity
        }

        fn complete(&self) -> bool {
            true
        }

        fn stationary(
            &self,
            _node: crate::NodeId,
            bounds: crate::Interval,
            work: &mut ModelWork,
            budget: ModelBudget,
        ) -> Result<StationaryPartition, ModelErrorKind> {
            work.charge(ModelOperation::StationaryQuery, budget)?;
            Ok(StationaryPartition {
                bounds,
                spans: alloc::vec![ModelSpan {
                    start: bounds.start(),
                    end: bounds.end(),
                    kind: SpanKind::CertifiedClear,
                }],
            })
        }

        fn stationary_with_view(
            &self,
            node: crate::NodeId,
            bounds: crate::Interval,
            entries: &[ModelEntry],
            work: &mut ModelWork,
            budget: ModelBudget,
        ) -> Result<StationaryPartition, ModelErrorKind> {
            work.charge(ModelOperation::StationaryQuery, budget)?;
            let blocking = entries.iter().find_map(|entry| {
                let occupied_node = match entry.phase {
                    Phase::NodeHold { node } | Phase::TerminalHold { node } => node,
                    Phase::EdgeMotion { .. } | Phase::External => return None,
                };
                if occupied_node != node {
                    return None;
                }
                let start = entry.interval.start().max(bounds.start());
                let end = entry.interval.end().min(bounds.end());
                (end > crate::End::Finite(start)).then_some((start, end))
            });
            let spans = if let Some((blocked_start, blocked_end)) = blocking {
                let mut spans = Vec::new();
                if bounds.start() < blocked_start {
                    spans.push(ModelSpan {
                        start: bounds.start(),
                        end: crate::End::Finite(blocked_start),
                        kind: SpanKind::CertifiedClear,
                    });
                }
                spans.push(ModelSpan {
                    start: blocked_start,
                    end: blocked_end,
                    kind: SpanKind::Conflict,
                });
                if blocked_end < bounds.end() {
                    let crate::End::Finite(clear_start) = blocked_end else {
                        return Err(ModelErrorKind::Malformed);
                    };
                    spans.push(ModelSpan {
                        start: clear_start,
                        end: bounds.end(),
                        kind: SpanKind::CertifiedClear,
                    });
                }
                spans
            } else {
                alloc::vec![ModelSpan {
                    start: bounds.start(),
                    end: bounds.end(),
                    kind: SpanKind::CertifiedClear,
                }]
            };
            Ok(StationaryPartition { bounds, spans })
        }

        fn departures(
            &self,
            _edge: crate::EdgeId,
            _duration: DurationTicks,
            bounds: crate::Interval,
            work: &mut ModelWork,
            budget: ModelBudget,
        ) -> Result<DeparturePartition, ModelErrorKind> {
            work.charge(ModelOperation::DepartureQuery, budget)?;
            Ok(DeparturePartition {
                bounds,
                spans: alloc::vec![ModelSpan {
                    start: bounds.start(),
                    end: bounds.end(),
                    kind: SpanKind::CertifiedClear,
                }],
            })
        }

        fn validate_view(
            &self,
            _entries: &[ModelEntry],
            work: &mut ModelWork,
            budget: ModelBudget,
        ) -> Result<ModelOutcome, ModelErrorKind> {
            work.charge(ModelOperation::Validation, budget)?;
            Ok(ModelOutcome::Certified)
        }
    }

    #[test]
    fn managed_plan_publishes_resource_and_model_state_at_one_revision() {
        let limits = ModelLimits::default();
        let catalog = ResourceCatalog::new(
            (1..=3).map(|id| ResourceDefinition {
                id: ResourceId::new(id),
                capacity: NonZeroU32::new(1).unwrap(),
            }),
            limits,
        )
        .unwrap();
        let demand_set = |id| {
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
            DomainId::new(1),
            crate::GraphVersion::new(1),
            &catalog,
            alloc::vec![
                Node {
                    id: crate::NodeId::new(1),
                    hold: demand_set(1)
                },
                Node {
                    id: crate::NodeId::new(2),
                    hold: demand_set(2)
                },
            ],
            alloc::vec![Edge {
                id: crate::EdgeId::new(1),
                from: crate::NodeId::new(1),
                to: crate::NodeId::new(2),
                duration: DurationTicks::new(1).unwrap(),
                transit: demand_set(3)
            }],
            limits,
        )
        .unwrap();
        let identity = ModelIdentity {
            domain: DomainId::new(1),
            graph: GraphVersion::new(1),
            profile: crate::ProfileId::new(1),
            configuration: crate::ConfigurationId::new(1),
            model: crate::ModelVersion::new(1),
        };
        let model = crate::IdentityModel::new(identity);
        let mut authority = HybridCoordinator::new(
            Coordinator::new(graph, Ledger::new(DomainId::new(1), catalog)).unwrap(),
            model,
        )
        .unwrap();
        let budget = ModelBudget {
            view_builds: 10,
            stationary_queries: 10,
            departure_queries: 10,
            validations: 10,
        };
        authority
            .register(
                StationaryEvidence {
                    owner: OwnerId::new(1),
                    node: crate::NodeId::new(1),
                    observed_at: Tick::new(0),
                },
                budget,
            )
            .unwrap();
        let snapshot = authority.snapshot();
        let request = PlanRequest {
            id: crate::RequestId::new(1),
            owner: OwnerId::new(1),
            start: crate::NodeId::new(1),
            goal: crate::NodeId::new(2),
            start_at: Tick::new(0),
            latest_arrival: Tick::new(10),
            allowed: AccessFilter::all(),
            budget: SearchBudget {
                queue_pops: 100,
                successor_examinations: 100,
                boundary_examinations: 100,
            },
        };
        let hybrid_request = HybridPlanRequest {
            route: request.clone(),
            model_budget: budget,
        };
        let planned = hybrid_plan(
            snapshot.coordinator().graph(),
            snapshot.coordinator().reservations(),
            &hybrid_request,
            &crate::IdentityModel::new(identity),
        )
        .unwrap();
        let HybridPlanOutcome::Found { plan, .. } = planned else {
            panic!("expected plan")
        };
        let receipt = authority
            .commit_plan(
                &request,
                StationaryEvidence {
                    owner: OwnerId::new(1),
                    node: crate::NodeId::new(1),
                    observed_at: Tick::new(0),
                },
                plan,
                budget,
            )
            .unwrap();
        let committed = authority.snapshot();
        assert_eq!(committed.revision(), receipt.commit.current.revision);
        assert_eq!(committed.revision().get(), 2);
        assert_eq!(committed.model_entries().len(), 3);
        assert!(
            committed
                .model_entries()
                .iter()
                .all(|entry| entry.owner == OwnerId::new(1))
        );
        let external = authority
            .add_external_occupancies(
                committed.coordinator().token(),
                &[NewExternalModelOccupancy {
                    owner: OwnerId::new(99),
                    phase: Phase::External,
                    interval: crate::Interval::forever(Tick::new(4)),
                }],
                budget,
            )
            .unwrap();
        assert!(external.added.is_empty());
        assert_eq!(external.current.revision.get(), 3);
        let external_entry = authority.snapshot().model_entries().last().unwrap().id;
        assert_eq!(authority.snapshot().model_entries().len(), 4);
        let removed = authority
            .remove_external_occupancies(external.current, &[external_entry], budget)
            .unwrap();
        assert!(removed.removed.is_empty());
        assert_eq!(removed.current.revision.get(), 4);
        assert_eq!(authority.snapshot().model_entries().len(), 3);
    }

    #[test]
    fn proposal_uses_other_owners_model_entries_to_wait_for_clearance() {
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
                    units: NonZeroU32::new(1).unwrap(),
                }],
                &catalog,
                limits,
            )
            .unwrap()
        };
        let graph = Graph::new_hybrid(
            DomainId::new(5),
            GraphVersion::new(5),
            &catalog,
            alloc::vec![
                Node {
                    id: crate::NodeId::new(1),
                    hold: demand(1),
                },
                Node {
                    id: crate::NodeId::new(2),
                    hold: demand(2),
                },
            ],
            alloc::vec![Edge {
                id: crate::EdgeId::new(7),
                from: crate::NodeId::new(1),
                to: crate::NodeId::new(2),
                duration: DurationTicks::new(1).unwrap(),
                transit: demand(3),
            }],
            limits,
        )
        .unwrap();
        let identity = ModelIdentity {
            domain: DomainId::new(5),
            graph: GraphVersion::new(5),
            profile: crate::ProfileId::new(5),
            configuration: crate::ConfigurationId::new(5),
            model: crate::ModelVersion::new(5),
        };
        let model = OccupiedNodeModel { identity };
        let mut authority = HybridCoordinator::new(
            Coordinator::new(graph, Ledger::new(DomainId::new(5), catalog)).unwrap(),
            model,
        )
        .unwrap();
        let budget = ModelBudget {
            stationary_queries: 100,
            departure_queries: 100,
            validations: 100,
            ..ModelBudget::default()
        };
        let evidence = StationaryEvidence {
            owner: OwnerId::new(1),
            node: crate::NodeId::new(1),
            observed_at: Tick::new(0),
        };
        authority.register(evidence, budget).unwrap();
        authority
            .add_external_occupancies(
                authority.snapshot().coordinator().token(),
                &[NewExternalModelOccupancy {
                    owner: OwnerId::new(99),
                    phase: Phase::NodeHold {
                        node: crate::NodeId::new(2),
                    },
                    interval: crate::Interval::finite(Tick::new(0), Tick::new(5)).unwrap(),
                }],
                budget,
            )
            .unwrap();
        let request = PlanRequest {
            id: crate::RequestId::new(5),
            owner: OwnerId::new(1),
            start: crate::NodeId::new(1),
            goal: crate::NodeId::new(2),
            start_at: Tick::new(0),
            latest_arrival: Tick::new(10),
            allowed: AccessFilter::all(),
            budget: SearchBudget {
                queue_pops: 100,
                successor_examinations: 100,
                boundary_examinations: 100,
            },
        };
        let outcome = authority
            .propose(&request, evidence, budget)
            .expect("proposal query succeeds");
        let HybridPlanOutcome::Found { plan, .. } = outcome else {
            panic!("expected a route after the model occupancy clears")
        };
        assert_eq!(plan.steps[0].depart, Tick::new(4));
        assert_eq!(plan.arrival, Tick::new(5));
        let receipt = authority
            .commit_plan(&request, evidence, plan, budget)
            .expect("view-aware verification accepts the clearance time");
        assert_eq!(receipt.commit.current.revision.get(), 3);
        assert_eq!(authority.snapshot().model_entries().len(), 4);
    }

    #[test]
    fn hybrid_batch_publishes_all_entries_and_resource_claims_once() {
        use crate::multi::{BatchBudget, BatchOutcome, BatchRequest};
        let limits = ModelLimits::default();
        let catalog = ResourceCatalog::new(
            (1..=3).map(|id| ResourceDefinition {
                id: ResourceId::new(id),
                capacity: NonZeroU32::new(1).unwrap(),
            }),
            limits,
        )
        .unwrap();
        let demands = |id| {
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
            DomainId::new(2),
            GraphVersion::new(2),
            &catalog,
            alloc::vec![
                Node {
                    id: crate::NodeId::new(1),
                    hold: demands(1)
                },
                Node {
                    id: crate::NodeId::new(2),
                    hold: demands(2)
                },
            ],
            alloc::vec![Edge {
                id: crate::EdgeId::new(1),
                from: crate::NodeId::new(1),
                to: crate::NodeId::new(2),
                duration: DurationTicks::new(1).unwrap(),
                transit: demands(3)
            }],
            limits,
        )
        .unwrap();
        let identity = ModelIdentity {
            domain: DomainId::new(2),
            graph: GraphVersion::new(2),
            profile: crate::ProfileId::new(2),
            configuration: crate::ConfigurationId::new(2),
            model: crate::ModelVersion::new(2),
        };
        let mut authority = HybridCoordinator::new(
            Coordinator::new(graph, Ledger::new(DomainId::new(2), catalog)).unwrap(),
            crate::IdentityModel::new(identity),
        )
        .unwrap();
        let budget = ModelBudget {
            stationary_queries: 10,
            departure_queries: 10,
            validations: 10,
            ..ModelBudget::default()
        };
        let evidence = StationaryEvidence {
            owner: OwnerId::new(2),
            node: crate::NodeId::new(1),
            observed_at: Tick::new(0),
        };
        authority.register(evidence, budget).unwrap();
        let request = PlanRequest {
            id: crate::RequestId::new(2),
            owner: OwnerId::new(2),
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
        let proposed = authority
            .coordinator
            .propose_batch(
                &[BatchRequest {
                    request,
                    priority: 1,
                    evidence,
                }],
                BatchBudget {
                    queue_pops: 100,
                    successor_examinations: 100,
                    boundary_examinations: 100,
                },
                &[],
            )
            .unwrap();
        let BatchOutcome::Found { proposal, .. } = proposed else {
            panic!("expected batch proposal")
        };
        let receipt = authority.commit_batch(proposal, budget).unwrap();
        assert_eq!(receipt.commit.current.revision.get(), 2);
        assert_eq!(authority.snapshot().revision().get(), 2);
        assert_eq!(authority.snapshot().model_entries().len(), 3);
    }

    #[test]
    fn rejected_model_view_preserves_revision_registry_and_entry_ids() {
        use crate::model::{ModelSpan, ScriptedModel, SpanKind};
        let limits = ModelLimits::default();
        let catalog = ResourceCatalog::new(
            (1..=2).map(|id| ResourceDefinition {
                id: ResourceId::new(id),
                capacity: NonZeroU32::new(1).unwrap(),
            }),
            limits,
        )
        .unwrap();
        let hold = |id| {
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
            DomainId::new(3),
            GraphVersion::new(3),
            &catalog,
            alloc::vec![
                Node {
                    id: crate::NodeId::new(1),
                    hold: hold(1)
                },
                Node {
                    id: crate::NodeId::new(2),
                    hold: hold(2)
                }
            ],
            alloc::vec![],
            limits,
        )
        .unwrap();
        let identity = ModelIdentity {
            domain: DomainId::new(3),
            graph: GraphVersion::new(3),
            profile: crate::ProfileId::new(3),
            configuration: crate::ConfigurationId::new(3),
            model: crate::ModelVersion::new(3),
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
        let model =
            ScriptedModel::new_complete(identity, stationary, alloc::collections::BTreeMap::new())
                .with_conflicting_pairs([(ModelEntryId::new(1), ModelEntryId::new(2))]);
        let mut authority = HybridCoordinator::new(
            Coordinator::new(graph, Ledger::new(DomainId::new(3), catalog)).unwrap(),
            model,
        )
        .unwrap();
        let budget = ModelBudget {
            validations: 10,
            ..ModelBudget::default()
        };
        authority
            .register(
                StationaryEvidence {
                    owner: OwnerId::new(1),
                    node: crate::NodeId::new(1),
                    observed_at: Tick::new(0),
                },
                budget,
            )
            .unwrap();
        let before = authority.snapshot();
        let rejected = authority.register(
            StationaryEvidence {
                owner: OwnerId::new(2),
                node: crate::NodeId::new(2),
                observed_at: Tick::new(0),
            },
            budget,
        );
        assert_eq!(
            rejected,
            Err(HybridCoordinatorError::Rejected(ModelOutcome::Conflict))
        );
        let after = authority.snapshot();
        assert_eq!(after.revision(), before.revision());
        assert_eq!(after.model_entries(), before.model_entries());
        assert!(after.coordinator().owner(OwnerId::new(2)).is_none());
    }
}
