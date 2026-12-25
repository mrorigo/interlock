//! Deterministic temporal constraint model contracts and partition validation.

use alloc::collections::BTreeMap;
use alloc::vec::Vec;

use crate::{
    ConfigurationId, DomainId, EdgeId, GraphVersion, ModelEntryId, ModelVersion, NodeId, ProfileId,
    Tick,
};

/// Immutable identity binding a temporal model to its planning inputs.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ModelIdentity {
    /// Coordination domain.
    pub domain: DomainId,
    /// Exact graph version.
    pub graph: GraphVersion,
    /// Immutable profile identity.
    pub profile: ProfileId,
    /// Immutable model configuration identity.
    pub configuration: ConfigurationId,
    /// Implementation semantics version.
    pub model: ModelVersion,
}

/// A logical phase represented in a canonical model entry.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Phase {
    /// Stationary occupancy at a graph node.
    NodeHold { node: NodeId },
    /// Motion on a graph edge.
    EdgeMotion { edge: EdgeId },
    /// Indefinite terminal occupancy.
    TerminalHold { node: NodeId },
    /// Occupancy supplied by an external authority.
    External,
}

/// Canonical additional occupancy represented in the model view.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ModelEntry {
    /// Stable model entry identity.
    pub id: ModelEntryId,
    /// Owner that retains or executes the occupancy.
    pub owner: crate::OwnerId,
    /// Occupancy phase.
    pub phase: Phase,
    /// Half-open or indefinite interval occupied by the phase.
    pub interval: crate::Interval,
}

/// A model-certified interval for one graph element.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ModelWindow {
    /// Bounds of this certified interval.
    pub interval: crate::Interval,
}

/// Converts a partition into only its certified-clear spans.
#[must_use]
pub fn certified_windows(spans: &[ModelSpan]) -> Vec<ModelWindow> {
    spans
        .iter()
        .filter(|span| span.kind == SpanKind::CertifiedClear)
        .filter_map(|span| crate::Interval::new(span.start, span.end).ok())
        .map(|interval| ModelWindow { interval })
        .collect()
}

/// Intersects resource-safe occupancy intervals with model-certified departures.
///
/// A resource interval `[a,b)` permits departures `d` only while the full
/// transit occupancy `[d,d+duration)` stays inside it. The resulting integer
/// departure ticks are represented as half-open ranges.
pub fn intersect_departure_windows(
    resource_safe: &[crate::Interval],
    model: &DeparturePartition,
    duration: crate::DurationTicks,
) -> Result<Vec<crate::Interval>, ModelErrorKind> {
    validate_departure_partition(model)?;
    let mut result = Vec::new();
    for resource in resource_safe {
        let crate::End::Finite(resource_end) = resource.end() else {
            continue;
        };
        if resource_end.get().saturating_sub(resource.start().get()) < duration.get() {
            continue;
        }
        let last_departure = resource_end
            .get()
            .checked_sub(duration.get())
            .ok_or(ModelErrorKind::Malformed)?;
        let resource_departures_end = last_departure
            .checked_add(1)
            .ok_or(ModelErrorKind::Malformed)?;
        if resource_departures_end <= resource.start().get() {
            continue;
        }
        let candidate =
            crate::Interval::finite(resource.start(), Tick::new(resource_departures_end))
                .map_err(|_| ModelErrorKind::Malformed)?;
        for span in model
            .spans
            .iter()
            .filter(|span| span.kind == SpanKind::CertifiedClear)
        {
            let model_window = crate::Interval::new(span.start, span.end)
                .map_err(|_| ModelErrorKind::Malformed)?;
            if let Some(overlap) = candidate.intersection(model_window) {
                result.push(overlap);
            }
        }
    }
    result.sort_by_key(|interval| interval.start());
    let mut merged: Vec<crate::Interval> = Vec::new();
    for interval in result {
        if let Some(last) = merged.last_mut() {
            if last.end() == crate::End::Finite(interval.start()) {
                let crate::End::Finite(end) = interval.end() else {
                    return Err(ModelErrorKind::Malformed);
                };
                *last = crate::Interval::finite(last.start(), end)
                    .map_err(|_| ModelErrorKind::Malformed)?;
                continue;
            }
        }
        merged.push(interval);
    }
    Ok(merged)
}

