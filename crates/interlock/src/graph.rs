//! Validated immutable directed graphs and request access filters.

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::vec::Vec;

use crate::DurationTicks;
use crate::resource::check_limit;
use crate::{
    DemandSet, DomainId, EdgeId, GraphVersion, LimitKind, ModelError, ModelLimits, NodeId,
    ResourceCatalog,
};

/// A graph node that can retain an owner while it waits.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Node {
    /// Stable caller-supplied node identity.
    pub id: NodeId,
    /// Resources occupied while stationary at this node.
    pub hold: DemandSet,
}

/// A directed edge with fixed positive duration and transit demands.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Edge {
    /// Stable caller-supplied edge identity.
    pub id: EdgeId,
    /// Source node.
    pub from: NodeId,
    /// Destination node.
    pub to: NodeId,
    /// Positive logical travel duration.
    pub duration: DurationTicks,
    /// Explicit resources occupied while traversing this edge.
    pub transit: DemandSet,
}

/// Request-level allowlists for graph traversal.
///
/// `None` means all IDs are permitted; `Some(empty)` permits none.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct AccessFilter {
    /// Optional set of allowed node IDs.
    pub allowed_nodes: Option<BTreeSet<NodeId>>,
    /// Optional set of allowed edge IDs.
    pub allowed_edges: Option<BTreeSet<EdgeId>>,
}

impl AccessFilter {
    /// Creates an unrestricted filter.
    #[must_use]
    pub const fn all() -> Self {
        Self {
            allowed_nodes: None,
            allowed_edges: None,
        }
    }

    /// Returns whether a node passes this filter.
    #[must_use]
    pub fn allows_node(&self, node: NodeId) -> bool {
        self.allowed_nodes
            .as_ref()
            .is_none_or(|allowed| allowed.contains(&node))
    }

    /// Returns whether an edge passes this filter.
    #[must_use]
    pub fn allows_edge(&self, edge: EdgeId) -> bool {
        self.allowed_edges
            .as_ref()
            .is_none_or(|allowed| allowed.contains(&edge))
    }
}

/// An error found while validating graph topology or resource demands.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum GraphError {
    /// A graph node ID occurs more than once.
    DuplicateNode(NodeId),
    /// A graph edge ID occurs more than once.
    DuplicateEdge(EdgeId),
    /// A node or edge references a missing node.
    UnknownNode(NodeId),
    /// An edge has identical source and destination.
    SelfLoop(EdgeId),
    /// A node has no stationary demand.
    EmptyNodeDemand(NodeId),
    /// An allowed-node filter references a missing node.
    UnknownAllowedNode(NodeId),
    /// An allowed-edge filter references a missing edge.
    UnknownAllowedEdge(EdgeId),
    /// A valid node is outside the request's allowed-node set.
    NodeNotAllowed(NodeId),
    /// A demand set exceeds a configured graph or model constraint.
    InvalidDemand(ModelError),
}

impl core::fmt::Display for GraphError {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::DuplicateNode(id) => write!(formatter, "duplicate node {}", id.get()),
            Self::DuplicateEdge(id) => write!(formatter, "duplicate edge {}", id.get()),
            Self::UnknownNode(id) => write!(formatter, "unknown node {}", id.get()),
            Self::SelfLoop(id) => write!(formatter, "edge {} is a self-loop", id.get()),
            Self::EmptyNodeDemand(id) => {
                write!(formatter, "node {} has an empty hold demand", id.get())
            }
            Self::UnknownAllowedNode(id) => write!(formatter, "unknown allowed node {}", id.get()),
            Self::UnknownAllowedEdge(id) => write!(formatter, "unknown allowed edge {}", id.get()),
            Self::NodeNotAllowed(id) => write!(
                formatter,
                "node {} is excluded by the access filter",
                id.get()
            ),
            Self::InvalidDemand(error) => write!(formatter, "invalid graph demand: {error}"),
        }
    }
}

#[cfg(feature = "std")]
impl std::error::Error for GraphError {}

