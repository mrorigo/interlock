//! Revisioned reservation ledger, immutable snapshots, and safe interval queries.

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::vec::Vec;
use core::cmp::Ordering;
use core::num::NonZeroU32;

use crate::resource::{Demand, DemandSet, ResourceCatalog, check_limit};
use crate::time::{DurationTicks, End, Interval, TimeError};
use crate::{
    ClaimId, DomainId, LimitKind, ModelError, ModelLimits, OwnerId, PlanId, ResourceId, Revision,
    Tick,
};

/// Identifies the immutable state against which a proposal was created.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct SnapshotToken {
    /// Coordination domain that issued the revision.
    pub domain: DomainId,
    /// Exact ledger revision.
    pub revision: Revision,
}

/// Describes the source of a reservation claim.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Provenance {
    /// A generic caller-created reservation.
    Standalone,
    /// A claim generated from a managed plan.
    Plan(PlanId),
    /// A modeled external block with no privileged behavior.
    ExternalBlock,
    /// An indefinite hold owned by the managed coordinator registry.
    ManagedHold,
}

/// A proposed reservation that has not yet received an authoritative claim ID.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NewClaim {
    /// Independently coordinated body or consumer.
    pub owner: OwnerId,
    /// Resource being occupied.
    pub resource: ResourceId,
    /// Positive capacity units claimed during the interval.
    pub units: NonZeroU32,
    /// Half-open logical occupancy interval.
    pub interval: Interval,
    /// Descriptive source of this claim.
    pub provenance: Provenance,
}

/// A committed reservation claim with a ledger-generated ID.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Claim {
    /// Monotonically allocated claim ID.
    pub id: ClaimId,
    /// Independently coordinated body or consumer.
    pub owner: OwnerId,
    /// Resource being occupied.
    pub resource: ResourceId,
    /// Positive capacity units claimed during the interval.
    pub units: NonZeroU32,
    /// Half-open logical occupancy interval.
    pub interval: Interval,
    /// Descriptive source of this claim.
    pub provenance: Provenance,
}

impl Claim {
    fn new(id: ClaimId, claim: NewClaim) -> Self {
        Self {
            id,
            owner: claim.owner,
            resource: claim.resource,
            units: claim.units,
            interval: claim.interval,
            provenance: claim.provenance,
        }
    }
}

/// An optimistic atomic change to a ledger.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Transaction {
    /// Exact base state required for commit.
    pub expected: SnapshotToken,
    /// Existing claim IDs to remove.
    pub remove: Vec<ClaimId>,
    /// New claims to validate and add.
    pub add: Vec<NewClaim>,
}

/// A deterministic witness for the first modeled capacity violation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Conflict {
    /// Smallest resource ID with a violation.
    pub resource: ResourceId,
    /// First violating elementary interval for that resource.
    pub interval: Interval,
    /// Configured resource capacity.
    pub capacity: NonZeroU32,
    /// Actual sum of per-owner maximum loads.
    pub load: u128,
    /// Positive owner contributions in ascending owner ID order.
    pub owners: Vec<OwnerLoad>,
}

/// One owner's positive contribution to a conflict witness.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct OwnerLoad {
    /// Owner identity.
    pub owner: OwnerId,
    /// Owner's maximum active units on the resource.
    pub units: NonZeroU32,
}

/// Receipt for one successful nonempty transaction.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CommitReceipt {
    /// Token before publication.
    pub previous: SnapshotToken,
    /// Token after publication.
    pub current: SnapshotToken,
    /// Removed claim IDs in ascending order.
    pub removed: Vec<ClaimId>,
    /// Canonically ordered new claims with authoritative IDs.
    pub added: Vec<Claim>,
}

/// A transaction failure. Every failure leaves the ledger unchanged.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CommitError {
    /// The transaction belongs to another coordination domain.
    WrongDomain {
        /// Ledger domain expected by the authority.
        expected: DomainId,
        /// Domain supplied by the transaction.
        actual: DomainId,
    },
    /// The transaction was based on an older or newer revision.
    StaleRevision {
        /// Current authority revision.
        current: Revision,
        /// Transaction's expected revision.
        expected: Revision,
    },
    /// No claims were removed or added.
    EmptyTransaction,
    /// A claim ID occurs more than once in removals.
    DuplicateRemoval(ClaimId),
    /// A requested claim ID is absent.
    UnknownClaim(ClaimId),
    /// A canonical addition failed model validation.
    InvalidClaim {
        /// Position in canonical addition order.
        index: usize,
        /// Validation failure.
        error: ModelError,
    },
    /// The resulting ledger would exceed a configured model limit.
    LimitExceeded(ModelError),
    /// Claim ID allocation would exceed `u64::MAX`.
    ClaimIdExhausted,
    /// The ledger revision cannot be incremented.
    RevisionExhausted,
    /// The tentative full ledger violates resource capacity.
    CapacityConflict(Conflict),
}

/// A safe-interval query failure, including deterministic boundary-budget exhaustion.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SafeIntervalError {
    /// The demand set or query model was invalid.
    Model(ModelError),
    /// The next distinct resource boundary would exceed the supplied limit.
    BudgetExceeded {
        /// Boundaries successfully examined before exhaustion.
        completed: u64,
    },
}

impl core::fmt::Display for CommitError {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::WrongDomain { expected, actual } => write!(
                formatter,
                "transaction domain {} does not match ledger domain {}",
                actual.get(),
                expected.get()
            ),
            Self::StaleRevision { current, expected } => write!(
                formatter,
                "transaction revision {} does not match current revision {}",
                expected.get(),
                current.get()
            ),
            Self::EmptyTransaction => formatter.write_str("transaction is empty"),
            Self::DuplicateRemoval(id) => {
                write!(formatter, "claim {} is removed more than once", id.get())
            }
            Self::UnknownClaim(id) => write!(formatter, "unknown claim {}", id.get()),
            Self::InvalidClaim { index, error } => {
                write!(formatter, "invalid canonical addition {index}: {error}")
            }
            Self::LimitExceeded(error) => write!(formatter, "ledger limit exceeded: {error}"),
            Self::ClaimIdExhausted => formatter.write_str("claim ID space exhausted"),
            Self::RevisionExhausted => formatter.write_str("ledger revision space exhausted"),
            Self::CapacityConflict(conflict) => write!(
                formatter,
                "resource {} load {} exceeds capacity {}",
                conflict.resource.get(),
                conflict.load,
                conflict.capacity.get()
            ),
        }
    }
}

#[cfg(feature = "std")]
impl std::error::Error for CommitError {}

impl core::fmt::Display for SafeIntervalError {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Model(error) => write!(formatter, "invalid safe-interval query: {error}"),
            Self::BudgetExceeded { completed } => write!(
                formatter,
                "safe-interval boundary budget exhausted after {completed} examinations"
            ),
        }
    }
}

#[cfg(feature = "std")]
impl std::error::Error for SafeIntervalError {}

/// A mutable, single-authority reservation ledger.
#[derive(Clone, Debug)]
pub struct Ledger {
    domain: DomainId,
    catalog: ResourceCatalog,
    revision: Revision,
    next_claim_id: Option<u64>,
    claims: BTreeMap<ClaimId, Claim>,
    by_resource: BTreeMap<ResourceId, BTreeSet<ClaimId>>,
    by_owner: BTreeMap<OwnerId, BTreeSet<ClaimId>>,
    limits: ModelLimits,
}

impl Ledger {
    /// Creates an empty ledger at revision zero.
    #[must_use]
    pub fn new(domain: DomainId, catalog: ResourceCatalog) -> Self {
        Self::with_limits(domain, catalog, ModelLimits::default())
    }

    /// Creates an empty ledger with explicit configured limits.
    #[must_use]
    pub fn with_limits(domain: DomainId, catalog: ResourceCatalog, limits: ModelLimits) -> Self {
        Self {
            domain,
            catalog,
            revision: Revision::new(0),
            next_claim_id: Some(1),
            claims: BTreeMap::new(),
            by_resource: BTreeMap::new(),
            by_owner: BTreeMap::new(),
            limits,
        }
    }