/// Meaning of one model span.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SpanKind {
    /// The model certifies this span clear for the queried phase.
    CertifiedClear,
    /// A known conflict prevents occupancy/departure in this span.
    Conflict,
    /// The model blocks this span conservatively without an exact conflict.
    ConservativeBlock,
    /// The model cannot determine safety in this span.
    Undetermined,
}

/// One ordered span in a model partition.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ModelSpan {
    /// Inclusive first tick.
    pub start: Tick,
    /// Exclusive finite endpoint, or an indefinite endpoint.
    pub end: crate::End,
    /// Model conclusion for this span.
    pub kind: SpanKind,
}

/// A complete stationary safety partition over an exact query interval.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StationaryPartition {
    /// Exact bounds requested by the caller.
    pub bounds: crate::Interval,
    /// Ordered, gap-free spans covering the bounds.
    pub spans: Vec<ModelSpan>,
}

/// A complete edge-departure partition over an exact departure range.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DeparturePartition {
    /// Exact inclusive departure range represented by `bounds`.
    pub bounds: crate::Interval,
    /// Ordered, gap-free spans covering the bounds.
    pub spans: Vec<ModelSpan>,
}

/// Stable model failure categories.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ModelErrorKind {
    /// Model construction or query returned malformed data.
    Malformed,
    /// The model could not determine a result.
    Undetermined,
    /// A deterministic model work limit was reached.
    BudgetExhausted,
    /// Model implementation failed internally.
    Internal,
    /// Model identity did not match planning inputs.
    IdentityMismatch,
}

/// Deterministic model work operation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ModelOperation {
    /// Construct or validate a view.
    ViewBuild,
    /// Query stationary safety.
    StationaryQuery,
    /// Query edge departure safety.
    DepartureQuery,
    /// Validate a complete candidate model state.
    Validation,
}

/// Explicit per-operation work allowances for temporal model calls.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ModelBudget {
    /// Maximum view construction operations.
    pub view_builds: u64,
    /// Maximum stationary queries.
    pub stationary_queries: u64,
    /// Maximum departure queries.
    pub departure_queries: u64,
    /// Maximum validation operations.
    pub validations: u64,
}

/// Work counters consumed by model operations.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ModelWork {
    /// View construction operations consumed.
    pub view_builds: u64,
    /// Stationary queries consumed.
    pub stationary_queries: u64,
    /// Departure queries consumed.
    pub departure_queries: u64,
    /// Validation operations consumed.
    pub validations: u64,
}

impl ModelWork {
    /// Charges one operation, returning exhaustion without changing counters.
    pub fn charge(
        &mut self,
        operation: ModelOperation,
        budget: ModelBudget,
    ) -> Result<(), ModelErrorKind> {
        let (used, limit) = match operation {
            ModelOperation::ViewBuild => (&mut self.view_builds, budget.view_builds),
            ModelOperation::StationaryQuery => {
                (&mut self.stationary_queries, budget.stationary_queries)
            }
            ModelOperation::DepartureQuery => {
                (&mut self.departure_queries, budget.departure_queries)
            }
            ModelOperation::Validation => (&mut self.validations, budget.validations),
        };
        if *used >= limit {
            return Err(ModelErrorKind::BudgetExhausted);
        }
        *used = used.checked_add(1).ok_or(ModelErrorKind::BudgetExhausted)?;
        Ok(())
    }
}

