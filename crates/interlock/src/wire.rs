//! Versioned wire DTOs used for JSON exchange.

use alloc::boxed::Box;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use serde::{Deserialize, Serialize};

use crate::model::{ModelEntry, ModelIdentity, ModelProvenance, Phase};
use crate::{
    ConfigurationId, DomainId, EdgeId, GraphVersion, ModelEntryId, ModelVersion, NodeId, OwnerId,
    PlanId, Tick,
};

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

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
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

/// Hybrid planning input using the tagged schema-v2 contract.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HybridScenarioDto {
    /// Must be `hybrid`.
    pub scenario_kind: String,
    /// Must be 2; v1 readers must reject this document.
    pub schema_version: u32,
    /// Coordination domain identity.
    pub domain: String,
    /// Exact graph version.
    pub graph_version: String,
    /// Resource definitions used by the conjunctive resource model.
    pub resources: Vec<ResourceDto>,
    /// Directed graph nodes.
    pub nodes: Vec<NodeDto>,
    /// Directed graph edges.
    pub edges: Vec<EdgeDto>,
    /// Existing resource reservations.
    pub claims: Vec<ClaimDto>,
    /// Single-owner planning request.
    pub request: RequestDto,
    /// Exact model/profile binding and scripted temporal partitions.
    pub model: HybridModelDto,
    /// Explicit deterministic work allowances.
    pub model_budget: ModelBudgetDto,
}

/// Deterministic replay of one schema-v2 hybrid planning decision.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HybridReplayScenarioDto {
    /// Must be `replay`.
    pub scenario_kind: String,
    /// Must be 2.
    pub schema_version: u32,
    /// Hybrid scenario whose decision is replayed.
    pub scenario: HybridScenarioDto,
    /// Deterministic authority operations replayed after the planning input is built.
    #[serde(default)]
    pub operations: Vec<HybridReplayOperationDto>,
    /// Expected deterministic planner result.
    pub expected: HybridReplayExpectationDto,
}

/// Hybrid authority mutation represented in a replay record.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum HybridReplayOperationDto {
    /// Register a managed stationary owner.
    Register {
        /// Owner identity.
        owner: String,
        /// Stationary node.
        node: String,
        /// Observation tick.
        since: String,
        /// Expected authority revision after this operation.
        expected_revision: String,
    },
    /// Add one external model occupancy.
    ExternalAdd {
        /// External owner identity.
        owner: String,
        /// Occupancy phase.
        phase: HybridPhaseDto,
        /// Inclusive first tick.
        start: String,
        /// Exclusive finite endpoint; `None` represents `Forever`.
        end: Option<String>,
        /// Expected authority revision after this operation.
        expected_revision: String,
    },
    /// Remove external model entries by stable identity.
    ExternalRemove {
        /// Entry identities to remove.
        entry_ids: Vec<String>,
        /// Expected authority revision after this operation.
        expected_revision: String,
    },
}

/// Expected values checked by a hybrid replay.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct HybridReplayExpectationDto {
    /// `found`, `no_plan`, or `budget_exhausted`.
    pub result: String,
    /// Result quality, when applicable.
    pub quality: Option<String>,
    /// Arrival tick, when a route is found.
    pub arrival: Option<String>,
    /// Ordered route movements.
    pub steps: Vec<HybridReplayMoveDto>,
    /// Deterministic work counters.
    pub stats: HybridStatsDto,
    /// Expected final shared authority revision.
    pub final_revision: String,
    /// Expected number of live model entries.
    pub model_entries: String,
}

/// Expected route movement in a hybrid replay.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct HybridReplayMoveDto {
    /// Edge identity.
    pub edge: String,
    /// Departure tick.
    pub depart: String,
    /// Arrival tick.
    pub arrive: String,
}

/// Result of replaying a schema-v2 hybrid decision.
#[derive(Debug, Serialize)]
pub struct HybridReplayResultDto {
    /// Always 2 for hybrid replay.
    pub schema_version: u32,
    /// Deterministic algorithm and decision semantics version.
    pub decision_version: u32,
    /// `replayed` or `replay_mismatch`.
    pub result: &'static str,
    /// Number of hybrid decisions replayed.
    pub operations: String,
    /// Error details for invalid input or mismatched expectations.
    pub error: Option<String>,
}

