use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use mellos_adapters::generic::CustomAgentRegistry;
use mellos_core::data::node::{
    AgentKind, ContractApprover, DirectoryMode, GitMode, ManagedNode, ManagedNodeParams, NodeId,
};
use mellos_core::data::paths::{RelDirPath, RelFilePath, RelGlob};
use mellos_core::data::project::LanguageKind;
use mellos_core::data::text::NonEmptyText;
use mellos_core::data::tree::TreeTopology;
use mellos_core::rules::build_attribution::DiagnosticSeverity;
use mellos_metrics::anti_demo_review::{
    AntiDemoReviewError, parse_anti_demo_findings_json, plan_headless_anti_demo_review,
    select_cross_vendor_reviewer,
};
use mellos_metrics::cpp_plugin::{
    ClangTidyOutcome, audit_cpp_includes, parse_clang_tidy_output, run_clang_tidy_if_available,
};
use mellos_metrics::git_hotspots::{parse_git_numstat_log, rank_hotspots};
use mellos_metrics::lang_plugins::{parse_cargo_clippy_json, parse_ruff_json, parse_tsc_output};
use mellos_metrics::treesitter_scan::{compute_structural_delta, scan_source_str};
use mellos_store::metrics_repo::{AntiDemoCategory, AntiDemoSeverity};
use tempfile::TempDir;

fn make_node(
    id: &str,
    name: &str,
    dir: RelDirPath,
    mode: DirectoryMode,
    agent: Option<AgentKind>,
) -> ManagedNode {
    ManagedNode::new(ManagedNodeParams {
        id: NodeId::parse(id).unwrap(),
        display_name: NonEmptyText::parse(name).unwrap(),
        dir,
        mode,
        agent,
        fallback_agents: vec![],
        git_mode: GitMode::Inherit,
        watch_voice: false,
        agent_sandbox: false,
    })
    .unwrap()
}

fn sample_game_topology() -> TreeTopology {
    let root = make_node(
        "root",
        "AGame",
        RelDirPath::root(),
        DirectoryMode::Manager {
            own_writable_globs: vec![RelGlob::parse("CMakeLists.txt").unwrap()],
        },
        Some(AgentKind::Agy),
    );
    let source = make_node(
        "source",
        "Source",
        RelDirPath::parse("Source").unwrap(),
        DirectoryMode::Manager {
            own_writable_globs: vec![],
        },
        Some(AgentKind::Agy),
    );
    let shared = make_node(
        "source/shared",
        "Shared",
        RelDirPath::parse("Source/Shared").unwrap(),
        DirectoryMode::Contract {
            allowed_readers: vec![
                NodeId::parse("source/game-core").unwrap(),
                NodeId::parse("source/rendering").unwrap(),
            ],
            approver: ContractApprover::Boss,
            public_api_globs: vec![RelGlob::parse("Public/**/*.h").unwrap()],
        },
        None,
    );
    let game_core = make_node(
        "source/game-core",
        "GameCore",
        RelDirPath::parse("Source/GameCore").unwrap(),
        DirectoryMode::Leaf {
            allowed_deps: vec![NodeId::parse("source/shared").unwrap()],
            public_api_globs: vec![],
        },
        Some(AgentKind::Agy),
    );
    let rendering = make_node(
        "source/rendering",
        "Rendering",
        RelDirPath::parse("Source/Rendering").unwrap(),
        DirectoryMode::Leaf {
            allowed_deps: vec![NodeId::parse("source/shared").unwrap()],
            public_api_globs: vec![],
        },
        Some(AgentKind::Claude),
    );
    let third_party = make_node(
        "third-party",
        "ThirdParty",
        RelDirPath::parse("ThirdParty").unwrap(),
        DirectoryMode::Frozen,
        None,
    );
    let sandbox = make_node(
        "prototypes/sandbox",
        "_Sandbox",
        RelDirPath::parse("_Sandbox").unwrap(),
        DirectoryMode::Sandbox { expires_at: None },
        Some(AgentKind::Codex),
    );

    TreeTopology::build(vec![
        root,
        source,
        shared,
        game_core,
        rendering,
        third_party,
        sandbox,
    ])
    .unwrap()
}

