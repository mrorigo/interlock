// Rust guideline compliant 2026-12-25
//! Managed ownership and atomic plan lifecycle over a private reservation ledger.

use crate::graph::{Graph, GraphError};
use crate::ledger::{
    CommitError, CommitReceipt, Ledger, NewClaim, Provenance, Snapshot, SnapshotToken, Transaction,
};
use crate::planner::{self, Plan, PlanOutcome, PlanRequest, PlanValidationError};
use crate::time::Interval;
use crate::{ClaimId, DomainId, NodeId, OwnerId, PlanId, Revision, Tick};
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
        request: PlanRequest,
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
        let owner = self
            .owners
            .get(&request.owner)
            .ok_or(CoordinatorError::OwnerNotRegistered(request.owner))?;
        validate_evidence(&self.graph, owner, request, evidence)?;
        let draft = self
            .reservations
            .overlay(&owner.claim_ids, &[])
            .map_err(CoordinatorError::Ledger)?;
        planner::plan(&self.graph, &draft, request).map_err(CoordinatorError::Planner)
    }
}

/// The single mutable authority for managed owners and external blocks.
#[derive(Debug)]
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

    /// Plans against an immutable draft after removing this owner's managed claims.
    pub fn propose(
        &self,
        request: &PlanRequest,
        evidence: StationaryEvidence,
    ) -> Result<PlanOutcome, CoordinatorError> {
        self.snapshot().propose(request, evidence)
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
                    request: request.clone(),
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
}
