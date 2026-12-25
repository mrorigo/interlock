//! Reproducible coordination workloads with CSV latency and logical-work summaries.

use std::hint::black_box;
use std::num::NonZeroU32;
use std::time::Instant;

use interlock::coordinator::{Coordinator, StationaryEvidence};
use interlock::execution::{ArrivalEvidence, ExecutionCoordinator};
use interlock::graph::{Edge, Graph, Node};
use interlock::ledger::{Ledger, NewClaim, Transaction};
use interlock::multi::{BatchBudget, BatchOutcome, BatchRequest};
use interlock::planner::{PlanOutcome, PlanRequest, SearchBudget};
use interlock::resource::{Demand, DemandSet, ResourceCatalog, ResourceDefinition};
use interlock::{
    DomainId, DurationTicks, EdgeId, GraphVersion, ModelLimits, NodeId, OwnerId, Provenance,
    RequestId, ResourceId, Tick,
};

const SAMPLES: usize = 31;

#[derive(Clone, Copy)]
struct ResultCounters {
    operations: u64,
    success: bool,
    budget_exhausted: bool,
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!(
        "workload,parameters,samples,p50_ns,p95_ns,p99_ns,max_ns,operations,successes,budget_exhaustions,throughput_ops_s"
    );
    ledger_workloads()?;
    overlapping_owner_workloads()?;
    sparse_workloads()?;
    planner_workloads()?;
    batch_workloads()?;
    execution_workload()?;
    adversarial_workload()?;
    Ok(())
}

fn ledger_workloads() -> Result<(), Box<dyn std::error::Error>> {
    for count in [1_000_u64, 10_000, 100_000] {
        for resource_count in [1_u64, 100, 1_000] {
            let limits = ModelLimits::default();
            let catalog = ResourceCatalog::new(
                (1..=resource_count).map(|id| ResourceDefinition {
                    id: ResourceId::new(id),
                    capacity: NonZeroU32::new(1).expect("one"),
                }),
                limits,
            )?;
            let additions = (0..count)
                .map(|index| NewClaim {
                    owner: OwnerId::new(index + 1),
                    resource: ResourceId::new(index % resource_count + 1),
                    units: NonZeroU32::new(1).expect("one"),
                    interval: interlock::Interval::finite(
                        Tick::new(index * 3),
                        Tick::new(index * 3 + 1),
                    )
                    .expect("interval"),
                    provenance: Provenance::Standalone,
                })
                .collect();
            let mut base = Ledger::new(DomainId::new(1), catalog.clone());
            base.try_commit(Transaction {
                expected: base.snapshot().token(),
                remove: Vec::new(),
                add: additions,
            })?;
            let snapshot = base.snapshot();
            let expected = snapshot.token();
            let demand = DemandSet::new(
                vec![Demand {
                    resource: ResourceId::new(1),
                    units: NonZeroU32::new(1).expect("one"),
                }],
                &catalog,
                limits,
            )?;
            let query = interlock::Interval::finite(Tick::new(0), Tick::new(count * 3 + 2))?;
            let mut timings = Vec::with_capacity(SAMPLES);
            let mut successes = 0;
            let mut operations = 0_u64;
            for _ in 0..SAMPLES {
                let mut candidate = base.clone();
                let start = Instant::now();
                let result = candidate.try_commit(Transaction {
                    expected,
                    remove: Vec::new(),
                    add: vec![NewClaim {
                        owner: OwnerId::new(count + 1),
                        resource: ResourceId::new(1),
                        units: NonZeroU32::new(1).expect("one"),
                        interval: interlock::Interval::finite(
                            Tick::new(count * 3 + 10),
                            Tick::new(count * 3 + 11),
                        )?,
                        provenance: Provenance::Standalone,
                    }],
                });
                timings.push(start.elapsed().as_nanos());
                if result.is_ok() {
                    successes += 1;
                }
                operations = count;
            }
            emit(
                "ledger_replacement",
                &format!("claims={count};resources={resource_count};distribution=uniform_sparse"),
                timings,
                operations,
                successes,
                0,
            );
            let timings = sample(SAMPLES, || {
                let result = snapshot.safe_intervals(OwnerId::new(count + 2), &demand, query);
                ResultCounters {
                    operations: count / resource_count,
                    success: result.is_ok(),
                    budget_exhausted: false,
                }
            });
            emit(
                "ledger_safe_query",
                &format!("claims={count};resources={resource_count}"),
                timings.0,
                timings.1,
                timings.2,
                timings.3,
            );
        }
    }
    Ok(())
}

