//! End-to-end integration coverage for the Phase 0 WorkGraph flow.

use std::collections::BTreeMap;

use serde_yaml::Value;
use tempfile::tempdir;
use tokio::fs;
use wg_cli::execute;
use wg_graph::{NeighborDirection, NodeRef, build_graph};
use wg_ledger::verify_chain;
use wg_mission::{
    MissionMilestoneInput, approve_mission, complete_mission, create_mission, mission_progress,
    plan_mission, start_mission, validate_mission,
};
use wg_orientation::{brief, checkpoint, status};
use wg_paths::WorkspacePath;
use wg_policy::{PolicyAction, PolicyContext, PolicyDecision, PolicyEngine};
use wg_store::{PrimitiveFrontmatter, StoredPrimitive, write_primitive};
use wg_thread::{add_message, claim_thread, complete_thread, create_thread, open_thread};
use wg_types::{ActorId, Registry};

#[tokio::test]
async fn init_create_query_and_verify_ledger_chain() {
    let temp_dir = tempdir().expect("temporary directory should be created");

    let init_output = execute(["workgraph", "--json", "init"], temp_dir.path())
        .await
        .expect("workspace initialization should succeed");
    let init_json: serde_json::Value =
        serde_json::from_str(&init_output).expect("init output should be valid JSON");
    assert_eq!(init_json["schema_version"], "v1");
    assert_eq!(init_json["success"], true);
    assert_eq!(init_json["command"], "init");
    assert_eq!(
        init_json["result"]["config"]["config_file"],
        temp_dir
            .path()
            .join(".workgraph")
            .join("config.yaml")
            .display()
            .to_string()
    );
    assert!(
        fs::try_exists(temp_dir.path().join(".workgraph").join("config.yaml"))
            .await
            .expect("config file existence check should succeed")
    );

    execute(
        [
            "workgraph",
            "--json",
            "create",
            "org",
            "--title",
            "Versatly",
            "--field",
            "summary=AI-native company",
        ],
        temp_dir.path(),
    )
    .await
    .expect("org creation should succeed");

    execute(
        [
            "workgraph",
            "--json",
            "create",
            "client",
            "--title",
            "Hale Pet Door",
            "--field",
            "account_owner=pedro",
        ],
        temp_dir.path(),
    )
    .await
    .expect("client creation should succeed");

    execute(
        [
            "workgraph",
            "--json",
            "create",
            "decision",
            "--title",
            "Rust for WorkGraph v4",
            "--field",
            "status=decided",
        ],
        temp_dir.path(),
    )
    .await
    .expect("decision creation should succeed");

    let query_output = execute(["workgraph", "--json", "query", "client"], temp_dir.path())
        .await
        .expect("client query should succeed");
    let query_json: serde_json::Value =
        serde_json::from_str(&query_output).expect("query output should be valid JSON");
    assert_eq!(query_json["success"], true);
    assert_eq!(query_json["command"], "query");
    assert_eq!(query_json["result"]["count"], 1);
    assert_eq!(
        query_json["result"]["items"][0]["frontmatter"]["id"],
        "hale-pet-door"
    );

    let status_output = execute(["workgraph", "--json", "status"], temp_dir.path())
        .await
        .expect("status should succeed");
    let status_json: serde_json::Value =
        serde_json::from_str(&status_output).expect("status output should be valid JSON");
    assert_eq!(status_json["success"], true);
    assert_eq!(status_json["command"], "status");
    assert_eq!(status_json["result"]["type_counts"]["org"], 1);
    assert_eq!(status_json["result"]["type_counts"]["client"], 1);
    assert_eq!(status_json["result"]["type_counts"]["decision"], 1);
    assert_eq!(
        status_json["result"]["last_entry"]["primitive_type"],
        "decision"
    );

    let brief_output = execute(
        ["workgraph", "--json", "brief", "--lens", "workspace"],
        temp_dir.path(),
    )
    .await
    .expect("brief should succeed");
    let brief_json: serde_json::Value =
        serde_json::from_str(&brief_output).expect("brief output should be valid JSON");
    assert_eq!(brief_json["success"], true);
    assert_eq!(brief_json["command"], "brief");
    assert_eq!(brief_json["result"]["orientation"]["lens"], "workspace");
    assert!(brief_json["result"]["workspace"]["id"].is_string());
    assert_eq!(
        brief_json["result"]["workspace"]["root"],
        temp_dir.path().display().to_string()
    );
    assert!(brief_json["result"]["primitive_counts"].is_object());
    assert!(brief_json["result"]["recent_ledger_entries"].is_array());
    assert!(
        brief_json["result"]["orientation"]["sections"]
            .as_array()
            .is_some_and(|sections| !sections.is_empty())
    );

    let capabilities_output = execute(["workgraph", "--json", "capabilities"], temp_dir.path())
        .await
        .expect("capabilities should succeed");
    let capabilities_json: serde_json::Value = serde_json::from_str(&capabilities_output)
        .expect("capabilities output should be valid JSON");
    assert_eq!(capabilities_json["command"], "capabilities");
    assert_eq!(
        capabilities_json["result"]["first_command"],
        "workgraph brief --json"
    );
    assert!(capabilities_json["result"]["commands"].is_array());
    assert!(capabilities_json["result"]["commands"][0]["flags"].is_array());
    assert!(capabilities_json["result"]["commands"][0]["examples"].is_array());

    let schema_output = execute(["workgraph", "--json", "schema", "org"], temp_dir.path())
        .await
        .expect("schema should succeed");
    let schema_json: serde_json::Value =
        serde_json::from_str(&schema_output).expect("schema output should be valid JSON");
    assert_eq!(schema_json["command"], "schema");
    assert!(schema_json["result"]["envelope_fields"].is_array());
    assert!(schema_json["result"]["primitive_types"].is_array());
    assert_eq!(
        schema_json["result"]["primitive_types"]
            .as_array()
            .expect("primitive types should be an array")
            .len(),
        1
    );

    let workspace = WorkspacePath::new(temp_dir.path());

    create_thread(
        &workspace,
        "kernel-thread-1",
        "Kernel implementation thread",
        Some("phase-1-kernel"),
    )
    .await
    .expect("thread should be created");
    open_thread(&workspace, "kernel-thread-1")
        .await
        .expect("thread should open");
    claim_thread(&workspace, "kernel-thread-1", ActorId::new("pedro"))
        .await
        .expect("thread should be claimed");
    add_message(
        &workspace,
        "kernel-thread-1",
        ActorId::new("agent:cursor"),
        "Linking implementation to [[decision/rust-for-workgraph-v4]].",
    )
    .await
    .expect("thread message should be added");
    complete_thread(&workspace, "kernel-thread-1")
        .await
        .expect("thread should complete");

    create_mission(
        &workspace,
        "phase-1-kernel",
        "Phase 1 kernel implementation",
        "Implement remaining kernel crates and tests.",
    )
    .await
    .expect("mission should be created");
    let planned = plan_mission(
        &workspace,
        "phase-1-kernel",
        vec![MissionMilestoneInput {
            id: "verification".into(),
            title: "Kernel implementation thread".into(),
            description: None,
        }],
    )
    .await
    .expect("mission should be planned");
    assert_eq!(planned.thread_ids, vec!["phase-1-kernel-verification"]);
    assert_eq!(
        planned.milestones[0].thread_id,
        "phase-1-kernel-verification"
    );
    approve_mission(&workspace, "phase-1-kernel")
        .await
        .expect("mission should be approved");
    start_mission(&workspace, "phase-1-kernel")
        .await
        .expect("mission should start");
    claim_thread(
        &workspace,
        "phase-1-kernel-verification",
        ActorId::new("pedro"),
    )
    .await
    .expect("planned milestone thread should be claimed");
    complete_thread(&workspace, "phase-1-kernel-verification")
        .await
        .expect("planned milestone thread should complete");
    validate_mission(&workspace, "phase-1-kernel")
        .await
        .expect("mission should validate");
    complete_mission(&workspace, "phase-1-kernel")
        .await
        .expect("mission should complete");
    let progress = mission_progress(&workspace, "phase-1-kernel")
        .await
        .expect("mission progress should compute");
    assert_eq!(progress.completed_threads, 1);
    assert_eq!(progress.total_threads, 1);

    let policy_primitive = StoredPrimitive {
        frontmatter: PrimitiveFrontmatter {
            r#type: "policy".to_owned(),
            id: "decision-guard".to_owned(),
            title: "Decision create guard".to_owned(),
            extra_fields: BTreeMap::from([
                (
                    "scope".to_owned(),
                    Value::Sequence(vec![Value::String("decision".to_owned())]),
                ),
                (
                    "rules".to_owned(),
                    Value::Sequence(vec![
                        Value::Mapping(
                            [
                                (
                                    Value::String("effect".to_owned()),
                                    Value::String("allow".to_owned()),
                                ),
                                (
                                    Value::String("actions".to_owned()),
                                    Value::Sequence(vec![Value::String("create".to_owned())]),
                                ),
                                (
                                    Value::String("actors".to_owned()),
                                    Value::Sequence(vec![Value::String("pedro".to_owned())]),
                                ),
                            ]
                            .into_iter()
                            .collect(),
                        ),
                        Value::Mapping(
                            [
                                (
                                    Value::String("effect".to_owned()),
                                    Value::String("deny".to_owned()),
                                ),
                                (
                                    Value::String("actions".to_owned()),
                                    Value::Sequence(vec![Value::String("create".to_owned())]),
                                ),
                                (
                                    Value::String("actors".to_owned()),
                                    Value::Sequence(vec![Value::String("intern".to_owned())]),
                                ),
                            ]
                            .into_iter()
                            .collect(),
                        ),
                    ]),
                ),
            ]),
        },
        body: "Policy body".to_owned(),
    };
    write_primitive(&workspace, &Registry::builtins(), &policy_primitive)
        .await
        .expect("policy should be written");
    let policy_engine = PolicyEngine::load(&workspace)
        .await
        .expect("policy engine should load");
    assert_eq!(
        policy_engine.evaluate(
            &ActorId::new("pedro"),
            PolicyAction::Create,
            "decision",
            &PolicyContext::default(),
        ),
        PolicyDecision::Allow
    );
    assert_eq!(
        policy_engine.evaluate(
            &ActorId::new("intern"),
            PolicyAction::Create,
            "decision",
            &PolicyContext::default(),
        ),
        PolicyDecision::Deny
    );

    let graph = build_graph(&workspace)
        .await
        .expect("graph should build from workspace primitives");
    let thread_node = NodeRef::new("thread", "kernel-thread-1");
    assert!(
        graph
            .neighbors(&thread_node, NeighborDirection::Outbound)
            .contains(&NodeRef::new("decision", "rust-for-workgraph-v4"))
    );

    let workspace_status = status(&workspace)
        .await
        .expect("orientation status should load");
    assert_eq!(workspace_status.type_counts.get("thread"), Some(&2));
    assert_eq!(workspace_status.type_counts.get("mission"), Some(&1));

    let actor_brief = brief(&workspace, &ActorId::new("pedro"))
        .await
        .expect("orientation brief should load");
    assert_eq!(actor_brief.assigned_threads.len(), 2);
    assert_eq!(actor_brief.assigned_missions.len(), 1);
    assert!(
        actor_brief
            .warnings
            .iter()
            .any(|warning| warning.contains("Graph issue"))
    );

    let checkpoint_primitive = checkpoint(
        &workspace,
        "Kernel crate implementation",
        "Finalize tests and quality checks",
    )
    .await
    .expect("checkpoint primitive should be saved");
    assert_eq!(checkpoint_primitive.frontmatter.r#type, "checkpoint");
    let actor_thread = wg_thread::load_thread(&workspace, "kernel-thread-1")
        .await
        .expect("thread should still be readable");
    assert_eq!(actor_thread.messages.len(), 1);

    verify_chain(temp_dir.path())
        .await
        .expect("ledger chain should remain valid");
}

#[tokio::test]
async fn mission_cli_lifecycle_runs_draft_through_completion() {
    let temp_dir = tempdir().expect("temporary directory should be created");

    execute(["workgraph", "--json", "init"], temp_dir.path())
        .await
        .expect("workspace initialization should succeed");

    let dry_run_output = execute(
        [
            "workgraph",
            "--json",
            "mission",
            "create",
            "--title",
            "Launch",
            "--objective",
            "Ship the launch safely.",
            "--dry-run",
        ],
        temp_dir.path(),
    )
    .await
    .expect("mission dry-run should succeed");
    let dry_run_json: serde_json::Value =
        serde_json::from_str(&dry_run_output).expect("dry-run output should be valid JSON");
    assert_eq!(dry_run_json["command"], "mission_create");
    assert_eq!(dry_run_json["result"]["outcome"], "dry_run");
    assert!(
        !fs::try_exists(temp_dir.path().join("missions").join("launch.md"))
            .await
            .expect("dry-run existence check should succeed")
    );

    let create_output = execute(
        [
            "workgraph",
            "--json",
            "mission",
            "create",
            "--title",
            "Launch",
            "--objective",
            "Ship the launch safely.",
        ],
        temp_dir.path(),
    )
    .await
    .expect("mission create should succeed");
    let create_json: serde_json::Value =
        serde_json::from_str(&create_output).expect("create output should be valid JSON");
    assert_eq!(create_json["success"], true);
    assert_eq!(create_json["result"]["outcome"], "created");
    assert_eq!(create_json["result"]["reference"], "mission/launch");
    assert_eq!(create_json["result"]["mission"]["status"], "draft");
    assert!(create_json["result"]["ledger_entry"]["hash"].is_string());

    let repeat_output = execute(
        [
            "workgraph",
            "--json",
            "mission",
            "create",
            "--title",
            "Launch",
            "--objective",
            "Ship the launch safely.",
        ],
        temp_dir.path(),
    )
    .await
    .expect("repeated identical mission create should noop");
    let repeat_json: serde_json::Value =
        serde_json::from_str(&repeat_output).expect("noop output should be valid JSON");
    assert_eq!(repeat_json["result"]["outcome"], "noop");

    let plan_output = execute(
        [
            "workgraph",
            "--json",
            "mission",
            "plan",
            "launch",
            "--milestone",
            "scoping=Scoping",
            "--milestone",
            "verification=Verification",
        ],
        temp_dir.path(),
    )
    .await
    .expect("mission plan should succeed");
    let plan_json: serde_json::Value =
        serde_json::from_str(&plan_output).expect("plan output should be valid JSON");
    assert_eq!(plan_json["command"], "mission_plan");
    assert_eq!(plan_json["result"]["mission"]["status"], "planned");
    assert_eq!(plan_json["result"]["progress"]["total_threads"], 2);

    execute(
        ["workgraph", "--json", "mission", "approve", "launch"],
        temp_dir.path(),
    )
    .await
    .expect("mission approve should succeed");
    execute(
        ["workgraph", "--json", "mission", "start", "launch"],
        temp_dir.path(),
    )
    .await
    .expect("mission start should succeed");

    for thread_id in ["launch-scoping", "launch-verification"] {
        execute(["workgraph", "--json", "claim", thread_id], temp_dir.path())
            .await
            .expect("milestone thread should claim");
        execute(
            ["workgraph", "--json", "complete", thread_id],
            temp_dir.path(),
        )
        .await
        .expect("milestone thread should complete");
    }

    execute(
        ["workgraph", "--json", "mission", "validate", "launch"],
        temp_dir.path(),
    )
    .await
    .expect("mission validate should succeed");
    let complete_output = execute(
        ["workgraph", "--json", "mission", "complete", "launch"],
        temp_dir.path(),
    )
    .await
    .expect("mission complete should succeed");
    let complete_json: serde_json::Value =
        serde_json::from_str(&complete_output).expect("complete output should be valid JSON");
    assert_eq!(complete_json["command"], "mission_complete");
    assert_eq!(complete_json["result"]["mission"]["status"], "completed");
    assert_eq!(complete_json["result"]["progress"]["completed_threads"], 2);

    execute(
        ["workgraph", "--json", "mission", "cancel", "launch"],
        temp_dir.path(),
    )
    .await
    .expect_err("completed mission should reject cancellation");

    verify_chain(temp_dir.path())
        .await
        .expect("ledger chain should remain valid");
}

#[tokio::test]
async fn mission_cli_cancel_and_status_frontmatter_hygiene() {
    let temp_dir = tempdir().expect("temporary directory should be created");

    execute(["workgraph", "--json", "init"], temp_dir.path())
        .await
        .expect("workspace initialization should succeed");
    execute(
        [
            "workgraph",
            "--json",
            "mission",
            "create",
            "--title",
            "Abandoned effort",
            "--objective",
            "An objective that will be cancelled.",
        ],
        temp_dir.path(),
    )
    .await
    .expect("mission create should succeed");

    let cancel_output = execute(
        [
            "workgraph",
            "--json",
            "mission",
            "cancel",
            "abandoned-effort",
        ],
        temp_dir.path(),
    )
    .await
    .expect("mission cancel should succeed");
    let cancel_json: serde_json::Value =
        serde_json::from_str(&cancel_output).expect("cancel output should be valid JSON");
    assert_eq!(cancel_json["command"], "mission_cancel");
    assert_eq!(cancel_json["result"]["mission"]["status"], "cancelled");

    fs::create_dir_all(temp_dir.path().join("people"))
        .await
        .expect("people directory should exist");
    fs::write(
        temp_dir.path().join("people").join("drifted.md"),
        "---\ntype: person\nid: drifted\ntitle: Drifted\nnickname: ped\n---\n",
    )
    .await
    .expect("hand-edited person should be written");

    let status_output = execute(["workgraph", "--json", "status"], temp_dir.path())
        .await
        .expect("status should succeed");
    let status_json: serde_json::Value =
        serde_json::from_str(&status_output).expect("status output should be valid JSON");
    let frontmatter_issues = status_json["result"]["frontmatter_issues"]
        .as_array()
        .expect("frontmatter issues should be an array");
    assert_eq!(frontmatter_issues.len(), 1);
    assert_eq!(frontmatter_issues[0]["reference"], "person/drifted");
    assert_eq!(frontmatter_issues[0]["field"], "nickname");
    assert!(
        frontmatter_issues[0]["fix"]
            .as_str()
            .expect("fix should be a string")
            .contains("workgraph schema person")
    );

    verify_chain(temp_dir.path())
        .await
        .expect("ledger chain should remain valid");
}