    /// Returns an immutable snapshot isolated from later commits.
    #[must_use]
    pub fn snapshot(&self) -> Snapshot {
        Snapshot {
            domain: self.domain,
            revision: self.revision,
            catalog: self.catalog.clone(),
            claims: self.claims.clone(),
            by_resource: self.by_resource.clone(),
            by_owner: self.by_owner.clone(),
            limits: self.limits,
        }
    }

    /// Applies a revision-checked transaction atomically.
    ///
    /// Additions are canonicalized before ID allocation. Capacity is checked
    /// against the complete tentative ledger, so removals and replacements have
    /// no intermediate observable state. Any error preserves all counters and
    /// claims.
    pub fn try_commit(&mut self, transaction: Transaction) -> Result<CommitReceipt, CommitError> {
        let current = SnapshotToken {
            domain: self.domain,
            revision: self.revision,
        };
        if transaction.expected.domain != self.domain {
            return Err(CommitError::WrongDomain {
                expected: self.domain,
                actual: transaction.expected.domain,
            });
        }
        if transaction.expected.revision != self.revision {
            return Err(CommitError::StaleRevision {
                current: self.revision,
                expected: transaction.expected.revision,
            });
        }
        if transaction.remove.is_empty() && transaction.add.is_empty() {
            return Err(CommitError::EmptyTransaction);
        }

        let mut removed = transaction.remove;
        removed.sort_unstable();
        for (index, id) in removed.iter().enumerate() {
            if index > 0 && removed[index - 1] == *id {
                return Err(CommitError::DuplicateRemoval(*id));
            }
            if !self.claims.contains_key(id) {
                return Err(CommitError::UnknownClaim(*id));
            }
        }

        let mut additions = transaction.add;
        additions.sort_by(canonical_new_claim_order);
        for (index, addition) in additions.iter().enumerate() {
            validate_claim(addition, &self.catalog)
                .map_err(|error| CommitError::InvalidClaim { index, error })?;
        }

        check_claim_limit(
            self.claims.len(),
            removed.len(),
            additions.len(),
            self.limits,
        )
        .map_err(CommitError::LimitExceeded)?;
        let allocation = if additions.is_empty() {
            None
        } else {
            let first_id = self.next_claim_id.ok_or(CommitError::ClaimIdExhausted)?;
            let last_id = u128::from(first_id) + additions.len() as u128 - 1;
            if last_id > u128::from(u64::MAX) {
                return Err(CommitError::ClaimIdExhausted);
            }
            Some((first_id, last_id))
        };
        let next_revision = self
            .revision
            .get()
            .checked_add(1)
            .map(Revision::new)
            .ok_or(CommitError::RevisionExhausted)?;

        let mut candidate = self.claims.clone();
        for id in &removed {
            candidate.remove(id);
        }
        let mut added = Vec::with_capacity(additions.len());
        let first_id = allocation.map(|(first_id, _)| first_id);
        for (offset, addition) in additions.into_iter().enumerate() {
            let id = ClaimId::new(first_id.unwrap_or(0) + offset as u64);
            let claim = Claim::new(id, addition);
            candidate.insert(id, claim);
            added.push(claim);
        }

        let affected: BTreeSet<_> = removed
            .iter()
            .filter_map(|id| self.claims.get(id).map(|claim| claim.resource))
            .chain(added.iter().map(|claim| claim.resource))
            .collect();
        let (candidate_by_resource, candidate_by_owner) = build_indices(&candidate);
        if let Some(conflict) =
            first_conflict(&candidate, &candidate_by_resource, &self.catalog, &affected)
        {
            return Err(CommitError::CapacityConflict(conflict));
        }

        self.claims = candidate;
        self.by_resource = candidate_by_resource;
        self.by_owner = candidate_by_owner;
        if let Some((_, last_id)) = allocation {
            self.next_claim_id = if last_id < u128::from(u64::MAX) {
                Some(last_id as u64 + 1)
            } else {
                None
            };
        }
        let previous = current;
        self.revision = next_revision;
        Ok(CommitReceipt {
            previous,
            current: SnapshotToken {
                domain: self.domain,
                revision: self.revision,
            },
            removed,
            added,
        })
    }

    /// Advances the shared revision for an atomic non-resource authority change.
    pub(crate) fn advance_revision(
        &mut self,
        expected: SnapshotToken,
    ) -> Result<CommitReceipt, CommitError> {
        let current = SnapshotToken {
            domain: self.domain,
            revision: self.revision,
        };
        if expected.domain != self.domain {
            return Err(CommitError::WrongDomain {
                expected: self.domain,
                actual: expected.domain,
            });
        }
        if expected.revision != self.revision {
            return Err(CommitError::StaleRevision {
                current: self.revision,
                expected: expected.revision,
            });
        }
        let next = self
            .revision
            .get()
            .checked_add(1)
            .map(Revision::new)
            .ok_or(CommitError::RevisionExhausted)?;
        self.revision = next;
        Ok(CommitReceipt {
            previous: current,
            current: SnapshotToken {
                domain: self.domain,
                revision: next,
            },
            removed: Vec::new(),
            added: Vec::new(),
        })
    }
}

/// An immutable, revisioned view of a reservation ledger.
#[derive(Clone, Debug)]
pub struct Snapshot {
    domain: DomainId,
    revision: Revision,
    catalog: ResourceCatalog,
    claims: BTreeMap<ClaimId, Claim>,
    by_resource: BTreeMap<ResourceId, BTreeSet<ClaimId>>,
    by_owner: BTreeMap<OwnerId, BTreeSet<ClaimId>>,
    limits: ModelLimits,
}

impl Snapshot {
    /// Returns the domain and revision represented by this snapshot.
    #[must_use]
    pub const fn token(&self) -> SnapshotToken {
        SnapshotToken {
            domain: self.domain,
            revision: self.revision,
        }
    }

    /// Returns the immutable resource catalog.
    #[must_use]
    pub const fn catalog(&self) -> &ResourceCatalog {
        &self.catalog
    }

    /// Returns a claim by exact ID.
    #[must_use]
    pub fn claim(&self, id: ClaimId) -> Option<&Claim> {
        self.claims.get(&id)
    }

    /// Returns claims on one resource in ascending claim ID order.
    #[must_use]
    pub fn claims_for_resource(&self, resource: ResourceId) -> Vec<&Claim> {
        self.by_resource
            .get(&resource)
            .into_iter()
            .flatten()
            .filter_map(|id| self.claims.get(id))
            .collect()
    }

    /// Returns claims for one owner in ascending claim ID order.
    #[must_use]
    pub fn claims_for_owner(&self, owner: OwnerId) -> Vec<&Claim> {
        self.by_owner
            .get(&owner)
            .into_iter()
            .flatten()
            .filter_map(|id| self.claims.get(id))
            .collect()
    }

    /// Returns all claims in ascending claim ID order.
    pub fn claims(&self) -> impl Iterator<Item = &Claim> {
        self.claims.values()
    }

    /// Returns each positive owner's maximum load on a resource at a tick.
    pub fn owner_loads(
        &self,
        resource: ResourceId,
        tick: Tick,
    ) -> Result<Vec<OwnerLoad>, ModelError> {
        if self.catalog.get(resource).is_none() {
            return Err(ModelError::UnknownResource(resource));
        }
        Ok(owner_loads_at(self.claims_for_resource(resource), tick))
    }

    /// Returns total load on a resource at a tick, summing owner maxima.
    pub fn load(&self, resource: ResourceId, tick: Tick) -> Result<u128, ModelError> {
        Ok(self
            .owner_loads(resource, tick)?
            .iter()
            .map(|load| u128::from(load.units.get()))
            .sum())
    }

    /// Returns maximal intervals where all demands are feasible for this owner.
    ///
    /// Existing same-owner claims remain and are combined by maximum. Returned
    /// spans are clipped to `query` and adjacent feasible spans are merged.
    pub fn safe_intervals(
        &self,
        owner: OwnerId,
        demands: &DemandSet,
        query: Interval,
    ) -> Result<Vec<Interval>, ModelError> {
        self.safe_intervals_with_boundary_budget(owner, demands, query, u64::MAX)
            .map(|(intervals, _)| intervals)
            .map_err(|error| match error {
                SafeIntervalError::Model(model) => model,
                SafeIntervalError::BudgetExceeded { .. } => ModelError::CountOverflow,
            })
    }

