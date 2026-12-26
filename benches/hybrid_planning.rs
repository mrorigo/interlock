//! Scripted hybrid SIPP scaling by temporal departure partition size.

use std::collections::BTreeMap;
use std::hint::black_box;
use std::num::NonZeroU32;
use std::time::Instant;

use interlock::coordinator::Coordinator;
use interlock::coordinator::StationaryEvidence;
use interlock::execution::ExecutionCoordinator;
use interlock::graph::{AccessFilter, Edge, Graph, Node};
use interlock::hybrid::{HybridCoordinator, NewExternalModelOccupancy};
use interlock::hybrid_execution::HybridExecutionCoordinator;
use interlock::ledger::Ledger;
use interlock::model::{
    IdentityModel, ModelBudget, ModelIdentity, ModelSpan, Phase, ScriptedModel, SpanKind,
};
use interlock::planner::{
    HybridPlanOutcome, HybridPlanRequest, HybridQuality, PlanRequest, SearchBudget, hybrid_plan,
};
use interlock::resource::{Demand, DemandSet, ResourceCatalog, ResourceDefinition};
use interlock::{
    ConfigurationId, DomainId, DurationTicks, EdgeId, End, GraphVersion, ModelLimits, ModelVersion,
    NodeId, OwnerId, ProfileId, RequestId, Tick,
};

const SAMPLES: usize = 31;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!(
        "workload,partition_spans,unknown_stride,samples,p50_ns,p95_ns,p99_ns,max_ns,operations,successes,unknowns"
    );
    for (span_count, unknown_stride) in [
        (2_u64, 0_u64),
        (32, 0),
        (512, 0),
        (2048, 0),
        (2048, 100),
        (2048, 2),
    ] {
        let limits = ModelLimits::default();
        let domain = DomainId::new(1);
        let version = GraphVersion::new(1);
        let catalog = ResourceCatalog::new([], limits)?;
        let empty = DemandSet::new(Vec::new(), &catalog, limits)?;
        let graph = Graph::new_hybrid(
            domain,
            version,
            &catalog,
            [
                Node {
                    id: NodeId::new(1),
                    hold: empty.clone(),
                },
                Node {
                    id: NodeId::new(2),
                    hold: empty.clone(),
                },
            ],
            [Edge {
                id: EdgeId::new(1),
                from: NodeId::new(1),
                to: NodeId::new(2),
                duration: DurationTicks::new(1)?,
                transit: empty,
            }],
            limits,
        )?;
        let ledger = Ledger::new(domain, catalog);
        let partition_end = span_count + 1;
        let mut departure_spans = Vec::with_capacity(partition_end as usize);
        for start in 0..partition_end {
            departure_spans.push(ModelSpan {
                start: Tick::new(start),
                end: End::Finite(Tick::new(start + 1)),
                kind: if unknown_stride != 0 && start % unknown_stride == 0 {
                    SpanKind::Undetermined
                } else if start % 2 == 0 {
                    SpanKind::Conflict
                } else {
                    SpanKind::CertifiedClear
                },
            });
        }
        let stationary = [
            (
                NodeId::new(1),
                vec![ModelSpan {
                    start: Tick::new(0),
                    end: End::Forever,
                    kind: SpanKind::CertifiedClear,
                }],
            ),
            (
                NodeId::new(2),
                vec![ModelSpan {
                    start: Tick::new(0),
                    end: End::Forever,
                    kind: SpanKind::CertifiedClear,
                }],
            ),
        ]
        .into_iter()
        .collect::<BTreeMap<_, _>>();
        let departures = [(EdgeId::new(1), departure_spans)].into_iter().collect();
        let model = ScriptedModel::new_complete(
            ModelIdentity {
                domain,
                graph: version,
                profile: ProfileId::new(1),
                configuration: ConfigurationId::new(1),
                model: ModelVersion::new(1),
            },
            stationary,
            departures,
        );
        let request = HybridPlanRequest {
            route: PlanRequest {
                id: RequestId::new(1),
                owner: OwnerId::new(1),
                start: NodeId::new(1),
                goal: NodeId::new(2),
                start_at: Tick::new(0),
                latest_arrival: Tick::new(span_count),
                allowed: AccessFilter::default(),
                budget: SearchBudget {
                    queue_pops: 10_000,
                    successor_examinations: 10_000,
                    boundary_examinations: 10_000,
                },
            },
            model_budget: ModelBudget {
                stationary_queries: 10_000,
                departure_queries: 10_000,
                ..ModelBudget::default()
            },
        };
        let snapshot = ledger.snapshot();
        let mut timings = Vec::with_capacity(SAMPLES);
        let mut operations = 0;
        let mut successes = 0;
        let mut unknowns = 0;
        for _ in 0..SAMPLES {
            let start = Instant::now();
            let outcome = hybrid_plan(&graph, &snapshot, &request, &model)
                .map_err(|error| format!("hybrid planner failed: {error:?}"))?;
            timings.push(start.elapsed().as_nanos());
            match outcome {
                HybridPlanOutcome::Found { stats, quality, .. } => {
                    successes += 1;
                    if quality != HybridQuality::ExactModelEarliest {
                        unknowns += 1;
                    }
                    operations = stats.search.successor_examinations
                        + stats.model.stationary_queries
                        + stats.model.departure_queries;
                }
                HybridPlanOutcome::NoPlan { .. } | HybridPlanOutcome::BudgetExhausted { .. } => {}
            }
            black_box(operations);
        }
        timings.sort_unstable();
        let p50 = timings[timings.len() * 50 / 100];
        let p95 = timings[(timings.len() * 95 / 100).min(timings.len() - 1)];
        let p99 = timings[(timings.len() * 99 / 100).min(timings.len() - 1)];
        println!(
            "scripted_hybrid_sipp,{span_count},{unknown_stride},{SAMPLES},{p50},{p95},{p99},{},{operations},{successes},{unknowns}",
            timings[timings.len() - 1]
        );
    }
    hybrid_external_batch_workloads()?;
    hybrid_live_gate_workload()?;
    Ok(())
}