/// A validated immutable directed graph tied to one domain and graph version.
#[derive(Clone, Debug)]
pub struct Graph {
    domain: DomainId,
    version: GraphVersion,
    catalog: ResourceCatalog,
    nodes: BTreeMap<NodeId, Node>,
    edges: BTreeMap<EdgeId, Edge>,
    outgoing: BTreeMap<NodeId, Vec<EdgeId>>,
    effective: BTreeMap<EdgeId, DemandSet>,
    limits: ModelLimits,
}

impl Graph {
    /// Validates and constructs a canonical graph.
    pub fn new(
        domain: DomainId,
        version: GraphVersion,
        catalog: &ResourceCatalog,
        nodes: impl IntoIterator<Item = Node>,
        edges: impl IntoIterator<Item = Edge>,
        limits: ModelLimits,
    ) -> Result<Self, GraphError> {
        Self::new_inner(domain, version, catalog, nodes, edges, limits, false)
    }

    /// Validates a graph whose additional temporal model can constrain routes
    /// even when resource demand sets are empty.
    pub fn new_hybrid(
        domain: DomainId,
        version: GraphVersion,
        catalog: &ResourceCatalog,
        nodes: impl IntoIterator<Item = Node>,
        edges: impl IntoIterator<Item = Edge>,
        limits: ModelLimits,
    ) -> Result<Self, GraphError> {
        Self::new_inner(domain, version, catalog, nodes, edges, limits, true)
    }

    fn new_inner(
        domain: DomainId,
        version: GraphVersion,
        catalog: &ResourceCatalog,
        nodes: impl IntoIterator<Item = Node>,
        edges: impl IntoIterator<Item = Edge>,
        limits: ModelLimits,
        allow_empty_node_demands: bool,
    ) -> Result<Self, GraphError> {
        let mut node_map = BTreeMap::new();
        for node in nodes {
            if node_map.contains_key(&node.id) {
                return Err(GraphError::DuplicateNode(node.id));
            }
            if node.hold.is_empty() && !allow_empty_node_demands {
                return Err(GraphError::EmptyNodeDemand(node.id));
            }
            validate_demands(&node.hold, catalog, limits).map_err(GraphError::InvalidDemand)?;
            node_map.insert(node.id, node);
            check_limit(LimitKind::Nodes, limits.nodes, node_map.len() as u64)
                .map_err(GraphError::InvalidDemand)?;
        }

        let mut edge_map = BTreeMap::new();
        let mut outgoing = BTreeMap::<NodeId, Vec<EdgeId>>::new();
        let mut effective = BTreeMap::new();
        for edge in edges {
            if edge_map.contains_key(&edge.id) {
                return Err(GraphError::DuplicateEdge(edge.id));
            }
            if edge.from == edge.to {
                return Err(GraphError::SelfLoop(edge.id));
            }
            let Some(source) = node_map.get(&edge.from) else {
                return Err(GraphError::UnknownNode(edge.from));
            };
            let Some(destination) = node_map.get(&edge.to) else {
                return Err(GraphError::UnknownNode(edge.to));
            };
            validate_demands(&edge.transit, catalog, limits).map_err(GraphError::InvalidDemand)?;
            let edge_demands = edge
                .transit
                .max_union(&source.hold)
                .max_union(&destination.hold);
            validate_demands(&edge_demands, catalog, limits).map_err(GraphError::InvalidDemand)?;
            outgoing.entry(edge.from).or_default().push(edge.id);
            effective.insert(edge.id, edge_demands);
            edge_map.insert(edge.id, edge);
            check_limit(LimitKind::Edges, limits.edges, edge_map.len() as u64)
                .map_err(GraphError::InvalidDemand)?;
        }
        for edge_ids in outgoing.values_mut() {
            edge_ids.sort_unstable();
        }
        Ok(Self {
            domain,
            version,
            catalog: catalog.clone(),
            nodes: node_map,
            edges: edge_map,
            outgoing,
            effective,
            limits,
        })
    }