/// Result quality retained by hybrid planning.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ModelOutcome {
    /// The model certifies exact safety for the queried temporal domain.
    Certified,
    /// The model found a conflict.
    Conflict,
    /// The model blocks conservatively.
    ConservativeBlock,
    /// The model cannot determine safety.
    Undetermined,
    /// The query exhausted its deterministic budget.
    BudgetExhausted,
    /// The model reported malformed data or an internal failure.
    Error(ModelErrorKind),
}

/// Temporal constraints used by the pure hybrid planner.
pub trait ConstraintModel {
    /// Returns the immutable identity of this model instance.
    fn identity(&self) -> ModelIdentity;

    /// Returns stationary safety over the requested exact interval.
    fn stationary(
        &self,
        node: NodeId,
        bounds: crate::Interval,
        work: &mut ModelWork,
        budget: ModelBudget,
    ) -> Result<StationaryPartition, ModelErrorKind>;

    /// Returns edge-departure safety over the requested exact interval.
    fn departures(
        &self,
        edge: EdgeId,
        duration: crate::DurationTicks,
        bounds: crate::Interval,
        work: &mut ModelWork,
        budget: ModelBudget,
    ) -> Result<DeparturePartition, ModelErrorKind>;
}

/// Model that certifies every queried temporal interval as clear.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct IdentityModel {
    identity: ModelIdentity,
}

impl IdentityModel {
    /// Creates an identity model bound to one exact planning configuration.
    #[must_use]
    pub const fn new(identity: ModelIdentity) -> Self {
        Self { identity }
    }
}

impl ConstraintModel for IdentityModel {
    fn identity(&self) -> ModelIdentity {
        self.identity
    }
    fn stationary(
        &self,
        _node: NodeId,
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
                kind: SpanKind::CertifiedClear
            }],
        })
    }
    fn departures(
        &self,
        _edge: EdgeId,
        _duration: crate::DurationTicks,
        bounds: crate::Interval,
        work: &mut ModelWork,
        budget: ModelBudget,
    ) -> Result<DeparturePartition, ModelErrorKind> {
        work.charge(ModelOperation::DepartureQuery, budget)?;
        if bounds.end() == crate::End::Forever {
            return Err(ModelErrorKind::Malformed);
        }
        Ok(DeparturePartition {
            bounds,
            spans: alloc::vec![ModelSpan {
                start: bounds.start(),
                end: bounds.end(),
                kind: SpanKind::CertifiedClear
            }],
        })
    }
}

/// Validates exact, ordered, gap-free stationary spans.
pub fn validate_stationary_partition(
    partition: &StationaryPartition,
) -> Result<(), ModelErrorKind> {
    validate_partition(partition.bounds, &partition.spans, true)
}

/// Validates exact, ordered, gap-free edge-departure spans.
pub fn validate_departure_partition(partition: &DeparturePartition) -> Result<(), ModelErrorKind> {
    validate_partition(partition.bounds, &partition.spans, false)
}

fn validate_partition(
    bounds: crate::Interval,
    spans: &[ModelSpan],
    stationary: bool,
) -> Result<(), ModelErrorKind> {
    if spans.is_empty() {
        return Err(ModelErrorKind::Malformed);
    }
    let mut expected = bounds.start();
    for (index, span) in spans.iter().enumerate() {
        if span.start != expected || span.end <= crate::End::Finite(span.start) {
            return Err(ModelErrorKind::Malformed);
        }
        if span.end == crate::End::Forever && (!stationary || index + 1 != spans.len()) {
            return Err(ModelErrorKind::Malformed);
        }
        if index > 0 && spans[index - 1].kind == span.kind {
            return Err(ModelErrorKind::Malformed);
        }
        match span.end {
            crate::End::Finite(end) => expected = end,
            crate::End::Forever if bounds.end() == crate::End::Forever => return Ok(()),
            crate::End::Forever => return Err(ModelErrorKind::Malformed),
        }
    }
    if spans.last().is_some_and(|span| span.end == bounds.end()) {
        Ok(())
    } else {
        Err(ModelErrorKind::Malformed)
    }
}

