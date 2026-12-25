// Rust guideline compliant 2026-12-25
//! Generates a deterministic rectangular warehouse batch scenario as JSON.

use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::error::Error;
use std::io::{self, Write};

fn main() {
    if let Err(error) = run() {
        eprintln!("{error}");
        std::process::exit(2);
    }
}

fn run() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args().skip(1);
    let rows = parse_dimension(args.next(), "rows")?;
    let columns = parse_dimension(args.next(), "columns")?;
    let agents = parse_agents(args.next())?;
    if args.next().is_some() {
        return Err("usage: interlock-warehouse ROWS COLUMNS AGENTS".into());
    }
    if rows < 2 || columns < 2 || rows.checked_mul(columns).is_none_or(|count| count > 10_000) {
        return Err("rows and columns must be at least 2 and contain at most 10,000 nodes".into());
    }
    if agents == 0 || agents > columns || agents > 1_000 {
        return Err("agents must be between 1 and min(columns, 1000)".into());
    }

    let node_count = rows * columns;
    let latest_arrival = u64::try_from(rows.checked_mul(2).ok_or("arrival horizon overflow")?)?;
    let node_resource_base = 10_000_u64;
    let corridor_resource_base = 100_000_u64;
    let mut resources = Vec::new();
    let mut nodes = Vec::new();
    for index in 0..node_count {
        let node_id = u64::try_from(index + 1)?;
        let resource_id = node_resource_base
            .checked_add(node_id)
            .ok_or("node resource ID overflow")?;
        resources.push(json!({"id": resource_id.to_string(), "capacity": 1}));
        nodes.push(json!({
            "id": node_id.to_string(),
            "hold": [{"resource": resource_id.to_string(), "units": 1}]
        }));
    }

    let mut corridors = BTreeMap::<(u64, u64), u64>::new();
    let mut next_corridor = corridor_resource_base;
    for row in 0..rows {
        for column in 0..columns {
            let node = u64::try_from(row * columns + column + 1)?;
            if column + 1 < columns {
                let other = node + 1;
                corridors.insert((node, other), next_corridor);
                next_corridor = next_corridor
                    .checked_add(1)
                    .ok_or("corridor resource ID overflow")?;
            }
            if row + 1 < rows {
                let other = node + u64::try_from(columns)?;
                corridors.insert((node, other), next_corridor);
                next_corridor = next_corridor
                    .checked_add(1)
                    .ok_or("corridor resource ID overflow")?;
            }
        }
    }
    resources.extend(
        corridors
            .values()
            .map(|id| json!({"id": id.to_string(), "capacity": 1})),
    );

    let mut edges = Vec::new();
    let mut next_edge = 1_u64;
    for ((from, to), corridor) in &corridors {
        for (source, destination) in [(*from, *to), (*to, *from)] {
            edges.push(json!({
                "id": next_edge.to_string(),
                "from": source.to_string(),
                "to": destination.to_string(),
                "duration": "1",
                "transit": [{"resource": corridor.to_string(), "units": 1}]
            }));
            next_edge = next_edge.checked_add(1).ok_or("edge ID overflow")?;
        }
    }

    let mut stationary = Vec::new();
    let mut requests = Vec::new();
    for column in 0..agents {
        let owner = u64::try_from(column + 1)?;
        let start = owner;
        let goal = u64::try_from((rows - 1) * columns + column + 1)?;
        stationary
            .push(json!({"owner": owner.to_string(), "node": start.to_string(), "since": "0"}));
        requests.push(json!({
            "priority": i64::try_from(agents - column - 1)?.to_string(),
            "request": {
                "id": (1_000_u64 + owner).to_string(),
                "owner": owner.to_string(),
                "start": start.to_string(),
                "goal": goal.to_string(),
                "start_at": "0",
                "latest_arrival": latest_arrival.to_string(),
                "allowed_nodes": null,
                "allowed_edges": null,
                "budget": {"queue_pops": "10000", "successor_examinations": "100000", "boundary_examinations": "100000"}
            },
            "evidence": {"owner": owner.to_string(), "node": start.to_string(), "observed_at": "0"}
        }));
    }
    let scenario: Value = json!({
        "scenario_kind": "batch",
        "schema_version": 1,
        "domain": "1",
        "graph_version": "1",
        "resources": resources,
        "nodes": nodes,
        "edges": edges,
        "claims": [],
        "stationary": stationary,
        "requests": requests,
        "budget": {"queue_pops": "1000000", "successor_examinations": "10000000", "boundary_examinations": "10000000"},
        "alternate_orders": null
    });
    let stdout = io::stdout();
    serde_json::to_writer_pretty(stdout.lock(), &scenario)?;
    io::stdout().write_all(b"\n")?;
    Ok(())
}

fn parse_dimension(value: Option<String>, name: &str) -> Result<usize, Box<dyn Error>> {
    value
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("usage: interlock-warehouse ROWS COLUMNS AGENTS (missing {name})"),
            )
        })?
        .parse::<usize>()
        .map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("{name} must be a positive integer"),
            )
            .into()
        })
}

fn parse_agents(value: Option<String>) -> Result<usize, Box<dyn Error>> {
    value
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "usage: interlock-warehouse ROWS COLUMNS AGENTS (missing agents)",
            )
        })?
        .parse::<usize>()
        .map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "agents must be a positive integer",
            )
            .into()
        })
}