fn overlapping_owner_workloads() -> Result<(), Box<dyn std::error::Error>> {
    for count in [1_000_u64, 10_000, 100_000] {
        let limits = ModelLimits::default();
        let resource = ResourceId::new(1);
        let catalog = ResourceCatalog::new(
            [ResourceDefinition {
                id: resource,
                capacity: NonZeroU32::new(2).expect("positive capacity"),
            }],
            limits,
        )?;
        let mut base = Ledger::new(DomainId::new(3), catalog.clone());
        let claims = (0..count)
            .map(|_| NewClaim {
                owner: OwnerId::new(1),
                resource,
                units: NonZeroU32::MIN,
                interval: interlock::Interval::finite(Tick::new(0), Tick::new(100))
                    .expect("interval"),
                provenance: Provenance::Standalone,
            })
            .collect();
        base.try_commit(Transaction {
            expected: base.snapshot().token(),
            remove: Vec::new(),
            add: claims,
        })?;
        let snapshot = base.snapshot();
        let expected = snapshot.token();
        let timings = sample(SAMPLES, || {
            let mut candidate = base.clone();
            let result = candidate.try_commit(Transaction {
                expected,
                remove: Vec::new(),
                add: vec![NewClaim {
                    owner: OwnerId::new(1),
                    resource,
                    units: NonZeroU32::MIN,
                    interval: interlock::Interval::finite(Tick::new(25), Tick::new(75))
                        .expect("interval"),
                    provenance: Provenance::Standalone,
                }],
            });
            ResultCounters {
                operations: count,
                success: result.is_ok(),
                budget_exhausted: false,
            }
        });
        emit(
            "ledger_overlapping_owner_replacement",
            &format!(
                "claims={count};resources=1;distribution=fully_overlapping_same_owner;capacity=2"
            ),
            timings.0,
            timings.1,
            timings.2,
            timings.3,
        );
        let demand = DemandSet::new(
            vec![Demand {
                resource,
                units: NonZeroU32::MIN,
            }],
            &catalog,
            limits,
        )?;
        let query = interlock::Interval::finite(Tick::new(0), Tick::new(100))?;
        let timings = sample(SAMPLES, || {
            let result = snapshot.safe_intervals(OwnerId::new(2), &demand, query);
            ResultCounters {
                operations: count,
                success: result.is_ok(),
                budget_exhausted: false,
            }
        });
        emit(
            "ledger_overlapping_owner_query",
            &format!(
                "claims={count};resources=1;distribution=fully_overlapping_same_owner;capacity=2"
            ),
            timings.0,
            timings.1,
            timings.2,
            timings.3,
        );
    }
    Ok(())
}

fn sparse_workloads() -> Result<(), Box<dyn std::error::Error>> {
    for gap in [1_000_u64, 1_000_000_000_000, u64::MAX - 2] {
        let resource = ResourceId::new(1);
        let catalog = ResourceCatalog::new(
            [ResourceDefinition {
                id: resource,
                capacity: NonZeroU32::MIN,
            }],
            ModelLimits::default(),
        )?;
        let mut ledger = Ledger::new(DomainId::new(2), catalog.clone());
        ledger.try_commit(Transaction {
            expected: ledger.snapshot().token(),
            remove: Vec::new(),
            add: vec![NewClaim {
                owner: OwnerId::new(1),
                resource,
                units: NonZeroU32::MIN,
                interval: interlock::Interval::new(
                    Tick::new(0),
                    interlock::End::Finite(Tick::new(gap)),
                )?,
                provenance: Provenance::Standalone,
            }],
        })?;
        let snapshot = ledger.snapshot();
        let demand = DemandSet::new(
            vec![Demand {
                resource,
                units: NonZeroU32::MIN,
            }],
            &catalog,
            ModelLimits::default(),
        )?;
        let query =
            interlock::Interval::new(Tick::new(0), interlock::End::Finite(Tick::new(gap + 1)))?;
        let timings = sample(SAMPLES, || ResultCounters {
            operations: 2,
            success: snapshot
                .safe_intervals(OwnerId::new(2), &demand, query)
                .is_ok(),
            budget_exhausted: false,
        });
        emit(
            "sparse_time",
            &format!("gap={gap};claims=1"),
            timings.0,
            timings.1,
            timings.2,
            timings.3,
        );
    }
    Ok(())
}

