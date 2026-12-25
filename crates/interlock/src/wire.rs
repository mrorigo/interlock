//! Versioned wire DTOs used for JSON exchange.

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;
use serde::{Deserialize, Serialize};

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scenario {
    pub schema_version: u32,
    pub domain: String,
    pub graph_version: String,
    pub resources: Vec<ResourceDto>,
    pub nodes: Vec<NodeDto>,
    pub edges: Vec<EdgeDto>,
    pub claims: Vec<ClaimDto>,
    pub request: RequestDto,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BatchScenario {
    pub scenario_kind: String,
    pub schema_version: u32,
    pub domain: String,
    pub graph_version: String,
    pub resources: Vec<ResourceDto>,
    pub nodes: Vec<NodeDto>,
    pub edges: Vec<EdgeDto>,
    pub claims: Vec<ClaimDto>,
    pub stationary: Vec<StationaryDto>,
    pub requests: Vec<BatchRequestDto>,
    pub budget: BatchBudgetDto,
    pub alternate_orders: Option<Vec<Vec<String>>>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StationaryDto {
    pub owner: String,
    pub node: String,
    pub since: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EvidenceDto {
    pub owner: String,
    pub node: String,
    pub observed_at: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BatchRequestDto {
    pub priority: String,
    pub request: RequestDto,
    pub evidence: EvidenceDto,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BatchBudgetDto {
    pub queue_pops: String,
    pub successor_examinations: String,
    pub boundary_examinations: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReplayScenario {
    pub scenario_kind: String,
    pub schema_version: u32,
    pub domain: String,
    pub graph_version: String,
    pub resources: Vec<ResourceDto>,
    pub nodes: Vec<NodeDto>,
    pub edges: Vec<EdgeDto>,
    pub claims: Vec<ClaimDto>,
    pub operations: Vec<ReplayOperation>,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ReplayOperation {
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
pub struct ReplayExpectation {
    pub result: String,
    pub revision: String,
    pub planning_order: Option<Vec<String>>,
    pub arrivals: Option<Vec<ReplayArrival>>,
    pub claims: Vec<OutputClaimDto>,
    pub stats: StatsDto,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ReplayArrival {
    pub owner: String,
    pub tick: String,
}

#[derive(Debug, Serialize)]
pub struct ReplayResultDto {
    pub schema_version: u32,
    pub decision_version: u32,
    pub result: &'static str,
    pub operations: String,
    pub final_source: Option<SourceDto>,
    pub error: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResourceDto {
    pub id: String,
    pub capacity: u32,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DemandDto {
    pub resource: String,
    pub units: u32,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NodeDto {
    pub id: String,
    pub hold: Vec<DemandDto>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EdgeDto {
    pub id: String,
    pub from: String,
    pub to: String,
    pub duration: String,
    pub transit: Vec<DemandDto>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClaimDto {
    pub owner: String,
    pub resource: String,
    pub units: u32,
    pub start: String,
    pub end: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RequestDto {
    pub id: String,
    pub owner: String,
    pub start: String,
    pub goal: String,
    pub start_at: String,
    pub latest_arrival: String,
    pub allowed_nodes: Option<Vec<String>>,
    pub allowed_edges: Option<Vec<String>>,
    pub budget: BudgetDto,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BudgetDto {
    pub queue_pops: String,
    pub successor_examinations: String,
    pub boundary_examinations: String,
}

#[derive(Debug, Serialize)]
pub struct ResultDto {
    pub schema_version: u32,
    pub decision_version: u32,
    pub result: &'static str,
    pub source: Option<SourceDto>,
    pub arrival: Option<String>,
    pub steps: Vec<StepDto>,
    pub claims: Vec<OutputClaimDto>,
    pub stats: StatsDto,
    pub error: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct SourceDto {
    pub domain: String,
    pub revision: String,
    pub graph_version: String,
}

#[derive(Debug, Serialize)]
pub struct StepDto {
    pub edge: String,
    pub depart: String,
    pub arrive: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct OutputClaimDto {
    pub id: Option<String>,
    pub owner: String,
    pub resource: String,
    pub units: u32,
    pub start: String,
    pub end: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct StatsDto {
    pub queue_pops: String,
    pub successor_examinations: String,
    pub boundary_examinations: String,
    pub interval_queries: String,
    pub cache_hits: String,
    pub expanded_states: String,
    pub generated_labels: String,
    pub peak_heap_length: String,
    pub cached_intervals: String,
    pub exhausted_budget: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct BatchResultDto {
    pub schema_version: u32,
    pub decision_version: u32,
    pub result: &'static str,
    pub source: Option<SourceDto>,
    pub committed: Option<SourceDto>,
    pub planning_order: Vec<String>,
    pub plans: Vec<BatchPlanDto>,
    pub claims: Vec<OutputClaimDto>,
    pub attempts: Vec<BatchAttemptDto>,
    pub stats: StatsDto,
    pub conflict: Option<ConflictDto>,
    pub failure: Option<BatchFailureDto>,
    pub error: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct BatchPlanDto {
    pub owner: String,
    pub plan_id: String,
    pub arrival: String,
    pub steps: Vec<StepDto>,
}

#[derive(Debug, Serialize)]
pub struct BatchAttemptDto {
    pub order: Vec<String>,
    pub failure: Option<BatchFailureDto>,
}

#[derive(Debug, Serialize)]
pub struct BatchFailureDto {
    pub request_id: String,
    pub owner: String,
    pub cause: &'static str,
    pub exhausted_budgets: Vec<&'static str>,
}

#[derive(Debug, Serialize)]
pub struct ConflictDto {
    pub resource: String,
    pub start: String,
    pub end: Option<String>,
    pub capacity: u32,
    pub load: String,
    pub owners: Vec<ConflictOwnerDto>,
}

#[derive(Debug, Serialize)]
pub struct ConflictOwnerDto {
    pub owner: String,
    pub units: u32,
}
