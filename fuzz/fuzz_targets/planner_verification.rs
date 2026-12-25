#![no_main]

use std::num::NonZeroU32;

use interlock::graph::{AccessFilter, Edge, Graph, Node};
use interlock::ledger::{Ledger, NewClaim, Provenance, Transaction};
use interlock::planner::{PlanOutcome, PlanRequest, SearchBudget, plan, verify_plan};
use interlock::resource::{Demand, DemandSet, ResourceCatalog, ResourceDefinition};
use interlock::{
    DomainId, DurationTicks, EdgeId, GraphVersion, ModelLimits, NodeId, OwnerId, RequestId,
    ResourceId, Tick,
};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let byte = |index: usize| data.get(index).copied().unwrap_or(0);
    let limits = ModelLimits::default();
    let resource = ResourceId::new(1);
    let catalog = ResourceCatalog::new(
        [ResourceDefinition {
            id: resource,
            capacity: NonZeroU32::MIN,
        }],
        limits,
    )
    .expect("fixed catalog is valid");
    let demand = || {
        DemandSet::new(
            vec![Demand {
                resource,
                units: NonZeroU32::MIN,
            }],
            &catalog,
            limits,
        )
        .expect("fixed demand is valid")
    };
    let domain = DomainId::new(1);
    let start = NodeId::new(1);
    let goal = NodeId::new(2);
    let duration = u64::from(byte(0) % 8) + 1;
    let graph = Graph::new(
        domain,
        GraphVersion::new(1),
        &catalog,
        [
            Node {
                id: start,
                hold: demand(),
            },
            Node {
                id: goal,
                hold: demand(),
            },
        ],
        [Edge {
            id: EdgeId::new(1),
            from: start,
            to: goal,
            duration: DurationTicks::new(duration).expect("positive duration"),
            transit: demand(),
        }],
        limits,
    )
    .expect("fixed graph is valid");
    let mut ledger = Ledger::new(domain, catalog.clone());
    let blocked_start = u64::from(byte(1) % 32);
    let blocked_end = blocked_start + u64::from(byte(2) % 16) + 1;
    ledger
        .try_commit(Transaction {
            expected: ledger.snapshot().token(),
            remove: Vec::new(),
            add: vec![NewClaim {
                owner: OwnerId::new(2),
                resource,
                units: NonZeroU32::MIN,
                interval: interlock::Interval::finite(
                    Tick::new(blocked_start),
                    Tick::new(blocked_end),
                )
                .expect("generated interval is nonempty"),
                provenance: Provenance::Standalone,
            }],
        })
        .expect("one valid claim fits capacity");
    let request = PlanRequest {
        id: RequestId::new(1),
        owner: OwnerId::new(1),
        start,
        goal,
        start_at: Tick::new(u64::from(byte(3) % 16)),
        latest_arrival: Tick::new(64),
        allowed: AccessFilter::all(),
        budget: SearchBudget {
            queue_pops: 128,
            successor_examinations: 128,
            boundary_examinations: 512,
        },
    };
    let snapshot = ledger.snapshot();
    if let Ok(PlanOutcome::Found { plan, .. }) = plan(&graph, &snapshot, &request) {
        assert!(verify_plan(&graph, &snapshot, &request, &plan).is_ok());
    }
});
