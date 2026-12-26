//! Deterministic Safe Interval Path Planning and independent plan verification.

use alloc::collections::{BTreeMap, BinaryHeap};
use alloc::vec::Vec;
use core::cmp::Ordering;

use crate::DurationTicks;
use crate::graph::{AccessFilter, Graph, GraphError};
use crate::ledger::{
    CommitError, Conflict, NewClaim, Provenance, SafeIntervalError, Snapshot, SnapshotToken,
};
use crate::model::{
    ConstraintModel, DeparturePartition, ModelBudget, ModelEntry, ModelErrorKind, ModelIdentity,
    ModelOutcome, ModelWork, SpanKind, StationaryPartition, intersect_departure_windows,
    intersect_stationary_windows, validate_departure_partition, validate_stationary_partition,
};
use crate::time::{End, Interval};
use crate::{DemandSet, EdgeId, ModelError, NodeId, OwnerId, RequestId, Tick};

/// Deterministic work limits for one search.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct SearchBudget {
    /// Maximum total heap pops, including stale entries.
    pub queue_pops: u64,
    /// Maximum candidate and edge-safe-interval examinations.
    pub successor_examinations: u64,
    /// Maximum distinct resource boundaries examined while building safe intervals.
    pub boundary_examinations: u64,
}

/// Counters produced by one search.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct SearchStats {
    /// Heap entries removed, including stale entries.
    pub queue_pops: u64,
    /// Candidate edge/destination pairs and edge intervals visited.
    pub successor_examinations: u64,
    /// Distinct resource boundaries examined across uncached safe interval queries.
    pub boundary_examinations: u64,
    /// Safe interval cache lookups that computed a new list.
    pub interval_queries: u64,
    /// Safe interval cache lookups served from request-local caches.
    pub cache_hits: u64,
    /// Total intervals retained across both request-local caches.
    pub cached_intervals: u64,
    /// Current labels expanded after a non-stale heap pop.
    pub expanded_states: u64,
    /// Labels inserted or improved.
    pub generated_labels: u64,
    /// Maximum queue length observed after an insertion.
    pub peak_heap_length: u64,
    /// Exact work dimension that blocked the next required operation.
    pub exhausted_budget: Option<SearchWorkKind>,
}

/// Hybrid planning input with explicit temporal model work limits.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HybridPlanRequest {
    /// Resource-only route request.
    pub route: PlanRequest,
    /// Explicit work limits for model operations.
    pub model_budget: ModelBudget,
}

/// Work counters produced by hybrid planning.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct HybridSearchStats {
    /// Resource planner work counters.
    pub search: SearchStats,
    /// Temporal model operation counters.
    pub model: ModelWork,
}

/// Quality of a hybrid result under the model's certified information.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HybridQuality {
    /// The exact model proves this is the earliest feasible result.
    ExactModelEarliest,
    /// The route is earliest among windows the model certified clear.
    EarliestInCertifiedWindows,
    /// No route exists in certified windows, but unknown spans remain.
    NoCertifiedPlan,
    /// Exact model partitions prove no route exists within the horizon.
    ExactNoPlan,
}

/// Result of a hybrid SIPP search.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum HybridPlanOutcome {
    /// A route found in certified stationary and departure windows.
    Found {
        /// Resource-verifiable route proposal.
        plan: Plan,
        /// Search and model work counters.
        stats: HybridSearchStats,
        /// Earliest-result guarantee.
        quality: HybridQuality,
    },
    /// Search completed without a route in certified windows.
    NoPlan {
        /// Search and model work counters.
        stats: HybridSearchStats,
        /// Whether unmodeled possibilities remain.
        quality: HybridQuality,
    },
    /// A deterministic resource or model budget prevented completion.
    BudgetExhausted {
        /// Work counters completed before exhaustion.
        stats: HybridSearchStats,
        /// Model operation that exhausted, when applicable.
        model_error: Option<ModelErrorKind>,
    },
}

/// Invalid model binding or model response during hybrid planning.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum HybridPlannerError {
    /// Resource planner request validation or internal failure.
    Planner(PlannerError),
    /// The model is bound to another domain or graph.
    IdentityMismatch {
        expected: ModelIdentity,
        actual: ModelIdentity,
    },
    /// The model returned malformed or failed data.
    Model(ModelErrorKind),
    /// Independent hybrid verification rejected a generated route.
    Verification(HybridVerificationError),
}

/// Failure while independently verifying a hybrid route.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum HybridVerificationError {
    /// Existing resource-only verification rejected the route.
    Planner(PlanValidationError),
    /// The model identity did not match the route graph and domain.
    IdentityMismatch {
        expected: ModelIdentity,
        actual: ModelIdentity,
    },
    /// A model query failed or returned a malformed partition.
    Model(ModelErrorKind),
    /// The model did not certify the complete queried phase.
    NotCertified(ModelOutcome),
}

/// Kind of deterministic planner work limit that prevented completion.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SearchWorkKind {
    /// The next heap pop exceeded its limit.
    QueuePops,
    /// The next edge or interval examination exceeded its limit.
    SuccessorExaminations,
    /// The next safe-interval boundary examination exceeded its limit.
    BoundaryExaminations,
}

/// One timed graph transition in a plan.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Move {
    /// Directed edge traversed.
    pub edge: EdgeId,
    /// Exact scheduled departure tick.
    pub depart: Tick,
    /// Exact arrival tick.
    pub arrive: Tick,
}

/// A validated route proposal tied to exact snapshot and graph versions.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Plan {
    /// Request that produced the route.
    pub request_id: RequestId,
    /// Independently coordinated owner.
    pub owner: OwnerId,
    /// Exact reservation snapshot used for planning.
    pub source: SnapshotToken,
    /// Graph version used for planning.
    pub graph_version: crate::GraphVersion,
    /// Start node.
    pub start: NodeId,
    /// Start tick.
    pub start_at: Tick,
    /// Goal node.
    pub goal: NodeId,
    /// Arrival tick at the goal.
    pub arrival: Tick,
    /// Ordered timed movements from start to goal.
    pub steps: Vec<Move>,
}

/// Complete input for a pure single-owner planning request.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PlanRequest {
    /// Caller-supplied request ID.
    pub id: RequestId,
    /// Owner to plan for.
    pub owner: OwnerId,
    /// Current stationary node.
    pub start: NodeId,
    /// Indefinite terminal node.
    pub goal: NodeId,
    /// Exact current stationary tick; the planner does not delay spawn.
    pub start_at: Tick,
    /// Inclusive latest arrival tick, strictly below `u64::MAX`.
    pub latest_arrival: Tick,
    /// Request-level node and edge allowlists.
    pub allowed: AccessFilter,
    /// Explicit deterministic work limits.
    pub budget: SearchBudget,
}

/// Result of a bounded single-agent planning search.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PlanOutcome {
    /// Earliest modeled arrival found and independently verified.
    Found {
        /// Verified plan.
        plan: Plan,
        /// Search work counters.
        stats: SearchStats,
    },
    /// No feasible plan reaches an indefinitely safe goal by the horizon.
    NoPlanWithinHorizon {
        /// Search work counters.
        stats: SearchStats,
    },
    /// A deterministic work limit prevented a complete answer.
    BudgetExhausted {
        /// Search work counters completed before the next operation was blocked.
        stats: SearchStats,
    },
}

/// Request validation or internal planner failure.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PlannerError {
    /// Graph and reservation snapshot belong to different domains.
    WrongDomain,
    /// Request fields do not satisfy the planning contract.
    InvalidRequest(RequestError),
    /// A validated model operation failed.
    Model(ModelError),
    /// Search counter or insertion sequence overflowed.
    ArithmeticOverflow,
    /// Search generated a plan that its independent verifier rejected.
    InternalInvariantViolation(PlanValidationError),
}

impl core::fmt::Display for PlannerError {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::WrongDomain => formatter.write_str("graph and snapshot domains differ"),
            Self::InvalidRequest(error) => write!(formatter, "invalid plan request: {error}"),
            Self::Model(error) => write!(formatter, "planning model error: {error}"),
            Self::ArithmeticOverflow => formatter.write_str("planner counter overflow"),
            Self::InternalInvariantViolation(error) => {
                write!(
                    formatter,
                    "search result failed independent verification: {error}"
                )
            }
        }
    }
}

#[cfg(feature = "std")]
impl std::error::Error for PlannerError {}

/// A specific invalid request condition.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RequestError {
    /// Latest arrival precedes the requested start tick.
    HorizonBeforeStart,
    /// Latest arrival is `u64::MAX`, which leaves no representable dwell tick.
    HorizonAtMaximum,
    /// Start or goal is unknown or excluded by the access filter.
    InvalidEndpoint(GraphError),
}

impl core::fmt::Display for RequestError {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::HorizonBeforeStart => formatter.write_str("latest arrival precedes start"),
            Self::HorizonAtMaximum => formatter.write_str("latest arrival must be below u64::MAX"),
            Self::InvalidEndpoint(error) => {
                write!(formatter, "invalid endpoint or access filter: {error}")
            }
        }
    }
}