fn hybrid_external_batch_workloads() -> Result<(), Box<dyn std::error::Error>> {
    for entries in [10_u64, 100, 1_000, 10_000] {
        let limits = ModelLimits::default();
        let domain = DomainId::new(1);
        let version = GraphVersion::new(1);
        let catalog = ResourceCatalog::new([], limits)?;
        let empty = DemandSet::new(Vec::new(), &catalog, limits)?;
        let graph = Graph::new_hybrid(
            domain,
            version,
            &catalog,
            [
                Node {
                    id: NodeId::new(1),
                    hold: empty.clone(),
                },
                Node {
                    id: NodeId::new(2),
                    hold: empty.clone(),
                },
            ],
            [Edge {
                id: EdgeId::new(1),
                from: NodeId::new(1),
                to: NodeId::new(2),
                duration: DurationTicks::new(1)?,
                transit: empty,
            }],
            limits,
        )?;
        let coordinator = Coordinator::new(graph, Ledger::new(domain, catalog))?;
        let model = ScriptedModel::new_complete(
            ModelIdentity {
                domain,
                graph: version,
                profile: ProfileId::new(1),
                configuration: ConfigurationId::new(1),
                model: ModelVersion::new(1),
            },
            BTreeMap::new(),
            BTreeMap::new(),
        );
        let authority = HybridCoordinator::new(coordinator, model)
            .map_err(|error| format!("hybrid coordinator creation failed: {error:?}"))?;
        let additions = (0..entries)
            .map(|index| {
                Ok(NewExternalModelOccupancy {
                    owner: OwnerId::new(index + 1),
                    phase: Phase::External,
                    interval: interlock::Interval::finite(
                        Tick::new(index * 2),
                        Tick::new(index * 2 + 1),
                    )?,
                })
            })
            .collect::<Result<Vec<_>, interlock::TimeError>>()?;
        let mut timings = Vec::with_capacity(SAMPLES);
        let mut successes = 0;
        for _ in 0..SAMPLES {
            let mut candidate = authority.clone();
            let token = candidate.snapshot().coordinator().token();
            let start = Instant::now();
            let result = candidate.add_external_occupancies(
                token,
                &additions,
                ModelBudget {
                    validations: 1,
                    ..ModelBudget::default()
                },
            );
            timings.push(start.elapsed().as_nanos());
            if result.is_ok() {
                successes += 1;
            }
        }
        timings.sort_unstable();
        let p50 = timings[timings.len() * 50 / 100];
        let p95 = timings[(timings.len() * 95 / 100).min(timings.len() - 1)];
        let p99 = timings[(timings.len() * 99 / 100).min(timings.len() - 1)];
        println!(
            "hybrid_external_batch_commit,{entries},none,{SAMPLES},{p50},{p95},{p99},{},{entries},{successes},0",
            timings[timings.len() - 1]
        );
    }
    Ok(())
}