#[test]
fn cpp_include_audit_catches_illegal_cross_node_dep_and_sandbox_violation_and_degrades_without_compile_commands()
 {
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path();
    fs::create_dir_all(repo.join("Source/Shared/Public")).unwrap();
    fs::create_dir_all(repo.join("Source/Shared/Private")).unwrap();
    fs::create_dir_all(repo.join("Source/GameCore/Combat")).unwrap();
    fs::create_dir_all(repo.join("Source/Rendering")).unwrap();
    fs::create_dir_all(repo.join("ThirdParty/Fmt")).unwrap();
    fs::create_dir_all(repo.join("_Sandbox")).unwrap();

    fs::write(
        repo.join("Source/Shared/Public/Attr.h"),
        "#include \"ThirdParty/Fmt/format.h\"\nstruct Attr {};\n",
    )
    .unwrap();
    fs::write(
        repo.join("Source/Shared/Private/SecretImpl.h"),
        "struct Secret {};\n",
    )
    .unwrap();
    fs::write(
        repo.join("Source/Rendering/Shader.h"),
        "struct Shader {};\n",
    )
    .unwrap();
    fs::write(repo.join("ThirdParty/Fmt/format.h"), "struct Fmt {};\n").unwrap();
    fs::write(repo.join("_Sandbox/ProtoPhysics.h"), "struct Proto {};\n").unwrap();

    fs::write(
        repo.join("Source/GameCore/Combat/Damage.cpp"),
        r#"
#include "Source/Shared/Public/Attr.h"
/* inline comment */ #include "Source/Rendering/Shader.h"
#include "Source/Shared/Private/SecretImpl.h"
#include "_Sandbox/ProtoPhysics.h"
/* multi-line
#include "Source/Rendering/CommentedOut.h"
*/
// #include "Source/Rendering/IgnoredInComment.h"
int ComputeDamage(int x) { return x; }
"#,
    )
    .unwrap();

    let tree = sample_game_topology();
    let damage_rel = RelFilePath::parse("Source/GameCore/Combat/Damage.cpp").unwrap();
    let shared_attr_rel = RelFilePath::parse("Source/Shared/Public/Attr.h").unwrap();
    let report =
        audit_cpp_includes(repo, &tree, &[damage_rel.clone(), shared_attr_rel], &[]).unwrap();

    assert_eq!(report.scanned_files, 2);
    // 1) inline-commented `#include "Source/Rendering/Shader.h"` caught (undeclared cross-node dep)
    // 2) `#include "Source/Shared/Private/SecretImpl.h"` caught (private header outside Shared's `Public/**/*.h`)
    // 3) Contract `Shared/Public/Attr.h` -> Frozen `ThirdParty/Fmt/format.h` is ALLOWED!
    assert_eq!(report.illegal_deps.len(), 2);
    assert!(
        report
            .illegal_deps
            .iter()
            .any(|d| d.to_node.as_str() == "source/rendering")
    );
    assert!(
        report
            .illegal_deps
            .iter()
            .any(|d| d.to_node.as_str() == "source/shared"
                && d.detail.as_str().contains("public_api_globs"))
    );

    assert_eq!(report.sandbox_violations.len(), 1);
    assert_eq!(
        report.sandbox_violations[0].referenced_sandbox.as_str(),
        "prototypes/sandbox"
    );
    assert_eq!(
        report.sandbox_violations[0].referenced_path.as_str(),
        "_Sandbox/ProtoPhysics.h"
    );

    // Missing compile_commands.json degrades cleanly without failing.
    let tidy = run_clang_tidy_if_available(repo, None, &[damage_rel]);
    assert!(matches!(
        tidy,
        ClangTidyOutcome::DegradedMissingCompileCommands { .. }
    ));

    // Parser handles Windows absolute paths with drive colon cleanly.
    let fake_tidy = format!(
        "{}:12:5: warning: magic number 4002 [cppcoreguidelines-avoid-magic-numbers]\n",
        repo.join("Source/GameCore/Combat/Damage.cpp").display()
    );
    let parsed = parse_clang_tidy_output(repo, &fake_tidy);
    assert_eq!(parsed.len(), 1);
    assert_eq!(parsed[0].file.as_str(), "Source/GameCore/Combat/Damage.cpp");
    assert_eq!(parsed[0].line, Some(12));
    assert_eq!(parsed[0].severity, DiagnosticSeverity::Warning);
}

