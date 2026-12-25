// Rust guideline compliant 2026-12-25
//! Immutable resource catalogs and canonical demand sets.

use alloc::collections::BTreeMap;
use alloc::vec::Vec;
use core::num::NonZeroU32;

use crate::{LimitKind, ModelError, ModelLimits, ResourceId};

/// A resource with a fixed positive capacity.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ResourceDefinition {
    /// Stable caller-supplied resource identity.
    pub id: ResourceId,
    /// Maximum aggregate owner load at any tick.
    pub capacity: NonZeroU32,
}

/// A validated, immutable mapping from resource IDs to capacities.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ResourceCatalog {
    resources: BTreeMap<ResourceId, ResourceDefinition>,
}

impl ResourceCatalog {
    /// Builds a catalog, rejecting duplicate IDs and configured size overflow.
    pub fn new(
        definitions: impl IntoIterator<Item = ResourceDefinition>,
        limits: ModelLimits,
    ) -> Result<Self, ModelError> {
        let mut resources = BTreeMap::new();
        for definition in definitions {
            if resources.contains_key(&definition.id) {
                return Err(ModelError::DuplicateResource(definition.id));
            }
            resources.insert(definition.id, definition);
            check_limit(
                LimitKind::Resources,
                limits.resources,
                resources.len() as u64,
            )?;
        }
        Ok(Self { resources })
    }

    /// Returns the definition for a resource ID.
    #[must_use]
    pub fn get(&self, id: ResourceId) -> Option<&ResourceDefinition> {
        self.resources.get(&id)
    }

    /// Returns resource definitions in ascending ID order.
    pub fn iter(&self) -> impl Iterator<Item = &ResourceDefinition> {
        self.resources.values()
    }

    /// Returns the number of resources in this catalog.
    #[must_use]
    pub fn len(&self) -> usize {
        self.resources.len()
    }

    /// Returns whether this catalog contains no resources.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.resources.is_empty()
    }
}

/// A positive unit demand on one resource.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Demand {
    /// Resource being claimed.
    pub resource: ResourceId,
    /// Positive capacity units requested.
    pub units: NonZeroU32,
}

/// A canonical demand set with at most one entry per resource.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct DemandSet {
    demands: Vec<Demand>,
}

impl DemandSet {
    /// Validates and canonicalizes demands against a resource catalog.
    pub fn new(
        mut demands: Vec<Demand>,
        catalog: &ResourceCatalog,
        limits: ModelLimits,
    ) -> Result<Self, ModelError> {
        check_limit(
            LimitKind::DemandsPerSet,
            limits.demands_per_set,
            demands.len() as u64,
        )?;
        demands.sort_unstable_by_key(|demand| demand.resource);
        for (index, demand) in demands.iter().enumerate() {
            if index > 0 && demands[index - 1].resource == demand.resource {
                return Err(ModelError::DuplicateDemand(demand.resource));
            }
            let Some(resource) = catalog.get(demand.resource) else {
                return Err(ModelError::UnknownResource(demand.resource));
            };
            if demand.units > resource.capacity {
                return Err(ModelError::UnitsExceedCapacity {
                    resource: demand.resource,
                    units: demand.units.get(),
                    capacity: resource.capacity.get(),
                });
            }
        }
        Ok(Self { demands })
    }

    /// Returns canonical demands ordered by resource ID.
    #[must_use]
    pub fn as_slice(&self) -> &[Demand] {
        &self.demands
    }

    /// Returns the demand for a resource, if present.
    #[must_use]
    pub fn get(&self, resource: ResourceId) -> Option<NonZeroU32> {
        self.demands
            .binary_search_by_key(&resource, |demand| demand.resource)
            .ok()
            .map(|index| self.demands[index].units)
    }

    /// Returns whether this demand set has no resources.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.demands.is_empty()
    }

    /// Returns the number of resource demands.
    #[must_use]
    pub fn len(&self) -> usize {
        self.demands.len()
    }

    /// Returns the per-resource maximum union of two validated demand sets.
    #[must_use]
    pub fn max_union(&self, other: &Self) -> Self {
        let mut result = Vec::new();
        let (mut left, mut right) = (0, 0);
        while left < self.len() || right < other.len() {
            match (self.demands.get(left), other.demands.get(right)) {
                (Some(a), Some(b)) if a.resource == b.resource => {
                    result.push(Demand {
                        resource: a.resource,
                        units: a.units.max(b.units),
                    });
                    left += 1;
                    right += 1;
                }
                (Some(a), Some(b)) if a.resource < b.resource => {
                    result.push(*a);
                    left += 1;
                }
                (Some(_), Some(b)) => {
                    result.push(*b);
                    right += 1;
                }
                (Some(a), None) => {
                    result.push(*a);
                    left += 1;
                }
                (None, Some(b)) => {
                    result.push(*b);
                    right += 1;
                }
                (None, None) => break,
            }
        }
        Self { demands: result }
    }
}

/// Returns a typed limit error when `actual` exceeds `limit`.
pub(crate) fn check_limit(kind: LimitKind, limit: u64, actual: u64) -> Result<(), ModelError> {
    if actual > limit {
        Err(ModelError::LimitExceeded {
            kind,
            limit,
            actual,
        })
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn definition(id: u64, capacity: u32) -> ResourceDefinition {
        ResourceDefinition {
            id: ResourceId::new(id),
            capacity: NonZeroU32::new(capacity).expect("test capacity is positive"),
        }
    }

    #[test]
    fn catalog_and_demand_sets_validate_and_canonicalize() {
        let limits = ModelLimits::default();
        assert_eq!(
            ResourceCatalog::new([definition(1, 1), definition(1, 2)], limits),
            Err(ModelError::DuplicateResource(ResourceId::new(1)))
        );
        let catalog = ResourceCatalog::new([definition(2, 3), definition(1, 2)], limits)
            .expect("unique resources");
        let demands = DemandSet::new(
            alloc::vec![
                Demand {
                    resource: ResourceId::new(2),
                    units: NonZeroU32::new(2).unwrap(),
                },
                Demand {
                    resource: ResourceId::new(1),
                    units: NonZeroU32::MIN,
                },
            ],
            &catalog,
            limits,
        )
        .expect("valid demands");
        assert_eq!(demands.as_slice()[0].resource, ResourceId::new(1));
        assert_eq!(
            DemandSet::new(
                alloc::vec![
                    Demand {
                        resource: ResourceId::new(1),
                        units: NonZeroU32::MIN,
                    },
                    Demand {
                        resource: ResourceId::new(1),
                        units: NonZeroU32::MIN,
                    },
                ],
                &catalog,
                limits,
            ),
            Err(ModelError::DuplicateDemand(ResourceId::new(1)))
        );
        assert_eq!(
            DemandSet::new(
                alloc::vec![Demand {
                    resource: ResourceId::new(1),
                    units: NonZeroU32::new(3).unwrap(),
                }],
                &catalog,
                limits,
            ),
            Err(ModelError::UnitsExceedCapacity {
                resource: ResourceId::new(1),
                units: 3,
                capacity: 2,
            })
        );
        let union = demands.max_union(
            &DemandSet::new(
                alloc::vec![Demand {
                    resource: ResourceId::new(2),
                    units: NonZeroU32::new(3).unwrap(),
                }],
                &catalog,
                limits,
            )
            .unwrap(),
        );
        assert_eq!(union.get(ResourceId::new(2)), NonZeroU32::new(3));
    }
}
