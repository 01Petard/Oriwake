// [INPUT]: 数据流指令及本机记录。
// [OUTPUT]: 展示清单、确认清除并验证留存。
// [POS]: 由 native/workflow/mod.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;

impl App {
    pub(in crate::native) unsafe fn route_dataflow(&mut self, command: crate::diagnostics::dataflow::Command) {
        use crate::diagnostics::dataflow::{self, Command};
        match command {
            Command::ShowFlows => {
                let text = dataflow::text_summary();
                self.local_answer(&text);
            }
            Command::ShowRetention => {
                let text = dataflow::inventory_text(&dataflow::support_dir());
                self.local_answer(&text);
            }
            Command::ShowAll => {
                let mut text = dataflow::text_summary();
                text.push('\n');
                text.push_str(&dataflow::inventory_text(&dataflow::support_dir()));
                self.local_answer(&text);
            }
            Command::ExportDiagnostics => {
                let context = dataflow::DiagnosticsContext {
                    model: self.profile.model.clone(),
                    host: self.profile.url.host_str().unwrap_or("").to_owned(),
                    ax_trusted: controls::trusted(),
                    ax_usable: controls::usable(),
                    post_events: controls::event_access(),
                    mic_allowed: permissions::microphone_allowed(),
                    screen_capture: video::allowed(),
                };
                let dir = dataflow::diagnostics_dir(&dataflow::support_dir());
                match dataflow::export_diagnostics(&dir, &context) {
                    Ok(path) => self.local_answer(&format!(
                        "已导出脱敏诊断：{}（不含密钥、对话正文、截图或音频）",
                        path.display()
                    )),
                    Err(error) => set(self.status, &error),
                }
            }
            Command::DeleteHistory => {
                self.history_delete_pending = true;
                self.local_answer(
                    "将删除本机历史对话（wali.db 及 WAL/SHM），已生成的成果文件、产物清单、性能日志与设置不变。输入「确认删除历史」执行；其他输入取消。",
                );
            }
            Command::ConfirmDeleteHistory => {
                if !self.history_delete_pending {
                    self.local_answer("当前没有待删除的本机历史；如需删除请先输入「删除历史」。");
                    return;
                }
                self.history_delete_pending = false;
                match self.delete_local_history() {
                    Ok(bytes) => self.local_answer(&format!(
                        "已删除本机历史对话（{bytes} 字节）；产物清单、性能日志与设置保留。"
                    )),
                    Err(error) => set(self.status, &error),
                }
            }
            Command::CancelDeleteHistory => {
                self.history_delete_pending = false;
                set(self.status, "已取消删除历史");
            }
        }
    }

    pub(in crate::native) unsafe fn delete_local_history(&mut self) -> Result<u64, String> {
        self.archive.close_db();
        let removed = crate::diagnostics::dataflow::delete_history(&crate::diagnostics::dataflow::support_dir());
        self.reset_chat();
        let _ = self.init_archive();
        removed
    }
}