#[test]
fn treesitter_scan_computes_metrics_across_four_languages_anti_gaming_and_delta() {
    let cpp_before = r"
int calc(int x) {
    if (x > 0) {
        return x;
    }
    return 0;
}
";
    let cpp_after = r"
// TODO: remove HACK and DEMO fallback
int tiny1() { return 1; }
int tiny2() { return 2; }
int tiny3() { return 3; }
int complex_fn(int a, int b) {
    if (a > 0 && b > 0) {
        for (int i = 0; i < a; ++i) {
            if (i == b) {
                return i;
            }
        }
    }
    return 0;
}
";

    let cpp_path = RelFilePath::parse("Source/GameCore/Calc.cpp").unwrap();
    let m_before = scan_source_str(&cpp_path, cpp_before).unwrap();
    let m_after = scan_source_str(&cpp_path, cpp_after).unwrap();

    assert_eq!(m_after.language, LanguageKind::Cpp);
    assert_eq!(m_after.function_count, 4);
    assert_eq!(m_after.short_function_count, 3);
    assert!(m_after.short_function_ratio >= 0.74);
    assert_eq!(m_after.max_nesting_depth, 3);
    assert!(m_after.approximate_cyclomatic >= 5);
    assert_eq!(m_after.marker_counts.todo, 1);
    assert_eq!(m_after.marker_counts.hack, 1);
    assert_eq!(m_after.marker_counts.demo, 1);

    let delta = compute_structural_delta(Some(&m_before), &m_after);
    assert!(delta.max_nesting_delta > 0);
    assert_eq!(delta.todo_hack_demo_delta, 3);
    assert!(delta.cyclomatic_delta > 0);

    // Rust, TypeScript, and Python grammars all parse cleanly
    let rust_m = scan_source_str(
        &RelFilePath::parse("crates/core/src/lib.rs").unwrap(),
        "pub fn check(v: i32) -> i32 { if v > 0 { match v { 1 => 1, _ => 2 } } else { 0 } }",
    )
    .unwrap();
    assert_eq!(rust_m.language, LanguageKind::Rust);
    assert_eq!(rust_m.function_count, 1);
    assert!(rust_m.max_nesting_depth >= 2);

    let ts_m = scan_source_str(
        &RelFilePath::parse("apps/desktop/src/view.tsx").unwrap(),
        "export function View(x: number) { if (x > 1) { return <div/>; } return null; }",
    )
    .unwrap();
    assert_eq!(ts_m.language, LanguageKind::TypeScript);
    assert_eq!(ts_m.function_count, 1);

    let py_m = scan_source_str(
        &RelFilePath::parse("scripts/check.py").unwrap(),
        "def run(xs):\n    for x in xs:\n        if x > 0:\n            return x\n    return 0\n",
    )
    .unwrap();
    assert_eq!(py_m.language, LanguageKind::Python);
    assert_eq!(py_m.function_count, 1);
    assert_eq!(py_m.max_nesting_depth, 2);
}

#[test]
fn git_hotspots_parses_numstat_renames_and_ranks_churn_times_complexity() {
    let raw_log = r"
__COMMIT__
15	3	Source/GameCore/Combat/Damage.cpp
2	1	Source/Shared/Attr.h
-	-	Assets/Hero.png
__COMMIT__
8	4	Source/GameCore/Combat/{OldDamage.cpp => Damage.cpp}
__COMMIT__
10	2	Source/GameCore/Combat/Damage.cpp
1	0	.mellos/project.toml
";

    let churn = parse_git_numstat_log(raw_log);
    assert_eq!(churn.len(), 3);

    let damage = RelFilePath::parse("Source/GameCore/Combat/Damage.cpp").unwrap();
    let attr = RelFilePath::parse("Source/Shared/Attr.h").unwrap();
    let damage_churn = churn.iter().find(|c| c.rel_path == damage).unwrap();
    assert_eq!(damage_churn.commits_count, 3);
    assert_eq!(damage_churn.lines_added, 33);

    let mut cyclo = BTreeMap::new();
    cyclo.insert(damage.clone(), 18);
    cyclo.insert(attr.clone(), 2);

    let hotspots = rank_hotspots(&churn, &cyclo, 2);
    assert_eq!(hotspots[0].rel_path, damage);
    assert_eq!(hotspots[0].hotspot_score, 54);
}

#[test]
fn language_plugin_diagnostic_parsers_decode_cargo_tsc_and_ruff() {
    let cargo_jsonl = r#"{"reason":"compiler-message","message":{"level":"warning","message":"unused variable: `x`","spans":[{"file_name":"crates/mellos-core/src/lib.rs","line_start":10,"column_start":9,"is_primary":true}]}}"#;
    let rust_diags = parse_cargo_clippy_json(cargo_jsonl);
    assert_eq!(rust_diags.len(), 1);
    assert_eq!(rust_diags[0].file.as_str(), "crates/mellos-core/src/lib.rs");
    assert_eq!(rust_diags[0].severity, DiagnosticSeverity::Warning);

    let tsc_out =
        "src/api/client.ts(42,13): error TS2345: Argument of type 'string' is not assignable.\n";
    let ts_diags = parse_tsc_output(tsc_out);
    assert_eq!(ts_diags.len(), 1);
    assert_eq!(ts_diags[0].line, Some(42));
    assert_eq!(ts_diags[0].column, Some(13));
    assert_eq!(ts_diags[0].severity, DiagnosticSeverity::Error);

    let ruff_json = r#"[{"filename":"C:/Repo/scripts/lint.py","message":"Unused import","code":"F401","location":{"row":3,"column":8}}]"#;
    let py_diags = parse_ruff_json(Path::new("C:/Repo"), ruff_json);
    assert_eq!(py_diags.len(), 1);
    assert_eq!(py_diags[0].file.as_str(), "scripts/lint.py");
    assert_eq!(py_diags[0].severity, DiagnosticSeverity::Error);
}