fn planner_workloads() -> Result<(), Box<dyn std::error::Error>> {
    let (graph, ledger, request) = line_model(100)?;
    let snapshot = ledger.snapshot();
    let mut work = 0_u64;
    let timings = sample(SAMPLES, || {
        match interlock::planner::plan(&graph, &snapshot, &request) {
            Ok(PlanOutcome::Found { stats, .. }) => {
                work =
                    stats.queue_pops + stats.successor_examinations + stats.boundary_examinations;
                ResultCounters {
                    operations: work,
                    success: true,
                    budget_exhausted: false,
                }
            }
            Ok(PlanOutcome::BudgetExhausted { stats }) => ResultCounters {
                operations: stats.queue_pops
                    + stats.successor_examinations
                    + stats.boundary_examinations,
                success: false,
                budget_exhausted: true,
            },
            _ => ResultCounters {
                operations: 0,
                success: false,
                budget_exhausted: false,
            },
        }
    });
    emit(
        "single_agent_line",
        "nodes=101;edges=100;claims=0",
        timings.0,
        timings.1,
        timings.2,
        timings.3,
    );
    let (graph, ledger, request) = grid_model(16)?;
    let snapshot = ledger.snapshot();
    let preflight = interlock::planner::plan(&graph, &snapshot, &request)?;
    if !matches!(preflight, PlanOutcome::Found { .. }) {
        return Err(format!("reserved grid preflight did not find a plan: {preflight:?}").into());
    }
    let timings = sample(SAMPLES, || {
        match interlock::planner::plan(&graph, &snapshot, &request) {
            Ok(PlanOutcome::Found { stats, .. }) => ResultCounters {
                operations: stats.queue_pops
                    + stats.successor_examinations
                    + stats.boundary_examinations,
                success: true,
                budget_exhausted: false,
            },
            Ok(PlanOutcome::BudgetExhausted { stats }) => ResultCounters {
                operations: stats.queue_pops
                    + stats.successor_examinations
                    + stats.boundary_examinations,
                success: false,
                budget_exhausted: true,
            },
            _ => ResultCounters {
                operations: 0,
                success: false,
                budget_exhausted: false,
            },
        }
    });
    emit(
        "reserved_grid",
        "side=16;nodes=256;directed_edges=960;blocked_edges=480;block_until=10",
        timings.0,
        timings.1,
        timings.2,
        timings.3,
    );
    Ok(())
}

fn batch_workloads() -> Result<(), Box<dyn std::error::Error>> {
    for owners in [20_u64, 100, 500, 1_000] {
        let timings = sample(SAMPLES, || {
            let Ok((mut coordinator, requests)) = independent_batch(owners) else {
                return ResultCounters {
                    operations: 0,
                    success: false,
                    budget_exhausted: false,
                };
            };
            let outcome = coordinator.propose_batch(
                &requests,
                BatchBudget {
                    queue_pops: owners * 100,
                    successor_examinations: owners * 1_000,
                    boundary_examinations: owners * 1_000,
                },
                &[],
            );
            match outcome {
                Ok(BatchOutcome::Found { proposal, stats }) => {
                    let success = coordinator.commit_batch(proposal).is_ok();
                    ResultCounters {
                        operations: stats.total.queue_pops
                            + stats.total.successor_examinations
                            + stats.total.boundary_examinations,
                        success,
                        budget_exhausted: false,
                    }
                }
                Ok(BatchOutcome::BudgetExhausted { stats, .. }) => ResultCounters {
                    operations: stats.total.queue_pops
                        + stats.total.successor_examinations
                        + stats.total.boundary_examinations,
                    success: false,
                    budget_exhausted: true,
                },
                _ => ResultCounters {
                    operations: 0,
                    success: false,
                    budget_exhausted: false,
                },
            }
        });
        emit(
            "warehouse_batch_end_to_end",
            &format!("owners={owners};layout=independent_vertical_lanes"),
            timings.0,
            timings.1,
            timings.2,
            timings.3,
        );
    }
    Ok(())
}

