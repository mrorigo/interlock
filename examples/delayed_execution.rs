// Rust guideline compliant 2026-12-25
//! Demonstrates a late arrival retaining a live corridor lock until evidence.

use interlock::coordinator::{Coordinator, StationaryEvidence};
use interlock::execution::{ArrivalEvidence, ExecutionCoordinator};
use interlock::graph::{Edge, Graph, Node};
use interlock::ledger::Ledger;
use interlock::planner::{PlanOutcome, PlanRequest, SearchBudget};
use interlock::resource::{Demand, DemandSet, ResourceCatalog, ResourceDefinition};
use interlock::{
    DomainId, DurationTicks, EdgeId, GraphVersion, ModelLimits, NodeId, OwnerId, ResourceId, Tick,
};
use std::num::NonZeroU32;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let limits = ModelLimits::default();
    let catalog = ResourceCatalog::new(
        [10, 20, 30].into_iter().map(|id| ResourceDefinition {
            id: ResourceId::new(id),
            capacity: NonZeroU32::MIN,
        }),
        limits,
    )?;
    let demand = |id| {
        DemandSet::new(
            vec![Demand {
                resource: ResourceId::new(id),
                units: NonZeroU32::MIN,
            }],
            &catalog,
            limits,
        )
    };
    let graph = Graph::new(
        DomainId::new(1),
        GraphVersion::new(1),
        &catalog,
        [
            Node {
                id: NodeId::new(1),
                hold: demand(10)?,
            },
            Node {
                id: NodeId::new(2),
                hold: demand(20)?,
            },
        ],
        [Edge {
            id: EdgeId::new(7),
            from: NodeId::new(1),
            to: NodeId::new(2),
            duration: DurationTicks::new(2)?,
            transit: demand(30)?,
        }],
        limits,
    )?;
    let coordinator = Coordinator::new(graph, Ledger::new(DomainId::new(1), catalog))?;
    let mut authority = ExecutionCoordinator::new(coordinator)?;
    let snapshot = authority.snapshot();
    authority.register(
        snapshot.coordinator().token(),
        snapshot.gate_revision(),
        StationaryEvidence {
            owner: OwnerId::new(1),
            node: NodeId::new(1),
            observed_at: Tick::new(0),
        },
    )?;
    let request = PlanRequest {
        id: interlock::RequestId::new(1),
        owner: OwnerId::new(1),
        start: NodeId::new(1),
        goal: NodeId::new(2),
        start_at: Tick::new(0),
        latest_arrival: Tick::new(3),
        allowed: interlock::graph::AccessFilter::all(),
        budget: SearchBudget {
            queue_pops: 100,
            successor_examinations: 100,
            boundary_examinations: 100,
        },
    };
    let evidence = StationaryEvidence {
        owner: OwnerId::new(1),
        node: NodeId::new(1),
        observed_at: Tick::new(0),
    };
    let PlanOutcome::Found { plan, .. } = authority.propose(&request, evidence)? else {
        return Err("no plan found".into());
    };
    let receipt = authority.commit_plan(
        authority.snapshot().gate_revision(),
        &request,
        evidence,
        plan,
    )?;
    let grant = authority.authorize_step(receipt.owner, receipt.plan_id, 0, Tick::new(1))?;
    let delayed = ArrivalEvidence {
        owner: grant.owner,
        grant_id: grant.id,
        plan_id: grant.plan_id,
        step_index: grant.step_index,
        edge: grant.edge,
        destination: NodeId::new(2),
        observed_at: Tick::new(4),
        released_resources_clear: true,
    };
    authority.confirm_arrival(delayed)?;
    println!("arrival confirmed at tick 4; live edge locks remained until evidence");
    Ok(())
}