/// Deterministic scripted model for conformance and integration testing.
#[derive(Clone, Debug)]
pub struct ScriptedModel {
    identity: ModelIdentity,
    stationary: BTreeMap<NodeId, Vec<ModelSpan>>,
    departures: BTreeMap<EdgeId, Vec<ModelSpan>>,
}

impl ScriptedModel {
    /// Creates a model from predeclared canonical node and edge partitions.
    pub fn new(
        identity: ModelIdentity,
        stationary: BTreeMap<NodeId, Vec<ModelSpan>>,
        departures: BTreeMap<EdgeId, Vec<ModelSpan>>,
    ) -> Self {
        Self {
            identity,
            stationary,
            departures,
        }
    }
}

impl ConstraintModel for ScriptedModel {
    fn identity(&self) -> ModelIdentity {
        self.identity
    }

    fn stationary(
        &self,
        node: NodeId,
        bounds: crate::Interval,
        work: &mut ModelWork,
        budget: ModelBudget,
    ) -> Result<StationaryPartition, ModelErrorKind> {
        work.charge(ModelOperation::StationaryQuery, budget)?;
        let spans = self
            .stationary
            .get(&node)
            .ok_or(ModelErrorKind::Undetermined)?;
        let result = StationaryPartition {
            bounds,
            spans: clip_spans(spans, bounds)?,
        };
        validate_stationary_partition(&result)?;
        Ok(result)
    }

    fn departures(
        &self,
        edge: EdgeId,
        _duration: crate::DurationTicks,
        bounds: crate::Interval,
        work: &mut ModelWork,
        budget: ModelBudget,
    ) -> Result<DeparturePartition, ModelErrorKind> {
        work.charge(ModelOperation::DepartureQuery, budget)?;
        let spans = self
            .departures
            .get(&edge)
            .ok_or(ModelErrorKind::Undetermined)?;
        let result = DeparturePartition {
            bounds,
            spans: clip_spans(spans, bounds)?,
        };
        validate_departure_partition(&result)?;
        Ok(result)
    }
}