/// A structural or modeled capacity failure found by plan verification.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PlanValidationError {
    /// Plan source token differs from the verified snapshot.
    WrongSnapshot,
    /// Plan graph version differs from the supplied graph.
    WrongGraphVersion,
    /// Plan request identity differs from the request.
    WrongRequest,
    /// Plan owner differs from the request.
    WrongOwner,
    /// Plan start node or tick differs from the request.
    WrongStart,
    /// Plan goal differs from the request.
    WrongGoal,
    /// The route uses an unknown or disallowed edge.
    InvalidEdge { index: usize, edge: EdgeId },
    /// Edge source does not match the previous node.
    DisconnectedRoute { index: usize },
    /// Departure fails the mandatory positive dwell rule.
    InsufficientDwell { index: usize },
    /// Arrival does not equal departure plus edge duration.
    InvalidArrival { index: usize },
    /// Arrival exceeds the inclusive horizon.
    BeyondHorizon { index: usize },
    /// Final node or arrival metadata differs from the reconstructed route.
    InvalidTerminal,
    /// Candidate claims exceed modeled capacity.
    CapacityConflict(Conflict),
    /// Model validation failed while compiling route claims.
    Model(ModelError),
    /// Ledger claim validation failed before the route was accepted.
    Ledger(CommitError),
}

impl core::fmt::Display for PlanValidationError {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::WrongSnapshot => formatter.write_str("plan snapshot token mismatch"),
            Self::WrongGraphVersion => formatter.write_str("plan graph version mismatch"),
            Self::WrongRequest => formatter.write_str("plan request ID mismatch"),
            Self::WrongOwner => formatter.write_str("plan owner mismatch"),
            Self::WrongStart => formatter.write_str("plan start node or tick mismatch"),
            Self::WrongGoal => formatter.write_str("plan goal mismatch"),
            Self::InvalidEdge { index, edge } => {
                write!(formatter, "invalid edge {} at step {index}", edge.get())
            }
            Self::DisconnectedRoute { index } => {
                write!(formatter, "route is disconnected at step {index}")
            }
            Self::InsufficientDwell { index } => {
                write!(formatter, "step {index} violates positive dwell")
            }
            Self::InvalidArrival { index } => write!(formatter, "invalid arrival at step {index}"),
            Self::BeyondHorizon { index } => {
                write!(formatter, "step {index} arrives beyond the horizon")
            }
            Self::InvalidTerminal => {
                formatter.write_str("terminal node or arrival metadata is invalid")
            }
            Self::CapacityConflict(conflict) => write!(
                formatter,
                "plan conflicts on resource {}",
                conflict.resource.get()
            ),
            Self::Model(error) => write!(formatter, "plan model error: {error}"),
            Self::Ledger(error) => write!(formatter, "plan ledger validation error: {error}"),
        }
    }
}

#[cfg(feature = "std")]
impl std::error::Error for PlanValidationError {}

/// Finds the earliest feasible arrival using deterministic Safe Interval Path Planning.
pub fn plan(
    graph: &Graph,
    snapshot: &Snapshot,
    request: &PlanRequest,
) -> Result<PlanOutcome, PlannerError> {
    validate_request(graph, snapshot, request)?;
    let mut context = SearchContext::new(graph, snapshot, request);
    let intervals = match context.node_intervals(request.start)? {
        CacheResult::Ready(intervals) => intervals,
        CacheResult::BudgetExhausted => {
            context.stats.exhausted_budget = Some(SearchWorkKind::BoundaryExaminations);
            return Ok(PlanOutcome::BudgetExhausted {
                stats: context.stats,
            });
        }
    };
    let dwell_end = request
        .start_at
        .checked_add(DurationTicks::new(1).map_err(|_| PlannerError::ArithmeticOverflow)?)
        .map_err(|_| PlannerError::ArithmeticOverflow)?;
    let initial_dwell = Interval::finite(request.start_at, dwell_end)
        .map_err(|_| PlannerError::ArithmeticOverflow)?;
    let Some(initial_index) = intervals
        .iter()
        .position(|interval| interval.contains_interval(initial_dwell))
    else {
        return Ok(PlanOutcome::NoPlanWithinHorizon {
            stats: context.stats,
        });
    };

    let initial_state = StateKey {
        node: request.start,
        interval_index: initial_index,
    };
    let mut labels = BTreeMap::<StateKey, Tick>::new();
    let mut predecessors = BTreeMap::<StateKey, (StateKey, Move)>::new();
    let mut queue = BinaryHeap::new();
    let initial_interval = intervals[initial_index];
    context.push_label(
        &mut queue,
        &mut labels,
        initial_state,
        request.start_at,
        initial_interval,
    )?;

    while !queue.is_empty() {
        if context.stats.queue_pops == request.budget.queue_pops {
            context.stats.exhausted_budget = Some(SearchWorkKind::QueuePops);
            return Ok(PlanOutcome::BudgetExhausted {
                stats: context.stats,
            });
        }
        let Some(entry) = queue.pop() else {
            break;
        };
        context.stats.queue_pops = checked_increment(context.stats.queue_pops)?;
        if labels.get(&entry.state) != Some(&entry.arrival) {
            continue;
        }
        if entry.state.node == request.goal && entry.interval.end() == End::Forever {
            let plan = reconstruct_plan(
                request,
                snapshot.token(),
                graph.version(),
                entry.arrival,
                entry.state,
                initial_state,
                &predecessors,
            );
            verify_plan(graph, snapshot, request, &plan)
                .map_err(PlannerError::InternalInvariantViolation)?;
            return Ok(PlanOutcome::Found {
                plan,
                stats: context.stats,
            });
        }
        context.stats.expanded_states = checked_increment(context.stats.expanded_states)?;
        let outgoing: Vec<_> = graph
            .outgoing(entry.state.node)
            .filter(|edge| request.allowed.allows_edge(edge.id))
            .filter(|edge| request.allowed.allows_node(edge.to))
            .cloned()
            .collect();
        for edge in outgoing {
            let destination_intervals = match context.node_intervals(edge.to)? {
                CacheResult::Ready(intervals) => intervals,
                CacheResult::BudgetExhausted => {
                    context.stats.exhausted_budget = Some(SearchWorkKind::BoundaryExaminations);
                    return Ok(PlanOutcome::BudgetExhausted {
                        stats: context.stats,
                    });
                }
            };
            let edge_intervals = match context.edge_intervals(edge.id)? {
                CacheResult::Ready(intervals) => intervals,
                CacheResult::BudgetExhausted => {
                    context.stats.exhausted_budget = Some(SearchWorkKind::BoundaryExaminations);
                    return Ok(PlanOutcome::BudgetExhausted {
                        stats: context.stats,
                    });
                }
            };
            let source_interval = entry.interval;
            for (destination_index, destination_interval) in
                destination_intervals.iter().copied().enumerate()
            {
                if !context.consume_successor()? {
                    context.stats.exhausted_budget = Some(SearchWorkKind::SuccessorExaminations);
                    return Ok(PlanOutcome::BudgetExhausted {
                        stats: context.stats,
                    });
                }
                let mut best = None;
                for edge_interval in edge_intervals.iter().copied() {
                    if !context.consume_successor()? {
                        context.stats.exhausted_budget =
                            Some(SearchWorkKind::SuccessorExaminations);
                        return Ok(PlanOutcome::BudgetExhausted {
                            stats: context.stats,
                        });
                    }
                    if let Some(depart) = earliest_departure(
                        entry.arrival,
                        source_interval,
                        edge.duration,
                        edge_interval,
                        destination_interval,
                        request.latest_arrival,
                    ) {
                        best = Some(depart);
                        break;
                    }
                }
                let Some(depart) = best else { continue };
                let arrive = depart
                    .checked_add(edge.duration)
                    .map_err(|_| PlannerError::ArithmeticOverflow)?;
                let destination_state = StateKey {
                    node: edge.to,
                    interval_index: destination_index,
                };
                let is_better = labels
                    .get(&destination_state)
                    .is_none_or(|current| arrive < *current);
                if is_better {
                    context.push_label(
                        &mut queue,
                        &mut labels,
                        destination_state,
                        arrive,
                        destination_interval,
                    )?;
                    predecessors.insert(
                        destination_state,
                        (
                            entry.state,
                            Move {
                                edge: edge.id,
                                depart,
                                arrive,
                            },
                        ),
                    );
                }
            }
        }
    }
    Ok(PlanOutcome::NoPlanWithinHorizon {
        stats: context.stats,
    })
}

/// Finds the earliest route inside certified resource and temporal-model windows.
pub fn hybrid_plan<M: ConstraintModel>(
    graph: &Graph,
    snapshot: &Snapshot,
    request: &HybridPlanRequest,
    model: &M,
) -> Result<HybridPlanOutcome, HybridPlannerError> {
    hybrid_plan_with_view(graph, snapshot, request, model, &[])
}