    /// Returns maximal safe intervals and the number of distinct boundaries examined.
    ///
    /// Each resource demand is counted independently. The query start and finite
    /// query end count once per resource, as do earlier boundaries used to
    /// initialize active owner loads. Cached callers should account zero work
    /// when reusing an existing result.
    pub fn safe_intervals_with_boundary_budget(
        &self,
        owner: OwnerId,
        demands: &DemandSet,
        query: Interval,
        boundary_limit: u64,
    ) -> Result<(Vec<Interval>, u64), SafeIntervalError> {
        for demand in demands.as_slice() {
            let Some(resource) = self.catalog.get(demand.resource) else {
                return Err(SafeIntervalError::Model(ModelError::UnknownResource(
                    demand.resource,
                )));
            };
            if demand.units > resource.capacity {
                return Err(SafeIntervalError::Model(ModelError::UnitsExceedCapacity {
                    resource: demand.resource,
                    units: demand.units.get(),
                    capacity: resource.capacity.get(),
                }));
            }
        }
        if demands.is_empty() {
            return Ok((alloc::vec![query], 0));
        }

        let mut result = alloc::vec![query];
        let mut completed = 0u64;
        for demand in demands.as_slice() {
            let capacity = self
                .catalog
                .get(demand.resource)
                .ok_or(SafeIntervalError::Model(ModelError::UnknownResource(
                    demand.resource,
                )))?
                .capacity;
            let remaining = boundary_limit - completed;
            let (resource_spans, examined) = self
                .safe_intervals_for_resource(owner, *demand, query, capacity, remaining)
                .map_err(|local_completed| SafeIntervalError::BudgetExceeded {
                    completed: completed + local_completed,
                })?;
            completed += examined;
            result = intersect_interval_lists(&result, &resource_spans);
            if result.is_empty() {
                break;
            }
        }
        Ok((result, completed))
    }

    /// Finds the earliest start whose fixed-duration occupancy ends by `upper`.
    pub fn earliest_feasible_start(
        &self,
        owner: OwnerId,
        demands: &DemandSet,
        duration: DurationTicks,
        lower: Tick,
        upper: Tick,
    ) -> Result<Option<Tick>, ModelError> {
        if lower >= upper {
            return Ok(None);
        }
        let query = Interval::finite(lower, upper).map_err(|_| ModelError::InvalidInterval)?;
        for safe in self.safe_intervals(owner, demands, query)? {
            let start = safe.start();
            let end = start
                .checked_add(duration)
                .map_err(|_| ModelError::ArithmeticOverflow)?;
            if end.get() <= upper.get() && end_within(safe.end(), end) {
                return Ok(Some(start));
            }
        }
        Ok(None)
    }

    /// Checks prospective additions/removals and returns the first capacity witness.
    pub fn conflict_with(
        &self,
        remove: &[ClaimId],
        add: &[NewClaim],
    ) -> Result<Option<Conflict>, CommitError> {
        let mut removals = remove.to_vec();
        removals.sort_unstable();
        for (index, id) in removals.iter().enumerate() {
            if index > 0 && removals[index - 1] == *id {
                return Err(CommitError::DuplicateRemoval(*id));
            }
            if !self.claims.contains_key(id) {
                return Err(CommitError::UnknownClaim(*id));
            }
        }
        let mut additions = add.to_vec();
        additions.sort_by(canonical_new_claim_order);
        for (index, claim) in additions.iter().enumerate() {
            validate_claim(claim, &self.catalog)
                .map_err(|error| CommitError::InvalidClaim { index, error })?;
        }
        check_claim_limit(
            self.claims.len(),
            removals.len(),
            additions.len(),
            self.limits,
        )
        .map_err(CommitError::LimitExceeded)?;
        let mut candidate = self.claims.clone();
        for id in &removals {
            candidate.remove(id);
        }
        let mut affected = BTreeSet::new();
        for id in &removals {
            if let Some(claim) = self.claims.get(id) {
                affected.insert(claim.resource);
            }
        }
        let mut next_id = u64::MAX;
        for addition in additions {
            affected.insert(addition.resource);
            while candidate.contains_key(&ClaimId::new(next_id)) {
                next_id = next_id
                    .checked_sub(1)
                    .ok_or(CommitError::ClaimIdExhausted)?;
            }
            let id = ClaimId::new(next_id);
            candidate.insert(id, Claim::new(id, addition));
            next_id = next_id.saturating_sub(1);
        }
        let (by_resource, _) = build_indices(&candidate);
        Ok(first_conflict(
            &candidate,
            &by_resource,
            &self.catalog,
            &affected,
        ))
    }

    /// Builds a validated private planning view without publishing a revision.
    ///
    /// Claim IDs in the overlay are synthetic and must never be committed. A
    /// coordinator uses this to plan against an owner's exact replacement set
    /// while preserving the authoritative source token.
    pub(crate) fn overlay(
        &self,
        remove: &[ClaimId],
        add: &[NewClaim],
    ) -> Result<Self, CommitError> {
        if let Some(conflict) = self.conflict_with(remove, add)? {
            return Err(CommitError::CapacityConflict(conflict));
        }
        let mut removals = remove.to_vec();
        removals.sort_unstable();
        let mut claims = self.claims.clone();
        for id in removals {
            claims.remove(&id);
        }
        let mut additions = add.to_vec();
        additions.sort_by(canonical_new_claim_order);
        let mut synthetic_id = u64::MAX;
        for addition in additions {
            while claims.contains_key(&ClaimId::new(synthetic_id)) {
                synthetic_id = synthetic_id
                    .checked_sub(1)
                    .ok_or(CommitError::ClaimIdExhausted)?;
            }
            claims.insert(
                ClaimId::new(synthetic_id),
                Claim::new(ClaimId::new(synthetic_id), addition),
            );
            synthetic_id = synthetic_id.saturating_sub(1);
        }
        let (by_resource, by_owner) = build_indices(&claims);
        Ok(Self {
            domain: self.domain,
            revision: self.revision,
            catalog: self.catalog.clone(),
            claims,
            by_resource,
            by_owner,
            limits: self.limits,
        })
    }

    fn safe_intervals_for_resource(
        &self,
        owner: OwnerId,
        demand: Demand,
        query: Interval,
        capacity: NonZeroU32,
        boundary_limit: u64,
    ) -> Result<(Vec<Interval>, u64), u64> {
        let claims = self.claims_for_resource(demand.resource);
        let query_start = query.start();
        let mut boundaries = BTreeSet::new();
        boundaries.insert(query_start);
        let mut active = BTreeMap::<OwnerId, BTreeMap<NonZeroU32, usize>>::new();
        let mut events = Vec::new();
        for claim in &claims {
            if !claim.interval.overlaps(query) {
                if claim.interval.start() < query_start {
                    boundaries.insert(claim.interval.start());
                }
                if let End::Finite(end) = claim.interval.end() {
                    if end < query_start {
                        boundaries.insert(end);
                    }
                }
                continue;
            }
            boundaries.insert(claim.interval.start());
            if claim.interval.contains_tick(query_start) {
                *active
                    .entry(claim.owner)
                    .or_default()
                    .entry(claim.units)
                    .or_default() += 1;
            } else if claim.interval.start() > query_start
                && tick_before_end(claim.interval.start(), query.end())
            {
                events.push(Event {
                    tick: claim.interval.start(),
                    owner: claim.owner,
                    units: claim.units,
                    start: true,
                });
            }
            if let End::Finite(end) = claim.interval.end() {
                if tick_before_end(end, query.end()) || query.end() == End::Finite(end) {
                    boundaries.insert(end);
                }
                if end > query_start && tick_before_end(end, query.end()) {
                    events.push(Event {
                        tick: end,
                        owner: claim.owner,
                        units: claim.units,
                        start: false,
                    });
                }
            }
        }
        if let End::Finite(end) = query.end() {
            boundaries.insert(end);
        }
        let mut completed = 0u64;
        for boundary in &boundaries {
            if completed == boundary_limit {
                return Err(completed);
            }
            completed += 1;
            if *boundary >= query_start {
                break;
            }
        }
        events.sort_unstable_by_key(|event| (event.tick, event.start, event.owner, event.units));
        let mut total_load = active_max_sum(&active);
        let mut safe = Vec::new();
        let mut cursor = query_start;
        let mut index = 0;
        while index < events.len() {
            let tick = events[index].tick;
            if completed == boundary_limit {
                return Err(completed);
            }
            completed += 1;
            if projected_load(&active, owner, demand.units, total_load)
                <= u128::from(capacity.get())
            {
                if let Ok(interval) = Interval::finite(cursor, tick) {
                    push_merged(&mut safe, interval);
                }
            }
            let mut end = index + 1;
            while end < events.len() && events[end].tick == tick {
                end += 1;
            }
            apply_event_group(&mut active, &events[index..end], &mut total_load);
            cursor = tick;
            index = end;
        }
        if let End::Finite(_) = query.end() {
            if completed == boundary_limit {
                return Err(completed);
            }
            completed += 1;
        }
        if projected_load(&active, owner, demand.units, total_load) <= u128::from(capacity.get()) {
            match query.end() {
                End::Finite(end) => {
                    if let Ok(interval) = Interval::finite(cursor, end) {
                        push_merged(&mut safe, interval);
                    }
                }
                End::Forever => push_merged(&mut safe, Interval::forever(cursor)),
            }
        }
        Ok((safe, completed))
    }
}

