#![no_main]

use std::num::NonZeroU32;

use interlock::ledger::{Ledger, NewClaim, Provenance, Transaction};
use interlock::resource::{Demand, DemandSet, ResourceCatalog, ResourceDefinition};
use interlock::{DomainId, ModelLimits, OwnerId, ResourceId, Tick};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let resource = ResourceId::new(1);
    let limits = ModelLimits::default();
    let catalog = ResourceCatalog::new(
        [ResourceDefinition {
            id: resource,
            capacity: NonZeroU32::MIN,
        }],
        limits,
    )
    .expect("fixed catalog is valid");
    let mut ledger = Ledger::new(DomainId::new(1), catalog.clone());
    let claims = data
        .chunks(4)
        .take(32)
        .enumerate()
        .filter_map(|(index, bytes)| {
            if bytes.len() < 4 {
                return None;
            }
            let start = u64::from(bytes[0]);
            let end = start + 1 + u64::from(bytes[1] % 64);
            Some(NewClaim {
                owner: OwnerId::new(u64::from(bytes[2] % 4) + 1),
                resource,
                units: NonZeroU32::MIN,
                interval: interlock::Interval::finite(Tick::new(start), Tick::new(end))
                    .expect("generated interval is nonempty"),
                provenance: Provenance::Standalone,
            })
            .map(|claim| (index, claim))
        })
        .map(|(_, claim)| claim)
        .collect::<Vec<_>>();

    if claims.is_empty() {
        return;
    }

    let before = ledger.snapshot();
    let result = ledger.try_commit(Transaction {
        expected: before.token(),
        remove: Vec::new(),
        add: claims,
    });
    if result.is_err() {
        assert_eq!(ledger.snapshot().token(), before.token());
        assert_eq!(ledger.snapshot().claims().count(), before.claims().count());
    }

    let snapshot = ledger.snapshot();
    for tick in 0..=u64::from(data.len() as u8) {
        assert!(
            snapshot
                .load(resource, Tick::new(tick))
                .expect("known resource")
                <= 1
        );
    }
    let demand = DemandSet::new(
        vec![Demand {
            resource,
            units: NonZeroU32::MIN,
        }],
        &catalog,
        limits,
    )
    .expect("fixed demand is valid");
    let _ = snapshot.safe_intervals(
        OwnerId::new(5),
        &demand,
        interlock::Interval::finite(Tick::new(0), Tick::new(256)).expect("query interval"),
    );
});