/// Finds the earliest route while exposing published model occupancies to
/// view-aware model implementations. Entries should exclude the requesting
/// owner's replaceable commitments.
pub fn hybrid_plan_with_view<M: ConstraintModel>(
    graph: &Graph,
    snapshot: &Snapshot,
    request: &HybridPlanRequest,
    model: &M,
    model_entries: &[ModelEntry],
) -> Result<HybridPlanOutcome, HybridPlannerError> {
    let route = &request.route;
    validate_request(graph, snapshot, route).map_err(HybridPlannerError::Planner)?;
    let identity = model.identity();
    let expected = ModelIdentity {
        domain: graph.domain(),
        graph: graph.version(),
        ..identity
    };
    if identity.domain != expected.domain || identity.graph != expected.graph {
        return Err(HybridPlannerError::IdentityMismatch {
            expected,
            actual: identity,
        });
    }
    let mut context = SearchContext::new(graph, snapshot, route);
    let mut model_work = ModelWork::default();
    let mut uncertain = false;
    let mut model_exhausted = false;
    let mut node_windows = BTreeMap::<NodeId, Vec<Interval>>::new();
    let mut edge_windows = BTreeMap::<EdgeId, Vec<Interval>>::new();

    let mut node_intervals = |node: NodeId,
                              context: &mut SearchContext<'_>,
                              model_work: &mut ModelWork,
                              uncertain: &mut bool|
     -> Result<Option<Vec<Interval>>, HybridPlannerError> {
        if let Some(intervals) = node_windows.get(&node) {
            return Ok(Some(intervals.clone()));
        }
        let safe = match context
            .node_intervals(node)
            .map_err(HybridPlannerError::Planner)?
        {
            CacheResult::Ready(intervals) => intervals,
            CacheResult::BudgetExhausted => return Ok(None),
        };
        let bounds = Interval::forever(route.start_at);
        let partition = match model.stationary_with_view(
            node,
            bounds,
            model_entries,
            model_work,
            request.model_budget,
        ) {
            Ok(partition) => partition,
            Err(ModelErrorKind::BudgetExhausted) => {
                model_exhausted = true;
                return Ok(None);
            }
            Err(error) => return Err(HybridPlannerError::Model(error)),
        };
        validate_stationary_partition(&partition).map_err(HybridPlannerError::Model)?;
        *uncertain |= partition.spans.iter().any(|span| {
            matches!(
                span.kind,
                SpanKind::ConservativeBlock | SpanKind::Undetermined
            )
        });
        let intervals =
            intersect_stationary_windows(&safe, &partition).map_err(HybridPlannerError::Model)?;
        node_windows.insert(node, intervals.clone());
        Ok(Some(intervals))
    };

    let initial_intervals =
        match node_intervals(route.start, &mut context, &mut model_work, &mut uncertain)? {
            Some(intervals) => intervals,
            None => {
                return Ok(hybrid_budget_result(
                    context.stats,
                    model_work,
                    model_exhausted.then_some(ModelErrorKind::BudgetExhausted),
                ));
            }
        };
    let dwell_end = route
        .start_at
        .checked_add(
            DurationTicks::new(1)
                .map_err(|_| HybridPlannerError::Planner(PlannerError::ArithmeticOverflow))?,
        )
        .map_err(|_| HybridPlannerError::Planner(PlannerError::ArithmeticOverflow))?;
    let initial_dwell = Interval::finite(route.start_at, dwell_end)
        .map_err(|_| HybridPlannerError::Planner(PlannerError::ArithmeticOverflow))?;
    let Some(initial_index) = initial_intervals
        .iter()
        .position(|interval| interval.contains_interval(initial_dwell))
    else {
        return Ok(HybridPlanOutcome::NoPlan {
            stats: HybridSearchStats {
                search: context.stats,
                model: model_work,
            },
            quality: if uncertain {
                HybridQuality::NoCertifiedPlan
            } else {
                HybridQuality::ExactNoPlan
            },
        });
    };

    let initial_state = StateKey {
        node: route.start,
        interval_index: initial_index,
    };
    let mut labels = BTreeMap::<StateKey, Tick>::new();
    let mut predecessors = BTreeMap::<StateKey, (StateKey, Move)>::new();
    let mut queue = BinaryHeap::new();
    context
        .push_label(
            &mut queue,
            &mut labels,
            initial_state,
            route.start_at,
            initial_intervals[initial_index],
        )
        .map_err(HybridPlannerError::Planner)?;

    while !queue.is_empty() {
        if context.stats.queue_pops == route.budget.queue_pops {
            context.stats.exhausted_budget = Some(SearchWorkKind::QueuePops);
            return Ok(hybrid_budget_result(context.stats, model_work, None));
        }
        let entry = queue.pop().ok_or(HybridPlannerError::Planner(
            PlannerError::ArithmeticOverflow,
        ))?;
        context.stats.queue_pops =
            checked_increment(context.stats.queue_pops).map_err(HybridPlannerError::Planner)?;
        if labels.get(&entry.state) != Some(&entry.arrival) {
            continue;
        }
        if entry.state.node == route.goal && entry.interval.end() == End::Forever {
            let plan = reconstruct_plan(
                route,
                snapshot.token(),
                graph.version(),
                entry.arrival,
                entry.state,
                initial_state,
                &predecessors,
            );
            verify_plan(graph, snapshot, route, &plan).map_err(|error| {
                HybridPlannerError::Planner(PlannerError::InternalInvariantViolation(error))
            })?;
            let verification_budget = remaining_model_budget(request.model_budget, model_work);
            let verification_work = match verify_hybrid_plan_with_view(
                graph,
                snapshot,
                request,
                &plan,
                model,
                verification_budget,
                model_entries,
            ) {
                Ok(work) => work,
                Err(HybridVerificationError::Model(ModelErrorKind::BudgetExhausted)) => {
                    return Ok(hybrid_budget_result(
                        context.stats,
                        model_work,
                        Some(ModelErrorKind::BudgetExhausted),
                    ));
                }
                Err(error) => return Err(HybridPlannerError::Verification(error)),
            };
            model_work = add_model_work(model_work, verification_work)
                .map_err(HybridPlannerError::Planner)?;
            let quality = if model.complete() && !uncertain {
                HybridQuality::ExactModelEarliest
            } else {
                HybridQuality::EarliestInCertifiedWindows
            };
            return Ok(HybridPlanOutcome::Found {
                plan,
                stats: HybridSearchStats {
                    search: context.stats,
                    model: model_work,
                },
                quality,
            });
        }
        context.stats.expanded_states = checked_increment(context.stats.expanded_states)
            .map_err(HybridPlannerError::Planner)?;
        let outgoing: Vec<_> = graph
            .outgoing(entry.state.node)
            .filter(|edge| route.allowed.allows_edge(edge.id) && route.allowed.allows_node(edge.to))
            .cloned()
            .collect();
        for edge in outgoing {
            let destinations =
                match node_intervals(edge.to, &mut context, &mut model_work, &mut uncertain)? {
                    Some(intervals) => intervals,
                    None => {
                        context.stats.exhausted_budget = Some(SearchWorkKind::BoundaryExaminations);
                        return Ok(hybrid_budget_result(
                            context.stats,
                            model_work,
                            model_exhausted.then_some(ModelErrorKind::BudgetExhausted),
                        ));
                    }
                };
            let departures = if let Some(windows) = edge_windows.get(&edge.id) {
                windows.clone()
            } else {
                let resource_safe = match context
                    .edge_intervals(edge.id)
                    .map_err(HybridPlannerError::Planner)?
                {
                    CacheResult::Ready(intervals) => intervals,
                    CacheResult::BudgetExhausted => {
                        context.stats.exhausted_budget = Some(SearchWorkKind::BoundaryExaminations);
                        return Ok(hybrid_budget_result(context.stats, model_work, None));
                    }
                };
                let end = route
                    .latest_arrival
                    .checked_add(DurationTicks::new(1).map_err(|_| {
                        HybridPlannerError::Planner(PlannerError::ArithmeticOverflow)
                    })?)
                    .map_err(|_| HybridPlannerError::Planner(PlannerError::ArithmeticOverflow))?;
                let bounds = Interval::finite(route.start_at, end)
                    .map_err(|_| HybridPlannerError::Planner(PlannerError::ArithmeticOverflow))?;
                let partition: DeparturePartition = match model.departures_with_view(
                    edge.id,
                    edge.duration,
                    bounds,
                    model_entries,
                    &mut model_work,
                    request.model_budget,
                ) {
                    Ok(partition) => partition,
                    Err(ModelErrorKind::BudgetExhausted) => {
                        return Ok(hybrid_budget_result(
                            context.stats,
                            model_work,
                            Some(ModelErrorKind::BudgetExhausted),
                        ));
                    }
                    Err(error) => return Err(HybridPlannerError::Model(error)),
                };
                validate_departure_partition(&partition).map_err(HybridPlannerError::Model)?;
                uncertain |= partition.spans.iter().any(|span| {
                    matches!(
                        span.kind,
                        SpanKind::ConservativeBlock | SpanKind::Undetermined
                    )
                });
                let windows =
                    intersect_departure_windows(&resource_safe, &partition, edge.duration)
                        .map_err(HybridPlannerError::Model)?;
                edge_windows.insert(edge.id, windows.clone());
                windows
            };
            for (destination_index, destination_interval) in
                destinations.iter().copied().enumerate()
            {
                if !context
                    .consume_successor()
                    .map_err(HybridPlannerError::Planner)?
                {
                    context.stats.exhausted_budget = Some(SearchWorkKind::SuccessorExaminations);
                    return Ok(hybrid_budget_result(context.stats, model_work, None));
                }
                let mut best = None;
                for departure_window in departures.iter().copied() {
                    if !context
                        .consume_successor()
                        .map_err(HybridPlannerError::Planner)?
                    {
                        context.stats.exhausted_budget =
                            Some(SearchWorkKind::SuccessorExaminations);
                        return Ok(hybrid_budget_result(context.stats, model_work, None));
                    }
                    if let Some(depart) = earliest_hybrid_departure(
                        entry.arrival,
                        entry.interval,
                        edge.duration,
                        departure_window,
                        destination_interval,
                        route.latest_arrival,
                    ) {
                        best = Some(depart);
                        break;
                    }
                }
                let Some(depart) = best else { continue };
                let arrive = depart
                    .checked_add(edge.duration)
                    .map_err(|_| HybridPlannerError::Planner(PlannerError::ArithmeticOverflow))?;
                let state = StateKey {
                    node: edge.to,
                    interval_index: destination_index,
                };
                if labels.get(&state).is_none_or(|current| arrive < *current) {
                    context
                        .push_label(&mut queue, &mut labels, state, arrive, destination_interval)
                        .map_err(HybridPlannerError::Planner)?;
                    predecessors.insert(
                        state,
                        (
                            entry.state,
                            Move {
                                edge: edge.id,
                                depart,
                                arrive,
                            },
                        ),
                    );
                }
            }
        }
    }
    Ok(HybridPlanOutcome::NoPlan {
        stats: HybridSearchStats {
            search: context.stats,
            model: model_work,
        },
        quality: if model.complete() && !uncertain {
            HybridQuality::ExactNoPlan
        } else {
            HybridQuality::NoCertifiedPlan
        },
    })
}