/// A ledger capacity violation or invalid transaction condition.
pub type LedgerError = CommitError;

fn validate_claim(claim: &NewClaim, catalog: &ResourceCatalog) -> Result<(), ModelError> {
    let Some(resource) = catalog.get(claim.resource) else {
        return Err(ModelError::UnknownResource(claim.resource));
    };
    if claim.units > resource.capacity {
        return Err(ModelError::UnitsExceedCapacity {
            resource: claim.resource,
            units: claim.units.get(),
            capacity: resource.capacity.get(),
        });
    }
    Ok(())
}

fn check_claim_limit(
    existing: usize,
    removals: usize,
    additions: usize,
    limits: ModelLimits,
) -> Result<(), ModelError> {
    let remaining = existing.saturating_sub(removals);
    let actual = remaining
        .checked_add(additions)
        .ok_or(ModelError::CountOverflow)?;
    check_limit(LimitKind::Claims, limits.claims, actual as u64)
}

fn canonical_new_claim_order(a: &NewClaim, b: &NewClaim) -> Ordering {
    (
        a.resource,
        a.interval.start(),
        a.interval.end(),
        a.owner,
        a.units,
        a.provenance,
    )
        .cmp(&(
            b.resource,
            b.interval.start(),
            b.interval.end(),
            b.owner,
            b.units,
            b.provenance,
        ))
}

fn build_indices(
    claims: &BTreeMap<ClaimId, Claim>,
) -> (
    BTreeMap<ResourceId, BTreeSet<ClaimId>>,
    BTreeMap<OwnerId, BTreeSet<ClaimId>>,
) {
    let mut by_resource = BTreeMap::<ResourceId, BTreeSet<ClaimId>>::new();
    let mut by_owner = BTreeMap::<OwnerId, BTreeSet<ClaimId>>::new();
    for claim in claims.values() {
        by_resource
            .entry(claim.resource)
            .or_default()
            .insert(claim.id);
        by_owner.entry(claim.owner).or_default().insert(claim.id);
    }
    (by_resource, by_owner)
}

fn first_conflict(
    claims: &BTreeMap<ClaimId, Claim>,
    by_resource: &BTreeMap<ResourceId, BTreeSet<ClaimId>>,
    catalog: &ResourceCatalog,
    affected: &BTreeSet<ResourceId>,
) -> Option<Conflict> {
    for resource_id in affected {
        let definition = catalog.get(*resource_id)?;
        let relevant: Vec<_> = by_resource
            .get(resource_id)
            .into_iter()
            .flatten()
            .filter_map(|id| claims.get(id).copied())
            .collect();
        if let Some(conflict) = sweep_conflict(&relevant, *resource_id, definition.capacity) {
            return Some(Conflict {
                resource: *resource_id,
                ..conflict
            });
        }
    }
    None
}

#[derive(Clone, Copy)]
struct Event {
    tick: Tick,
    owner: OwnerId,
    units: NonZeroU32,
    start: bool,
}

fn sweep_conflict(
    claims: &[Claim],
    resource: ResourceId,
    capacity: NonZeroU32,
) -> Option<Conflict> {
    let mut events = Vec::with_capacity(claims.len().saturating_mul(2));
    for claim in claims {
        events.push(Event {
            tick: claim.interval.start(),
            owner: claim.owner,
            units: claim.units,
            start: true,
        });
        if let End::Finite(tick) = claim.interval.end() {
            events.push(Event {
                tick,
                owner: claim.owner,
                units: claim.units,
                start: false,
            });
        }
    }
    events.sort_unstable_by_key(|event| (event.tick, event.start, event.owner, event.units));
    let mut active = BTreeMap::<OwnerId, BTreeMap<NonZeroU32, usize>>::new();
    let mut load = 0u128;
    let mut index = 0;
    while index < events.len() {
        let tick = events[index].tick;
        let mut end = index + 1;
        while end < events.len() && events[end].tick == tick {
            end += 1;
        }
        let mut touched = BTreeSet::new();
        for event in &events[index..end] {
            touched.insert(event.owner);
        }
        let old_max: BTreeMap<_, _> = touched
            .iter()
            .map(|owner| {
                (
                    *owner,
                    active
                        .get(owner)
                        .and_then(|units| units.keys().next_back())
                        .copied(),
                )
            })
            .collect();
        for event in &events[index..end] {
            if event.start {
                *active
                    .entry(event.owner)
                    .or_default()
                    .entry(event.units)
                    .or_default() += 1;
            } else if let Some(by_units) = active.get_mut(&event.owner) {
                if let Some(count) = by_units.get_mut(&event.units) {
                    *count -= 1;
                    if *count == 0 {
                        by_units.remove(&event.units);
                    }
                }
                if by_units.is_empty() {
                    active.remove(&event.owner);
                }
            }
        }
        for owner in touched {
            if let Some(old) = old_max.get(&owner).copied().flatten() {
                load -= u128::from(old.get());
            }
            if let Some(new) = active
                .get(&owner)
                .and_then(|units| units.keys().next_back())
            {
                load += u128::from(new.get());
            }
        }
        let next_tick = events.get(end).map(|event| event.tick);
        let violation_end = next_tick
            .map(End::Finite)
            .or_else(|| (!active.is_empty()).then_some(End::Forever));
        if load > u128::from(capacity.get()) {
            if let Some(end) = violation_end {
                let owners = active
                    .iter()
                    .filter_map(|(owner, units)| {
                        units.keys().next_back().map(|units| OwnerLoad {
                            owner: *owner,
                            units: *units,
                        })
                    })
                    .collect();
                return Interval::new(tick, end).ok().map(|interval| Conflict {
                    resource,
                    interval,
                    capacity,
                    load,
                    owners,
                });
            }
        }
        index = end;
    }
    None
}

fn owner_loads_at<'a>(claims: impl IntoIterator<Item = &'a Claim>, tick: Tick) -> Vec<OwnerLoad> {
    let mut loads = BTreeMap::<OwnerId, NonZeroU32>::new();
    for claim in claims {
        if claim.interval.contains_tick(tick) {
            loads
                .entry(claim.owner)
                .and_modify(|units| *units = (*units).max(claim.units))
                .or_insert(claim.units);
        }
    }
    loads
        .into_iter()
        .map(|(owner, units)| OwnerLoad { owner, units })
        .collect()
}

fn tick_before_end(tick: Tick, end: End) -> bool {
    match end {
        End::Finite(finish) => tick < finish,
        End::Forever => true,
    }
}

