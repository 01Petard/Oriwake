// [INPUT]: dataflow.rs的公开与内部接口。
// [OUTPUT]: 验证生成数据清单及脱敏诊断报告。
// [POS]: 仅在测试构建中编译，由 diagnostics/dataflow.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;

fn temp(label: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!("wali-dataflow-{label}-{}-{}", std::process::id(), now_ms()));
    let _ = std::fs::remove_dir_all(&path);
    path
}

#[test]
fn manifest_lists_every_data_flow_and_controls() {
    let text = text_summary();
    for needle in ["麦克风", "屏幕", "对话", "历史", "产物", "日志", "密钥", "诊断"] {
        assert!(text.contains(needle), "manifest missing {needle}");
    }
    assert!(FLOWS.iter().any(|f| f.id == "model" && f.leaves_device));
    let json = manifest_json();
    assert!(json["flows"].as_array().unwrap().len() >= 8);
    assert!(
        json["secrets_excluded_from_diagnostics"]
            .as_array()
            .unwrap()
            .contains(&serde_json::json!("api_key"))
    );
}

#[test]
fn first_install_upgrade_rollback_delete_and_inventory() {
    let root = temp("lifecycle");
    let first = first_install(&root, 1000).unwrap();
    assert_eq!(first.schema, 1);
    assert!(root.join("wali.db").is_file());
    assert!(first_install(&root, 1001).is_err(), "重复安装必须被拒绝");
    // Seed real history and an artifact ledger entry.
    {
        let mut store = crate::conversation::history::Store::open(&root.join("wali.db")).unwrap();
        store.scope("local").unwrap();
        store
            .append(
                &crate::conversation::history::Item::Line("你".into(), "保留的旧对话".into()),
                "旧上下文",
            )
            .unwrap();
    }
    std::fs::write(root.join("artifacts.jsonl"), "{\"path\":\"a.xlsx\"}\n").unwrap();
    let before_db = std::fs::read(root.join("wali.db")).unwrap();
    let before_artifacts = std::fs::read(root.join("artifacts.jsonl")).unwrap();

    let upgraded = upgrade(&root, 2).unwrap();
    assert_eq!(upgraded.schema, 2);
    assert!(upgraded.features.iter().any(|f| f == "dataflow-manifest-v2"));
    assert_eq!(std::fs::read(root.join("wali.db")).unwrap(), before_db);
    assert_eq!(std::fs::read(root.join("artifacts.jsonl")).unwrap(), before_artifacts);
    assert!(!root.join("backups").read_dir().unwrap().next().is_none());

    let rolled = rollback(&root).unwrap();
    assert_eq!(rolled.schema, 1);
    assert_eq!(std::fs::read(root.join("wali.db")).unwrap(), before_db);
    assert_eq!(std::fs::read(root.join("artifacts.jsonl")).unwrap(), before_artifacts);
    // History is still readable after rollback.
    {
        let mut store = crate::conversation::history::Store::open(&root.join("wali.db")).unwrap();
        store.scope("local").unwrap();
        assert_eq!(store.list("").unwrap().len(), 1);
    }
    let inventory = retention_inventory(&root);
    let history = inventory.iter().find(|entry| entry.kind == "history").unwrap();
    assert!(history.exists && history.bytes > 0);
    assert!(inventory_text(&root).contains("本机历史对话"));

    // Delete only the history database; artifact ledger must stay.
    let removed = delete_history(&root).unwrap();
    assert!(removed > 0);
    assert!(!root.join("wali.db").exists());
    assert_eq!(std::fs::read(root.join("artifacts.jsonl")).unwrap(), before_artifacts);
    assert!(root.join("install.json").is_file());
}

#[test]
fn diagnostics_export_excludes_secrets_and_conversation() {
    let root = temp("diagnostics");
    let context = DiagnosticsContext {
        model: "deepseek-flash".into(),
        host: "https://api.example.test/v1".into(),
        ax_trusted: true,
        ax_usable: true,
        post_events: false,
        mic_allowed: true,
        screen_capture: false,
    };
    let path = export_diagnostics(&root, &context).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("deepseek-flash"));
    assert!(text.contains("dataflow") || text.contains("麦克风"));
    assert!(text.contains("\"diagnostics_contains_secrets\": false"));
    for forbidden in ["sk-secret", "Bearer ", "这段对话不能泄露"] {
        assert!(!text.contains(forbidden));
    }
    redaction_check(&path, &["sk-secret", "Bearer "]).unwrap();
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn chat_commands_are_explicit_and_ignore_task_requests() {
    use Command::*;
    assert_eq!(parse_command("查看数据流"), Some(ShowFlows));
    assert_eq!(parse_command("请帮我查看一下留存清单。"), Some(ShowRetention));
    assert_eq!(parse_command("数据流与留存清单"), Some(ShowAll));
    assert_eq!(parse_command("导出诊断"), Some(ExportDiagnostics));
    assert_eq!(parse_command("删除历史"), Some(DeleteHistory));
    assert_eq!(parse_command("确认删除历史"), Some(ConfirmDeleteHistory));
    assert_eq!(parse_command("取消删除"), Some(CancelDeleteHistory));
    // Ordinary task requests that merely mention a keyword are not hijacked.
    assert_eq!(parse_command("帮我打开浏览器查看数据流页面"), None);
    assert_eq!(parse_command("删除历史记录里那个重复文件"), None);
    assert_eq!(parse_command("导出一个诊断工具"), None);
}

#[test]
fn permission_gate_blocks_each_missing_grant_without_dispatch() {
    let granted = PermissionState {
        ax_trusted: true,
        ax_usable: true,
        post_events: true,
        screen_capture: true,
        microphone: true,
    };
    assert!(permission_gate(granted).is_ok());
    let cases = [
        (
            PermissionState {
                ax_trusted: false,
                ax_usable: false,
                ..granted
            },
            "[BLOCKED_PERMISSION_AX]",
        ),
        (
            PermissionState {
                post_events: false,
                ..granted
            },
            "[BLOCKED_PERMISSION_POST_EVENTS]",
        ),
        (
            PermissionState {
                screen_capture: false,
                ..granted
            },
            "[BLOCKED_PERMISSION_SCREEN]",
        ),
        (
            PermissionState {
                microphone: false,
                ..granted
            },
            "[BLOCKED_PERMISSION_MIC]",
        ),
    ];
    for (state, code) in cases {
        let mut dispatched = 0;
        let error = gated_action(state, || dispatched += 1).unwrap_err();
        assert!(error.starts_with(code), "{error}");
        assert_eq!(dispatched, 0, "blocked action must not be dispatched: {code}");
    }
    let mut dispatched = 0;
    gated_action(granted, || dispatched += 1).unwrap();
    assert_eq!(dispatched, 1);
}

#[test]
fn same_acceptance_contract_covers_macos_and_windows() {
    let mac = acceptance_contract("macos");
    let win = acceptance_contract("windows");
    let ids = |cases: &[ContractCase]| cases.iter().map(|c| (c.id, c.expected)).collect::<Vec<_>>();
    assert_eq!(ids(&mac), ids(&win));
    for required in [
        "first-install",
        "insufficient-permission",
        "upgrade",
        "rollback",
        "delete-history",
        "diagnostics-export",
        "data-flows",
        "same-contract",
    ] {
        assert!(mac.iter().any(|c| c.id == required), "contract lacks {required}");
    }
    assert!(mac.iter().all(|c| !c.windows_supported));
    assert!(win.iter().any(|c| c.windows_adapter.contains("计划")));
}