fn hybrid_budget_result(
    stats: SearchStats,
    model: ModelWork,
    model_error: Option<ModelErrorKind>,
) -> HybridPlanOutcome {
    HybridPlanOutcome::BudgetExhausted {
        stats: HybridSearchStats {
            search: stats,
            model,
        },
        model_error,
    }
}

fn remaining_model_budget(budget: ModelBudget, work: ModelWork) -> ModelBudget {
    ModelBudget {
        view_builds: budget.view_builds.saturating_sub(work.view_builds),
        stationary_queries: budget
            .stationary_queries
            .saturating_sub(work.stationary_queries),
        departure_queries: budget
            .departure_queries
            .saturating_sub(work.departure_queries),
        validations: budget.validations.saturating_sub(work.validations),
    }
}

fn add_model_work(left: ModelWork, right: ModelWork) -> Result<ModelWork, PlannerError> {
    Ok(ModelWork {
        view_builds: left
            .view_builds
            .checked_add(right.view_builds)
            .ok_or(PlannerError::ArithmeticOverflow)?,
        stationary_queries: left
            .stationary_queries
            .checked_add(right.stationary_queries)
            .ok_or(PlannerError::ArithmeticOverflow)?,
        departure_queries: left
            .departure_queries
            .checked_add(right.departure_queries)
            .ok_or(PlannerError::ArithmeticOverflow)?,
        validations: left
            .validations
            .checked_add(right.validations)
            .ok_or(PlannerError::ArithmeticOverflow)?,
    })
}

/// Independently validates resource claims and every model-backed route phase.
pub fn verify_hybrid_plan<M: ConstraintModel>(
    graph: &Graph,
    snapshot: &Snapshot,
    request: &HybridPlanRequest,
    plan: &Plan,
    model: &M,
    budget: ModelBudget,
) -> Result<ModelWork, HybridVerificationError> {
    verify_hybrid_plan_with_view(graph, snapshot, request, plan, model, budget, &[])
}

/// Independently validates a route while exposing published model occupancies
/// to view-aware model implementations. Entries should exclude the requesting
/// owner's replaceable commitments.
pub fn verify_hybrid_plan_with_view<M: ConstraintModel>(
    graph: &Graph,
    snapshot: &Snapshot,
    request: &HybridPlanRequest,
    plan: &Plan,
    model: &M,
    budget: ModelBudget,
    model_entries: &[ModelEntry],
) -> Result<ModelWork, HybridVerificationError> {
    verify_plan(graph, snapshot, &request.route, plan).map_err(HybridVerificationError::Planner)?;
    let actual = model.identity();
    let expected = ModelIdentity {
        domain: graph.domain(),
        graph: graph.version(),
        ..actual
    };
    if actual.domain != expected.domain || actual.graph != expected.graph {
        return Err(HybridVerificationError::IdentityMismatch { expected, actual });
    }
    let mut work = ModelWork::default();
    let mut current_node = request.route.start;
    let mut current_arrival = request.route.start_at;
    for movement in &plan.steps {
        let edge = graph
            .edge(movement.edge)
            .ok_or(HybridVerificationError::Planner(
                PlanValidationError::InvalidEdge {
                    index: 0,
                    edge: movement.edge,
                },
            ))?;
        let stationary = Interval::finite(current_arrival, movement.depart)
            .map_err(|_| HybridVerificationError::Model(ModelErrorKind::Malformed))?;
        let partition = model
            .stationary_with_view(current_node, stationary, model_entries, &mut work, budget)
            .map_err(HybridVerificationError::Model)?;
        check_stationary_clear(&partition)?;
        let departure_end = movement
            .depart
            .checked_add(
                DurationTicks::new(1)
                    .map_err(|_| HybridVerificationError::Model(ModelErrorKind::Malformed))?,
            )
            .map_err(|_| HybridVerificationError::Model(ModelErrorKind::Malformed))?;
        let departure_bounds = Interval::finite(movement.depart, departure_end)
            .map_err(|_| HybridVerificationError::Model(ModelErrorKind::Malformed))?;
        let departure_partition = model
            .departures_with_view(
                edge.id,
                edge.duration,
                departure_bounds,
                model_entries,
                &mut work,
                budget,
            )
            .map_err(HybridVerificationError::Model)?;
        check_departure_clear(&departure_partition)?;
        current_node = edge.to;
        current_arrival = movement.arrive;
    }
    let terminal = Interval::forever(current_arrival);
    let partition = model
        .stationary_with_view(current_node, terminal, model_entries, &mut work, budget)
        .map_err(HybridVerificationError::Model)?;
    check_stationary_clear(&partition)?;
    Ok(work)
}

fn check_stationary_clear(partition: &StationaryPartition) -> Result<(), HybridVerificationError> {
    validate_stationary_partition(partition).map_err(HybridVerificationError::Model)?;
    check_all_spans_clear(&partition.spans)
}

fn check_departure_clear(partition: &DeparturePartition) -> Result<(), HybridVerificationError> {
    validate_departure_partition(partition).map_err(HybridVerificationError::Model)?;
    check_all_spans_clear(&partition.spans)
}

fn check_all_spans_clear(spans: &[crate::ModelSpan]) -> Result<(), HybridVerificationError> {
    for span in spans {
        let outcome = match span.kind {
            SpanKind::CertifiedClear => continue,
            SpanKind::Conflict => ModelOutcome::Conflict,
            SpanKind::ConservativeBlock => ModelOutcome::ConservativeBlock,
            SpanKind::Undetermined => ModelOutcome::Undetermined,
        };
        return Err(HybridVerificationError::NotCertified(outcome));
    }
    Ok(())
}