#[test]
fn anti_demo_reviewer_prefers_cross_vendor_and_strictly_validates_five_variant_enum() {
    let chosen = select_cross_vendor_reviewer(
        &AgentKind::Agy,
        Some(&AgentKind::Codex),
        &[AgentKind::Agy, AgentKind::Codex, AgentKind::Claude],
    );
    assert_eq!(chosen, Some(AgentKind::Codex));

    // When author == configured reviewer, still pick a distinct vendor if available
    let distinct = select_cross_vendor_reviewer(
        &AgentKind::Codex,
        Some(&AgentKind::Codex),
        &[AgentKind::Codex, AgentKind::Claude],
    );
    assert_eq!(distinct, Some(AgentKind::Claude));

    let tmp = TempDir::new().unwrap();
    let spec = plan_headless_anti_demo_review(
        &AgentKind::Codex,
        &CustomAgentRegistry::empty(),
        tmp.path(),
        &tmp.path().join("rt"),
        "No hardcodes",
        "Keep inventory generic",
        "+ if (item_id == 4002) return 999;",
    )
    .unwrap();
    assert!(spec.args.contains(&"read-only".to_owned()));

    let valid_json = r#"
{
  "findings": [
    {
      "severity": "warning",
      "category": "hardcode_branch",
      "rel_path": "Source/GameCore/Inventory/Slot.cpp",
      "line": 88,
      "summary": "Hardcoded item ID 4002 bypasses modifier table."
    }
  ]
}
"#;
    let findings = parse_anti_demo_findings_json(valid_json, &AgentKind::Codex).unwrap();
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].severity, AntiDemoSeverity::Warning);
    assert_eq!(findings[0].category, AntiDemoCategory::HardcodeBranch);
    assert_eq!(findings[0].reviewer_agent, AgentKind::Codex);

    // Real `codex exec --json` multi-line JSONL output format
    let codex_jsonl = concat!(
        r#"{"type":"thread.started","thread_id":"th_123"}"#,
        "\n",
        r#"{"type":"item.completed","item":{"id":"it_1","type":"agent_message","text":"{\"findings\":[{\"severity\":\"error\",\"category\":\"demo_placeholder\",\"rel_path\":\"Source/GameCore/Stub.cpp\",\"line\":12,\"summary\":\"Dummy stub returns hardcoded true\"}]}"}}"#,
        "\n",
        r#"{"type":"turn.completed","usage":{"input_tokens":100}}"#
    );
    let codex_findings = parse_anti_demo_findings_json(codex_jsonl, &AgentKind::Codex).unwrap();
    assert_eq!(codex_findings.len(), 1);
    assert_eq!(
        codex_findings[0].category,
        AntiDemoCategory::DemoPlaceholder
    );
    assert_eq!(codex_findings[0].severity, AntiDemoSeverity::Error);

    // Real `claude --print --output-format json --json-schema` envelope with `structured_output`
    let claude_envelope = r#"{"type":"result","subtype":"success","is_error":false,"structured_output":{"findings":[{"severity":"warning","category":"generality_erosion","rel_path":"Source/GameCore/Slot.cpp","line":44,"summary":"Third item-specific branch added."}]}}"#;
    let claude_findings =
        parse_anti_demo_findings_json(claude_envelope, &AgentKind::Claude).unwrap();
    assert_eq!(claude_findings.len(), 1);
    assert_eq!(
        claude_findings[0].category,
        AntiDemoCategory::GeneralityErosion
    );

    // Agy/Claude envelope with JSON embedded inside `"result"` string
    let result_string_envelope = r#"{"type":"result","result":"```json\n{\"findings\":[{\"severity\":\"info\",\"category\":\"invariant_leak\",\"rel_path\":\"Source/Shared/Attr.h\",\"line\":null,\"summary\":\"Leaks raw internal vector.\"}]}\n```"}"#;
    let agy_findings =
        parse_anti_demo_findings_json(result_string_envelope, &AgentKind::Agy).unwrap();
    assert_eq!(agy_findings.len(), 1);
    assert_eq!(agy_findings[0].category, AntiDemoCategory::InvariantLeak);

    let invalid_cat = r#"{"findings":[{"severity":"warning","category":"made_up_cat","rel_path":"Source/A.cpp","line":1,"summary":"bad"}]}"#;
    assert!(matches!(
        parse_anti_demo_findings_json(invalid_cat, &AgentKind::Codex),
        Err(AntiDemoReviewError::InvalidCategory { .. })
    ));
}