    /// Returns the graph's coordination domain.
    #[must_use]
    pub const fn domain(&self) -> DomainId {
        self.domain
    }

    /// Returns the caller-supplied graph version.
    #[must_use]
    pub const fn version(&self) -> GraphVersion {
        self.version
    }

    /// Returns configured model limits applied when the graph was constructed.
    #[must_use]
    pub const fn limits(&self) -> ModelLimits {
        self.limits
    }

    /// Returns the validated resource catalog used by this graph.
    #[must_use]
    pub const fn catalog(&self) -> &ResourceCatalog {
        &self.catalog
    }

    /// Returns a node by ID.
    #[must_use]
    pub fn node(&self, id: NodeId) -> Option<&Node> {
        self.nodes.get(&id)
    }

    /// Returns an edge by ID.
    #[must_use]
    pub fn edge(&self, id: EdgeId) -> Option<&Edge> {
        self.edges.get(&id)
    }

    /// Returns effective demand for an edge, including both endpoint holds.
    #[must_use]
    pub fn effective_demands(&self, id: EdgeId) -> Option<&DemandSet> {
        self.effective.get(&id)
    }

    /// Returns outgoing edges in ascending edge ID order.
    pub fn outgoing(&self, node: NodeId) -> impl Iterator<Item = &Edge> {
        self.outgoing
            .get(&node)
            .into_iter()
            .flatten()
            .filter_map(|id| self.edges.get(id))
    }

    /// Returns nodes in ascending node ID order.
    pub fn nodes(&self) -> impl Iterator<Item = &Node> {
        self.nodes.values()
    }

    /// Returns edges in ascending edge ID order.
    pub fn edges(&self) -> impl Iterator<Item = &Edge> {
        self.edges.values()
    }

    /// Validates all IDs in a request filter and its start and goal.
    pub fn validate_filter(
        &self,
        filter: &AccessFilter,
        start: NodeId,
        goal: NodeId,
    ) -> Result<(), GraphError> {
        if !self.nodes.contains_key(&start) {
            return Err(GraphError::UnknownNode(start));
        }
        if !self.nodes.contains_key(&goal) {
            return Err(GraphError::UnknownNode(goal));
        }
        if let Some(nodes) = &filter.allowed_nodes {
            for id in nodes {
                if !self.nodes.contains_key(id) {
                    return Err(GraphError::UnknownAllowedNode(*id));
                }
            }
        }
        if let Some(edges) = &filter.allowed_edges {
            for id in edges {
                if !self.edges.contains_key(id) {
                    return Err(GraphError::UnknownAllowedEdge(*id));
                }
            }
        }
        if !filter.allows_node(start) || !filter.allows_node(goal) {
            return Err(GraphError::NodeNotAllowed(if !filter.allows_node(start) {
                start
            } else {
                goal
            }));
        }
        Ok(())
    }
}