/// Serializable identity and temporal partitions for a scripted model.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HybridModelDto {
    /// Immutable profile identity.
    pub profile: String,
    /// Immutable model configuration identity.
    pub configuration: String,
    /// Model implementation semantics version.
    pub model_version: String,
    /// Node stationary partitions.
    pub stationary: Vec<StationaryPartitionDto>,
    /// Edge-departure partitions.
    pub departures: Vec<DeparturePartitionDto>,
    /// Caller declaration that supplied partitions are complete.
    pub complete: bool,
}

/// Stationary partition for one graph node.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StationaryPartitionDto {
    /// Node identity.
    pub node: String,
    /// Exact ordered partition spans.
    pub spans: Vec<ModelSpanDto>,
}

/// Departure partition for one graph edge.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeparturePartitionDto {
    /// Edge identity.
    pub edge: String,
    /// Exact ordered partition spans.
    pub spans: Vec<ModelSpanDto>,
}

/// One stationary or departure partition result.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelSpanDto {
    /// Inclusive first tick as a canonical unsigned decimal string.
    pub start: String,
    /// Exclusive finite endpoint; `None` represents `Forever`.
    pub end: Option<String>,
    /// `certified_clear`, `conflict`, `conservative_block`, or `undetermined`.
    pub kind: String,
}

/// Hybrid planner work allowances, all encoded as canonical decimal strings.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelBudgetDto {
    /// Maximum view builds.
    pub view_builds: String,
    /// Maximum stationary queries.
    pub stationary_queries: String,
    /// Maximum departure queries.
    pub departure_queries: String,
    /// Maximum model validations.
    pub validations: String,
}

/// Stable model/profile identity used in state, proposal, and diagnostic DTOs.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ModelIdentityDto {
    /// Coordination domain identity.
    pub domain: String,
    /// Exact graph version.
    pub graph: String,
    /// Immutable model profile.
    pub profile: String,
    /// Immutable model configuration.
    pub configuration: String,
    /// Model implementation semantics version.
    pub model_version: String,
}

impl From<ModelIdentity> for ModelIdentityDto {
    fn from(identity: ModelIdentity) -> Self {
        Self {
            domain: identity.domain.get().to_string(),
            graph: identity.graph.get().to_string(),
            profile: identity.profile.get().to_string(),
            configuration: identity.configuration.get().to_string(),
            model_version: identity.model.get().to_string(),
        }
    }
}

impl TryFrom<ModelIdentityDto> for ModelIdentity {
    type Error = HybridDtoValidationError;

    fn try_from(dto: ModelIdentityDto) -> Result<Self, Self::Error> {
        Ok(Self {
            domain: DomainId::new(parse_wire_u64(&dto.domain, "domain")?),
            graph: GraphVersion::new(parse_wire_u64(&dto.graph, "graph")?),
            profile: crate::ProfileId::new(parse_wire_u64(&dto.profile, "profile")?),
            configuration: ConfigurationId::new(parse_wire_u64(
                &dto.configuration,
                "configuration",
            )?),
            model: ModelVersion::new(parse_wire_u64(&dto.model_version, "model_version")?),
        })
    }
}

/// Occupancy phase in a serialized hybrid state or proposal.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum HybridPhaseDto {
    /// Stationary node occupancy.
    NodeHold { node: String },
    /// Directed edge transit occupancy.
    EdgeMotion { edge: String },
    /// Persistent terminal occupancy.
    TerminalHold { node: String },
    /// External occupancy without a graph phase.
    External,
}

/// Authority-owned additional model occupancy entry.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct HybridModelEntryDto {
    /// Stable model entry identity.
    pub id: String,
    /// Occupancy owner.
    pub owner: String,
    /// Occupancy phase.
    pub phase: HybridPhaseDto,
    /// Inclusive first tick as a canonical unsigned decimal string.
    pub start: String,
    /// Exclusive finite endpoint; `None` represents `Forever`.
    pub end: Option<String>,
    /// `managed` or `external`.
    pub provenance: HybridProvenanceDto,
    /// Managed plan identity when associated with a plan.
    pub plan_id: Option<String>,
    /// Execution grant identity when associated with live transit.
    pub grant_id: Option<String>,
}

/// Source authority of a model occupancy entry.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum HybridProvenanceDto {
    /// Created by a managed authority operation.
    Managed,
    /// Supplied by an external authority.
    External,
}