fn execution_workload() -> Result<(), Box<dyn std::error::Error>> {
    let timings = sample(SAMPLES, || {
        let Ok((graph, ledger, request)) = line_model(1) else {
            return ResultCounters {
                operations: 0,
                success: false,
                budget_exhausted: false,
            };
        };
        let Ok(coordinator) = Coordinator::new(graph, ledger) else {
            return ResultCounters {
                operations: 0,
                success: false,
                budget_exhausted: false,
            };
        };
        let Ok(mut authority) = ExecutionCoordinator::new(coordinator) else {
            return ResultCounters {
                operations: 0,
                success: false,
                budget_exhausted: false,
            };
        };
        let snapshot = authority.snapshot();
        let evidence = StationaryEvidence {
            owner: OwnerId::new(1),
            node: request.start,
            observed_at: request.start_at,
        };
        if authority
            .register(
                snapshot.coordinator().token(),
                snapshot.gate_revision(),
                evidence,
            )
            .is_err()
        {
            return ResultCounters {
                operations: 0,
                success: false,
                budget_exhausted: false,
            };
        }
        let Ok(PlanOutcome::Found { plan, .. }) = authority.propose(&request, evidence) else {
            return ResultCounters {
                operations: 0,
                success: false,
                budget_exhausted: false,
            };
        };
        let Ok(receipt) = authority.commit_plan(
            authority.snapshot().gate_revision(),
            &request,
            evidence,
            plan,
        ) else {
            return ResultCounters {
                operations: 0,
                success: false,
                budget_exhausted: false,
            };
        };
        let result = authority
            .authorize_step(receipt.owner, receipt.plan_id, 0, Tick::new(1))
            .and_then(|grant| {
                authority.confirm_arrival(ArrivalEvidence {
                    owner: grant.owner,
                    grant_id: grant.id,
                    plan_id: grant.plan_id,
                    step_index: 0,
                    edge: grant.edge,
                    destination: NodeId::new(2),
                    observed_at: Tick::new(3),
                    released_resources_clear: true,
                })
            });
        black_box(authority.snapshot());
        ResultCounters {
            operations: 2,
            success: result.is_ok(),
            budget_exhausted: false,
        }
    });
    emit(
        "execution_authority_end_to_end",
        "owners=1;delayed_ticks=1",
        timings.0,
        timings.1,
        timings.2,
        timings.3,
    );
    Ok(())
}