pub(in crate::native) unsafe fn check_dataflow(a: &mut App, workdir: &str) {
    use crate::diagnostics::dataflow::{self, PermissionState};
    let workdir = std::path::PathBuf::from(workdir);
    let previous_data = std::env::var_os("WALI_DATA_DIR");
    let previous_diag = std::env::var_os("WALI_DIAGNOSTICS_DIR");
    let model = if a.profile.model.trim().is_empty() {
        "未配置模型（仅本地路径）".to_owned()
    } else {
        a.profile.model.clone()
    };
    let os = crate::desktop::adaptation::os_version();
    let started = Instant::now();
    let root = workdir.join("data");
    let result: Result<(), String> = (|| {
        let _ = std::fs::remove_dir_all(&workdir);
        std::fs::create_dir_all(&workdir).map_err(|e| format!("无法创建验证目录：{e}"))?;
        std::env::set_var("WALI_DATA_DIR", &root);
        std::env::remove_var("WALI_DIAGNOSTICS_DIR");
        a.settings.speak_enabled = false;

        // 1. Clean first install: private directory, empty history, manifests;
        //    a second install must refuse to overwrite.
        let first = dataflow::first_install(&root, dataflow::now_ms())?;
        let state = dataflow::read_install(&root)?;
        if first.schema != 1
            || !first.history_empty
            || state.schema != 1
            || !first.created.iter().any(|c| c == "wali.db")
            || !first.created.iter().any(|c| c == "install.json")
            || !first.created.iter().any(|c| c == "dataflow.json")
            || !first.created.iter().any(|c| c == "retention.txt")
        {
            return Err(format!("首次安装产物不完整：{first:?}"));
        }
        let reinstall = dataflow::first_install(&root, dataflow::now_ms())
            .err()
            .ok_or("重复首次安装未被拒绝")?;
        {
            use std::os::unix::fs::PermissionsExt;
            let dir_mode = std::fs::metadata(&root)
                .map_err(|e| format!("无法读取数据目录权限：{e}"))?
                .permissions()
                .mode()
                & 0o777;
            let install_mode = std::fs::metadata(root.join("install.json"))
                .map_err(|e| format!("无法读取安装状态权限：{e}"))?
                .permissions()
                .mode()
                & 0o777;
            if dir_mode != 0o700 || install_mode != 0o600 {
                return Err(format!(
                    "首次安装权限不符：目录 {dir_mode:o}，install.json {install_mode:o}"
                ));
            }
        }
        println!(
            "数据流与留存: 首次安装 → 0700 数据目录、空历史库、schema=1、清单与留存文件（{}）；重复安装被拒绝（{}）",
            first.created.join("/"),
            reinstall
        );
        println!("{}", dataflow::text_summary());
        println!("{}", dataflow::inventory_text(&root));

        // 2. Chat commands show the data flows and the on-disk retention list.
        a.last_reply = None;
        a.route_input("查看数据流".into(), false);
        let flows_reply = a.last_reply.clone().unwrap_or_default();
        for needle in [
            "麦克风",
            "屏幕",
            "对话",
            "历史",
            "产物",
            "日志",
            "密钥",
            "诊断",
            "去向：",
            "留存：",
            "控制：",
        ] {
            if !flows_reply.contains(needle) {
                return Err(format!("「查看数据流」回复缺少「{needle}」"));
            }
        }
        a.last_reply = None;
        a.route_input("留存清单".into(), false);
        let inventory_reply = a.last_reply.clone().unwrap_or_default();
        for needle in ["留存清单", "本机历史对话", "wali.db", "保留至删除"] {
            if !inventory_reply.contains(needle) {
                return Err(format!("「留存清单」回复缺少「{needle}」"));
            }
        }
        let root_text = root.to_string_lossy().into_owned();
        if !inventory_reply.contains(&root_text) {
            return Err("留存清单未标出当前数据目录".into());
        }
        let inventory = dataflow::retention_inventory(&root);
        println!(
            "数据流与留存: 聊天「查看数据流」列出 {} 条数据流（去向/留存/控制），「留存清单」列出 {} 项（含 wali.db 路径与大小）",
            dataflow::FLOWS.len(),
            inventory.len()
        );

        // 3. Insufficient permissions: each missing grant has an explicit
        //    [BLOCKED_*] reason and never dispatches the gated action.
        let real_state = PermissionState {
            ax_trusted: controls::trusted(),
            ax_usable: controls::usable(),
            post_events: controls::event_access(),
            screen_capture: video::allowed(),
            microphone: permissions::microphone_allowed(),
        };
        let granted = PermissionState {
            ax_trusted: true,
            ax_usable: true,
            post_events: true,
            screen_capture: true,
            microphone: true,
        };
        let denied_cases = [
            (
                "辅助功能",
                PermissionState {
                    ax_trusted: false,
                    ax_usable: false,
                    ..granted
                },
                "[BLOCKED_PERMISSION_AX]",
            ),
            (
                "事件投递",
                PermissionState {
                    post_events: false,
                    ..granted
                },
                "[BLOCKED_PERMISSION_POST_EVENTS]",
            ),
            (
                "录屏",
                PermissionState {
                    screen_capture: false,
                    ..granted
                },
                "[BLOCKED_PERMISSION_SCREEN]",
            ),
            (
                "麦克风",
                PermissionState {
                    microphone: false,
                    ..granted
                },
                "[BLOCKED_PERMISSION_MIC]",
            ),
        ];
        for (label, state, code) in denied_cases {
            let mut dispatched = 0;
            let error = dataflow::gated_action(state, || dispatched += 1).expect_err("缺少权限时动作不应通过");
            if !error.starts_with(code) || dispatched != 0 {
                return Err(format!("{label}权限不足处理不符：{error}，派发 {dispatched} 次"));
            }
        }
        let mut granted_dispatched = 0;
        dataflow::gated_action(granted, || granted_dispatched += 1).map_err(|e| format!("全部授权时仍被阻断：{e}"))?;
        if granted_dispatched != 1 {
            return Err("全部授权时动作未派发".into());
        }
        println!(
            "数据流与留存: 权限不足 → 缺少辅助功能/事件投递/录屏/麦克风分别返回 [BLOCKED_PERMISSION_*] 且动作派发 0 次；全部授权派发 1 次（实机 AX={}/{} 事件={} 录屏={} 麦克风={}）",
            real_state.ax_trusted,
            real_state.ax_usable,
            real_state.post_events,
            real_state.screen_capture,
            real_state.microphone
        );

        // 4. Seed real history and artifact ledger, upgrade, then roll back.
        let conversation_marker = "绝密对话标记·不应进入诊断";
        let artifact_line = "{\"path\":\"/tmp/wali-dataflow-artifact.xlsx\",\"kind\":\"xlsx\"}\n";
        {
            let mut store = crate::conversation::history::Store::open(&root.join("wali.db"))?;
            store.scope("local")?;
            store.append(
                &crate::conversation::history::Item::Line("你".into(), conversation_marker.into()),
                "升级前上下文",
            )?;
        }
        std::fs::write(root.join("artifacts.jsonl"), artifact_line).map_err(|e| format!("无法写入产物清单：{e}"))?;
        let before_db = std::fs::read(root.join("wali.db")).map_err(|e| format!("无法读取历史库：{e}"))?;
        let before_artifacts =
            std::fs::read(root.join("artifacts.jsonl")).map_err(|e| format!("无法读取产物清单：{e}"))?;
        let before_install = std::fs::read(root.join("install.json")).map_err(|e| format!("无法读取安装状态：{e}"))?;
        let upgraded = dataflow::upgrade(&root, 2)?;
        if upgraded.schema != 2 || !upgraded.features.iter().any(|f| f == "dataflow-manifest-v2") {
            return Err(format!("升级后的安装状态不符：{upgraded:?}"));
        }
        if std::fs::read(root.join("wali.db")).map_err(|e| e.to_string())? != before_db {
            return Err("升级改写了既有历史库".into());
        }
        if std::fs::read(root.join("artifacts.jsonl")).map_err(|e| e.to_string())? != before_artifacts {
            return Err("升级改写了产物清单".into());
        }
        {
            let mut store = crate::conversation::history::Store::open(&root.join("wali.db"))?;
            store.scope("local")?;
            let rows = store.list("")?;
            if !rows.iter().any(|row| row.title.contains("绝密对话标记")) {
                return Err("升级后历史对话未保留".into());
            }
        }
        let backups: Vec<_> = std::fs::read_dir(root.join("backups"))
            .map_err(|e| format!("升级未创建备份目录：{e}"))?
            .flatten()
            .filter(|entry| entry.path().join("backup.json").is_file())
            .collect();
        if backups.is_empty() {
            return Err("升级前未留下可回滚快照".into());
        }
        std::fs::write(root.join("upgrade-created.tmp"), b"new in schema 2")
            .map_err(|e| format!("无法写入升级后新增文件：{e}"))?;
        let rolled = dataflow::rollback(&root)?;
        if rolled.schema != 1 {
            return Err(format!("回滚后 schema 应为 1，实际 {}", rolled.schema));
        }
        if root.join("upgrade-created.tmp").exists() {
            return Err("回滚未清理升级后新增文件".into());
        }
        if std::fs::read(root.join("wali.db")).map_err(|e| e.to_string())? != before_db
            || std::fs::read(root.join("artifacts.jsonl")).map_err(|e| e.to_string())? != before_artifacts
            || std::fs::read(root.join("install.json")).map_err(|e| e.to_string())? != before_install
        {
            return Err("回滚后数据文件未逐字节恢复".into());
        }
        {
            let mut store = crate::conversation::history::Store::open(&root.join("wali.db"))?;
            store.scope("local")?;
            if store.list("")?.is_empty() {
                return Err("回滚后历史对话不可读".into());
            }
        }
        println!(
            "数据流与留存: 升级 → schema 1→2（保留历史 {} 字节与产物清单 {} 字节，备份快照 {} 份）；回滚 → schema 2→1，历史库/产物/安装状态逐字节一致，升级新增文件已清理",
            before_db.len(),
            before_artifacts.len(),
            backups.len()
        );

        // 5. Redacted diagnostics export: includes versions/permissions/model/
        //    flows but never the stored key, conversation or artifact content.
        a.last_reply = None;
        a.route_input("导出诊断".into(), false);
        let export_reply = a.last_reply.clone().unwrap_or_default();
        if !export_reply.contains("已导出脱敏诊断") {
            return Err(format!("「导出诊断」未完成：{export_reply}"));
        }
        let diag_dir = dataflow::diagnostics_dir(&root);
        let diag_path = std::fs::read_dir(&diag_dir)
            .map_err(|e| format!("无法读取诊断目录：{e}"))?
            .flatten()
            .map(|entry| entry.path())
            .find(|path| {
                path.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with("diagnostics-") && n.ends_with(".json"))
            })
            .ok_or("未生成诊断 JSON")?;
        let diag_text = std::fs::read_to_string(&diag_path).map_err(|e| format!("无法读取诊断导出：{e}"))?;
        let json: serde_json::Value = serde_json::from_str(&diag_text).map_err(|e| format!("诊断 JSON 损坏：{e}"))?;
        if json["schema"].as_u64() != Some(1)
            || json["app"]["version"].as_str() != Some(env!("CARGO_PKG_VERSION"))
            || json["system"]["platform"].as_str() != Some(std::env::consts::OS)
            || json["system"]["os_version"].as_str().unwrap_or("").is_empty()
            || json["model"]["name"].as_str() != Some(model.as_str())
            || json["data_flows"]["flows"]
                .as_array()
                .map(|flows| flows.len())
                .unwrap_or(0)
                != dataflow::FLOWS.len()
            || json["retention_policy"]["diagnostics_contains_secrets"].as_bool() != Some(false)
            || json["retention_policy"]["diagnostics_contains_conversation"].as_bool() != Some(false)
            || json["retention_policy"]["diagnostics_contains_screenshots"].as_bool() != Some(false)
            || json["retention_policy"]["diagnostics_contains_audio"].as_bool() != Some(false)
            || json["permissions"]["accessibility_trusted"].as_bool() != Some(real_state.ax_trusted)
            || json["permissions"]["microphone"].as_bool() != Some(real_state.microphone)
            || json["permissions"]["screen_capture"].as_bool() != Some(real_state.screen_capture)
        {
            return Err(format!("诊断 JSON 内容不符：{diag_text}"));
        }
        let db_text = String::from_utf8_lossy(&before_db);
        if !db_text.contains("绝密对话标记") {
            return Err("对话标记未写入历史库，无法核验导出脱敏".into());
        }
        let stored_key = crate::services::connection::Profile::stored_key(&a.profile.account());
        let key_checked = stored_key.as_deref().is_some_and(|key| !key.is_empty());
        let mut forbidden: Vec<&str> = vec!["绝密对话标记", "Bearer ", artifact_line.trim(), "sk-"];
        if let Some(key) = stored_key.as_deref()
            && !key.is_empty()
        {
            forbidden.push(key);
        }
        dataflow::redaction_check(&diag_path, &forbidden)?;
        println!(
            "数据流与留存: 诊断导出 → {}（{} 字节，schema=1，含版本/权限/模型「{}」/{} 条数据流，明确排除密钥/正文/截图/音频；敏感标记与对话正文不在文件中{}）",
            diag_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("diagnostics.json"),
            diag_text.len(),
            model,
            dataflow::FLOWS.len(),
            if key_checked {
                "，已用钥匙串密钥核验"
            } else {
                "，本机未存密钥"
            }
        );

        // 6. Deleting history needs explicit confirmation and only removes the
        //    history database files; artifacts and settings stay byte-equal.
        let db_size = std::fs::metadata(root.join("wali.db"))
            .map_err(|e| format!("无法读取历史库大小：{e}"))?
            .len();
        a.last_reply = None;
        a.route_input("删除历史".into(), false);
        if !a.history_delete_pending || !root.join("wali.db").is_file() {
            return Err("「删除历史」未进入等待确认或提前删除了文件".into());
        }
        let ask = a.last_reply.clone().unwrap_or_default();
        if !ask.contains("确认删除历史") {
            return Err(format!("删除确认提示缺少指令：{ask}"));
        }
        a.route_input("查看数据流".into(), false);
        if a.history_delete_pending || !root.join("wali.db").is_file() {
            return Err("其他输入未取消删除历史或历史已被删除".into());
        }
        a.route_input("删除历史".into(), false);
        a.last_reply = None;
        a.route_input("确认删除历史".into(), false);
        let deleted_reply = a.last_reply.clone().unwrap_or_default();
        if !deleted_reply.contains("已删除本机历史对话") {
            return Err(format!("确认删除未完成：{deleted_reply}"));
        }
        if root.join("wali.db").exists() {
            return Err("删除历史后 wali.db 仍存在".into());
        }
        if std::fs::read(root.join("artifacts.jsonl")).map_err(|e| e.to_string())? != before_artifacts
            || std::fs::read(root.join("install.json")).map_err(|e| e.to_string())? != before_install
        {
            return Err("删除历史影响了产物清单或安装状态".into());
        }
        let after_inventory = dataflow::retention_inventory(&root);
        let history_gone = after_inventory
            .iter()
            .find(|entry| entry.kind == "history")
            .is_some_and(|entry| !entry.exists);
        let artifacts_kept = after_inventory
            .iter()
            .find(|entry| entry.kind == "artifact-ledger")
            .is_some_and(|entry| entry.exists && entry.bytes == before_artifacts.len() as u64);
        if !history_gone || !artifacts_kept {
            return Err("删除后留存清单状态不符".into());
        }
        println!(
            "数据流与留存: 删除历史 → 首句仅要求确认（{} 字节仍在）；「查看数据流」取消确认；「确认删除历史」仅移除 wali.db/-wal/-shm，产物清单 {} 字节与安装状态逐字节保留",
            db_size,
            before_artifacts.len()
        );

        // 7. One acceptance contract for macOS today and the planned Windows
        //    adapter; identical case ids and expectations, adapter column only.
        let mac = dataflow::acceptance_contract("macos");
        let win = dataflow::acceptance_contract("windows");
        let pairs =
            |cases: &[dataflow::ContractCase]| cases.iter().map(|case| (case.id, case.expected)).collect::<Vec<_>>();
        if pairs(&mac) != pairs(&win) {
            return Err("macOS 与 Windows 验收合同用例不一致".into());
        }
        for required in [
            "data-flows",
            "first-install",
            "insufficient-permission",
            "upgrade",
            "rollback",
            "delete-history",
            "diagnostics-export",
            "same-contract",
        ] {
            if !mac.iter().any(|case| case.id == required) {
                return Err(format!("验收合同缺少用例 {required}"));
            }
        }
        println!(
            "数据流与留存: 同一验收合同覆盖 macOS 与未来 Windows（{} 项，用例 id 与预期完全一致，仅适配器列不同）",
            mac.len()
        );
        for case in &mac {
            println!(
                "  合同[{}] {} → 预期：{}；macOS：{}；Windows（计划）：{}",
                case.id, case.requirement, case.expected, case.macos_adapter, case.windows_adapter
            );
        }
        println!(
            "数据流与留存清单验收通过：数据流 {} 项 · 留存清单 {} 项 · 首次安装/权限不足/升级/回滚/诊断导出/删除历史/同一合同 全部通过（模型「{}」× macOS {}，耗时 {}ms）",
            dataflow::FLOWS.len(),
            dataflow::retention_inventory(&root).len(),
            model,
            os,
            started.elapsed().as_millis()
        );
        Ok(())
    })();
    match previous_data {
        Some(value) => std::env::set_var("WALI_DATA_DIR", value),
        None => std::env::remove_var("WALI_DATA_DIR"),
    }
    match previous_diag {
        Some(value) => std::env::set_var("WALI_DIAGNOSTICS_DIR", value),
        None => std::env::remove_var("WALI_DIAGNOSTICS_DIR"),
    }
    if let Err(error) = result {
        eprintln!("{error}");
        std::process::exit(1);
    }
}