impl From<&ModelEntry> for HybridModelEntryDto {
    fn from(entry: &ModelEntry) -> Self {
        let phase = match entry.phase {
            Phase::NodeHold { node } => HybridPhaseDto::NodeHold {
                node: node.get().to_string(),
            },
            Phase::EdgeMotion { edge } => HybridPhaseDto::EdgeMotion {
                edge: edge.get().to_string(),
            },
            Phase::TerminalHold { node } => HybridPhaseDto::TerminalHold {
                node: node.get().to_string(),
            },
            Phase::External => HybridPhaseDto::External,
        };
        Self {
            id: entry.id.get().to_string(),
            owner: entry.owner.get().to_string(),
            phase,
            start: entry.interval.start().get().to_string(),
            end: match entry.interval.end() {
                crate::End::Finite(tick) => Some(tick.get().to_string()),
                crate::End::Forever => None,
            },
            provenance: match entry.provenance {
                ModelProvenance::Managed => HybridProvenanceDto::Managed,
                ModelProvenance::External => HybridProvenanceDto::External,
            },
            plan_id: entry.plan_id.map(|id| id.get().to_string()),
            grant_id: entry.grant_id.map(|id| id.get().to_string()),
        }
    }
}

impl TryFrom<HybridModelEntryDto> for ModelEntry {
    type Error = HybridDtoValidationError;

    fn try_from(dto: HybridModelEntryDto) -> Result<Self, Self::Error> {
        let phase = match dto.phase {
            HybridPhaseDto::NodeHold { node } => Phase::NodeHold {
                node: NodeId::new(parse_wire_u64(&node, "phase.node")?),
            },
            HybridPhaseDto::EdgeMotion { edge } => Phase::EdgeMotion {
                edge: EdgeId::new(parse_wire_u64(&edge, "phase.edge")?),
            },
            HybridPhaseDto::TerminalHold { node } => Phase::TerminalHold {
                node: NodeId::new(parse_wire_u64(&node, "phase.node")?),
            },
            HybridPhaseDto::External => Phase::External,
        };
        let start = Tick::new(parse_wire_u64(&dto.start, "start")?);
        let end = match dto.end {
            Some(end) => crate::End::Finite(Tick::new(parse_wire_u64(&end, "end")?)),
            None => crate::End::Forever,
        };
        let interval = crate::Interval::new(start, end)
            .map_err(|_| HybridDtoValidationError::InvalidInterval)?;
        Ok(ModelEntry {
            id: ModelEntryId::new(parse_wire_u64(&dto.id, "id")?),
            owner: OwnerId::new(parse_wire_u64(&dto.owner, "owner")?),
            phase,
            interval,
            provenance: match dto.provenance {
                HybridProvenanceDto::Managed => ModelProvenance::Managed,
                HybridProvenanceDto::External => ModelProvenance::External,
            },
            plan_id: dto
                .plan_id
                .map(|id| parse_wire_u64(&id, "plan_id").map(PlanId::new))
                .transpose()?,
            grant_id: dto
                .grant_id
                .map(|id| parse_wire_u64(&id, "grant_id").map(crate::GrantId::new))
                .transpose()?,
        })
    }
}

/// Validation failure while converting a hybrid DTO to its runtime identity or entry.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HybridDtoValidationError {
    /// Schema version was not 2.
    InvalidSchemaVersion,
    /// Decision semantics version was unsupported.
    InvalidDecisionVersion,
    /// A named decimal field was not a canonical unsigned integer.
    InvalidDecimal(&'static str),
    /// Occupancy endpoints did not form a nonempty interval.
    InvalidInterval,
    /// A serialized resource claim has zero units.
    InvalidUnits,
}

fn parse_wire_u64(value: &str, field: &'static str) -> Result<u64, HybridDtoValidationError> {
    let parsed = value
        .parse::<u64>()
        .map_err(|_| HybridDtoValidationError::InvalidDecimal(field))?;
    if parsed.to_string() != value {
        return Err(HybridDtoValidationError::InvalidDecimal(field));
    }
    Ok(parsed)
}

/// Coherent serialized resource and temporal authority state at one revision.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct HybridStateDto {
    /// Always 2 for hybrid state.
    pub schema_version: u32,
    /// Deterministic algorithm and decision semantics version.
    pub decision_version: u32,
    /// Shared resource/authority revision.
    pub revision: String,
    /// Model identity bound to this state.
    pub model_identity: ModelIdentityDto,
    /// Canonical additional occupancy entries.
    pub entries: Vec<HybridModelEntryDto>,
    /// Canonical resource reservations.
    pub claims: Vec<OutputClaimDto>,
}

impl HybridStateDto {
    /// Checks schema, identity, entries, revision, and resource claim values.
    pub fn validate(&self) -> Result<(), HybridDtoValidationError> {
        validate_hybrid_header(self.schema_version, self.decision_version)?;
        parse_wire_u64(&self.revision, "revision")?;
        ModelIdentity::try_from(self.model_identity.clone())?;
        for entry in self.entries.iter().cloned() {
            ModelEntry::try_from(entry)?;
        }
        for claim in &self.claims {
            validate_output_claim(claim)?;
        }
        Ok(())
    }
}