fn adversarial_workload() -> Result<(), Box<dyn std::error::Error>> {
    let (graph, ledger, mut request) = parallel_edges(100)?;
    let snapshot = ledger.snapshot();
    let timings = sample(SAMPLES, || {
        match interlock::planner::plan(&graph, &snapshot, &request) {
            Ok(PlanOutcome::Found { stats, .. }) => ResultCounters {
                operations: stats.queue_pops
                    + stats.successor_examinations
                    + stats.boundary_examinations,
                success: true,
                budget_exhausted: false,
            },
            Ok(PlanOutcome::BudgetExhausted { stats }) => ResultCounters {
                operations: stats.queue_pops
                    + stats.successor_examinations
                    + stats.boundary_examinations,
                success: false,
                budget_exhausted: true,
            },
            _ => ResultCounters {
                operations: 0,
                success: false,
                budget_exhausted: false,
            },
        }
    });
    emit(
        "adversarial_parallel_edges",
        "edges=100;successor_budget=10000",
        timings.0,
        timings.1,
        timings.2,
        timings.3,
    );
    request.budget.successor_examinations = 0;
    let exhausted = sample(SAMPLES, || {
        match interlock::planner::plan(&graph, &snapshot, &request) {
            Ok(PlanOutcome::BudgetExhausted { stats }) => ResultCounters {
                operations: stats.queue_pops
                    + stats.successor_examinations
                    + stats.boundary_examinations,
                success: false,
                budget_exhausted: true,
            },
            Ok(PlanOutcome::Found { stats, .. }) => ResultCounters {
                operations: stats.queue_pops
                    + stats.successor_examinations
                    + stats.boundary_examinations,
                success: true,
                budget_exhausted: false,
            },
            _ => ResultCounters {
                operations: 0,
                success: false,
                budget_exhausted: false,
            },
        }
    });
    emit(
        "adversarial_budget_exhaustion",
        "edges=100;successor_budget=0",
        exhausted.0,
        exhausted.1,
        exhausted.2,
        exhausted.3,
    );
    Ok(())
}

fn sample<F>(count: usize, mut run: F) -> (Vec<u128>, u64, usize, usize)
where
    F: FnMut() -> ResultCounters,
{
    let mut samples = Vec::with_capacity(count);
    let mut operations = 0_u64;
    let mut successes = 0;
    let mut exhausted = 0;
    for _ in 0..count {
        let start = Instant::now();
        let result = black_box(run());
        samples.push(start.elapsed().as_nanos());
        operations = operations.saturating_add(result.operations);
        successes += usize::from(result.success);
        exhausted += usize::from(result.budget_exhausted);
    }
    (samples, operations / count as u64, successes, exhausted)
}

fn emit(
    name: &str,
    parameters: &str,
    mut values: Vec<u128>,
    operations: u64,
    successes: usize,
    exhausted: usize,
) {
    values.sort_unstable();
    let percentile = |p: usize| {
        let position = (values.len() - 1) * p;
        let lower = position / 100;
        let remainder = position % 100;
        let low = values[lower];
        let high = values[(lower + 1).min(values.len() - 1)];
        low + (high - low) * remainder as u128 / 100
    };
    let p50 = percentile(50);
    let throughput = (u128::from(operations) * 1_000_000_000)
        .checked_div(p50)
        .unwrap_or(0);
    println!(
        "{name},\"{parameters};allocator=system_uninstrumented\",{},{},{},{},{},{},{},{},{}",
        values.len(),
        p50,
        percentile(95),
        percentile(99),
        values[values.len() - 1],
        operations,
        successes,
        exhausted,
        throughput
    );
}

fn line_model(length: u64) -> Result<(Graph, Ledger, PlanRequest), Box<dyn std::error::Error>> {
    let node_count = length + 1;
    let resource_count = node_count + length;
    let catalog = ResourceCatalog::new(
        (1..=resource_count).map(|id| ResourceDefinition {
            id: ResourceId::new(id),
            capacity: NonZeroU32::MIN,
        }),
        ModelLimits::default(),
    )?;
    let demand = |id| {
        DemandSet::new(
            vec![Demand {
                resource: ResourceId::new(id),
                units: NonZeroU32::MIN,
            }],
            &catalog,
            ModelLimits::default(),
        )
    };
    let nodes = (0..=length)
        .map(|index| {
            Ok(Node {
                id: NodeId::new(index + 1),
                hold: demand(index + 1)?,
            })
        })
        .collect::<Result<Vec<_>, interlock::ModelError>>()?;
    let edges = (0..length)
        .map(|index| {
            Ok(Edge {
                id: EdgeId::new(index + 1),
                from: NodeId::new(index + 1),
                to: NodeId::new(index + 2),
                duration: DurationTicks::new(1)?,
                transit: demand(node_count + index + 1)?,
            })
        })
        .collect::<Result<Vec<_>, Box<dyn std::error::Error>>>()?;
    let graph = Graph::new(
        DomainId::new(10),
        GraphVersion::new(1),
        &catalog,
        nodes,
        edges,
        ModelLimits::default(),
    )?;
    let ledger = Ledger::new(DomainId::new(10), catalog);
    let request = PlanRequest {
        id: RequestId::new(1),
        owner: OwnerId::new(1),
        start: NodeId::new(1),
        goal: NodeId::new(node_count),
        start_at: Tick::new(0),
        latest_arrival: Tick::new(length * 3 + 2),
        allowed: interlock::graph::AccessFilter::all(),
        budget: SearchBudget {
            queue_pops: 100_000,
            successor_examinations: 100_000,
            boundary_examinations: 100_000,
        },
    };
    Ok((graph, ledger, request))
}

