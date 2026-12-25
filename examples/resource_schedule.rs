// Rust guideline compliant 2026-12-25
//! Creates adjacent reservations and queries their load.

use std::num::NonZeroU32;

use interlock::{
    DomainId, End, Interval, Ledger, ModelLimits, NewClaim, OwnerId, Provenance, ResourceCatalog,
    ResourceDefinition, ResourceId, Tick, Transaction,
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let resource = ResourceId::new(10);
    let catalog = ResourceCatalog::new(
        [ResourceDefinition {
            id: resource,
            capacity: NonZeroU32::MIN,
        }],
        ModelLimits::default(),
    )?;
    let mut ledger = Ledger::new(DomainId::new(1), catalog);
    let base = ledger.snapshot();
    ledger.try_commit(Transaction {
        expected: base.token(),
        remove: Vec::new(),
        add: vec![
            NewClaim {
                owner: OwnerId::new(1),
                resource,
                units: NonZeroU32::MIN,
                interval: Interval::new(Tick::new(0), End::Finite(Tick::new(5)))?,
                provenance: Provenance::Standalone,
            },
            NewClaim {
                owner: OwnerId::new(2),
                resource,
                units: NonZeroU32::MIN,
                interval: Interval::new(Tick::new(5), End::Finite(Tick::new(10)))?,
                provenance: Provenance::Standalone,
            },
        ],
    })?;

    let snapshot = ledger.snapshot();
    println!("revision: {}", snapshot.token().revision.get());
    println!("load at tick 4: {}", snapshot.load(resource, Tick::new(4))?);
    println!("load at tick 5: {}", snapshot.load(resource, Tick::new(5))?);
    println!(
        "load at tick 10: {}",
        snapshot.load(resource, Tick::new(10))?
    );
    Ok(())
}