/// A verified hybrid route proposal before authority publication.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct HybridProposalDto {
    /// Always 2 for hybrid proposals.
    pub schema_version: u32,
    /// Deterministic algorithm and decision semantics version.
    pub decision_version: u32,
    /// Source shared revision used by the proposal.
    pub revision: String,
    /// Exact model identity used for verification.
    pub model_identity: ModelIdentityDto,
    /// Verified route arrival.
    pub arrival: String,
    /// Ordered route movements.
    pub steps: Vec<HybridMoveDto>,
    /// Proposed resource reservations.
    pub claims: Vec<OutputClaimDto>,
}

impl HybridProposalDto {
    /// Checks schema, source revision, model identity, route, and claim values.
    pub fn validate(&self) -> Result<(), HybridDtoValidationError> {
        validate_hybrid_header(self.schema_version, self.decision_version)?;
        parse_wire_u64(&self.revision, "revision")?;
        ModelIdentity::try_from(self.model_identity.clone())?;
        parse_wire_u64(&self.arrival, "arrival")?;
        for step in &self.steps {
            parse_wire_u64(&step.edge, "step.edge")?;
            parse_wire_u64(&step.depart, "step.depart")?;
            parse_wire_u64(&step.arrive, "step.arrive")?;
        }
        for claim in &self.claims {
            validate_output_claim(claim)?;
        }
        Ok(())
    }
}

fn validate_hybrid_header(
    schema_version: u32,
    decision_version: u32,
) -> Result<(), HybridDtoValidationError> {
    if schema_version != 2 {
        return Err(HybridDtoValidationError::InvalidSchemaVersion);
    }
    if decision_version != crate::DECISION_VERSION {
        return Err(HybridDtoValidationError::InvalidDecisionVersion);
    }
    Ok(())
}

fn validate_output_claim(claim: &OutputClaimDto) -> Result<(), HybridDtoValidationError> {
    if let Some(id) = &claim.id {
        parse_wire_u64(id, "claim.id")?;
    }
    parse_wire_u64(&claim.owner, "claim.owner")?;
    parse_wire_u64(&claim.resource, "claim.resource")?;
    if claim.units == 0 {
        return Err(HybridDtoValidationError::InvalidUnits);
    }
    let start = Tick::new(parse_wire_u64(&claim.start, "claim.start")?);
    let end = match &claim.end {
        Some(end) => crate::End::Finite(Tick::new(parse_wire_u64(end, "claim.end")?)),
        None => crate::End::Forever,
    };
    crate::Interval::new(start, end).map_err(|_| HybridDtoValidationError::InvalidInterval)?;
    Ok(())
}

/// Stable serialized hybrid diagnostic category.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum HybridDiagnosticKindDto {
    /// Identity did not match the graph or profile.
    IdentityMismatch,
    /// Model output was incomplete or malformed.
    InvalidModelOutput,
    /// Explicit work allowance was reached.
    BudgetExhausted,
    /// Resource and temporal authorities disagreed.
    AuthorityRejected,
    /// Route failed independent verification.
    VerificationFailed,
}

/// Deterministic hybrid diagnostic envelope.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct HybridDiagnosticDto {
    /// Always 2 for hybrid diagnostics.
    pub schema_version: u32,
    /// Stable diagnostic category.
    pub kind: HybridDiagnosticKindDto,
    /// Human-readable explanatory detail.
    pub message: String,
    /// Model identity associated with the failure, when available.
    pub model_identity: Option<ModelIdentityDto>,
}

impl HybridDiagnosticDto {
    /// Checks schema and the optional model identity.
    pub fn validate(&self) -> Result<(), HybridDtoValidationError> {
        if self.schema_version != 2 {
            return Err(HybridDtoValidationError::InvalidSchemaVersion);
        }
        if let Some(identity) = &self.model_identity {
            ModelIdentity::try_from(identity.clone())?;
        }
        Ok(())
    }
}