fn grid_model(side: u64) -> Result<(Graph, Ledger, PlanRequest), Box<dyn std::error::Error>> {
    let node_count = side * side;
    let edge_count = side * (side - 1) * 4;
    let catalog = ResourceCatalog::new(
        (1..=node_count + edge_count).map(|id| ResourceDefinition {
            id: ResourceId::new(id),
            capacity: NonZeroU32::MIN,
        }),
        ModelLimits::default(),
    )?;
    let demand = |id| {
        DemandSet::new(
            vec![Demand {
                resource: ResourceId::new(id),
                units: NonZeroU32::MIN,
            }],
            &catalog,
            ModelLimits::default(),
        )
    };
    let nodes = (0..node_count)
        .map(|index| {
            Ok(Node {
                id: NodeId::new(index + 1),
                hold: demand(index + 1)?,
            })
        })
        .collect::<Result<Vec<_>, interlock::ModelError>>()?;
    let mut edges = Vec::with_capacity(edge_count as usize);
    for row in 0..side {
        for column in 0..side {
            let from = row * side + column + 1;
            if column + 1 < side {
                edges.push((from, from + 1));
                edges.push((from + 1, from));
            }
            if row + 1 < side {
                edges.push((from, from + side));
                edges.push((from + side, from));
            }
        }
    }
    let graph_edges = edges
        .iter()
        .enumerate()
        .map(|(index, (from, to))| {
            Ok(Edge {
                id: EdgeId::new(index as u64 + 1),
                from: NodeId::new(*from),
                to: NodeId::new(*to),
                duration: DurationTicks::new(1)?,
                transit: demand(node_count + index as u64 + 1)?,
            })
        })
        .collect::<Result<Vec<_>, Box<dyn std::error::Error>>>()?;
    let graph = Graph::new(
        DomainId::new(13),
        GraphVersion::new(1),
        &catalog,
        nodes,
        graph_edges,
        ModelLimits::default(),
    )?;
    let mut ledger = Ledger::new(DomainId::new(13), catalog);
    ledger.try_commit(Transaction {
        expected: ledger.snapshot().token(),
        remove: Vec::new(),
        add: edges
            .iter()
            .enumerate()
            .filter(|(index, _)| index % 2 == 1)
            .map(|(index, _)| NewClaim {
                owner: OwnerId::new(2),
                resource: ResourceId::new(node_count + index as u64 + 1),
                units: NonZeroU32::MIN,
                interval: interlock::Interval::finite(Tick::new(0), Tick::new(10))
                    .expect("interval"),
                provenance: Provenance::Standalone,
            })
            .collect(),
    })?;
    let request = PlanRequest {
        id: RequestId::new(2),
        owner: OwnerId::new(1),
        start: NodeId::new(1),
        goal: NodeId::new(node_count),
        start_at: Tick::new(0),
        latest_arrival: Tick::new(64),
        allowed: interlock::graph::AccessFilter::all(),
        budget: SearchBudget {
            queue_pops: 100_000,
            successor_examinations: 100_000,
            boundary_examinations: 100_000,
        },
    };
    Ok((graph, ledger, request))
}

