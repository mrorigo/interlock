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
    BatchAttempt, BatchBudget, BatchBudgetKind, BatchFailure, BatchOutcome, BatchRequest,
    Coordinator, DECISION_VERSION, Demand, DemandSet, DomainId, DurationTicks, EdgeId,
    GraphVersion, Ledger, ModelLimits, NodeId, OwnerId, RequestId, ResourceCatalog,
    ResourceDefinition, ResourceId, StationaryEvidence, Transaction,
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
struct BatchScenario {
    scenario_kind: String,
    schema_version: u32,
    domain: String,
    graph_version: String,
    resources: Vec<ResourceDto>,
    nodes: Vec<NodeDto>,
    edges: Vec<EdgeDto>,
    claims: Vec<ClaimDto>,
    stationary: Vec<StationaryDto>,
    requests: Vec<BatchRequestDto>,
    budget: BatchBudgetDto,
    alternate_orders: Option<Vec<Vec<String>>>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct StationaryDto {
    owner: String,
    node: String,
    since: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct EvidenceDto {
    owner: String,
    node: String,
    observed_at: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct BatchRequestDto {
    priority: String,
    request: RequestDto,
    evidence: EvidenceDto,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct BatchBudgetDto {
    queue_pops: String,
    successor_examinations: String,
    boundary_examinations: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReplayScenario {
    scenario_kind: String,
    schema_version: u32,
    domain: String,
    graph_version: String,
    resources: Vec<ResourceDto>,
    nodes: Vec<NodeDto>,
    edges: Vec<EdgeDto>,
    claims: Vec<ClaimDto>,
    operations: Vec<ReplayOperation>,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum ReplayOperation {
    Register {
        owner: String,
        node: String,
        since: String,
        expected_revision: String,
    },
    ExternalBlock {
        claim: ClaimDto,
        expected_revision: String,
    },
    Batch {
        requests: Vec<BatchRequestDto>,
        budget: BatchBudgetDto,
        alternate_orders: Option<Vec<Vec<String>>>,
        expected: Box<ReplayExpectation>,
    },
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReplayExpectation {
    result: String,
    revision: String,
    planning_order: Option<Vec<String>>,
    arrivals: Option<Vec<ReplayArrival>>,
    claims: Vec<OutputClaimDto>,
    stats: StatsDto,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
struct ReplayArrival {
    owner: String,
    tick: String,
}

#[derive(Debug, Serialize)]
struct ReplayResultDto {
    schema_version: u32,
    decision_version: u32,
    result: &'static str,
    operations: String,
    final_source: Option<SourceDto>,
    error: Option<String>,
}

struct BuiltBatch {
    coordinator: Coordinator,
    participants: Vec<BatchRequest>,
    budget: BatchBudget,
    alternate_orders: Vec<Vec<OwnerId>>,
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

#[derive(Clone, Debug, Deserialize)]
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

#[derive(Clone, Debug, Deserialize)]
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

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
struct OutputClaimDto {
    id: Option<String>,
    owner: String,
    resource: String,
    units: u32,
    start: String,
    end: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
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
    exhausted_budget: Option<String>,
}

#[derive(Debug, Serialize)]
struct BatchResultDto {
    schema_version: u32,
    decision_version: u32,
    result: &'static str,
    source: Option<SourceDto>,
    committed: Option<SourceDto>,
    planning_order: Vec<String>,
    plans: Vec<BatchPlanDto>,
    claims: Vec<OutputClaimDto>,
    attempts: Vec<BatchAttemptDto>,
    stats: StatsDto,
    conflict: Option<ConflictDto>,
    failure: Option<BatchFailureDto>,
    error: Option<String>,
}

#[derive(Debug, Serialize)]
struct BatchPlanDto {
    owner: String,
    plan_id: String,
    arrival: String,
    steps: Vec<StepDto>,
}

#[derive(Debug, Serialize)]
struct BatchAttemptDto {
    order: Vec<String>,
    failure: Option<BatchFailureDto>,
}

#[derive(Debug, Serialize)]
struct BatchFailureDto {
    request_id: String,
    owner: String,
    cause: &'static str,
    exhausted_budgets: Vec<&'static str>,
}

#[derive(Debug, Serialize)]
struct ConflictDto {
    resource: String,
    start: String,
    end: Option<String>,
    capacity: u32,
    load: String,
    owners: Vec<ConflictOwnerDto>,
}

#[derive(Debug, Serialize)]
struct ConflictOwnerDto {
    owner: String,
    units: u32,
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

pub fn fuzz_input(bytes: &[u8]) {
    if bytes.len() as u64 > MAX_INPUT_BYTES {
        return;
    }
    if let Ok(scenario) = serde_json::from_slice::<Scenario>(bytes) {
        let _ = build(scenario);
    }
    if let Ok(scenario) = serde_json::from_slice::<BatchScenario>(bytes) {
        let _ = build_batch(scenario);
    }
    if let Ok(scenario) = serde_json::from_slice::<ReplayScenario>(bytes) {
        let _ = run_replay(scenario);
    }
}

fn run() -> Result<u8, (u8, String)> {
    let mut args = std::env::args().skip(1);
    let command = args.next().ok_or_else(|| {
        (
            4,
            "usage: interlock <plan|validate|batch|replay> scenario.json".into(),
        )
    })?;
    let filename = args
        .next()
        .ok_or_else(|| (4, "missing scenario path".into()))?;
    if args.next().is_some() {
        return Err((4, "unexpected extra argument".into()));
    }
    if command != "plan" && command != "validate" && command != "batch" && command != "replay" {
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
    if command == "batch" {
        let scenario: BatchScenario = match serde_json::from_slice(&bytes) {
            Ok(scenario) => scenario,
            Err(error) => {
                let message = format!("invalid batch scenario JSON: {error}");
                emit_batch_error("invalid_input", &message);
                return Err((4, message));
            }
        };
        let BuiltBatch {
            mut coordinator,
            participants,
            budget,
            alternate_orders,
        } = build_batch(scenario).map_err(|error| {
            emit_batch_error("invalid_input", &error);
            (4, error)
        })?;
        return run_batch(&mut coordinator, &participants, budget, &alternate_orders);
    }
    if command == "replay" {
        let scenario: ReplayScenario = match serde_json::from_slice(&bytes) {
            Ok(scenario) => scenario,
            Err(error) => {
                let message = format!("invalid replay JSON: {error}");
                emit_replay_error("invalid_input", &message);
                return Err((4, message));
            }
        };
        let result = run_replay(scenario).map_err(|(code, message)| {
            emit_replay_error(
                if code == 4 {
                    "invalid_input"
                } else {
                    "replay_mismatch"
                },
                &message,
            );
            (code, message)
        })?;
        println!(
            "{}",
            serde_json::to_string(&result).map_err(|error| (5, error.to_string()))?
        );
        return Ok(0);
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
                        id: None,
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
    let request = parse_request(scenario.request, &graph)?;
    Ok((graph, ledger, request))
}

fn build_batch(scenario: BatchScenario) -> Result<BuiltBatch, String> {
    if scenario.scenario_kind != "batch" {
        return Err("scenario_kind must equal \"batch\"".into());
    }
    if scenario.schema_version != 1 {
        return Err("schema_version must equal 1".into());
    }
    let first_request = scenario
        .requests
        .first()
        .ok_or_else(|| "batch requests must not be empty".to_owned())?
        .request
        .clone();
    let single = Scenario {
        schema_version: scenario.schema_version,
        domain: scenario.domain,
        graph_version: scenario.graph_version,
        resources: scenario.resources,
        nodes: scenario.nodes,
        edges: scenario.edges,
        claims: scenario.claims,
        request: first_request,
    };
    let (graph, ledger, _) = build(single)?;
    let mut coordinator = Coordinator::new(graph, ledger).map_err(|error| error.to_string())?;

    let mut stationary = scenario
        .stationary
        .into_iter()
        .map(|item| {
            let owner = OwnerId::new(parse_u64(&item.owner, "stationary owner")?);
            Ok((
                owner,
                StationaryEvidence {
                    owner,
                    node: NodeId::new(parse_u64(&item.node, "stationary node")?),
                    observed_at: interlock::Tick::new(parse_u64(&item.since, "stationary since")?),
                },
            ))
        })
        .collect::<Result<Vec<_>, String>>()?;
    stationary.sort_by_key(|(owner, _)| *owner);
    for (_, evidence) in stationary {
        let token = coordinator.snapshot().token();
        coordinator
            .register(token, evidence)
            .map_err(|error| error.to_string())?;
    }

    let mut participants = Vec::with_capacity(scenario.requests.len());
    for item in scenario.requests {
        let priority = parse_i64(&item.priority, "priority")?;
        let request = parse_request(item.request, coordinator.graph())?;
        let evidence = StationaryEvidence {
            owner: OwnerId::new(parse_u64(&item.evidence.owner, "evidence owner")?),
            node: NodeId::new(parse_u64(&item.evidence.node, "evidence node")?),
            observed_at: interlock::Tick::new(parse_u64(
                &item.evidence.observed_at,
                "evidence observed_at",
            )?),
        };
        participants.push(BatchRequest {
            request,
            priority,
            evidence,
        });
    }
    let budget = BatchBudget {
        queue_pops: parse_u64(&scenario.budget.queue_pops, "batch queue_pops")?,
        successor_examinations: parse_u64(
            &scenario.budget.successor_examinations,
            "batch successor_examinations",
        )?,
        boundary_examinations: parse_u64(
            &scenario.budget.boundary_examinations,
            "batch boundary_examinations",
        )?,
    };
    let alternate_orders = scenario
        .alternate_orders
        .unwrap_or_default()
        .into_iter()
        .map(|order| {
            order
                .into_iter()
                .map(|owner| parse_u64(&owner, "alternate-order owner").map(OwnerId::new))
                .collect::<Result<Vec<_>, _>>()
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(BuiltBatch {
        coordinator,
        participants,
        budget,
        alternate_orders,
    })
}

fn parse_i64(value: &str, field: &str) -> Result<i64, String> {
    let parsed = value
        .parse::<i64>()
        .map_err(|_| format!("{field} must be a canonical signed decimal string"))?;
    if parsed.to_string() != value {
        return Err(format!("{field} must be a canonical signed decimal string"));
    }
    Ok(parsed)
}

fn run_replay(scenario: ReplayScenario) -> Result<ReplayResultDto, (u8, String)> {
    if scenario.scenario_kind != "replay" || scenario.schema_version != 1 {
        return Err((4, "replay scenario_kind/schema_version is invalid".into()));
    }
    let first_request = scenario
        .operations
        .iter()
        .find_map(|operation| match operation {
            ReplayOperation::Batch { requests, .. } => {
                requests.first().map(|item| item.request.clone())
            }
            _ => None,
        })
        .ok_or_else(|| (4, "replay operations must contain a batch request".into()))?;
    let operation_count = scenario.operations.len();
    let single = Scenario {
        schema_version: scenario.schema_version,
        domain: scenario.domain,
        graph_version: scenario.graph_version,
        resources: scenario.resources,
        nodes: scenario.nodes,
        edges: scenario.edges,
        claims: scenario.claims,
        request: first_request,
    };
    let (graph, ledger, _) = build(single).map_err(|error| (4, error))?;
    let mut coordinator =
        Coordinator::new(graph, ledger).map_err(|error| (4, error.to_string()))?;
    let version = coordinator.graph().version();
    for (index, operation) in scenario.operations.into_iter().enumerate() {
        match operation {
            ReplayOperation::Register {
                owner,
                node,
                since,
                expected_revision,
            } => {
                let evidence = StationaryEvidence {
                    owner: OwnerId::new(parse_u64(&owner, "replay owner").map_err(|e| (4, e))?),
                    node: NodeId::new(parse_u64(&node, "replay node").map_err(|e| (4, e))?),
                    observed_at: interlock::Tick::new(
                        parse_u64(&since, "replay since").map_err(|e| (4, e))?,
                    ),
                };
                let token = coordinator.snapshot().token();
                coordinator
                    .register(token, evidence)
                    .map_err(|error| (4, error.to_string()))?;
                check_replay_revision(
                    index,
                    &expected_revision,
                    coordinator.snapshot().token().revision.get(),
                )?;
            }
            ReplayOperation::ExternalBlock {
                claim,
                expected_revision,
            } => {
                let claim = parse_claim(claim).map_err(|error| (4, error))?;
                let token = coordinator.snapshot().token();
                coordinator
                    .add_external_blocks(token, vec![claim])
                    .map_err(|error| (4, error.to_string()))?;
                check_replay_revision(
                    index,
                    &expected_revision,
                    coordinator.snapshot().token().revision.get(),
                )?;
            }
            ReplayOperation::Batch {
                requests,
                budget,
                alternate_orders,
                expected,
            } => {
                let participants = requests
                    .into_iter()
                    .map(|item| parse_batch_request(item, coordinator.graph()))
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|error| (4, error))?;
                let budget = parse_batch_budget(budget).map_err(|error| (4, error))?;
                let orders = parse_orders(alternate_orders.unwrap_or_default())
                    .map_err(|error| (4, error))?;
                let outcome = coordinator
                    .propose_batch(&participants, budget, &orders)
                    .map_err(|error| (4, error.to_string()))?;
                let (actual_result, planning_order, arrivals, actual_stats, actual_claims) =
                    match outcome {
                        BatchOutcome::Found { proposal, stats } => {
                            let receipt = coordinator
                                .commit_batch(proposal)
                                .map_err(|error| (5, error.to_string()))?;
                            let order = receipt
                                .plans
                                .iter()
                                .map(|plan| plan.owner.get().to_string())
                                .collect();
                            let arrivals: Vec<ReplayArrival> = receipt
                                .plans
                                .iter()
                                .map(|plan| ReplayArrival {
                                    owner: plan.owner.get().to_string(),
                                    tick: plan.plan.arrival.get().to_string(),
                                })
                                .collect();
                            let claims = receipt.commit.added.iter().map(claim_dto).collect();
                            (
                                "found",
                                Some(order),
                                Some(arrivals),
                                stats_dto(stats.total),
                                claims,
                            )
                        }
                        BatchOutcome::InitialOccupancyConflict { stats, .. } => (
                            "initial_occupancy_conflict",
                            None,
                            None,
                            stats_dto(stats.total),
                            Vec::new(),
                        ),
                        BatchOutcome::NoBatchFoundWithOrders { stats } => (
                            "no_batch_found_with_orders",
                            None,
                            None,
                            stats_dto(stats.total),
                            Vec::new(),
                        ),
                        BatchOutcome::BudgetExhausted { stats, .. } => (
                            "budget_exhausted",
                            None,
                            None,
                            stats_dto(stats.total),
                            Vec::new(),
                        ),
                    };
                let revision = coordinator.snapshot().token().revision.get();
                check_replay_revision(index, &expected.revision, revision)?;
                if expected.result != actual_result
                    || expected.planning_order != planning_order
                    || expected.arrivals.as_ref().map(|items| {
                        items
                            .iter()
                            .map(|item| (item.owner.clone(), item.tick.clone()))
                            .collect::<Vec<_>>()
                    }) != arrivals.as_ref().map(|items| {
                        items
                            .iter()
                            .map(|item| (item.owner.clone(), item.tick.clone()))
                            .collect::<Vec<_>>()
                    })
                    || expected.stats != actual_stats
                    || expected.claims != actual_claims
                {
                    return Err((
                        5,
                        format!("replay operation {index} result did not match expected semantics"),
                    ));
                }
            }
        }
    }
    Ok(ReplayResultDto {
        schema_version: 1,
        decision_version: DECISION_VERSION,
        result: "replayed",
        operations: operation_count.to_string(),
        final_source: Some(source_for(coordinator.snapshot().token(), version)),
        error: None,
    })
}

fn check_replay_revision(index: usize, expected: &str, actual: u64) -> Result<(), (u8, String)> {
    let expected = parse_u64(expected, "expected_revision").map_err(|error| (4, error))?;
    if expected != actual {
        return Err((
            5,
            format!(
                "replay operation {index} revision mismatch: expected {expected}, got {actual}"
            ),
        ));
    }
    Ok(())
}

fn parse_batch_budget(dto: BatchBudgetDto) -> Result<BatchBudget, String> {
    Ok(BatchBudget {
        queue_pops: parse_u64(&dto.queue_pops, "batch queue_pops")?,
        successor_examinations: parse_u64(
            &dto.successor_examinations,
            "batch successor_examinations",
        )?,
        boundary_examinations: parse_u64(
            &dto.boundary_examinations,
            "batch boundary_examinations",
        )?,
    })
}

fn parse_orders(orders: Vec<Vec<String>>) -> Result<Vec<Vec<OwnerId>>, String> {
    orders
        .into_iter()
        .map(|order| {
            order
                .into_iter()
                .map(|owner| parse_u64(&owner, "alternate-order owner").map(OwnerId::new))
                .collect()
        })
        .collect()
}

fn parse_batch_request(item: BatchRequestDto, graph: &Graph) -> Result<BatchRequest, String> {
    let priority = parse_i64(&item.priority, "priority")?;
    let request = parse_request(item.request, graph)?;
    let evidence = StationaryEvidence {
        owner: OwnerId::new(parse_u64(&item.evidence.owner, "evidence owner")?),
        node: NodeId::new(parse_u64(&item.evidence.node, "evidence node")?),
        observed_at: interlock::Tick::new(parse_u64(
            &item.evidence.observed_at,
            "evidence observed_at",
        )?),
    };
    Ok(BatchRequest {
        request,
        priority,
        evidence,
    })
}

fn parse_claim(item: ClaimDto) -> Result<interlock::NewClaim, String> {
    let start = interlock::Tick::new(parse_u64(&item.start, "claim start")?);
    let end = match item.end {
        Some(value) => {
            interlock::End::Finite(interlock::Tick::new(parse_u64(&value, "claim end")?))
        }
        None => interlock::End::Forever,
    };
    Ok(interlock::NewClaim {
        owner: OwnerId::new(parse_u64(&item.owner, "claim owner")?),
        resource: ResourceId::new(parse_u64(&item.resource, "claim resource")?),
        units: NonZeroU32::new(item.units)
            .ok_or_else(|| "claim units must be positive".to_owned())?,
        interval: interlock::Interval::new(start, end).map_err(|error| error.to_string())?,
        provenance: interlock::Provenance::ExternalBlock,
    })
}

fn emit_replay_error(result: &'static str, message: &str) {
    let output = ReplayResultDto {
        schema_version: 1,
        decision_version: DECISION_VERSION,
        result,
        operations: "0".into(),
        final_source: None,
        error: Some(message.to_owned()),
    };
    println!(
        "{}",
        serde_json::to_string(&output).unwrap_or_else(|_| "{}".into())
    );
}

fn parse_request(request: RequestDto, graph: &Graph) -> Result<PlanRequest, String> {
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
    Ok(request)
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

fn run_batch(
    coordinator: &mut Coordinator,
    participants: &[BatchRequest],
    budget: BatchBudget,
    alternate_orders: &[Vec<OwnerId>],
) -> Result<u8, (u8, String)> {
    let base = coordinator.snapshot().token();
    let version = coordinator.graph().version();
    let outcome = match coordinator.propose_batch(participants, budget, alternate_orders) {
        Ok(outcome) => outcome,
        Err(error) => {
            let message = error.to_string();
            emit_batch_error("invalid_input", &message);
            return Err((4, message));
        }
    };
    match outcome {
        BatchOutcome::Found { proposal, stats } => {
            let order = proposal
                .planning_order
                .iter()
                .map(|owner| owner.get().to_string())
                .collect::<Vec<_>>();
            let attempts = attempts_dto(&stats.attempts);
            let receipt = match coordinator.commit_batch(proposal) {
                Ok(receipt) => receipt,
                Err(error) => {
                    let message = error.to_string();
                    emit_batch_error("invariant_error", &message);
                    return Err((5, message));
                }
            };
            let result = BatchResultDto {
                schema_version: 1,
                decision_version: DECISION_VERSION,
                result: "found",
                source: Some(source_for(base, version)),
                committed: Some(source_for(receipt.commit.current, version)),
                planning_order: order,
                plans: receipt
                    .plans
                    .iter()
                    .map(|item| BatchPlanDto {
                        owner: item.owner.get().to_string(),
                        plan_id: item.plan_id.get().to_string(),
                        arrival: item.plan.arrival.get().to_string(),
                        steps: item
                            .plan
                            .steps
                            .iter()
                            .map(|step| StepDto {
                                edge: step.edge.get().to_string(),
                                depart: step.depart.get().to_string(),
                                arrive: step.arrive.get().to_string(),
                            })
                            .collect(),
                    })
                    .collect(),
                claims: receipt.commit.added.iter().map(claim_dto).collect(),
                attempts,
                stats: stats_dto(stats.total),
                conflict: None,
                failure: None,
                error: None,
            };
            print_batch_result(&result)?;
            Ok(0)
        }
        BatchOutcome::InitialOccupancyConflict { conflict, stats } => {
            let result = empty_batch_result(
                "initial_occupancy_conflict",
                source_for(base, version),
                stats_dto(stats.total),
            );
            let result = BatchResultDto {
                conflict: Some(conflict_dto(&conflict)),
                ..result
            };
            print_batch_result(&result)?;
            Ok(2)
        }
        BatchOutcome::NoBatchFoundWithOrders { stats } => {
            let result = BatchResultDto {
                attempts: attempts_dto(&stats.attempts),
                ..empty_batch_result(
                    "no_batch_found_with_orders",
                    source_for(base, version),
                    stats_dto(stats.total),
                )
            };
            print_batch_result(&result)?;
            Ok(2)
        }
        BatchOutcome::BudgetExhausted { failure, stats } => {
            let result = BatchResultDto {
                attempts: attempts_dto(&stats.attempts),
                failure: Some(failure_dto(&failure)),
                ..empty_batch_result(
                    "budget_exhausted",
                    source_for(base, version),
                    stats_dto(stats.total),
                )
            };
            print_batch_result(&result)?;
            Ok(3)
        }
    }
}

fn empty_batch_result(result: &'static str, source: SourceDto, stats: StatsDto) -> BatchResultDto {
    BatchResultDto {
        schema_version: 1,
        decision_version: DECISION_VERSION,
        result,
        source: Some(source),
        committed: None,
        planning_order: Vec::new(),
        plans: Vec::new(),
        claims: Vec::new(),
        attempts: Vec::new(),
        stats,
        conflict: None,
        failure: None,
        error: None,
    }
}

fn print_batch_result(result: &BatchResultDto) -> Result<(), (u8, String)> {
    println!(
        "{}",
        serde_json::to_string(result).map_err(|error| (5, error.to_string()))?
    );
    Ok(())
}

fn emit_batch_error(result: &'static str, message: &str) {
    let mut output = empty_batch_result(
        result,
        source_for(
            interlock::SnapshotToken {
                domain: DomainId::new(0),
                revision: interlock::Revision::new(0),
            },
            GraphVersion::new(0),
        ),
        StatsDto::default(),
    );
    output.source = None;
    output.error = Some(message.to_owned());
    println!(
        "{}",
        serde_json::to_string(&output).unwrap_or_else(|_| "{}".into())
    );
}

fn attempts_dto(attempts: &[BatchAttempt]) -> Vec<BatchAttemptDto> {
    attempts
        .iter()
        .map(|attempt| BatchAttemptDto {
            order: attempt
                .order
                .iter()
                .map(|owner| owner.get().to_string())
                .collect(),
            failure: attempt.failure.as_ref().map(failure_dto),
        })
        .collect()
}

fn failure_dto(failure: &BatchFailure) -> BatchFailureDto {
    BatchFailureDto {
        request_id: failure.request_id.get().to_string(),
        owner: failure.owner.get().to_string(),
        cause: match failure.cause {
            interlock::BatchFailureCause::NoPlanWithinHorizon => "no_plan_within_horizon",
            interlock::BatchFailureCause::BudgetExhausted => "budget_exhausted",
        },
        exhausted_budgets: failure
            .exhausted_budgets
            .iter()
            .copied()
            .map(budget_kind)
            .collect(),
    }
}

fn budget_kind(kind: BatchBudgetKind) -> &'static str {
    match kind {
        BatchBudgetKind::QueuePops => "queue_pops",
        BatchBudgetKind::SuccessorExaminations => "successor_examinations",
        BatchBudgetKind::BoundaryExaminations => "boundary_examinations",
    }
}

fn claim_dto(claim: &interlock::Claim) -> OutputClaimDto {
    OutputClaimDto {
        id: Some(claim.id.get().to_string()),
        owner: claim.owner.get().to_string(),
        resource: claim.resource.get().to_string(),
        units: claim.units.get(),
        start: claim.interval.start().get().to_string(),
        end: match claim.interval.end() {
            interlock::End::Finite(tick) => Some(tick.get().to_string()),
            interlock::End::Forever => None,
        },
    }
}

fn conflict_dto(conflict: &interlock::Conflict) -> ConflictDto {
    ConflictDto {
        resource: conflict.resource.get().to_string(),
        start: conflict.interval.start().get().to_string(),
        end: match conflict.interval.end() {
            interlock::End::Finite(tick) => Some(tick.get().to_string()),
            interlock::End::Forever => None,
        },
        capacity: conflict.capacity.get(),
        load: conflict.load.to_string(),
        owners: conflict
            .owners
            .iter()
            .map(|owner| ConflictOwnerDto {
                owner: owner.owner.get().to_string(),
                units: owner.units.get(),
            })
            .collect(),
    }
}

fn source_for(token: interlock::SnapshotToken, graph_version: GraphVersion) -> SourceDto {
    SourceDto {
        domain: token.domain.get().to_string(),
        revision: token.revision.get().to_string(),
        graph_version: graph_version.get().to_string(),
    }
}

fn source(ledger: &Ledger, graph_version: GraphVersion) -> SourceDto {
    source_for(ledger.snapshot().token(), graph_version)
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
        exhausted_budget: stats.exhausted_budget.map(|kind| {
            match kind {
                interlock::planner::SearchWorkKind::QueuePops => "queue_pops",
                interlock::planner::SearchWorkKind::SuccessorExaminations => {
                    "successor_examinations"
                }
                interlock::planner::SearchWorkKind::BoundaryExaminations => "boundary_examinations",
            }
            .to_owned()
        }),
    }
}