fn active_max_sum(active: &BTreeMap<OwnerId, BTreeMap<NonZeroU32, usize>>) -> u128 {
    active
        .values()
        .filter_map(|units| units.keys().next_back())
        .map(|units| u128::from(units.get()))
        .sum()
}

fn projected_load(
    active: &BTreeMap<OwnerId, BTreeMap<NonZeroU32, usize>>,
    owner: OwnerId,
    demand: NonZeroU32,
    total_load: u128,
) -> u128 {
    let existing = active
        .get(&owner)
        .and_then(|units| units.keys().next_back())
        .map_or(0, |units| u128::from(units.get()));
    total_load - existing + existing.max(u128::from(demand.get()))
}

fn apply_event_group(
    active: &mut BTreeMap<OwnerId, BTreeMap<NonZeroU32, usize>>,
    events: &[Event],
    total_load: &mut u128,
) {
    let touched: BTreeSet<_> = events.iter().map(|event| event.owner).collect();
    let previous: BTreeMap<_, _> = touched
        .iter()
        .map(|owner| {
            (
                *owner,
                active
                    .get(owner)
                    .and_then(|units| units.keys().next_back())
                    .copied(),
            )
        })
        .collect();
    for event in events {
        if event.start {
            *active
                .entry(event.owner)
                .or_default()
                .entry(event.units)
                .or_default() += 1;
        } else if let Some(by_units) = active.get_mut(&event.owner) {
            if let Some(count) = by_units.get_mut(&event.units) {
                *count -= 1;
                if *count == 0 {
                    by_units.remove(&event.units);
                }
            }
            if by_units.is_empty() {
                active.remove(&event.owner);
            }
        }
    }
    for owner in touched {
        if let Some(old) = previous.get(&owner).copied().flatten() {
            *total_load -= u128::from(old.get());
        }
        if let Some(new) = active
            .get(&owner)
            .and_then(|units| units.keys().next_back())
        {
            *total_load += u128::from(new.get());
        }
    }
}

fn push_merged(intervals: &mut Vec<Interval>, next: Interval) {
    if let Some(last) = intervals.last_mut() {
        if last.end() == End::Finite(next.start()) {
            *last = Interval::new(last.start(), next.end()).unwrap_or(*last);
            return;
        }
    }
    intervals.push(next);
}

fn intersect_interval_lists(left: &[Interval], right: &[Interval]) -> Vec<Interval> {
    let mut result = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i < left.len() && j < right.len() {
        if let Some(intersection) = left[i].intersection(right[j]) {
            push_merged(&mut result, intersection);
        }
        if left[i].end() < right[j].end() {
            i += 1;
        } else {
            j += 1;
        }
    }
    result
}

fn end_within(end: End, candidate: Tick) -> bool {
    match end {
        End::Finite(bound) => candidate <= bound,
        End::Forever => true,
    }
}

#[cfg(test)]
fn reference_conflict(
    claims: &[Claim],
    resource: ResourceId,
    capacity: NonZeroU32,
) -> Option<Conflict> {
    let mut boundaries: Vec<_> = claims.iter().map(|claim| claim.interval.start()).collect();
    boundaries.extend(
        claims
            .iter()
            .filter_map(|claim| match claim.interval.end() {
                End::Finite(end) => Some(end),
                End::Forever => None,
            }),
    );
    boundaries.sort_unstable();
    boundaries.dedup();
    for (index, start) in boundaries.iter().copied().enumerate() {
        let end = boundaries
            .get(index + 1)
            .copied()
            .map(End::Finite)
            .or_else(|| {
                claims
                    .iter()
                    .any(|claim| claim.interval.contains_tick(start))
                    .then_some(End::Forever)
            });
        let Some(end) = end else { continue };
        let mut contributions = BTreeMap::<OwnerId, NonZeroU32>::new();
        for claim in claims {
            if claim.interval.contains_tick(start) {
                contributions
                    .entry(claim.owner)
                    .and_modify(|units| *units = (*units).max(claim.units))
                    .or_insert(claim.units);
            }
        }
        let owners: Vec<_> = contributions
            .into_iter()
            .map(|(owner, units)| OwnerLoad { owner, units })
            .collect();
        let load = owners
            .iter()
            .map(|owner| u128::from(owner.units.get()))
            .sum::<u128>();
        if load > u128::from(capacity.get()) {
            if let Ok(interval) = Interval::new(start, end) {
                return Some(Conflict {
                    resource,
                    interval,
                    capacity,
                    load,
                    owners,
                });
            }
        }
    }
    None
}