/// Hybrid planning result with explicit outcome quality.
#[derive(Clone, Debug, Serialize)]
pub struct HybridResultDto {
    /// Always 2 for hybrid results.
    pub schema_version: u32,
    /// Deterministic algorithm and decision semantics version.
    pub decision_version: u32,
    /// `found`, `no_plan`, or `budget_exhausted`.
    pub result: &'static str,
    /// Exact-model or certified-window quality when a route is found.
    pub quality: Option<&'static str>,
    /// Arrival tick, if found.
    pub arrival: Option<String>,
    /// Ordered route movements.
    pub steps: Vec<HybridMoveDto>,
    /// Resource and temporal-model counters.
    pub stats: HybridStatsDto,
    /// Validation or internal error text, when present.
    pub error: Option<String>,
}

/// One hybrid route transition.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct HybridMoveDto {
    /// Edge identity.
    pub edge: String,
    /// Departure tick.
    pub depart: String,
    /// Arrival tick.
    pub arrive: String,
}

/// Hybrid search and model operation counters.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct HybridStatsDto {
    /// Queue removals.
    pub queue_pops: String,
    /// Successor and departure-window examinations.
    pub successor_examinations: String,
    /// Resource boundaries examined.
    pub boundary_examinations: String,
    /// Stationary model queries.
    pub stationary_queries: String,
    /// Departure model queries.
    pub departure_queries: String,
    /// Complete-view model validations.
    pub validations: String,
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

#[cfg(test)]
mod hybrid_dto_tests {
    use super::*;

    fn identity_dto() -> ModelIdentityDto {
        ModelIdentityDto {
            domain: "1".into(),
            graph: "2".into(),
            profile: "3".into(),
            configuration: "4".into(),
            model_version: "5".into(),
        }
    }

    #[test]
    fn model_identity_and_entry_dtos_round_trip_canonical_values() {
        let identity = ModelIdentity {
            domain: DomainId::new(1),
            graph: GraphVersion::new(2),
            profile: crate::ProfileId::new(3),
            configuration: ConfigurationId::new(4),
            model: ModelVersion::new(5),
        };
        let identity_dto = ModelIdentityDto::from(identity);
        assert_eq!(ModelIdentity::try_from(identity_dto).unwrap(), identity);

        let entry = ModelEntry {
            id: ModelEntryId::new(7),
            owner: OwnerId::new(8),
            phase: Phase::EdgeMotion {
                edge: EdgeId::new(9),
            },
            interval: crate::Interval::finite(Tick::new(10), Tick::new(12)).unwrap(),
            provenance: ModelProvenance::Managed,
            plan_id: Some(PlanId::new(11)),
            grant_id: Some(crate::GrantId::new(12)),
        };
        let dto = HybridModelEntryDto::from(&entry);
        assert_eq!(ModelEntry::try_from(dto).unwrap(), entry);
    }

    #[test]
    fn model_dto_conversion_rejects_noncanonical_identity_and_empty_interval() {
        let identity = ModelIdentityDto {
            domain: "01".into(),
            graph: "2".into(),
            profile: "3".into(),
            configuration: "4".into(),
            model_version: "5".into(),
        };
        assert_eq!(
            ModelIdentity::try_from(identity),
            Err(HybridDtoValidationError::InvalidDecimal("domain"))
        );

        let entry = HybridModelEntryDto {
            id: "1".into(),
            owner: "2".into(),
            phase: HybridPhaseDto::External,
            start: "3".into(),
            end: Some("3".into()),
            provenance: HybridProvenanceDto::External,
            plan_id: None,
            grant_id: None,
        };
        assert_eq!(
            ModelEntry::try_from(entry),
            Err(HybridDtoValidationError::InvalidInterval)
        );
    }

    #[test]
    fn state_proposal_and_diagnostic_dtos_validate_their_headers_and_values() {
        let state = HybridStateDto {
            schema_version: 2,
            decision_version: crate::DECISION_VERSION,
            revision: "0".into(),
            model_identity: identity_dto(),
            entries: Vec::new(),
            claims: Vec::new(),
        };
        state.validate().unwrap();
        let mut invalid_state = state;
        invalid_state.revision = "00".into();
        assert_eq!(
            invalid_state.validate(),
            Err(HybridDtoValidationError::InvalidDecimal("revision"))
        );

        let proposal = HybridProposalDto {
            schema_version: 2,
            decision_version: crate::DECISION_VERSION,
            revision: "0".into(),
            model_identity: identity_dto(),
            arrival: "5".into(),
            steps: Vec::new(),
            claims: Vec::new(),
        };
        proposal.validate().unwrap();

        let diagnostic = HybridDiagnosticDto {
            schema_version: 2,
            kind: HybridDiagnosticKindDto::IdentityMismatch,
            message: "model identity mismatch".into(),
            model_identity: Some(identity_dto()),
        };
        diagnostic.validate().unwrap();
    }
}