fn validate_demands(
    demands: &DemandSet,
    catalog: &ResourceCatalog,
    limits: ModelLimits,
) -> Result<(), ModelError> {
    check_limit(
        LimitKind::DemandsPerSet,
        limits.demands_per_set,
        demands.len() as u64,
    )?;
    for demand in demands.as_slice() {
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
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;
    use core::num::NonZeroU32;

    fn catalog() -> ResourceCatalog {
        ResourceCatalog::new(
            [10, 20, 30]
                .into_iter()
                .map(|id| crate::ResourceDefinition {
                    id: crate::ResourceId::new(id),
                    capacity: NonZeroU32::MIN,
                }),
            ModelLimits::default(),
        )
        .unwrap()
    }

    fn demand(resource: u64) -> DemandSet {
        DemandSet::new(
            alloc::vec![crate::Demand {
                resource: crate::ResourceId::new(resource),
                units: NonZeroU32::MIN,
            }],
            &catalog(),
            ModelLimits::default(),
        )
        .unwrap()
    }

    #[test]
    fn graph_canonicalizes_and_expands_both_endpoint_demands() {
        let catalog = catalog();
        let graph = Graph::new(
            DomainId::new(1),
            GraphVersion::new(7),
            &catalog,
            vec![
                Node {
                    id: NodeId::new(2),
                    hold: demand(20),
                },
                Node {
                    id: NodeId::new(1),
                    hold: demand(10),
                },
            ],
            vec![Edge {
                id: EdgeId::new(8),
                from: NodeId::new(1),
                to: NodeId::new(2),
                duration: DurationTicks::new(3).unwrap(),
                transit: demand(30),
            }],
            ModelLimits::default(),
        )
        .unwrap();
        assert_eq!(
            graph.nodes().map(|node| node.id.get()).collect::<Vec<_>>(),
            vec![1, 2]
        );
        assert_eq!(
            graph.outgoing(NodeId::new(1)).next().unwrap().id,
            EdgeId::new(8)
        );
        let effective = graph.effective_demands(EdgeId::new(8)).unwrap();
        assert_eq!(effective.len(), 3);
        assert_eq!(effective.as_slice()[0].resource.get(), 10);
        assert_eq!(effective.as_slice()[1].resource.get(), 20);
        assert_eq!(effective.as_slice()[2].resource.get(), 30);
    }

    #[test]
    fn graph_rejects_duplicate_ids_bad_endpoints_and_self_loops() {
        let catalog = catalog();
        let node = Node {
            id: NodeId::new(1),
            hold: demand(10),
        };
        assert_eq!(
            Graph::new(
                DomainId::new(1),
                GraphVersion::new(1),
                &catalog,
                vec![node.clone(), node.clone()],
                vec![],
                ModelLimits::default(),
            )
            .unwrap_err(),
            GraphError::DuplicateNode(NodeId::new(1))
        );
        let node2 = Node {
            id: NodeId::new(2),
            hold: demand(20),
        };
        let make_edge = |id, from, to| Edge {
            id: EdgeId::new(id),
            from: NodeId::new(from),
            to: NodeId::new(to),
            duration: DurationTicks::new(1).unwrap(),
            transit: DemandSet::default(),
        };
        for (edge, expected) in [
            (make_edge(1, 1, 9), GraphError::UnknownNode(NodeId::new(9))),
            (make_edge(2, 1, 1), GraphError::SelfLoop(EdgeId::new(2))),
        ] {
            assert_eq!(
                Graph::new(
                    DomainId::new(1),
                    GraphVersion::new(1),
                    &catalog,
                    vec![node.clone(), node2.clone()],
                    vec![edge],
                    ModelLimits::default(),
                )
                .unwrap_err(),
                expected
            );
        }
    }

    #[test]
    fn hybrid_builder_accepts_geometry_only_route_demands() {
        let catalog = catalog();
        let empty = DemandSet::new(vec![], &catalog, ModelLimits::default()).unwrap();
        let nodes = vec![
            Node {
                id: NodeId::new(1),
                hold: empty.clone(),
            },
            Node {
                id: NodeId::new(2),
                hold: empty.clone(),
            },
        ];
        let edges = vec![Edge {
            id: EdgeId::new(1),
            from: NodeId::new(1),
            to: NodeId::new(2),
            duration: crate::DurationTicks::new(1).unwrap(),
            transit: empty,
        }];
        assert!(matches!(
            Graph::new(
                DomainId::new(1),
                GraphVersion::new(1),
                &catalog,
                nodes.clone(),
                edges.clone(),
                ModelLimits::default()
            ),
            Err(GraphError::EmptyNodeDemand(id)) if id == NodeId::new(1)
        ));
        let graph = Graph::new_hybrid(
            DomainId::new(1),
            GraphVersion::new(1),
            &catalog,
            nodes,
            edges,
            ModelLimits::default(),
        )
        .unwrap();
        assert!(graph.effective_demands(EdgeId::new(1)).unwrap().is_empty());
    }
}