/// Independently reconstructs, compiles, and capacity-checks a proposed route.
pub fn verify_plan(
    graph: &Graph,
    snapshot: &Snapshot,
    request: &PlanRequest,
    plan: &Plan,
) -> Result<Vec<NewClaim>, PlanValidationError> {
    if plan.source != snapshot.token() {
        return Err(PlanValidationError::WrongSnapshot);
    }
    if plan.graph_version != graph.version() {
        return Err(PlanValidationError::WrongGraphVersion);
    }
    if plan.request_id != request.id {
        return Err(PlanValidationError::WrongRequest);
    }
    if plan.owner != request.owner {
        return Err(PlanValidationError::WrongOwner);
    }
    if plan.start != request.start || plan.start_at != request.start_at {
        return Err(PlanValidationError::WrongStart);
    }
    if plan.goal != request.goal {
        return Err(PlanValidationError::WrongGoal);
    }
    graph
        .validate_filter(&request.allowed, request.start, request.goal)
        .map_err(|_| PlanValidationError::InvalidTerminal)?;
    if graph.domain() != snapshot.token().domain {
        return Err(PlanValidationError::WrongSnapshot);
    }
    if request.latest_arrival < request.start_at || request.latest_arrival.get() == u64::MAX {
        return Err(PlanValidationError::InvalidTerminal);
    }

    let mut claims = Vec::new();
    let mut current_node = request.start;
    let mut current_arrival = request.start_at;
    for (index, movement) in plan.steps.iter().enumerate() {
        let Some(edge) = graph.edge(movement.edge) else {
            return Err(PlanValidationError::InvalidEdge {
                index,
                edge: movement.edge,
            });
        };
        if !request.allowed.allows_edge(edge.id)
            || !request.allowed.allows_node(edge.from)
            || !request.allowed.allows_node(edge.to)
        {
            return Err(PlanValidationError::InvalidEdge {
                index,
                edge: movement.edge,
            });
        }
        if edge.from != current_node {
            return Err(PlanValidationError::DisconnectedRoute { index });
        }
        if movement.depart.get() <= current_arrival.get() {
            return Err(PlanValidationError::InsufficientDwell { index });
        }
        let expected_arrival = movement
            .depart
            .checked_add(edge.duration)
            .map_err(|_| PlanValidationError::InvalidArrival { index })?;
        if movement.arrive != expected_arrival {
            return Err(PlanValidationError::InvalidArrival { index });
        }
        if movement.arrive > request.latest_arrival {
            return Err(PlanValidationError::BeyondHorizon { index });
        }
        let source_interval = Interval::finite(current_arrival, movement.depart)
            .map_err(|_| PlanValidationError::InsufficientDwell { index })?;
        append_claims(
            &mut claims,
            request.owner,
            graph
                .node(current_node)
                .ok_or(PlanValidationError::InvalidTerminal)?
                .hold
                .as_slice(),
            source_interval,
        );
        let transit_interval = Interval::finite(movement.depart, movement.arrive)
            .map_err(|_| PlanValidationError::InvalidArrival { index })?;
        let effective =
            graph
                .effective_demands(edge.id)
                .ok_or(PlanValidationError::InvalidEdge {
                    index,
                    edge: edge.id,
                })?;
        append_claims(
            &mut claims,
            request.owner,
            effective.as_slice(),
            transit_interval,
        );
        current_node = edge.to;
        current_arrival = movement.arrive;
    }
    if current_node != request.goal || current_arrival != plan.arrival {
        return Err(PlanValidationError::InvalidTerminal);
    }
    if plan.arrival > request.latest_arrival {
        return Err(PlanValidationError::InvalidTerminal);
    }
    let terminal = Interval::forever(plan.arrival);
    append_claims(
        &mut claims,
        request.owner,
        graph
            .node(request.goal)
            .ok_or(PlanValidationError::InvalidTerminal)?
            .hold
            .as_slice(),
        terminal,
    );
    claims.sort_by_key(|claim| {
        (
            claim.resource,
            claim.interval.start(),
            claim.interval.end(),
            claim.owner,
            claim.units,
            claim.provenance,
        )
    });
    if let Some(conflict) = snapshot
        .conflict_with(&[], &claims)
        .map_err(PlanValidationError::Ledger)?
    {
        return Err(PlanValidationError::CapacityConflict(conflict));
    }
    Ok(claims)
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
struct StateKey {
    node: NodeId,
    interval_index: usize,
}

#[derive(Clone, Copy, Debug)]
struct QueueEntry {
    arrival: Tick,
    node: NodeId,
    interval: Interval,
    sequence: u64,
    state: StateKey,
}

impl PartialEq for QueueEntry {
    fn eq(&self, other: &Self) -> bool {
        (
            self.arrival,
            self.node,
            self.interval.start(),
            self.interval.end(),
            self.sequence,
        ) == (
            other.arrival,
            other.node,
            other.interval.start(),
            other.interval.end(),
            other.sequence,
        )
    }
}

impl Eq for QueueEntry {}

impl Ord for QueueEntry {
    fn cmp(&self, other: &Self) -> Ordering {
        (
            other.arrival,
            other.node,
            other.interval.start(),
            other.interval.end(),
            other.sequence,
        )
            .cmp(&(
                self.arrival,
                self.node,
                self.interval.start(),
                self.interval.end(),
                self.sequence,
            ))
    }
}

impl PartialOrd for QueueEntry {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

enum CacheResult<T> {
    Ready(T),
    BudgetExhausted,
}

struct SearchContext<'a> {
    graph: &'a Graph,
    snapshot: &'a Snapshot,
    request: &'a PlanRequest,
    node_cache: BTreeMap<NodeId, Vec<Interval>>,
    edge_cache: BTreeMap<EdgeId, Vec<Interval>>,
    stats: SearchStats,
    next_sequence: u64,
}

impl<'a> SearchContext<'a> {
    fn new(graph: &'a Graph, snapshot: &'a Snapshot, request: &'a PlanRequest) -> Self {
        Self {
            graph,
            snapshot,
            request,
            node_cache: BTreeMap::new(),
            edge_cache: BTreeMap::new(),
            stats: SearchStats::default(),
            next_sequence: 0,
        }
    }

    fn node_intervals(&mut self, node: NodeId) -> Result<CacheResult<Vec<Interval>>, PlannerError> {
        if let Some(intervals) = self.node_cache.get(&node) {
            self.stats.cache_hits = checked_increment(self.stats.cache_hits)?;
            return Ok(CacheResult::Ready(intervals.clone()));
        }
        let demands = &self
            .graph
            .node(node)
            .ok_or(PlannerError::ArithmeticOverflow)?
            .hold;
        let query = Interval::forever(self.request.start_at);
        let result = self.compute_intervals(demands, query)?;
        let CacheResult::Ready(intervals) = result else {
            return Ok(CacheResult::BudgetExhausted);
        };
        self.retain_intervals(intervals.len())?;
        self.node_cache.insert(node, intervals.clone());
        Ok(CacheResult::Ready(intervals))
    }

    fn edge_intervals(&mut self, edge: EdgeId) -> Result<CacheResult<Vec<Interval>>, PlannerError> {
        if let Some(intervals) = self.edge_cache.get(&edge) {
            self.stats.cache_hits = checked_increment(self.stats.cache_hits)?;
            return Ok(CacheResult::Ready(intervals.clone()));
        }
        let demands = self
            .graph
            .effective_demands(edge)
            .ok_or(PlannerError::ArithmeticOverflow)?;
        let query = Interval::forever(self.request.start_at);
        let result = self.compute_intervals(demands, query)?;
        let CacheResult::Ready(intervals) = result else {
            return Ok(CacheResult::BudgetExhausted);
        };
        self.retain_intervals(intervals.len())?;
        self.edge_cache.insert(edge, intervals.clone());
        Ok(CacheResult::Ready(intervals))
    }

    fn compute_intervals(
        &mut self,
        demands: &DemandSet,
        query: Interval,
    ) -> Result<CacheResult<Vec<Interval>>, PlannerError> {
        self.stats.interval_queries = checked_increment(self.stats.interval_queries)?;
        let remaining = self
            .request
            .budget
            .boundary_examinations
            .checked_sub(self.stats.boundary_examinations)
            .ok_or(PlannerError::ArithmeticOverflow)?;
        match self.snapshot.safe_intervals_with_boundary_budget(
            self.request.owner,
            demands,
            query,
            remaining,
        ) {
            Ok((intervals, examined)) => {
                self.stats.boundary_examinations = self
                    .stats
                    .boundary_examinations
                    .checked_add(examined)
                    .ok_or(PlannerError::ArithmeticOverflow)?;
                Ok(CacheResult::Ready(intervals))
            }
            Err(SafeIntervalError::Model(error)) => Err(PlannerError::Model(error)),
            Err(SafeIntervalError::BudgetExceeded { completed }) => {
                self.stats.boundary_examinations = self
                    .stats
                    .boundary_examinations
                    .checked_add(completed)
                    .ok_or(PlannerError::ArithmeticOverflow)?;
                Ok(CacheResult::BudgetExhausted)
            }
        }
    }

    fn consume_successor(&mut self) -> Result<bool, PlannerError> {
        if self.stats.successor_examinations == self.request.budget.successor_examinations {
            return Ok(false);
        }
        self.stats.successor_examinations = checked_increment(self.stats.successor_examinations)?;
        Ok(true)
    }

    fn retain_intervals(&mut self, count: usize) -> Result<(), PlannerError> {
        let count = u64::try_from(count).map_err(|_| PlannerError::ArithmeticOverflow)?;
        let total = self
            .stats
            .cached_intervals
            .checked_add(count)
            .ok_or(PlannerError::ArithmeticOverflow)?;
        if total > self.graph.limits().cached_intervals_per_search {
            return Err(PlannerError::Model(ModelError::LimitExceeded {
                kind: crate::LimitKind::CachedIntervalsPerSearch,
                limit: self.graph.limits().cached_intervals_per_search,
                actual: total,
            }));
        }
        self.stats.cached_intervals = total;
        Ok(())
    }

    fn push_label(
        &mut self,
        queue: &mut BinaryHeap<QueueEntry>,
        labels: &mut BTreeMap<StateKey, Tick>,
        state: StateKey,
        arrival: Tick,
        interval: Interval,
    ) -> Result<(), PlannerError> {
        labels.insert(state, arrival);
        let sequence = self.next_sequence;
        self.next_sequence = self
            .next_sequence
            .checked_add(1)
            .ok_or(PlannerError::ArithmeticOverflow)?;
        queue.push(QueueEntry {
            arrival,
            node: state.node,
            interval,
            sequence,
            state,
        });
        self.stats.generated_labels = checked_increment(self.stats.generated_labels)?;
        let length = u64::try_from(queue.len()).map_err(|_| PlannerError::ArithmeticOverflow)?;
        self.stats.peak_heap_length = self.stats.peak_heap_length.max(length);
        Ok(())
    }
}

fn validate_request(
    graph: &Graph,
    snapshot: &Snapshot,
    request: &PlanRequest,
) -> Result<(), PlannerError> {
    if graph.domain() != snapshot.token().domain {
        return Err(PlannerError::WrongDomain);
    }
    if request.latest_arrival < request.start_at {
        return Err(PlannerError::InvalidRequest(
            RequestError::HorizonBeforeStart,
        ));
    }
    if request.latest_arrival.get() == u64::MAX {
        return Err(PlannerError::InvalidRequest(RequestError::HorizonAtMaximum));
    }
    graph
        .validate_filter(&request.allowed, request.start, request.goal)
        .map_err(|error| PlannerError::InvalidRequest(RequestError::InvalidEndpoint(error)))
}

fn earliest_departure(
    arrival: Tick,
    source: Interval,
    duration: DurationTicks,
    edge: Interval,
    destination: Interval,
    horizon: Tick,
) -> Option<Tick> {
    let duration_value = duration.get();
    if duration_value > horizon.get() {
        return None;
    }
    let minimum_dwell = arrival.get().checked_add(1)?;
    let mut depart = minimum_dwell.max(edge.start().get());
    depart = depart.max(destination.start().get().saturating_sub(duration_value));
    if let End::Finite(source_end) = source.end() {
        if depart > source_end.get() {
            return None;
        }
    }
    if depart > horizon.get() - duration_value {
        return None;
    }
    let arrive = depart.checked_add(duration_value)?;
    if !end_at_least(edge.end(), arrive) || arrive < destination.start().get() {
        return None;
    }
    let dwell_end = arrive.checked_add(1)?;
    if !end_at_least(destination.end(), dwell_end) {
        return None;
    }
    Some(Tick::new(depart))
}

fn earliest_hybrid_departure(
    arrival: Tick,
    source: Interval,
    duration: DurationTicks,
    departures: Interval,
    destination: Interval,
    horizon: Tick,
) -> Option<Tick> {
    let duration = duration.get();
    let minimum_dwell = arrival.get().checked_add(1)?;
    let mut depart = minimum_dwell.max(departures.start().get());
    depart = depart.max(destination.start().get().saturating_sub(duration));
    if let End::Finite(source_end) = source.end() {
        if depart > source_end.get() {
            return None;
        }
    }
    if let End::Finite(departure_end) = departures.end() {
        if depart >= departure_end.get() {
            return None;
        }
    }
    if depart > horizon.get().checked_sub(duration)? {
        return None;
    }
    let arrive = depart.checked_add(duration)?;
    if arrive < destination.start().get()
        || !end_at_least(destination.end(), arrive.checked_add(1)?)
    {
        return None;
    }
    Some(Tick::new(depart))
}

fn end_at_least(end: End, tick: u64) -> bool {
    match end {
        End::Finite(bound) => tick <= bound.get(),
        End::Forever => true,
    }
}

fn append_claims(
    output: &mut Vec<NewClaim>,
    owner: OwnerId,
    demands: &[crate::Demand],
    interval: Interval,
) {
    for demand in demands {
        output.push(NewClaim {
            owner,
            resource: demand.resource,
            units: demand.units,
            interval,
            provenance: Provenance::Standalone,
        });
    }
}

fn reconstruct_plan(
    request: &PlanRequest,
    source: SnapshotToken,
    graph_version: crate::GraphVersion,
    arrival: Tick,
    goal: StateKey,
    start: StateKey,
    predecessors: &BTreeMap<StateKey, (StateKey, Move)>,
) -> Plan {
    let mut steps = Vec::new();
    let mut current = goal;
    while current != start {
        let Some((previous, movement)) = predecessors.get(&current) else {
            break;
        };
        steps.push(*movement);
        current = *previous;
    }
    steps.reverse();
    Plan {
        request_id: request.id,
        owner: request.owner,
        source,
        graph_version,
        start: request.start,
        start_at: request.start_at,
        goal: request.goal,
        arrival,
        steps,
    }
}

fn checked_increment(value: u64) -> Result<u64, PlannerError> {
    value.checked_add(1).ok_or(PlannerError::ArithmeticOverflow)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graph::{Edge, Node};
    use crate::model::{ModelIdentity, ModelSpan, ScriptedModel};
    use crate::{ConfigurationId, ModelVersion, ProfileId};
    use crate::{
        Demand, DomainId, GraphVersion, Ledger, ModelLimits, ResourceCatalog, ResourceDefinition,
        ResourceId, Transaction,
    };
    use core::num::NonZeroU32;

    fn demand(resource: u64) -> Demand {
        Demand {
            resource: ResourceId::new(resource),
            units: NonZeroU32::new(1).expect("one"),
        }
    }

    fn fixture(
        blocks: &[(u64, u64, u64)],
        horizon: u64,
        allowed_edges: Option<&[u64]>,
    ) -> (Graph, Ledger, PlanRequest) {
        let limits = ModelLimits::default();
        let catalog = ResourceCatalog::new(
            (10..=60).step_by(10).map(|id| ResourceDefinition {
                id: ResourceId::new(id),
                capacity: NonZeroU32::new(1).expect("one"),
            }),
            limits,
        )
        .expect("catalog");
        let hold = |id| DemandSet::new(alloc::vec![demand(id)], &catalog, limits).expect("hold");
        let nodes = alloc::vec![
            Node {
                id: NodeId::new(1),
                hold: hold(10)
            },
            Node {
                id: NodeId::new(2),
                hold: hold(20)
            },
            Node {
                id: NodeId::new(3),
                hold: hold(30)
            },
        ];
        let transit =
            |id| DemandSet::new(alloc::vec![demand(id)], &catalog, limits).expect("transit");
        let edges = alloc::vec![
            Edge {
                id: EdgeId::new(7),
                from: NodeId::new(1),
                to: NodeId::new(2),
                duration: DurationTicks::new(3).expect("duration"),
                transit: transit(40)
            },
            Edge {
                id: EdgeId::new(8),
                from: NodeId::new(2),
                to: NodeId::new(1),
                duration: DurationTicks::new(3).expect("duration"),
                transit: transit(40)
            },
            Edge {
                id: EdgeId::new(9),
                from: NodeId::new(2),
                to: NodeId::new(3),
                duration: DurationTicks::new(2).expect("duration"),
                transit: transit(50)
            },
            Edge {
                id: EdgeId::new(10),
                from: NodeId::new(3),
                to: NodeId::new(2),
                duration: DurationTicks::new(2).expect("duration"),
                transit: transit(50)
            },
            Edge {
                id: EdgeId::new(11),
                from: NodeId::new(1),
                to: NodeId::new(3),
                duration: DurationTicks::new(8).expect("duration"),
                transit: transit(60)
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
        let mut ledger = Ledger::new(DomainId::new(1), catalog);
        if !blocks.is_empty() {
            let add = blocks
                .iter()
                .map(|(resource, start, end)| NewClaim {
                    owner: OwnerId::new(99),
                    resource: ResourceId::new(*resource),
                    units: NonZeroU32::new(1).expect("one"),
                    interval: Interval::finite(Tick::new(*start), Tick::new(*end))
                        .expect("interval"),
                    provenance: Provenance::Standalone,
                })
                .collect();
            let token = ledger.snapshot().token();
            ledger
                .try_commit(Transaction {
                    expected: token,
                    remove: alloc::vec![],
                    add,
                })
                .expect("blocks");
        }
        let allowed = AccessFilter {
            allowed_nodes: None,
            allowed_edges: allowed_edges.map(|ids| ids.iter().map(|id| EdgeId::new(*id)).collect()),
        };
        let request = PlanRequest {
            id: RequestId::new(1),
            owner: OwnerId::new(1),
            start: NodeId::new(1),
            goal: NodeId::new(2),
            start_at: Tick::new(0),
            latest_arrival: Tick::new(horizon),
            allowed,
            budget: SearchBudget {
                queue_pops: 100_000,
                successor_examinations: 100_000,
                boundary_examinations: 100_000,
            },
        };
        (graph, ledger, request)
    }

    #[test]
    fn hybrid_sipp_waits_for_certified_departure_and_preserves_quality() {
        let (graph, ledger, route) = fixture(&[], 15, Some(&[7]));
        let stationary = [1, 2, 3]
            .into_iter()
            .map(|node| {
                (
                    NodeId::new(node),
                    alloc::vec![ModelSpan {
                        start: Tick::new(0),
                        end: End::Forever,
                        kind: SpanKind::CertifiedClear
                    }],
                )
            })
            .collect();
        let departures = [(
            EdgeId::new(7),
            alloc::vec![
                ModelSpan {
                    start: Tick::new(0),
                    end: End::Finite(Tick::new(5)),
                    kind: SpanKind::Conflict
                },
                ModelSpan {
                    start: Tick::new(5),
                    end: End::Finite(Tick::new(16)),
                    kind: SpanKind::CertifiedClear
                },
            ],
        )]
        .into_iter()
        .collect();
        let model = ScriptedModel::new_complete(
            ModelIdentity {
                domain: DomainId::new(1),
                graph: GraphVersion::new(1),
                profile: ProfileId::new(4),
                configuration: ConfigurationId::new(5),
                model: ModelVersion::new(6),
            },
            stationary,
            departures,
        );
        let request = HybridPlanRequest {
            route,
            model_budget: ModelBudget {
                stationary_queries: 4,
                departure_queries: 2,
                ..ModelBudget::default()
            },
        };
        let outcome =
            hybrid_plan(&graph, &ledger.snapshot(), &request, &model).expect("hybrid search");
        let HybridPlanOutcome::Found { plan, quality, .. } = outcome else {
            panic!("expected a route")
        };
        assert_eq!(plan.steps[0].depart, Tick::new(5));
        assert_eq!(plan.arrival, Tick::new(8));
        assert_eq!(quality, HybridQuality::ExactModelEarliest);
        verify_hybrid_plan(
            &graph,
            &ledger.snapshot(),
            &request,
            &plan,
            &model,
            request.model_budget,
        )
        .expect("independent hybrid verification");
        let unknown_model = ScriptedModel::new(
            model.identity(),
            [1, 2, 3]
                .into_iter()
                .map(|node| {
                    (
                        NodeId::new(node),
                        alloc::vec![ModelSpan {
                            start: Tick::new(0),
                            end: End::Forever,
                            kind: SpanKind::CertifiedClear
                        }],
                    )
                })
                .collect(),
            [(
                EdgeId::new(7),
                alloc::vec![ModelSpan {
                    start: Tick::new(0),
                    end: End::Finite(Tick::new(16)),
                    kind: SpanKind::Undetermined
                }],
            )]
            .into_iter()
            .collect(),
        );
        let unknown_outcome =
            hybrid_plan(&graph, &ledger.snapshot(), &request, &unknown_model).unwrap();
        assert!(matches!(
            unknown_outcome,
            HybridPlanOutcome::NoPlan {
                quality: HybridQuality::NoCertifiedPlan,
                ..
            }
        ));
        let exhausted_request = HybridPlanRequest {
            route: request.route.clone(),
            model_budget: ModelBudget {
                stationary_queries: 3,
                departure_queries: 0,
                ..ModelBudget::default()
            },
        };
        let exhausted =
            hybrid_plan(&graph, &ledger.snapshot(), &exhausted_request, &model).unwrap();
        assert!(matches!(
            exhausted,
            HybridPlanOutcome::BudgetExhausted {
                model_error: Some(ModelErrorKind::BudgetExhausted),
                ..
            }
        ));
    }

    #[test]
    fn hybrid_sipp_matches_independent_enumeration_for_10k_seeded_models() {
        let (graph, ledger, route) = fixture(&[(40, 3, 6)], 15, Some(&[7]));
        let identity = ModelIdentity {
            domain: DomainId::new(1),
            graph: GraphVersion::new(1),
            profile: ProfileId::new(12),
            configuration: ConfigurationId::new(13),
            model: ModelVersion::new(14),
        };
        let request = HybridPlanRequest {
            route,
            model_budget: ModelBudget {
                stationary_queries: 4,
                departure_queries: 2,
                ..ModelBudget::default()
            },
        };
        let snapshot = ledger.snapshot();
        let mut seed = 0x243f_6a88_85a3_08d3_u64;
        for case in 0..10_000 {
            let mut kinds = [SpanKind::Conflict; 16];
            for kind in &mut kinds {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                *kind = if seed & 1 == 0 {
                    SpanKind::CertifiedClear
                } else {
                    SpanKind::Conflict
                };
            }
            let mut spans = Vec::new();
            let mut start = 0;
            for index in 1..=16 {
                if index == 16 || kinds[index] != kinds[start] {
                    spans.push(ModelSpan {
                        start: Tick::new(start as u64),
                        end: End::Finite(Tick::new(index as u64)),
                        kind: kinds[start],
                    });
                    start = index;
                }
            }
            let stationary = [1, 2, 3]
                .into_iter()
                .map(|node| {
                    (
                        NodeId::new(node),
                        alloc::vec![ModelSpan {
                            start: Tick::new(0),
                            end: End::Forever,
                            kind: SpanKind::CertifiedClear
                        }],
                    )
                })
                .collect();
            let model = ScriptedModel::new_complete(
                identity,
                stationary,
                [(EdgeId::new(7), spans)].into_iter().collect(),
            );
            let expected = (1..=12).find(|depart| {
                kinds[*depart as usize] == SpanKind::CertifiedClear
                    && (*depart >= 6 || *depart + 3 <= 3)
            });
            let actual = hybrid_plan(&graph, &snapshot, &request, &model).unwrap();
            match (expected, actual) {
                (
                    Some(depart),
                    HybridPlanOutcome::Found {
                        plan,
                        quality: HybridQuality::ExactModelEarliest,
                        ..
                    },
                ) => assert_eq!(plan.steps[0].depart.get(), depart, "case={case}"),
                (
                    None,
                    HybridPlanOutcome::NoPlan {
                        quality: HybridQuality::ExactNoPlan,
                        ..
                    },
                ) => {}
                (expected, result) => {
                    panic!("case={case} expected={expected:?}, result={result:?}")
                }
            }
        }
    }

    fn found(graph: &Graph, ledger: &Ledger, request: &PlanRequest) -> Plan {
        match plan(graph, &ledger.snapshot(), request).expect("plan") {
            PlanOutcome::Found { plan, .. } => plan,
            result => panic!("expected a plan, got {result:?}"),
        }
    }

    #[test]
    fn p01_earliest_route_and_terminal_hold() {
        let (graph, mut ledger, mut request) = fixture(&[], 20, None);
        request.goal = NodeId::new(3);
        let proposal = found(&graph, &ledger, &request);
        assert_eq!(proposal.arrival, Tick::new(7));
        assert_eq!(
            proposal.steps,
            alloc::vec![
                Move {
                    edge: EdgeId::new(7),
                    depart: Tick::new(1),
                    arrive: Tick::new(4)
                },
                Move {
                    edge: EdgeId::new(9),
                    depart: Tick::new(5),
                    arrive: Tick::new(7)
                }
            ]
        );
        let claims =
            verify_plan(&graph, &ledger.snapshot(), &request, &proposal).expect("verified");
        assert!(
            claims
                .iter()
                .any(|claim| claim.resource == ResourceId::new(30)
                    && claim.interval == Interval::forever(Tick::new(7)))
        );
        let token = ledger.snapshot().token();
        ledger
            .try_commit(Transaction {
                expected: token,
                remove: alloc::vec![],
                add: claims,
            })
            .expect("commit");
    }

    #[test]
    fn p02_p03_and_p13_reservation_boundaries() {
        let (graph, ledger, request) = fixture(&[(40, 0, 6)], 20, Some(&[7]));
        let proposal = found(&graph, &ledger, &request);
        assert_eq!(
            proposal.steps[0],
            Move {
                edge: EdgeId::new(7),
                depart: Tick::new(6),
                arrive: Tick::new(9)
            }
        );
        let (graph, ledger, request) = fixture(&[(20, 5, 10)], 20, Some(&[7]));
        assert_eq!(found(&graph, &ledger, &request).arrival, Tick::new(13));
        let (graph, ledger, request) = fixture(&[(40, 4, 6)], 20, Some(&[7]));
        assert_eq!(
            found(&graph, &ledger, &request).steps[0].arrive,
            Tick::new(4)
        );
        let (graph, ledger, request) = fixture(&[(40, 3, 6)], 20, Some(&[7]));
        assert_eq!(
            found(&graph, &ledger, &request).steps[0].depart,
            Tick::new(6)
        );
    }

    #[test]
    fn p04_p05_p06_and_p11_outcomes() {
        let (graph, ledger, request) = fixture(&[(10, 0, 1)], 20, Some(&[7]));
        assert!(matches!(
            plan(&graph, &ledger.snapshot(), &request),
            Ok(PlanOutcome::NoPlanWithinHorizon { .. })
        ));
        let (graph, ledger, mut request) = fixture(&[], 20, Some(&[7, 8]));
        request.goal = NodeId::new(3);
        assert!(matches!(
            plan(&graph, &ledger.snapshot(), &request),
            Ok(PlanOutcome::NoPlanWithinHorizon { .. })
        ));
        request.allowed.allowed_nodes =
            Some([NodeId::new(1), NodeId::new(2)].into_iter().collect());
        assert!(matches!(
            plan(&graph, &ledger.snapshot(), &request),
            Err(PlannerError::InvalidRequest(_))
        ));
        let (graph, ledger, mut request) = fixture(&[], 3, Some(&[7]));
        assert!(matches!(
            plan(&graph, &ledger.snapshot(), &request),
            Ok(PlanOutcome::NoPlanWithinHorizon { .. })
        ));
        request.latest_arrival = Tick::new(4);
        assert_eq!(found(&graph, &ledger, &request).arrival, Tick::new(4));
        request.budget.queue_pops = 0;
        assert!(
            matches!(plan(&graph, &ledger.snapshot(), &request), Ok(PlanOutcome::BudgetExhausted { stats }) if stats.queue_pops == 0)
        );
        request.budget.queue_pops = 100;
        request.budget.boundary_examinations = 0;
        assert!(
            matches!(plan(&graph, &ledger.snapshot(), &request), Ok(PlanOutcome::BudgetExhausted { stats }) if stats.boundary_examinations == 0)
        );
        request.budget.boundary_examinations = 100;
        request.budget.successor_examinations = 0;
        assert!(
            matches!(plan(&graph, &ledger.snapshot(), &request), Ok(PlanOutcome::BudgetExhausted { stats }) if stats.successor_examinations == 0)
        );
        request.start = request.goal;
        request.budget.queue_pops = 1;
        request.budget.successor_examinations = 0;
        assert!(matches!(
            plan(&graph, &ledger.snapshot(), &request),
            Ok(PlanOutcome::Found { .. })
        ));
    }

    #[test]
    fn p07_start_goal_and_p08_tied_edges() {
        let (graph, ledger, mut request) = fixture(&[], 20, None);
        request.goal = request.start;
        let proposal = found(&graph, &ledger, &request);
        assert!(proposal.steps.is_empty());
        assert_eq!(proposal.arrival, Tick::new(0));
        let limits = ModelLimits {
            edges: 10,
            ..ModelLimits::default()
        };
        let catalog = ledger.snapshot().catalog().clone();
        let (mut tied_graph, _, mut tied_request) = fixture(&[], 20, Some(&[6, 7]));
        let mut edges = tied_graph.edges().cloned().collect::<Vec<_>>();
        edges.push(Edge {
            id: EdgeId::new(6),
            from: NodeId::new(1),
            to: NodeId::new(2),
            duration: DurationTicks::new(3).expect("duration"),
            transit: DemandSet::new(alloc::vec![demand(40)], &catalog, limits).expect("transit"),
        });
        let nodes = tied_graph.nodes().cloned().collect::<Vec<_>>();
        tied_graph = Graph::new(
            DomainId::new(1),
            GraphVersion::new(1),
            &catalog,
            nodes,
            edges,
            limits,
        )
        .expect("tied graph");
        tied_request.allowed.allowed_edges =
            Some([EdgeId::new(6), EdgeId::new(7)].into_iter().collect());
        let proposal = found(
            &tied_graph,
            &Ledger::new(DomainId::new(1), catalog.clone()),
            &tied_request,
        );
        assert_eq!(proposal.steps[0].edge, EdgeId::new(6));
        let reversed_catalog = catalog.clone();
        let mut reversed_nodes = tied_graph.nodes().cloned().collect::<Vec<_>>();
        let mut reversed_edges = tied_graph.edges().cloned().collect::<Vec<_>>();
        reversed_nodes.reverse();
        reversed_edges.reverse();
        let reversed = Graph::new(
            DomainId::new(1),
            GraphVersion::new(1),
            &reversed_catalog,
            reversed_nodes,
            reversed_edges,
            limits,
        )
        .expect("permuted graph");
        let repeated = found(
            &reversed,
            &Ledger::new(DomainId::new(1), reversed_catalog),
            &tied_request,
        );
        assert_eq!(proposal, repeated);
    }

    #[test]
    fn p07_finite_goal_visit_is_not_terminal() {
        let (graph, ledger, mut request) = fixture(&[(10, 4, 5)], 20, Some(&[7, 8]));
        request.start = NodeId::new(1);
        request.goal = NodeId::new(1);
        let proposal = found(&graph, &ledger, &request);
        assert_eq!(proposal.arrival, Tick::new(8));
        assert_eq!(
            proposal
                .steps
                .iter()
                .map(|movement| movement.edge)
                .collect::<Vec<_>>(),
            alloc::vec![EdgeId::new(7), EdgeId::new(8)]
        );
    }

    #[test]
    fn p09_sparse_gap_and_verifier_rejects_mutations() {
        let (graph, mut ledger, mut request) =
            fixture(&[(40, 0, 1_000_000_000_000)], 1_000_000_000_003, Some(&[7]));
        let proposal = found(&graph, &ledger, &request);
        assert_eq!(proposal.steps[0].depart, Tick::new(1_000_000_000_000));
        let stats = match plan(&graph, &ledger.snapshot(), &request).expect("repeat") {
            PlanOutcome::Found { stats, .. } => stats,
            _ => panic!("expected a plan"),
        };
        assert!(
            stats.boundary_examinations < 20,
            "sparse work grew with tick distance"
        );
        let snapshot = ledger.snapshot();
        let mut forged = proposal.clone();
        forged.steps[0].arrive = Tick::new(3);
        assert!(verify_plan(&graph, &snapshot, &request, &forged).is_err());
        forged = proposal.clone();
        forged.owner = OwnerId::new(2);
        assert!(verify_plan(&graph, &snapshot, &request, &forged).is_err());
        forged = proposal.clone();
        forged.graph_version = GraphVersion::new(2);
        assert!(verify_plan(&graph, &snapshot, &request, &forged).is_err());
        forged = proposal.clone();
        forged.request_id = RequestId::new(2);
        assert!(verify_plan(&graph, &snapshot, &request, &forged).is_err());
        forged = proposal.clone();
        forged.source.revision = crate::Revision::new(0);
        assert!(verify_plan(&graph, &snapshot, &request, &forged).is_err());
        forged = proposal.clone();
        forged.steps[0].edge = EdgeId::new(999);
        assert!(verify_plan(&graph, &snapshot, &request, &forged).is_err());
        forged = proposal.clone();
        forged.steps[0].depart = request.start_at;
        assert!(verify_plan(&graph, &snapshot, &request, &forged).is_err());
        forged = proposal.clone();
        forged.goal = NodeId::new(3);
        assert!(verify_plan(&graph, &snapshot, &request, &forged).is_err());
        let token = snapshot.token();
        ledger
            .try_commit(Transaction {
                expected: token,
                remove: alloc::vec![],
                add: alloc::vec![NewClaim {
                    owner: OwnerId::new(99),
                    resource: ResourceId::new(60),
                    units: NonZeroU32::new(1).expect("one"),
                    interval: Interval::finite(Tick::new(0), Tick::new(1)).expect("interval"),
                    provenance: Provenance::Standalone,
                }],
            })
            .expect("advance revision");
        assert!(verify_plan(&graph, &ledger.snapshot(), &request, &proposal).is_err());
        request.latest_arrival = Tick::new(1_000_000_000_002);
        assert!(matches!(
            plan(&graph, &snapshot, &request),
            Ok(PlanOutcome::NoPlanWithinHorizon { .. })
        ));
    }

    #[test]
    fn p10_max_tick_and_p12_verifier_mutations() {
        let (graph, ledger, mut request) = fixture(&[], u64::MAX - 1, Some(&[7]));
        request.start_at = Tick::new(u64::MAX - 5);
        request.latest_arrival = Tick::new(u64::MAX - 1);
        let proposal = found(&graph, &ledger, &request);
        assert_eq!(proposal.steps[0].arrive, Tick::new(u64::MAX - 1));
        request.latest_arrival = Tick::new(u64::MAX);
        assert!(matches!(
            plan(&graph, &ledger.snapshot(), &request),
            Err(PlannerError::InvalidRequest(_))
        ));
        request.start_at = Tick::new(u64::MAX - 4);
        request.latest_arrival = Tick::new(u64::MAX - 1);
        assert!(matches!(
            plan(&graph, &ledger.snapshot(), &request),
            Ok(PlanOutcome::NoPlanWithinHorizon { .. })
        ));
    }

    #[test]
    fn configured_cache_limit_is_enforced_separately_from_search_budgets() {
        let (base, ledger, request) = fixture(&[], 20, Some(&[7]));
        let limits = ModelLimits {
            cached_intervals_per_search: 1,
            ..ModelLimits::default()
        };
        let graph = Graph::new(
            base.domain(),
            base.version(),
            ledger.snapshot().catalog(),
            base.nodes().cloned(),
            base.edges().cloned(),
            limits,
        )
        .expect("limited graph");
        assert!(matches!(
            plan(&graph, &ledger.snapshot(), &request),
            Err(PlannerError::Model(ModelError::LimitExceeded {
                kind: crate::LimitKind::CachedIntervalsPerSearch,
                limit: 1,
                actual: 2,
            }))
        ));
    }

    #[test]
    fn exact_work_budgets_succeed_and_one_less_exhausts() {
        let (graph, ledger, mut request) = fixture(&[], 4, Some(&[7]));
        let snapshot = ledger.snapshot();
        let baseline = match plan(&graph, &snapshot, &request).expect("baseline") {
            PlanOutcome::Found { stats, .. } => stats,
            result => panic!("expected baseline plan, got {result:?}"),
        };
        request.budget = SearchBudget {
            queue_pops: baseline.queue_pops,
            successor_examinations: baseline.successor_examinations,
            boundary_examinations: baseline.boundary_examinations,
        };
        assert!(matches!(
            plan(&graph, &snapshot, &request),
            Ok(PlanOutcome::Found { .. })
        ));

        request.budget.queue_pops -= 1;
        assert!(matches!(
            plan(&graph, &snapshot, &request),
            Ok(PlanOutcome::BudgetExhausted { stats }) if stats.queue_pops == request.budget.queue_pops
        ));
        request.budget.queue_pops = baseline.queue_pops;

        request.budget.successor_examinations -= 1;
        assert!(matches!(
            plan(&graph, &snapshot, &request),
            Ok(PlanOutcome::BudgetExhausted { stats }) if stats.successor_examinations == request.budget.successor_examinations
        ));
        request.budget.successor_examinations = baseline.successor_examinations;

        request.budget.boundary_examinations -= 1;
        assert!(matches!(
            plan(&graph, &snapshot, &request),
            Ok(PlanOutcome::BudgetExhausted { stats }) if stats.boundary_examinations == request.budget.boundary_examinations
        ));
    }

    fn tick_enumerating_oracle(
        graph: &Graph,
        snapshot: &Snapshot,
        request: &PlanRequest,
    ) -> Option<Tick> {
        let mut frontier = alloc::vec![(request.start, request.start_at, Vec::<Move>::new())];
        let mut best = None;
        let mut index = 0;
        while index < frontier.len() {
            let (node, arrival, steps) = frontier[index].clone();
            index += 1;
            if node == request.goal {
                let candidate = Plan {
                    request_id: request.id,
                    owner: request.owner,
                    source: snapshot.token(),
                    graph_version: graph.version(),
                    start: request.start,
                    start_at: request.start_at,
                    goal: request.goal,
                    arrival,
                    steps: steps.clone(),
                };
                if verify_plan(graph, snapshot, request, &candidate).is_ok()
                    && best.is_none_or(|current| arrival < current)
                {
                    best = Some(arrival);
                }
            }
            for edge in graph.outgoing(node) {
                if !request.allowed.allows_edge(edge.id) || !request.allowed.allows_node(edge.to) {
                    continue;
                }
                let Some(first_departure) = arrival.get().checked_add(1) else {
                    continue;
                };
                let Some(last_departure) = request
                    .latest_arrival
                    .get()
                    .checked_sub(edge.duration.get())
                else {
                    continue;
                };
                if first_departure > last_departure {
                    continue;
                }
                for depart in first_departure..=last_departure {
                    let Some(arrive) = depart.checked_add(edge.duration.get()) else {
                        continue;
                    };
                    let mut next = steps.clone();
                    next.push(Move {
                        edge: edge.id,
                        depart: Tick::new(depart),
                        arrive: Tick::new(arrive),
                    });
                    frontier.push((edge.to, Tick::new(arrive), next));
                }
            }
        }
        best
    }

    #[test]
    fn sipp_matches_independent_tick_enumeration_on_seeded_cases() {
        let mut seed = 0x5eed_u64;
        for case in 0..10_000_u64 {
            let mut blocks = Vec::new();
            for _ in 0..(seed % 4) {
                seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
                let resource = [10, 20, 30, 40, 50, 60][(seed as usize) % 6];
                let start = (seed >> 8) % 7;
                let end = start + 1 + ((seed >> 16) % (7 - start));
                blocks.push((resource, start, end));
            }
            let horizon = 6 + (case % 3);
            let (graph, ledger, mut request) = fixture(&blocks, horizon, None);
            request.goal = NodeId::new(3);
            let snapshot = ledger.snapshot();
            let expected = tick_enumerating_oracle(&graph, &snapshot, &request);
            let actual = match plan(&graph, &snapshot, &request).expect("bounded SIPP") {
                PlanOutcome::Found { plan, .. } => Some(plan.arrival),
                PlanOutcome::NoPlanWithinHorizon { .. } => None,
                PlanOutcome::BudgetExhausted { .. } => panic!("generous budget exhausted"),
            };
            assert_eq!(
                actual, expected,
                "oracle mismatch in generated case {case}: {blocks:?}"
            );
        }
    }
}