fn hybrid_live_gate_workload() -> Result<(), Box<dyn std::error::Error>> {
    let limits = ModelLimits::default();
    let domain = DomainId::new(1);
    let version = GraphVersion::new(1);
    let catalog = ResourceCatalog::new(
        [1_u64, 2, 3].map(|id| ResourceDefinition {
            id: interlock::ResourceId::new(id),
            capacity: NonZeroU32::MIN,
        }),
        limits,
    )?;
    let demand = |resource| {
        DemandSet::new(
            vec![Demand {
                resource: interlock::ResourceId::new(resource),
                units: NonZeroU32::MIN,
            }],
            &catalog,
            limits,
        )
    };
    let graph = Graph::new_hybrid(
        domain,
        version,
        &catalog,
        [
            Node {
                id: NodeId::new(1),
                hold: demand(1)?,
            },
            Node {
                id: NodeId::new(2),
                hold: demand(2)?,
            },
        ],
        [Edge {
            id: EdgeId::new(1),
            from: NodeId::new(1),
            to: NodeId::new(2),
            duration: DurationTicks::new(1)?,
            transit: demand(3)?,
        }],
        limits,
    )?;
    let identity = ModelIdentity {
        domain,
        graph: version,
        profile: ProfileId::new(1),
        configuration: ConfigurationId::new(1),
        model: ModelVersion::new(1),
    };
    let coordinator = Coordinator::new(graph, Ledger::new(domain, catalog))
        .map_err(|error| format!("coordinator creation failed: {error:?}"))?;
    let execution = ExecutionCoordinator::new(coordinator)
        .map_err(|error| format!("execution coordinator creation failed: {error:?}"))?;
    let mut authority = HybridExecutionCoordinator::new(execution, IdentityModel::new(identity))
        .map_err(|error| format!("hybrid execution coordinator creation failed: {error:?}"))?;
    let evidence = StationaryEvidence {
        owner: OwnerId::new(1),
        node: NodeId::new(1),
        observed_at: Tick::new(0),
    };
    let budget = ModelBudget {
        stationary_queries: 10,
        departure_queries: 10,
        validations: 10,
        ..ModelBudget::default()
    };
    let initial = authority.snapshot();
    authority
        .register(
            initial.execution().coordinator().token(),
            initial.execution().gate_revision(),
            evidence,
            budget,
        )
        .map_err(|error| format!("hybrid owner registration failed: {error:?}"))?;
    let request = PlanRequest {
        id: RequestId::new(1),
        owner: OwnerId::new(1),
        start: NodeId::new(1),
        goal: NodeId::new(2),
        start_at: Tick::new(0),
        latest_arrival: Tick::new(10),
        allowed: AccessFilter::default(),
        budget: SearchBudget {
            queue_pops: 100,
            successor_examinations: 100,
            boundary_examinations: 100,
        },
    };
    let HybridPlanOutcome::Found { plan, .. } = authority
        .propose(&request, evidence, budget)
        .map_err(|error| format!("hybrid proposal failed: {error:?}"))?
    else {
        return Err("hybrid live-gate workload did not produce a route".into());
    };
    let gate = authority.snapshot().execution().gate_revision();
    let receipt = authority
        .commit_plan(gate, &request, evidence, plan, budget)
        .map_err(|error| format!("hybrid plan commit failed: {error:?}"))?;
    let mut timings = Vec::with_capacity(SAMPLES);
    let mut successes = 0;
    for _ in 0..SAMPLES {
        let mut candidate = authority.clone();
        let start = Instant::now();
        let result =
            candidate.authorize_step(OwnerId::new(1), receipt.plan_id, 0, Tick::new(1), budget);
        timings.push(start.elapsed().as_nanos());
        if result.is_ok() {
            successes += 1;
        }
    }
    timings.sort_unstable();
    let p50 = timings[timings.len() * 50 / 100];
    let p95 = timings[(timings.len() * 95 / 100).min(timings.len() - 1)];
    let p99 = timings[(timings.len() * 99 / 100).min(timings.len() - 1)];
    println!(
        "hybrid_live_gate_validation,1,none,{SAMPLES},{p50},{p95},{p99},{},1,{successes},0",
        timings[timings.len() - 1]
    );
    Ok(())
}
