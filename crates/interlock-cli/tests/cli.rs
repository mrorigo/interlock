#![forbid(unsafe_code)]

use std::fs;
use std::process::Command;

fn fixture() -> String {
    format!(
        "{}/../../tests/fixtures/minimal_plan.json",
        env!("CARGO_MANIFEST_DIR")
    )
}

fn batch_fixture() -> String {
    format!(
        "{}/../../tests/fixtures/prioritized_batch.json",
        env!("CARGO_MANIFEST_DIR")
    )
}

fn replay_fixture() -> String {
    format!(
        "{}/../../tests/fixtures/batch_replay.json",
        env!("CARGO_MANIFEST_DIR")
    )
}

fn hybrid_fixture() -> String {
    format!(
        "{}/../../tests/fixtures/hybrid_plan.json",
        env!("CARGO_MANIFEST_DIR")
    )
}

fn hybrid_replay_fixture() -> String {
    format!(
        "{}/../../tests/fixtures/hybrid_replay.json",
        env!("CARGO_MANIFEST_DIR")
    )
}

#[test]
fn plan_emits_documented_json_and_exit_code() {
    let output = Command::new(env!("CARGO_BIN_EXE_interlock"))
        .args(["plan", &fixture()])
        .output()
        .expect("run CLI");
    assert_eq!(output.status.code(), Some(0));
    let result: serde_json::Value = serde_json::from_slice(&output.stdout).expect("JSON result");
    assert_eq!(result["result"], "found");
    assert_eq!(result["arrival"], "4");
    assert_eq!(result["steps"][0]["depart"], "1");
    assert_eq!(result["claims"].as_array().expect("claims").len(), 5);
    assert_eq!(result["stats"]["boundary_examinations"], "5");
}

#[test]
fn validate_accepts_the_documented_fixture() {
    let output = Command::new(env!("CARGO_BIN_EXE_interlock"))
        .args(["validate", &fixture()])
        .output()
        .expect("run CLI");
    assert_eq!(output.status.code(), Some(0));
    let result: serde_json::Value = serde_json::from_slice(&output.stdout).expect("JSON result");
    assert_eq!(result["result"], "valid");
    assert_eq!(result["source"]["revision"], "0");
}

#[test]
fn hybrid_v2_plan_uses_certified_departure_windows() {
    let output = Command::new(env!("CARGO_BIN_EXE_interlock"))
        .args(["plan", &hybrid_fixture()])
        .output()
        .expect("run CLI");
    assert_eq!(output.status.code(), Some(0));
    let result: serde_json::Value = serde_json::from_slice(&output.stdout).expect("JSON result");
    assert_eq!(result["schema_version"], 2);
    assert_eq!(result["result"], "found");
    assert_eq!(result["quality"], "exact_model_earliest");
    assert_eq!(result["steps"][0]["depart"], "5");
    assert_eq!(result["arrival"], "8");
}

#[test]
fn hybrid_v2_validation_checks_all_supplied_partitions() {
    let output = Command::new(env!("CARGO_BIN_EXE_interlock"))
        .args(["validate", &hybrid_fixture()])
        .output()
        .expect("run CLI");
    assert_eq!(output.status.code(), Some(0));
    let result: serde_json::Value = serde_json::from_slice(&output.stdout).expect("JSON result");
    assert_eq!(result["schema_version"], 2);
    assert_eq!(result["result"], "valid");
    assert_eq!(result["stats"]["stationary_queries"], "2");
    assert_eq!(result["stats"]["departure_queries"], "1");
}

#[test]
fn hybrid_v2_replay_checks_route_quality_and_work_counters() {
    let output = Command::new(env!("CARGO_BIN_EXE_interlock"))
        .args(["replay", &hybrid_replay_fixture()])
        .output()
        .expect("run CLI");
    assert_eq!(output.status.code(), Some(0));
    let result: serde_json::Value = serde_json::from_slice(&output.stdout).expect("JSON result");
    assert_eq!(result["schema_version"], 2);
    assert_eq!(result["result"], "replayed");
    assert_eq!(result["operations"], "4");
}

