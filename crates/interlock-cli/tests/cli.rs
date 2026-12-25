// Rust guideline compliant 2026-12-25
#![forbid(unsafe_code)]

use std::fs;
use std::process::Command;

fn fixture() -> String {
    format!(
        "{}/../../tests/fixtures/stage2_minimal.json",
        env!("CARGO_MANIFEST_DIR")
    )
}

fn batch_fixture() -> String {
    format!(
        "{}/../../tests/fixtures/stage4_batch.json",
        env!("CARGO_MANIFEST_DIR")
    )
}

fn replay_fixture() -> String {
    format!(
        "{}/../../tests/fixtures/stage4_replay.json",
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