fn clip_spans(
    spans: &[ModelSpan],
    bounds: crate::Interval,
) -> Result<Vec<ModelSpan>, ModelErrorKind> {
    let mut clipped = Vec::new();
    for span in spans {
        let start = span.start.max(bounds.start());
        let end = span.end.min(bounds.end());
        if end > crate::End::Finite(start) {
            clipped.push(ModelSpan {
                start,
                end,
                kind: span.kind,
            });
        }
    }
    if clipped.is_empty() {
        Err(ModelErrorKind::Undetermined)
    } else {
        Ok(clipped)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn span(start: u64, end: u64, kind: SpanKind) -> ModelSpan {
        ModelSpan {
            start: Tick::new(start),
            end: crate::End::Finite(Tick::new(end)),
            kind,
        }
    }

    #[test]
    fn partition_validation_rejects_gaps_overlaps_and_mergeable_spans() {
        let bounds = crate::Interval::finite(Tick::new(0), Tick::new(10)).unwrap();
        assert!(
            validate_stationary_partition(&StationaryPartition {
                bounds,
                spans: alloc::vec![
                    span(0, 4, SpanKind::CertifiedClear),
                    span(5, 10, SpanKind::Conflict)
                ]
            })
            .is_err()
        );
        assert!(
            validate_stationary_partition(&StationaryPartition {
                bounds,
                spans: alloc::vec![
                    span(0, 6, SpanKind::CertifiedClear),
                    span(5, 10, SpanKind::Conflict)
                ]
            })
            .is_err()
        );
        assert!(
            validate_stationary_partition(&StationaryPartition {
                bounds,
                spans: alloc::vec![
                    span(0, 5, SpanKind::CertifiedClear),
                    span(5, 10, SpanKind::CertifiedClear)
                ]
            })
            .is_err()
        );
        assert!(
            validate_stationary_partition(&StationaryPartition {
                bounds,
                spans: alloc::vec![
                    span(0, 5, SpanKind::CertifiedClear),
                    span(5, 10, SpanKind::Undetermined)
                ]
            })
            .is_ok()
        );
    }

    #[test]
    fn departure_partition_rejects_forever_and_model_budget_is_exact() {
        let bounds = crate::Interval::finite(Tick::new(0), Tick::new(3)).unwrap();
        let invalid = DeparturePartition {
            bounds,
            spans: alloc::vec![ModelSpan {
                start: Tick::new(0),
                end: crate::End::Forever,
                kind: SpanKind::CertifiedClear
            }],
        };
        assert_eq!(
            validate_departure_partition(&invalid),
            Err(ModelErrorKind::Malformed)
        );
        let mut work = ModelWork::default();
        let budget = ModelBudget {
            stationary_queries: 1,
            ..ModelBudget::default()
        };
        assert_eq!(work.charge(ModelOperation::StationaryQuery, budget), Ok(()));
        assert_eq!(
            work.charge(ModelOperation::StationaryQuery, budget),
            Err(ModelErrorKind::BudgetExhausted)
        );
    }

    #[test]
    fn departure_intersection_uses_full_resource_occupancy() {
        let model = DeparturePartition {
            bounds: crate::Interval::finite(Tick::new(0), Tick::new(10)).unwrap(),
            spans: alloc::vec![
                span(0, 4, SpanKind::CertifiedClear),
                span(4, 7, SpanKind::Conflict),
                span(7, 10, SpanKind::CertifiedClear)
            ],
        };
        let resource = crate::Interval::finite(Tick::new(1), Tick::new(8)).unwrap();
        let windows =
            intersect_departure_windows(&[resource], &model, crate::DurationTicks::new(2).unwrap())
                .unwrap();
        assert_eq!(
            windows,
            alloc::vec![crate::Interval::finite(Tick::new(1), Tick::new(4)).unwrap()]
        );
    }

    #[test]
    fn departure_intersection_matches_independent_tick_oracle_for_seeded_inputs() {
        let bounds = crate::Interval::finite(Tick::new(0), Tick::new(20)).unwrap();
        let mut seed = 0x6a09_e667_f3bc_c909_u64;
        for _case in 0..10_000 {
            let mut kinds = [SpanKind::CertifiedClear; 20];
            for kind in &mut kinds {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                *kind = match seed % 4 {
                    0 => SpanKind::CertifiedClear,
                    1 => SpanKind::Conflict,
                    2 => SpanKind::ConservativeBlock,
                    _ => SpanKind::Undetermined,
                };
            }
            let mut spans = Vec::new();
            let mut start = 0;
            for index in 1..=20 {
                if index == 20 || kinds[index] != kinds[start] {
                    spans.push(span(start as u64, index as u64, kinds[start]));
                    start = index;
                }
            }
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            let resource_start = seed % 8;
            let resource_end = resource_start + 2 + (seed >> 8) % (18 - resource_start);
            let duration = 1 + (seed >> 16) % 5;
            let resource =
                crate::Interval::finite(Tick::new(resource_start), Tick::new(resource_end))
                    .unwrap();
            let partition = DeparturePartition { bounds, spans };
            let actual = intersect_departure_windows(
                &[resource],
                &partition,
                crate::DurationTicks::new(duration).unwrap(),
            )
            .unwrap();
            for departure in 0..20 {
                let expected = departure >= resource_start
                    && departure
                        .checked_add(duration)
                        .is_some_and(|arrival| arrival <= resource_end)
                    && departure < 20
                    && kinds[departure as usize] == SpanKind::CertifiedClear;
                let found = actual
                    .iter()
                    .any(|window| window.contains_tick(Tick::new(departure)));
                assert_eq!(found, expected, "case={_case} departure={departure}");
            }
        }
    }
}