#[test]
fn hybrid_v2_replay_reports_changed_expectation() {
    let mut scenario: serde_json::Value =
        serde_json::from_slice(&fs::read(hybrid_replay_fixture()).expect("read fixture"))
            .expect("fixture JSON");
    scenario["expected"]["arrival"] = serde_json::Value::String("9".into());
    let path = std::env::temp_dir().join(format!(
        "interlock-cli-{}-hybrid-replay-mismatch.json",
        std::process::id()
    ));
    fs::write(&path, serde_json::to_vec(&scenario).expect("encode JSON")).expect("write input");
    let output = Command::new(env!("CARGO_BIN_EXE_interlock"))
        .args(["replay", path.to_str().expect("path")])
        .output()
        .expect("run CLI");
    let _ = fs::remove_file(path);
    assert_eq!(output.status.code(), Some(5));
    let result: serde_json::Value = serde_json::from_slice(&output.stdout).expect("JSON result");
    assert_eq!(result["schema_version"], 2);
    assert_eq!(result["result"], "replay_mismatch");
}

#[test]
fn validation_rejects_noncanonical_numbers_and_unknown_fields() {
    let mut json: serde_json::Value =
        serde_json::from_slice(&fs::read(fixture()).expect("read fixture")).expect("fixture JSON");
    json["domain"] = serde_json::Value::String("01".into());
    let path =
        std::env::temp_dir().join(format!("interlock-cli-{}-invalid.json", std::process::id()));
    fs::write(&path, serde_json::to_vec(&json).expect("encode JSON")).expect("write input");
    let output = Command::new(env!("CARGO_BIN_EXE_interlock"))
        .args(["validate", path.to_str().expect("path")])
        .output()
        .expect("run CLI");
    let _ = fs::remove_file(path);
    assert_eq!(output.status.code(), Some(4));
    let result: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("structured error");
    assert_eq!(result["result"], "invalid_input");
}

#[test]
fn batch_runs_alternate_order_and_commits_one_revision() {
    let output = Command::new(env!("CARGO_BIN_EXE_interlock"))
        .args(["batch", &batch_fixture()])
        .output()
        .expect("run CLI");
    assert_eq!(output.status.code(), Some(0));
    let result: serde_json::Value = serde_json::from_slice(&output.stdout).expect("JSON result");
    assert_eq!(result["result"], "found");
    assert_eq!(result["planning_order"][0], "2");
    assert_eq!(result["planning_order"][1], "1");
    assert_eq!(result["source"]["revision"], "2");
    assert_eq!(result["committed"]["revision"], "3");
    assert_eq!(result["plans"].as_array().expect("plans").len(), 2);
    assert_eq!(result["attempts"].as_array().expect("attempts").len(), 2);
}

#[test]
fn replay_checks_ordered_batch_decision_and_revision() {
    let output = Command::new(env!("CARGO_BIN_EXE_interlock"))
        .args(["replay", &replay_fixture()])
        .output()
        .expect("run CLI");
    assert_eq!(output.status.code(), Some(0));
    let result: serde_json::Value = serde_json::from_slice(&output.stdout).expect("JSON result");
    assert_eq!(result["result"], "replayed");
    assert_eq!(result["operations"], "3");
    assert_eq!(result["final_source"]["revision"], "3");
}

#[test]
fn warehouse_generator_is_deterministic_and_emits_runnable_batch_input() {
    let generator = env!("CARGO_BIN_EXE_interlock-warehouse");
    let first = Command::new(generator)
        .args(["3", "4", "2"])
        .output()
        .expect("run warehouse generator");
    let second = Command::new(generator)
        .args(["3", "4", "2"])
        .output()
        .expect("repeat warehouse generator");
    assert_eq!(first.status.code(), Some(0));
    assert_eq!(first.stdout, second.stdout);
    let scenario: serde_json::Value = serde_json::from_slice(&first.stdout).expect("scenario JSON");
    assert_eq!(scenario["scenario_kind"], "batch");
    assert_eq!(scenario["nodes"].as_array().expect("nodes").len(), 12);
    assert_eq!(
        scenario["stationary"].as_array().expect("stationary").len(),
        2
    );

    let path =
        std::env::temp_dir().join(format!("interlock-warehouse-{}.json", std::process::id()));
    fs::write(&path, &first.stdout).expect("write generated scenario");
    let output = Command::new(env!("CARGO_BIN_EXE_interlock"))
        .args(["batch", path.to_str().expect("scenario path")])
        .output()
        .expect("run generated batch");
    let _ = fs::remove_file(path);
    assert_eq!(output.status.code(), Some(0));
    let result: serde_json::Value = serde_json::from_slice(&output.stdout).expect("batch result");
    assert_eq!(result["result"], "found");
    assert_eq!(result["plans"].as_array().expect("plans").len(), 2);
}
