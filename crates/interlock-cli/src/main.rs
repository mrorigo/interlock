// Rust guideline compliant 2026-12-25
#![forbid(unsafe_code)]

//! Versioned JSON scenario validation and single-agent planning commands.

use std::collections::BTreeSet;
use std::fs::File;
use std::io::Read;
use std::num::NonZeroU32;
use std::path::Path;
use std::process::ExitCode;

use interlock::graph::{AccessFilter, Edge, Graph, Node};
use interlock::planner::{PlanOutcome, PlanRequest, SearchBudget, plan};
use interlock::{
    DECISION_VERSION, Demand, DemandSet, DomainId, DurationTicks, EdgeId, GraphVersion, Ledger,
    ModelLimits, NodeId, OwnerId, RequestId, ResourceCatalog, ResourceDefinition, ResourceId,
    Transaction,
};
use serde::{Deserialize, Serialize};

const MAX_INPUT_BYTES: u64 = 32 * 1024 * 1024;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Scenario {
    schema_version: u32,
    domain: String,
    graph_version: String,
    resources: Vec<ResourceDto>,
    nodes: Vec<NodeDto>,
    edges: Vec<EdgeDto>,
    claims: Vec<ClaimDto>,
    request: RequestDto,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ResourceDto {
    id: String,
    capacity: u32,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct DemandDto {
    resource: String,
    units: u32,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct NodeDto {
    id: String,
    hold: Vec<DemandDto>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct EdgeDto {
    id: String,
    from: String,
    to: String,
    duration: String,
    transit: Vec<DemandDto>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ClaimDto {
    owner: String,
    resource: String,
    units: u32,
    start: String,
    end: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RequestDto {
    id: String,
    owner: String,
    start: String,
    goal: String,
    start_at: String,
    latest_arrival: String,
    allowed_nodes: Option<Vec<String>>,
    allowed_edges: Option<Vec<String>>,
    budget: BudgetDto,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct BudgetDto {
    queue_pops: String,
    successor_examinations: String,
    boundary_examinations: String,
}

#[derive(Debug, Serialize)]
struct ResultDto {
    schema_version: u32,
    decision_version: u32,
    result: &'static str,
    source: Option<SourceDto>,
    arrival: Option<String>,
    steps: Vec<StepDto>,
    claims: Vec<OutputClaimDto>,
    stats: StatsDto,
    error: Option<String>,
}

#[derive(Debug, Serialize)]
struct SourceDto {
    domain: String,
    revision: String,
    graph_version: String,
}

#[derive(Debug, Serialize)]
struct StepDto {
    edge: String,
    depart: String,
    arrive: String,
}

#[derive(Debug, Serialize)]
struct OutputClaimDto {
    owner: String,
    resource: String,
    units: u32,
    start: String,
    end: Option<String>,
}

#[derive(Debug, Default, Serialize)]
struct StatsDto {
    queue_pops: String,
    successor_examinations: String,
    boundary_examinations: String,
    interval_queries: String,
    cache_hits: String,
    expanded_states: String,
    generated_labels: String,
    peak_heap_length: String,
    cached_intervals: String,
}

fn main() -> ExitCode {
    match run() {
        Ok(code) => ExitCode::from(code),
        Err((code, message)) => {
            eprintln!("interlock: {message}");
            ExitCode::from(code)
        }
    }
}

fn run() -> Result<u8, (u8, String)> {
    let mut args = std::env::args().skip(1);
    let command = args
        .next()
        .ok_or_else(|| (4, "usage: interlock <plan|validate> scenario.json".into()))?;
    let filename = args
        .next()
        .ok_or_else(|| (4, "missing scenario path".into()))?;
    if args.next().is_some() {
        return Err((4, "unexpected extra argument".into()));
    }
    if command != "plan" && command != "validate" {
        return Err((4, format!("unknown command: {command}")));
    }
    let mut bytes = Vec::new();
    File::open(Path::new(&filename))
        .map_err(|error| (4, format!("cannot open {filename}: {error}")))?
        .take(MAX_INPUT_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| (4, format!("cannot read {filename}: {error}")))?;
    if bytes.len() as u64 > MAX_INPUT_BYTES {
        return Err((4, "scenario exceeds 32 MiB input limit".into()));
    }
    let scenario: Scenario = match serde_json::from_slice(&bytes) {
        Ok(scenario) => scenario,
        Err(error) => {
            let message = format!("invalid scenario JSON: {error}");
            emit_error("invalid_input", &message);
            return Err((4, message));
        }
    };
    let built = build(scenario).map_err(|error| {
        emit_error("invalid_input", &error);
        (4, error)
    })?;
    let (graph, ledger, request) = built;
    if command == "validate" {
        println!(
            "{}",
            serde_json::to_string(&ResultDto {
                schema_version: 1,
                decision_version: DECISION_VERSION,
                result: "valid",
                source: Some(source(&ledger, graph.version())),
                arrival: None,
                steps: Vec::new(),
                claims: Vec::new(),
                stats: StatsDto::default(),
                error: None
            })
            .map_err(|error| (5, error.to_string()))?
        );
        return Ok(0);
    }
    let snapshot = ledger.snapshot();
    let outcome = match plan(&graph, &snapshot, &request) {
        Ok(outcome) => outcome,
        Err(error) => {
            let message = error.to_string();
            emit_error("invariant_error", &message);
            return Err((5, message));
        }
    };
    match outcome {
        PlanOutcome::Found { plan, stats } => {
            let claims = match interlock::planner::verify_plan(&graph, &snapshot, &request, &plan) {
                Ok(claims) => claims,
                Err(error) => {
                    let message = error.to_string();
                    emit_error("invariant_error", &message);
                    return Err((5, message));
                }
            };
            let dto = ResultDto {
                schema_version: 1,
                decision_version: DECISION_VERSION,
                result: "found",
                source: Some(source(&ledger, graph.version())),
                arrival: Some(plan.arrival.get().to_string()),
                steps: plan
                    .steps
                    .iter()
                    .map(|step| StepDto {
                        edge: step.edge.get().to_string(),
                        depart: step.depart.get().to_string(),
                        arrive: step.arrive.get().to_string(),
                    })
                    .collect(),
                claims: claims
                    .iter()
                    .map(|claim| OutputClaimDto {
                        owner: claim.owner.get().to_string(),
                        resource: claim.resource.get().to_string(),
                        units: claim.units.get(),
                        start: claim.interval.start().get().to_string(),
                        end: match claim.interval.end() {
                            interlock::End::Finite(tick) => Some(tick.get().to_string()),
                            interlock::End::Forever => None,
                        },
                    })
                    .collect(),
                stats: stats_dto(stats),
                error: None,
            };
            println!(
                "{}",
                serde_json::to_string(&dto).map_err(|error| (5, error.to_string()))?
            );
            Ok(0)
        }
        PlanOutcome::NoPlanWithinHorizon { stats } => {
            println!(
                "{}",
                serde_json::to_string(&ResultDto {
                    schema_version: 1,
                    decision_version: DECISION_VERSION,
                    result: "no_plan",
                    source: Some(source(&ledger, graph.version())),
                    arrival: None,
                    steps: Vec::new(),
                    claims: Vec::new(),
                    stats: stats_dto(stats),
                    error: None
                })
                .map_err(|error| (5, error.to_string()))?
            );
            Ok(2)
        }
        PlanOutcome::BudgetExhausted { stats } => {
            println!(
                "{}",
                serde_json::to_string(&ResultDto {
                    schema_version: 1,
                    decision_version: DECISION_VERSION,
                    result: "budget_exhausted",
                    source: Some(source(&ledger, graph.version())),
                    arrival: None,
                    steps: Vec::new(),
                    claims: Vec::new(),
                    stats: stats_dto(stats),
                    error: None
                })
                .map_err(|error| (5, error.to_string()))?
            );
            Ok(3)
        }
    }
}

fn parse_u64(value: &str, field: &str) -> Result<u64, String> {
    let parsed = value
        .parse::<u64>()
        .map_err(|_| format!("{field} must be a canonical unsigned decimal string"))?;
    if parsed.to_string() != value {
        return Err(format!(
            "{field} must be a canonical unsigned decimal string"
        ));
    }
    Ok(parsed)
}

fn build(scenario: Scenario) -> Result<(Graph, Ledger, PlanRequest), String> {
    if scenario.schema_version != 1 {
        return Err("schema_version must equal 1".into());
    }
    let limits = ModelLimits::default();
    let domain = DomainId::new(parse_u64(&scenario.domain, "domain")?);
    let version = GraphVersion::new(parse_u64(&scenario.graph_version, "graph_version")?);
    let definitions = scenario
        .resources
        .into_iter()
        .map(|dto| {
            Ok(ResourceDefinition {
                id: ResourceId::new(parse_u64(&dto.id, "resource id")?),
                capacity: NonZeroU32::new(dto.capacity)
                    .ok_or_else(|| "resource capacity must be positive".to_owned())?,
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    let catalog = ResourceCatalog::new(definitions, limits).map_err(|error| error.to_string())?;
    let convert_demands = |items: Vec<DemandDto>| -> Result<DemandSet, String> {
        let demands = items
            .into_iter()
            .map(|item| {
                Ok(Demand {
                    resource: ResourceId::new(parse_u64(&item.resource, "demand resource")?),
                    units: NonZeroU32::new(item.units)
                        .ok_or_else(|| "demand units must be positive".to_owned())?,
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        DemandSet::new(demands, &catalog, limits).map_err(|error| error.to_string())
    };
    let nodes = scenario
        .nodes
        .into_iter()
        .map(|item| {
            Ok(Node {
                id: NodeId::new(parse_u64(&item.id, "node id")?),
                hold: convert_demands(item.hold)?,
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    let edges = scenario
        .edges
        .into_iter()
        .map(|item| {
            Ok(Edge {
                id: EdgeId::new(parse_u64(&item.id, "edge id")?),
                from: NodeId::new(parse_u64(&item.from, "edge source")?),
                to: NodeId::new(parse_u64(&item.to, "edge destination")?),
                duration: DurationTicks::new(parse_u64(&item.duration, "edge duration")?)
                    .map_err(|error| error.to_string())?,
                transit: convert_demands(item.transit)?,
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    let graph = Graph::new(domain, version, &catalog, nodes, edges, limits)
        .map_err(|error| error.to_string())?;
    let mut ledger = Ledger::new(domain, catalog.clone());
    let mut claims = Vec::new();
    for item in scenario.claims {
        let start = interlock::Tick::new(parse_u64(&item.start, "claim start")?);
        let end = match item.end {
            Some(value) => {
                interlock::End::Finite(interlock::Tick::new(parse_u64(&value, "claim end")?))
            }
            None => interlock::End::Forever,
        };
        let interval = interlock::Interval::new(start, end).map_err(|error| error.to_string())?;
        claims.push(interlock::NewClaim {
            owner: OwnerId::new(parse_u64(&item.owner, "claim owner")?),
            resource: ResourceId::new(parse_u64(&item.resource, "claim resource")?),
            units: NonZeroU32::new(item.units)
                .ok_or_else(|| "claim units must be positive".to_owned())?,
            interval,
            provenance: interlock::Provenance::Standalone,
        });
    }
    if !claims.is_empty() {
        let token = ledger.snapshot().token();
        ledger
            .try_commit(Transaction {
                expected: token,
                remove: Vec::new(),
                add: claims,
            })
            .map_err(|error| error.to_string())?;
    }
    let request = scenario.request;
    let allowed_nodes = request
        .allowed_nodes
        .map(|values| {
            values
                .into_iter()
                .map(|value| parse_u64(&value, "allowed node").map(NodeId::new))
                .collect::<Result<BTreeSet<_>, _>>()
        })
        .transpose()?;
    let allowed_edges = request
        .allowed_edges
        .map(|values| {
            values
                .into_iter()
                .map(|value| parse_u64(&value, "allowed edge").map(EdgeId::new))
                .collect::<Result<BTreeSet<_>, _>>()
        })
        .transpose()?;
    let request = PlanRequest {
        id: RequestId::new(parse_u64(&request.id, "request id")?),
        owner: OwnerId::new(parse_u64(&request.owner, "request owner")?),
        start: NodeId::new(parse_u64(&request.start, "request start")?),
        goal: NodeId::new(parse_u64(&request.goal, "request goal")?),
        start_at: interlock::Tick::new(parse_u64(&request.start_at, "start_at")?),
        latest_arrival: interlock::Tick::new(parse_u64(&request.latest_arrival, "latest_arrival")?),
        allowed: AccessFilter {
            allowed_nodes,
            allowed_edges,
        },
        budget: SearchBudget {
            queue_pops: parse_u64(&request.budget.queue_pops, "queue_pops")?,
            successor_examinations: parse_u64(
                &request.budget.successor_examinations,
                "successor_examinations",
            )?,
            boundary_examinations: parse_u64(
                &request.budget.boundary_examinations,
                "boundary_examinations",
            )?,
        },
    };
    if request.latest_arrival < request.start_at {
        return Err("latest_arrival precedes start_at".into());
    }
    if request.latest_arrival.get() == u64::MAX {
        return Err("latest_arrival must be below u64::MAX".into());
    }
    graph
        .validate_filter(&request.allowed, request.start, request.goal)
        .map_err(|error| error.to_string())?;
    Ok((graph, ledger, request))
}

fn emit_error(result: &'static str, message: &str) {
    let output = ResultDto {
        schema_version: 1,
        decision_version: DECISION_VERSION,
        result,
        source: None,
        arrival: None,
        steps: Vec::new(),
        claims: Vec::new(),
        stats: StatsDto::default(),
        error: Some(message.to_owned()),
    };
    println!(
        "{}",
        serde_json::to_string(&output).unwrap_or_else(|_| "{}".into())
    );
}

fn source(ledger: &Ledger, graph_version: GraphVersion) -> SourceDto {
    let token = ledger.snapshot().token();
    SourceDto {
        domain: token.domain.get().to_string(),
        revision: token.revision.get().to_string(),
        graph_version: graph_version.get().to_string(),
    }
}

fn stats_dto(stats: interlock::planner::SearchStats) -> StatsDto {
    StatsDto {
        queue_pops: stats.queue_pops.to_string(),
        successor_examinations: stats.successor_examinations.to_string(),
        boundary_examinations: stats.boundary_examinations.to_string(),
        interval_queries: stats.interval_queries.to_string(),
        cache_hits: stats.cache_hits.to_string(),
        expanded_states: stats.expanded_states.to_string(),
        generated_labels: stats.generated_labels.to_string(),
        peak_heap_length: stats.peak_heap_length.to_string(),
        cached_intervals: stats.cached_intervals.to_string(),
    }
}