impl From<TimeError> for ModelError {
    fn from(error: TimeError) -> Self {
        match error {
            TimeError::InvalidInterval => Self::InvalidInterval,
            TimeError::ZeroDuration => Self::ZeroDuration,
            TimeError::Overflow => Self::ArithmeticOverflow,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ResourceDefinition;
    use alloc::vec;

    fn resource(id: u64, capacity: u32) -> ResourceDefinition {
        ResourceDefinition {
            id: ResourceId::new(id),
            capacity: NonZeroU32::new(capacity).expect("test capacity is positive"),
        }
    }

    fn catalog(definitions: &[(u64, u32)]) -> ResourceCatalog {
        ResourceCatalog::new(
            definitions
                .iter()
                .map(|(id, capacity)| resource(*id, *capacity)),
            ModelLimits::default(),
        )
        .expect("test catalog is valid")
    }

    fn claim(owner: u64, resource: u64, units: u32, start: u64, end: End) -> NewClaim {
        NewClaim {
            owner: OwnerId::new(owner),
            resource: ResourceId::new(resource),
            units: NonZeroU32::new(units).expect("test demand is positive"),
            interval: Interval::new(Tick::new(start), end).expect("test interval is valid"),
            provenance: Provenance::Standalone,
        }
    }

    fn commit(ledger: &mut Ledger, add: Vec<NewClaim>, remove: Vec<ClaimId>) -> CommitReceipt {
        ledger
            .try_commit(Transaction {
                expected: ledger.snapshot().token(),
                remove,
                add,
            })
            .expect("test transaction should commit")
    }

    fn safe_demand(catalog: &ResourceCatalog, demands: Vec<Demand>) -> DemandSet {
        DemandSet::new(demands, catalog, ModelLimits::default()).expect("test demand is valid")
    }

    #[test]
    fn l01_adjacency_and_half_open_boundary() {
        let mut ledger = Ledger::new(DomainId::new(1), catalog(&[(10, 1)]));
        let receipt = commit(
            &mut ledger,
            vec![
                claim(1, 10, 1, 0, End::Finite(Tick::new(5))),
                claim(2, 10, 1, 5, End::Finite(Tick::new(10))),
            ],
            vec![],
        );
        assert_eq!(receipt.current.revision, Revision::new(1));
        let snapshot = ledger.snapshot();
        assert_eq!(snapshot.load(ResourceId::new(10), Tick::new(4)), Ok(1));
        assert_eq!(snapshot.load(ResourceId::new(10), Tick::new(5)), Ok(1));
        assert_eq!(snapshot.load(ResourceId::new(10), Tick::new(10)), Ok(0));
        let conflict = ledger
            .try_commit(Transaction {
                expected: snapshot.token(),
                remove: vec![],
                add: vec![claim(3, 10, 1, 4, End::Finite(Tick::new(6)))],
            })
            .expect_err("overlapping third owner must conflict");
        assert!(matches!(
            conflict,
            CommitError::CapacityConflict(Conflict {
                interval,
                load: 2,
                ..
            }) if interval == Interval::finite(Tick::new(4), Tick::new(5)).unwrap()
        ));
    }

    #[test]
    fn l02_owner_max_and_failed_id_rollback() {
        let mut ledger = Ledger::new(DomainId::new(2), catalog(&[(10, 3)]));
        let receipt = commit(
            &mut ledger,
            vec![
                claim(1, 10, 2, 0, End::Finite(Tick::new(10))),
                claim(1, 10, 3, 2, End::Finite(Tick::new(8))),
                claim(2, 10, 1, 8, End::Finite(Tick::new(12))),
            ],
            vec![],
        );
        let snapshot = ledger.snapshot();
        for (tick, expected) in [(1, 2), (2, 3), (7, 3), (8, 3), (9, 3), (10, 1), (12, 0)] {
            assert_eq!(
                snapshot.load(ResourceId::new(10), Tick::new(tick)),
                Ok(expected)
            );
        }
        let failed = ledger.try_commit(Transaction {
            expected: snapshot.token(),
            remove: vec![],
            add: vec![claim(3, 10, 1, 1, End::Finite(Tick::new(9)))],
        });
        let Err(CommitError::CapacityConflict(conflict)) = failed else {
            panic!("expected capacity conflict");
        };
        assert_eq!(
            conflict.interval,
            Interval::finite(Tick::new(2), Tick::new(8)).unwrap()
        );
        assert_eq!(conflict.load, 4);
        assert_eq!(
            conflict
                .owners
                .iter()
                .map(|item| item.owner.get())
                .collect::<Vec<_>>(),
            vec![1, 3]
        );
        assert_eq!(ledger.snapshot().token(), snapshot.token());

        let retry = ledger.try_commit(Transaction {
            expected: snapshot.token(),
            remove: vec![receipt.added[1].id],
            add: vec![claim(3, 10, 1, 1, End::Finite(Tick::new(9)))],
        });
        assert!(
            matches!(retry, Err(CommitError::CapacityConflict(Conflict { interval, load: 4, .. })) if interval == Interval::finite(Tick::new(8), Tick::new(9)).unwrap())
        );
        assert_eq!(
            ledger.snapshot().claim(receipt.added[1].id),
            Some(&receipt.added[1])
        );
    }

    #[test]
    fn l03_atomic_replacement_and_stale_revision() {
        let mut ledger = Ledger::new(DomainId::new(3), catalog(&[(10, 1)]));
        let first = commit(
            &mut ledger,
            vec![claim(1, 10, 1, 0, End::Finite(Tick::new(10)))],
            vec![],
        );
        assert_eq!(first.added[0].id, ClaimId::new(1));
        let second = commit(
            &mut ledger,
            vec![claim(2, 10, 1, 0, End::Finite(Tick::new(10)))],
            vec![first.added[0].id],
        );
        assert_eq!(second.added[0].id, ClaimId::new(2));
        assert_eq!(second.current.revision, Revision::new(2));
        let stale = ledger.try_commit(Transaction {
            expected: first.current,
            remove: vec![],
            add: vec![claim(3, 10, 1, 10, End::Finite(Tick::new(20)))],
        });
        assert!(matches!(stale, Err(CommitError::StaleRevision { .. })));
        let bad = ledger.try_commit(Transaction {
            expected: second.current,
            remove: vec![second.added[0].id],
            add: vec![
                claim(1, 10, 1, 0, End::Finite(Tick::new(10))),
                claim(3, 10, 1, 9, End::Finite(Tick::new(20))),
            ],
        });
        assert!(matches!(bad, Err(CommitError::CapacityConflict(_))));
        assert_eq!(
            ledger.snapshot().claim(second.added[0].id),
            Some(&second.added[0])
        );
        let valid = commit(
            &mut ledger,
            vec![claim(1, 10, 1, 0, End::Finite(Tick::new(10)))],
            vec![second.added[0].id],
        );
        assert_eq!(valid.added[0].id, ClaimId::new(3));
    }

    #[test]
    fn l04_forever_safe_intervals_and_max_tick() {
        let resources = catalog(&[(10, 1), (20, 1)]);
        let mut ledger = Ledger::new(DomainId::new(4), resources.clone());
        commit(&mut ledger, vec![claim(1, 10, 1, 5, End::Forever)], vec![]);
        commit(
            &mut ledger,
            vec![claim(2, 10, 1, 0, End::Finite(Tick::new(5)))],
            vec![],
        );
        assert!(matches!(
            ledger.try_commit(Transaction {
                expected: ledger.snapshot().token(),
                remove: vec![],
                add: vec![claim(3, 10, 1, 5, End::Finite(Tick::new(6)))],
            }),
            Err(CommitError::CapacityConflict(_))
        ));
        let demand = safe_demand(
            &resources,
            vec![Demand {
                resource: ResourceId::new(10),
                units: NonZeroU32::MIN,
            }],
        );
        let safe = ledger
            .snapshot()
            .safe_intervals(OwnerId::new(2), &demand, Interval::forever(Tick::new(0)))
            .expect("valid query");
        assert_eq!(
            safe,
            vec![Interval::finite(Tick::new(0), Tick::new(5)).unwrap()]
        );
        assert_eq!(
            ledger
                .snapshot()
                .load(ResourceId::new(10), Tick::new(u64::MAX)),
            Ok(1)
        );
        commit(
            &mut ledger,
            vec![claim(3, 20, 1, u64::MAX, End::Forever)],
            vec![],
        );
        assert_eq!(
            ledger
                .snapshot()
                .load(ResourceId::new(20), Tick::new(u64::MAX)),
            Ok(1)
        );
        let free_forever = safe_demand(
            &resources,
            vec![Demand {
                resource: ResourceId::new(20),
                units: NonZeroU32::MIN,
            }],
        );
        assert_eq!(
            ledger
                .snapshot()
                .safe_intervals(
                    OwnerId::new(4),
                    &free_forever,
                    Interval::forever(Tick::new(0)),
                )
                .unwrap(),
            vec![Interval::finite(Tick::new(0), Tick::new(u64::MAX)).unwrap()]
        );
        assert!(Interval::new(Tick::new(u64::MAX), End::Forever).is_ok());
        assert_eq!(
            Interval::finite(Tick::new(u64::MAX), Tick::new(u64::MAX)),
            Err(TimeError::InvalidInterval)
        );
        assert!(Interval::forever(Tick::new(u64::MAX)).contains_tick(Tick::new(u64::MAX)));
        let duration = DurationTicks::new(1).expect("positive duration");
        assert_eq!(
            Tick::new(u64::MAX).checked_add(duration),
            Err(TimeError::Overflow)
        );
    }

    #[test]
    fn l05_intersections_and_same_owner_projection() {
        let resources = catalog(&[(10, 2), (20, 1)]);
        let mut ledger = Ledger::new(DomainId::new(5), resources.clone());
        commit(
            &mut ledger,
            vec![
                claim(1, 10, 2, 2, End::Finite(Tick::new(5))),
                claim(2, 10, 1, 5, End::Finite(Tick::new(7))),
                claim(3, 20, 1, 4, End::Finite(Tick::new(6))),
            ],
            vec![],
        );
        let snapshot = ledger.snapshot();
        let both = safe_demand(
            &resources,
            vec![
                Demand {
                    resource: ResourceId::new(10),
                    units: NonZeroU32::MIN,
                },
                Demand {
                    resource: ResourceId::new(20),
                    units: NonZeroU32::MIN,
                },
            ],
        );
        let query = Interval::finite(Tick::new(0), Tick::new(10)).unwrap();
        let windows = snapshot
            .safe_intervals(OwnerId::new(4), &both, query)
            .unwrap();
        assert_eq!(
            windows,
            vec![
                Interval::finite(Tick::new(0), Tick::new(2)).unwrap(),
                Interval::finite(Tick::new(6), Tick::new(10)).unwrap(),
            ]
        );
        let two = DurationTicks::new(2).unwrap();
        let three = DurationTicks::new(3).unwrap();
        let five = DurationTicks::new(5).unwrap();
        assert_eq!(
            snapshot
                .earliest_feasible_start(OwnerId::new(4), &both, two, Tick::new(0), Tick::new(10))
                .unwrap(),
            Some(Tick::new(0))
        );
        assert_eq!(
            snapshot
                .earliest_feasible_start(OwnerId::new(4), &both, three, Tick::new(0), Tick::new(10))
                .unwrap(),
            Some(Tick::new(6))
        );
        assert_eq!(
            snapshot
                .earliest_feasible_start(OwnerId::new(4), &both, five, Tick::new(0), Tick::new(10))
                .unwrap(),
            None
        );

        let own = safe_demand(
            &resources,
            vec![Demand {
                resource: ResourceId::new(10),
                units: NonZeroU32::new(2).unwrap(),
            }],
        );
        assert_eq!(
            snapshot
                .safe_intervals(OwnerId::new(1), &own, query)
                .unwrap(),
            vec![
                Interval::finite(Tick::new(0), Tick::new(5)).unwrap(),
                Interval::finite(Tick::new(7), Tick::new(10)).unwrap(),
            ]
        );
        assert_eq!(
            snapshot
                .safe_intervals(OwnerId::new(4), &DemandSet::default(), query)
                .unwrap(),
            vec![query]
        );
    }

    #[test]
    fn l06_conflict_order_uses_resource_before_time() {
        let mut ledger = Ledger::new(DomainId::new(6), catalog(&[(10, 1), (20, 1)]));
        commit(
            &mut ledger,
            vec![
                claim(1, 10, 1, 3, End::Finite(Tick::new(9))),
                claim(1, 20, 1, 0, End::Finite(Tick::new(9))),
            ],
            vec![],
        );
        let result = ledger.try_commit(Transaction {
            expected: ledger.snapshot().token(),
            remove: vec![],
            add: vec![
                claim(2, 10, 1, 4, End::Finite(Tick::new(6))),
                claim(2, 20, 1, 0, End::Finite(Tick::new(1))),
            ],
        });
        let Err(CommitError::CapacityConflict(conflict)) = result else {
            panic!("expected conflict");
        };
        assert_eq!(conflict.resource, ResourceId::new(10));
        assert_eq!(
            conflict.interval,
            Interval::finite(Tick::new(4), Tick::new(6)).unwrap()
        );
    }

    #[test]
    fn l07_snapshots_and_invalid_operations_do_not_mutate() {
        let mut ledger = Ledger::new(DomainId::new(7), catalog(&[(10, 1)]));
        let old = ledger.snapshot();
        let first = commit(&mut ledger, vec![claim(1, 10, 1, 0, End::Forever)], vec![]);
        assert_eq!(old.load(ResourceId::new(10), Tick::new(0)), Ok(0));
        let before = ledger.snapshot();
        let bad = [
            ledger.try_commit(Transaction {
                expected: SnapshotToken {
                    domain: DomainId::new(99),
                    revision: before.token().revision,
                },
                remove: vec![],
                add: vec![claim(2, 10, 1, 0, End::Finite(Tick::new(1)))],
            }),
            ledger.try_commit(Transaction {
                expected: before.token(),
                remove: vec![first.added[0].id, first.added[0].id],
                add: vec![],
            }),
            ledger.try_commit(Transaction {
                expected: before.token(),
                remove: vec![ClaimId::new(77)],
                add: vec![],
            }),
            ledger.try_commit(Transaction {
                expected: before.token(),
                remove: vec![],
                add: vec![claim(2, 99, 1, 0, End::Finite(Tick::new(1)))],
            }),
            ledger.try_commit(Transaction {
                expected: before.token(),
                remove: vec![],
                add: vec![claim(2, 10, 2, 0, End::Finite(Tick::new(1)))],
            }),
            ledger.try_commit(Transaction {
                expected: before.token(),
                remove: vec![],
                add: vec![],
            }),
        ];
        assert!(matches!(bad[0], Err(CommitError::WrongDomain { .. })));
        assert!(matches!(bad[1], Err(CommitError::DuplicateRemoval(_))));
        assert!(matches!(bad[2], Err(CommitError::UnknownClaim(_))));
        assert!(matches!(bad[3], Err(CommitError::InvalidClaim { .. })));
        assert!(matches!(bad[4], Err(CommitError::InvalidClaim { .. })));
        assert!(matches!(bad[5], Err(CommitError::EmptyTransaction)));
        assert_eq!(ledger.snapshot().token(), before.token());
        assert_eq!(ledger.snapshot().claims().count(), 1);
        let valid = ledger.try_commit(Transaction {
            expected: before.token(),
            remove: vec![first.added[0].id],
            add: vec![claim(2, 10, 1, 0, End::Forever)],
        });
        assert_eq!(valid.unwrap().added[0].id, ClaimId::new(2));
    }

    #[test]
    fn l08_catalog_and_addition_permutations_are_canonical() {
        let definitions_a = catalog(&[(20, 2), (10, 3)]);
        let definitions_b = catalog(&[(10, 3), (20, 2)]);
        let claims = vec![
            claim(9, 20, 1, 3, End::Forever),
            claim(2, 10, 2, 0, End::Finite(Tick::new(8))),
            claim(1, 10, 1, 0, End::Finite(Tick::new(8))),
            claim(9, 20, 1, 3, End::Forever),
        ];
        let mut a = Ledger::new(DomainId::new(8), definitions_a);
        let mut b = Ledger::new(DomainId::new(8), definitions_b);
        let receipt_a = commit(&mut a, claims.clone(), vec![]);
        let mut reversed = claims;
        reversed.reverse();
        let receipt_b = commit(&mut b, reversed, vec![]);
        assert_eq!(receipt_a, receipt_b);
        assert_eq!(receipt_a.added[0].id, ClaimId::new(1));
        assert_eq!(receipt_a.added[3].id, ClaimId::new(4));
    }

    #[test]
    fn optimized_sweep_matches_independent_reference() {
        let capacity = NonZeroU32::new(3).unwrap();
        let resource = ResourceId::new(10);
        let mut state = 0x5eed_u64;
        for case in 0..5_000_u64 {
            let count = (next_random(&mut state) % 12) as usize;
            let mut claims = Vec::new();
            for id in 0..count {
                let start = next_random(&mut state) % 12;
                let finish = start + 1 + next_random(&mut state) % 8;
                let owner = next_random(&mut state) % 5;
                let units = 1 + (next_random(&mut state) % 4) as u32;
                let end = if next_random(&mut state) % 4 == 0 {
                    End::Forever
                } else {
                    End::Finite(Tick::new(finish))
                };
                let new = claim(owner, resource.get(), units, start, end);
                claims.push(Claim::new(ClaimId::new(id as u64 + 1), new));
            }
            let fast = sweep_conflict(&claims, resource, capacity);
            let reference = reference_conflict(&claims, resource, capacity);
            assert_eq!(fast, reference, "generated case {case}");
        }
    }

    #[test]
    fn safe_intervals_match_direct_tick_reference() {
        let mut state = 0x1ced_cafe_u64;
        for case in 0..400_u64 {
            let capacity_a = 1 + (next_random(&mut state) % 3) as u32;
            let capacity_b = 1 + (next_random(&mut state) % 3) as u32;
            let resources = catalog(&[(10, capacity_a), (20, capacity_b)]);
            let mut ledger = Ledger::new(DomainId::new(case), resources.clone());
            let mut additions = Vec::new();
            for _ in 0..(next_random(&mut state) % 18) {
                let resource_id = if next_random(&mut state) % 2 == 0 {
                    10
                } else {
                    20
                };
                let capacity = if resource_id == 10 {
                    capacity_a
                } else {
                    capacity_b
                };
                let start = next_random(&mut state) % 16;
                let end = start + 1 + next_random(&mut state) % (16 - start).max(1);
                let units = 1 + (next_random(&mut state) % u64::from(capacity)) as u32;
                additions.push(claim(
                    next_random(&mut state) % 4,
                    resource_id,
                    units,
                    start,
                    End::Finite(Tick::new(end)),
                ));
            }
            if !additions.is_empty() {
                let result = ledger.try_commit(Transaction {
                    expected: ledger.snapshot().token(),
                    remove: vec![],
                    add: additions,
                });
                if matches!(result, Err(CommitError::CapacityConflict(_))) {
                    continue;
                }
                assert!(result.is_ok());
            }
            let snapshot = ledger.snapshot();
            let demand_a = 1 + (next_random(&mut state) % u64::from(capacity_a)) as u32;
            let demand_b = 1 + (next_random(&mut state) % u64::from(capacity_b)) as u32;
            let demand_set = safe_demand(
                &resources,
                vec![
                    Demand {
                        resource: ResourceId::new(10),
                        units: NonZeroU32::new(demand_a).unwrap(),
                    },
                    Demand {
                        resource: ResourceId::new(20),
                        units: NonZeroU32::new(demand_b).unwrap(),
                    },
                ],
            );
            let owner = OwnerId::new(next_random(&mut state) % 4);
            let query = Interval::finite(Tick::new(0), Tick::new(16)).unwrap();
            let actual = snapshot.safe_intervals(owner, &demand_set, query).unwrap();
            for tick in 0..16 {
                let expected = [
                    (
                        ResourceId::new(10),
                        NonZeroU32::new(demand_a).unwrap(),
                        capacity_a,
                    ),
                    (
                        ResourceId::new(20),
                        NonZeroU32::new(demand_b).unwrap(),
                        capacity_b,
                    ),
                ]
                .into_iter()
                .all(|(resource_id, demand, capacity)| {
                    let mut by_owner = BTreeMap::<OwnerId, u32>::new();
                    for claim in snapshot.claims_for_resource(resource_id) {
                        if claim.interval.contains_tick(Tick::new(tick)) {
                            by_owner
                                .entry(claim.owner)
                                .and_modify(|units| *units = (*units).max(claim.units.get()))
                                .or_insert(claim.units.get());
                        }
                    }
                    let owner_load = by_owner.get(&owner).copied().unwrap_or(0);
                    let other_load = by_owner
                        .iter()
                        .filter(|(candidate, _)| **candidate != owner)
                        .map(|(_, units)| u128::from(*units))
                        .sum::<u128>();
                    other_load + u128::from(owner_load.max(demand.get())) <= u128::from(capacity)
                });
                let observed = actual
                    .iter()
                    .any(|interval| interval.contains_tick(Tick::new(tick)));
                assert_eq!(observed, expected, "case {case}, tick {tick}");
            }
        }
    }

    #[test]
    fn exhausted_counters_and_limits_are_atomic() {
        let mut ledger = Ledger::new(DomainId::new(9), catalog(&[(10, 1)]));
        ledger.next_claim_id = Some(u64::MAX);
        let expected = ledger.snapshot().token();
        let too_many = ledger.try_commit(Transaction {
            expected,
            remove: vec![],
            add: vec![
                claim(1, 10, 1, 0, End::Finite(Tick::new(1))),
                claim(2, 10, 1, 1, End::Finite(Tick::new(2))),
            ],
        });
        assert!(matches!(too_many, Err(CommitError::ClaimIdExhausted)));
        assert_eq!(ledger.snapshot().token(), expected);
        assert_eq!(ledger.next_claim_id, Some(u64::MAX));

        let max_receipt = ledger
            .try_commit(Transaction {
                expected,
                remove: vec![],
                add: vec![claim(1, 10, 1, 0, End::Finite(Tick::new(1)))],
            })
            .expect("last claim ID is usable");
        assert_eq!(max_receipt.added[0].id, ClaimId::new(u64::MAX));
        assert_eq!(ledger.next_claim_id, None);
        let removal = ledger
            .try_commit(Transaction {
                expected: max_receipt.current,
                remove: vec![ClaimId::new(u64::MAX)],
                add: vec![],
            })
            .expect("removal does not need a claim ID");
        assert_eq!(removal.current.revision, Revision::new(2));

        let mut revision_exhausted = Ledger::new(DomainId::new(10), catalog(&[(10, 1)]));
        revision_exhausted.revision = Revision::new(u64::MAX);
        let snapshot = revision_exhausted.snapshot();
        assert!(matches!(
            revision_exhausted.try_commit(Transaction {
                expected: snapshot.token(),
                remove: vec![],
                add: vec![claim(1, 10, 1, 0, End::Forever)],
            }),
            Err(CommitError::RevisionExhausted)
        ));
        assert_eq!(revision_exhausted.snapshot().claims().count(), 0);
        assert_eq!(revision_exhausted.next_claim_id, Some(1));

        let limits = ModelLimits {
            claims: 0,
            ..ModelLimits::default()
        };
        let mut limited = Ledger::with_limits(DomainId::new(11), catalog(&[(10, 1)]), limits);
        assert!(matches!(
            limited.try_commit(Transaction {
                expected: limited.snapshot().token(),
                remove: vec![],
                add: vec![claim(1, 10, 1, 0, End::Forever)],
            }),
            Err(CommitError::LimitExceeded(ModelError::LimitExceeded {
                kind: LimitKind::Claims,
                ..
            }))
        ));
        assert_eq!(limited.snapshot().token().revision, Revision::new(0));
        assert_eq!(limited.next_claim_id, Some(1));
    }

    #[test]
    fn sparse_tick_gaps_are_processed_as_boundaries() {
        let resources = catalog(&[(10, 1)]);
        let mut ledger = Ledger::new(DomainId::new(12), resources.clone());
        let distant = 1_000_000_000_000;
        commit(
            &mut ledger,
            vec![claim(1, 10, 1, 0, End::Finite(Tick::new(distant)))],
            vec![],
        );
        let demand = safe_demand(
            &resources,
            vec![Demand {
                resource: ResourceId::new(10),
                units: NonZeroU32::MIN,
            }],
        );
        let upper = Tick::new(distant + 3);
        let intervals = ledger
            .snapshot()
            .safe_intervals(
                OwnerId::new(2),
                &demand,
                Interval::finite(Tick::new(0), upper).unwrap(),
            )
            .unwrap();
        assert_eq!(
            intervals,
            vec![Interval::finite(Tick::new(distant), upper).unwrap()]
        );
        assert_eq!(
            ledger
                .snapshot()
                .earliest_feasible_start(
                    OwnerId::new(2),
                    &demand,
                    DurationTicks::new(3).unwrap(),
                    Tick::new(0),
                    upper,
                )
                .unwrap(),
            Some(Tick::new(distant))
        );
    }

    #[test]
    fn earliest_start_reports_checked_duration_overflow() {
        let resources = catalog(&[(10, 1)]);
        let ledger = Ledger::new(DomainId::new(13), resources.clone());
        let demand = safe_demand(
            &resources,
            vec![Demand {
                resource: ResourceId::new(10),
                units: NonZeroU32::MIN,
            }],
        );
        assert_eq!(
            ledger.snapshot().earliest_feasible_start(
                OwnerId::new(1),
                &demand,
                DurationTicks::new(3).unwrap(),
                Tick::new(u64::MAX - 2),
                Tick::new(u64::MAX),
            ),
            Err(ModelError::ArithmeticOverflow)
        );
    }

    #[test]
    fn safe_interval_boundary_budget_is_exact_and_counts_history() {
        let resources = catalog(&[(10, 1)]);
        let mut ledger = Ledger::new(DomainId::new(14), resources.clone());
        let demand = safe_demand(
            &resources,
            vec![Demand {
                resource: ResourceId::new(10),
                units: NonZeroU32::MIN,
            }],
        );
        let query = Interval::finite(Tick::new(0), Tick::new(10)).unwrap();
        assert_eq!(
            ledger.snapshot().safe_intervals_with_boundary_budget(
                OwnerId::new(2),
                &demand,
                query,
                1,
            ),
            Err(SafeIntervalError::BudgetExceeded { completed: 1 })
        );
        let (safe, examined) = ledger
            .snapshot()
            .safe_intervals_with_boundary_budget(OwnerId::new(2), &demand, query, 2)
            .unwrap();
        assert_eq!(safe, vec![query]);
        assert_eq!(examined, 2);

        commit(
            &mut ledger,
            vec![claim(1, 10, 1, 0, End::Finite(Tick::new(5)))],
            vec![],
        );
        let later = Interval::finite(Tick::new(5), Tick::new(10)).unwrap();
        let (_, examined) = ledger
            .snapshot()
            .safe_intervals_with_boundary_budget(OwnerId::new(2), &demand, later, 3)
            .unwrap();
        assert_eq!(examined, 3);
        assert_eq!(
            ledger.snapshot().safe_intervals_with_boundary_budget(
                OwnerId::new(2),
                &demand,
                later,
                2,
            ),
            Err(SafeIntervalError::BudgetExceeded { completed: 2 })
        );
    }

    fn next_random(state: &mut u64) -> u64 {
        *state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        *state
    }
}