fn independent_batch(
    owners: u64,
) -> Result<(Coordinator, Vec<BatchRequest>), Box<dyn std::error::Error>> {
    let resource_count = owners * 3;
    let catalog = ResourceCatalog::new(
        (1..=resource_count).map(|id| ResourceDefinition {
            id: ResourceId::new(id),
            capacity: NonZeroU32::MIN,
        }),
        ModelLimits::default(),
    )?;
    let demand = |id| {
        DemandSet::new(
            vec![Demand {
                resource: ResourceId::new(id),
                units: NonZeroU32::MIN,
            }],
            &catalog,
            ModelLimits::default(),
        )
    };
    let mut nodes = Vec::new();
    let mut edges = Vec::new();
    let mut coordinator_nodes = Vec::new();
    let mut requests = Vec::new();
    for index in 0..owners {
        let start = index * 2 + 1;
        let goal = start + 1;
        nodes.push(Node {
            id: NodeId::new(start),
            hold: demand(index * 2 + 1)?,
        });
        nodes.push(Node {
            id: NodeId::new(goal),
            hold: demand(index * 2 + 2)?,
        });
        edges.push(Edge {
            id: EdgeId::new(index + 1),
            from: NodeId::new(start),
            to: NodeId::new(goal),
            duration: DurationTicks::new(1)?,
            transit: demand(owners * 2 + index + 1)?,
        });
        coordinator_nodes.push((OwnerId::new(index + 1), start));
        requests.push(BatchRequest {
            request: PlanRequest {
                id: RequestId::new(index + 1),
                owner: OwnerId::new(index + 1),
                start: NodeId::new(start),
                goal: NodeId::new(goal),
                start_at: Tick::new(0),
                latest_arrival: Tick::new(4),
                allowed: interlock::graph::AccessFilter::all(),
                budget: SearchBudget {
                    queue_pops: 100,
                    successor_examinations: 100,
                    boundary_examinations: 100,
                },
            },
            priority: i64::try_from(owners - index)?,
            evidence: StationaryEvidence {
                owner: OwnerId::new(index + 1),
                node: NodeId::new(start),
                observed_at: Tick::new(0),
            },
        });
    }
    let graph = Graph::new(
        DomainId::new(11),
        GraphVersion::new(1),
        &catalog,
        nodes,
        edges,
        ModelLimits::default(),
    )?;
    let mut coordinator = Coordinator::new(graph, Ledger::new(DomainId::new(11), catalog))?;
    for (owner, node) in coordinator_nodes {
        coordinator.register(
            coordinator.snapshot().token(),
            StationaryEvidence {
                owner,
                node: NodeId::new(node),
                observed_at: Tick::new(0),
            },
        )?;
    }
    Ok((coordinator, requests))
}

fn parallel_edges(count: u64) -> Result<(Graph, Ledger, PlanRequest), Box<dyn std::error::Error>> {
    let resource_count = count + 2;
    let catalog = ResourceCatalog::new(
        (1..=resource_count).map(|id| ResourceDefinition {
            id: ResourceId::new(id),
            capacity: NonZeroU32::MIN,
        }),
        ModelLimits::default(),
    )?;
    let demand = |id| {
        DemandSet::new(
            vec![Demand {
                resource: ResourceId::new(id),
                units: NonZeroU32::MIN,
            }],
            &catalog,
            ModelLimits::default(),
        )
    };
    let graph = Graph::new(
        DomainId::new(12),
        GraphVersion::new(1),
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
        (0..count)
            .map(|i| {
                Ok(Edge {
                    id: EdgeId::new(i + 1),
                    from: NodeId::new(1),
                    to: NodeId::new(2),
                    duration: DurationTicks::new(1)?,
                    transit: demand(i + 3)?,
                })
            })
            .collect::<Result<Vec<_>, Box<dyn std::error::Error>>>()?,
        ModelLimits::default(),
    )?;
    let ledger = Ledger::new(DomainId::new(12), catalog);
    let request = PlanRequest {
        id: RequestId::new(1),
        owner: OwnerId::new(1),
        start: NodeId::new(1),
        goal: NodeId::new(2),
        start_at: Tick::new(0),
        latest_arrival: Tick::new(3),
        allowed: interlock::graph::AccessFilter::all(),
        budget: SearchBudget {
            queue_pops: 1000,
            successor_examinations: 10_000,
            boundary_examinations: 10_000,
        },
    };
    Ok((graph, ledger, request))
}
