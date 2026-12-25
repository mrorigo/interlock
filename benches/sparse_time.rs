// Rust guideline compliant 2026-12-25
//! Compares safe-interval query cost across sparse logical tick distances.

use std::hint::black_box;
use std::num::NonZeroU32;
use std::time::Instant;

use interlock::{
    Demand, DemandSet, DomainId, End, Interval, Ledger, ModelLimits, NewClaim, OwnerId, Provenance,
    ResourceCatalog, ResourceDefinition, ResourceId, Tick, Transaction,
};

fn main() {
    for gap in [1_000_u64, 1_000_000_000_000_u64, u64::MAX - 2] {
        let resource = ResourceId::new(1);
        let catalog = ResourceCatalog::new(
            [ResourceDefinition {
                id: resource,
                capacity: NonZeroU32::MIN,
            }],
            ModelLimits::default(),
        )
        .expect("one-resource catalog is valid");
        let mut ledger = Ledger::new(DomainId::new(gap), catalog.clone());
        let query_end = Tick::new(gap + 1);
        ledger
            .try_commit(Transaction {
                expected: ledger.snapshot().token(),
                remove: Vec::new(),
                add: vec![NewClaim {
                    owner: OwnerId::new(1),
                    resource,
                    units: NonZeroU32::MIN,
                    interval: Interval::new(Tick::new(0), End::Finite(Tick::new(gap)))
                        .expect("positive finite interval"),
                    provenance: Provenance::Standalone,
                }],
            })
            .expect("claim fits");
        let snapshot = ledger.snapshot();
        let demand = DemandSet::new(
            vec![Demand {
                resource,
                units: NonZeroU32::MIN,
            }],
            &catalog,
            ModelLimits::default(),
        )
        .expect("demand fits");
        let query = Interval::finite(Tick::new(0), query_end).expect("query is nonempty");
        let iterations = 10_000_u32;
        let start = Instant::now();
        for _ in 0..iterations {
            black_box(
                snapshot
                    .safe_intervals(OwnerId::new(2), &demand, query)
                    .expect("valid query"),
            );
        }
        let elapsed = start.elapsed();
        println!(
            "gap={gap} queries={iterations} elapsed_ns={} ns_per_query={}",
            elapsed.as_nanos(),
            elapsed.as_nanos() / u128::from(iterations)
        );
    }
}
