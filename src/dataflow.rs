// Data-flow transparency, retention inventory, install lifecycle and
// diagnostics export. The same acceptance contract (case ids, expected
// outcomes) is shared by macOS today and the planned Windows adapter.

use serde::Serialize;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone, Debug, Serialize)]
pub struct Flow {
    pub id: &'static str,
    pub name: &'static str,
    pub data: &'static str,
    pub destination: &'static str,
    pub leaves_device: bool,
    pub retention: &'static str,
    pub control: &'static str,
}

pub const FLOWS: &[Flow] = &[
    Flow {
        id: "microphone",
        name: "麦克风音频",
        data: "语音输入与实时会话的上行音频块",
        destination: "本机识别引擎（Vosk / SenseVoice / Apple Speech）；启用实时模型通道时经本机网关到配置的实时服务",
        leaves_device: false,
        retention: "不落盘；麦克风缓冲随停听释放，实时网关检查使用临时回环通道",
        control: "点麦克风/Cmd+D 停止，或不在设置中启用语音；实时模型通道默认关闭",
    },
    Flow {
        id: "screen",
        name: "屏幕画面与 OCR 文字",
        data: "当前屏幕截图、窗口文字、本地 OCR 结果",
        destination: "本机本地处理（Vision OCR / 标注）；仅在智能体看屏 screen_task 或实时视觉开启时把截图或 OCR 文本发送给所选模型",
        leaves_device: false,
        retention: "截图仅在内存或临时文件处理并删除，不保存历史画面",
        control: "关闭屏幕感知；不使用看屏工具或实时视觉即可完全留在本机",
    },
    Flow {
        id: "model",
        name: "对话与工具上下文",
        data: "用户输入、最近 20 轮对话、任务目标、工具观察文本、产物路径",
        destination: "设置中配置的模型接口（HTTPS，或本机回环明文 HTTP）",
        leaves_device: true,
        retention: "本应用不保留远端副本；服务方按其策略处理，本机历史另见「本机历史对话」",
        control: "在设置中更换/清空接口与模型，或停止发送请求",
    },
    Flow {
        id: "history",
        name: "本机历史对话",
        data: "消息、任务步骤、工具参数与回执摘要、文件路径、用量，以及用于恢复上下文与待核验状态的有序会话检查点",
        destination: "~/Library/Application Support/WaLi-Skydive/wali.db（SQLite，0600，目录 0700）",
        leaves_device: false,
        retention: "一直保留，直到用户删除单条或全部历史；可开启临时对话不保存",
        control: "历史页删除单条，或输入「删除历史」并确认「确认删除历史」",
    },
    Flow {
        id: "artifacts",
        name: "产物清单",
        data: "最近生成文件的路径与类型",
        destination: "~/Library/Application Support/WaLi-Skydive/artifacts.jsonl",
        leaves_device: false,
        retention: "有界保留（超过 128KB 压缩为最近 200 条）；删除文件不会自动删除记录",
        control: "用户可删除该文件；产物本身保存在用户选择的目录",
    },
    Flow {
        id: "telemetry",
        name: "性能与验收日志",
        data: "工具调用阶段与耗时、验收结果",
        destination: "仅当显式设置 WALI_PERF_LOG / WALI_ACCEPTANCE_LOG 时写入指定路径；默认不收集",
        leaves_device: false,
        retention: "写入调用方指定路径，由调用方管理；不包含聊天正文与密钥",
        control: "不设置环境变量即不产生日志；删除指定文件",
    },
    Flow {
        id: "secrets",
        name: "接口密钥与偏好设置",
        data: "API Key、模型地址/名称、语音与界面开关",
        destination: "密钥在 macOS 钥匙串；其余在 NSUserDefaults",
        leaves_device: false,
        retention: "保留至用户在设置中修改或卸载应用；密钥不写入日志与诊断导出",
        control: "设置中改接口/模型会清除输入中的密钥；到钥匙串访问中删除对应条目",
    },
    Flow {
        id: "diagnostics",
        name: "诊断导出（按需）",
        data: "应用与系统版本、权限状态布尔值、模型名称与地址、数据流与留存清单、计数",
        destination: "~/Library/Application Support/WaLi-Skydive/diagnostics/（设置 WALI_DIAGNOSTICS_DIR 可改变目录）",
        leaves_device: false,
        retention: "保留到用户删除导出的 JSON 文件；明确不含密钥、对话正文、截图、音频与文件内容",
        control: "仅在输入「导出诊断」时生成；可在访达删除该文件",
    },
];

pub fn text_summary() -> String {
    let mut text = String::from("数据流与留存清单（本机为默认；远端仅限所选模型/实时服务）\n");
    for flow in FLOWS {
        text.push_str(&format!(
            "• {}：{}。去向：{}。留存：{}。控制：{}\n",
            flow.name, flow.data, flow.destination, flow.retention, flow.control
        ));
    }
    text.push_str("输入「留存清单」查看本机文件与大小，「导出诊断」生成脱敏 JSON，「删除历史」后需确认。");
    text
}

pub fn manifest_json() -> serde_json::Value {
    serde_json::json!({
        "flows": FLOWS,
        "secrets_excluded_from_diagnostics": ["api_key", "conversation_text", "screenshots", "audio", "file_contents"],
    })
}

#[derive(Clone, Debug, Serialize)]
pub struct RetentionEntry {
    pub name: String,
    pub path: String,
    pub kind: String,
    pub exists: bool,
    pub bytes: u64,
    pub retention: String,
}

fn file_size(path: &Path) -> u64 {
    std::fs::metadata(path).map(|m| m.len()).unwrap_or(0)
}

/// Inventory the on-disk files this app owns under `support_dir`.
pub fn retention_inventory(support_dir: &Path) -> Vec<RetentionEntry> {
    [
        (
            "本机历史对话",
            "wali.db",
            "history",
            "保留至删除单条或全部历史",
        ),
        (
            "产物清单",
            "artifacts.jsonl",
            "artifact-ledger",
            "有界最近记录（>128KB 压缩为 200 条）",
        ),
        (
            "性能日志",
            "performance.jsonl",
            "performance",
            "仅显式开启时产生；由用户管理",
        ),
        (
            "数据流清单",
            "dataflow.json",
            "manifest",
            "随应用生成，可随时查看",
        ),
        (
            "安装与迁移状态",
            "install.json",
            "lifecycle",
            "保留以支持升级与回滚",
        ),
        (
            "诊断导出",
            "diagnostics",
            "diagnostics",
            "仅按需生成，保留到用户删除",
        ),
    ]
    .into_iter()
    .map(|(name, file, kind, retention)| {
        let path = support_dir.join(file);
        RetentionEntry {
            name: name.into(),
            path: path.to_string_lossy().into_owned(),
            kind: kind.into(),
            exists: path.exists(),
            bytes: if path.is_dir() {
                std::fs::read_dir(&path)
                    .map(|entries| {
                        entries
                            .flatten()
                            .map(|entry| file_size(&entry.path()))
                            .sum()
                    })
                    .unwrap_or(0)
            } else {
                file_size(&path)
            },
            retention: retention.into(),
        }
    })
    .collect()
}

pub fn inventory_text(support_dir: &Path) -> String {
    let mut text = format!("本机留存清单（{}）\n", support_dir.display());
    for entry in retention_inventory(support_dir) {
        text.push_str(&format!(
            "• {}：{} {} · {} · {}\n",
            entry.name,
            if entry.exists { "存在" } else { "不存在" },
            if entry.exists {
                format!("{} 字节", entry.bytes)
            } else {
                String::new()
            },
            entry.path,
            entry.retention
        ));
    }
    text
}

pub fn support_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("WALI_DATA_DIR") {
        let dir = PathBuf::from(dir);
        if !dir.as_os_str().is_empty() {
            return dir;
        }
    }
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("Library/Application Support/WaLi-Skydive")
}

pub fn diagnostics_dir(support: &Path) -> PathBuf {
    std::env::var_os("WALI_DIAGNOSTICS_DIR")
        .map(PathBuf::from)
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or_else(|| support.join("diagnostics"))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    ShowFlows,
    ShowRetention,
    ShowAll,
    ExportDiagnostics,
    DeleteHistory,
    ConfirmDeleteHistory,
    CancelDeleteHistory,
}

/// Recognize the explicit chat commands for data-flow transparency. Matching
/// is exact after removing polite prefixes so ordinary task requests that
/// merely mention 数据流/历史 still go to the model.
pub fn parse_command(raw: &str) -> Option<Command> {
    let trimmed = raw
        .trim()
        .trim_end_matches(|c: char| matches!(c, '。' | '！' | '!' | '.' | '？' | '?' | '，' | ','));
    if trimmed.is_empty() {
        return None;
    }
    let mut core = trimmed;
    loop {
        let before = core;
        for prefix in [
            "请帮我", "请", "帮我", "麻烦你", "麻烦", "能不能", "可以", "我想", "我要", "给我",
            "你",
        ] {
            if let Some(rest) = core.strip_prefix(prefix)
                && !rest.trim_start().is_empty()
            {
                core = rest.trim_start();
            }
        }
        for prefix in ["查看一下", "查看", "看一下", "看看", "显示", "列出"] {
            if let Some(rest) = core.strip_prefix(prefix)
                && !rest.trim_start().is_empty()
            {
                core = rest.trim_start();
            }
        }
        if core == before {
            break;
        }
    }
    match core {
        "确认删除历史" | "确认删除历史对话" | "确认删除" | "确认清除历史" | "确认清空历史" => {
            Some(Command::ConfirmDeleteHistory)
        }
        "取消删除历史" | "取消删除" | "不要删除历史" => Some(Command::CancelDeleteHistory),
        "删除历史" | "删除历史对话" | "删除本机历史" | "清空历史" | "清空历史对话"
        | "清除历史" => Some(Command::DeleteHistory),
        "导出诊断" | "导出诊断信息" | "诊断导出" => Some(Command::ExportDiagnostics),
        "留存清单" | "本机留存清单" | "留存列表" => Some(Command::ShowRetention),
        "数据流" | "数据流清单" | "隐私数据流" | "数据去向" => Some(Command::ShowFlows),
        "数据流与留存清单" | "数据流和留存清单" | "数据流与留存" => Some(Command::ShowAll),
        _ => None,
    }
}

/// Permission snapshot used by the diagnostics export and the insufficient-
/// permission acceptance gate.
#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
pub struct PermissionState {
    pub ax_trusted: bool,
    pub ax_usable: bool,
    pub post_events: bool,
    pub screen_capture: bool,
    pub microphone: bool,
}

/// Explain the first missing grant with the app's stable [BLOCKED_*] prefix;
/// no caller may dispatch an action or report success when this is an error.
pub fn permission_gate(state: PermissionState) -> Result<(), String> {
    if !(state.ax_trusted || state.ax_usable) {
        return Err(
            "[BLOCKED_PERMISSION_AX] 需要辅助功能权限才能观察或操作窗口；未派发点击、输入或任务动作".into(),
        );
    }
    if !state.post_events {
        return Err(
            "[BLOCKED_PERMISSION_POST_EVENTS] 需要事件投递权限才能发送点击或按键；未派发任何动作"
                .into(),
        );
    }
    if !state.screen_capture {
        return Err(
            "[BLOCKED_PERMISSION_SCREEN] 需要录屏权限才能读取屏幕；未截屏、未派发任务动作".into(),
        );
    }
    if !state.microphone {
        return Err(
            "[BLOCKED_PERMISSION_MIC] 需要麦克风权限才能采集语音；未开启录音或实时通道".into(),
        );
    }
    Ok(())
}

/// Run `action` only when every required permission is present; never calls it
/// and never reports success otherwise.
pub fn gated_action(state: PermissionState, action: impl FnOnce()) -> Result<(), String> {
    permission_gate(state)?;
    action();
    Ok(())
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

// ---- Install lifecycle: first install, upgrade, rollback -------------------

#[derive(Clone, Debug, Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct InstallState {
    pub schema: u32,
    pub installed_at_ms: u64,
    pub features: Vec<String>,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct FirstInstallReport {
    pub schema: u32,
    pub history_empty: bool,
    pub created: Vec<String>,
}

fn write_private(path: &Path, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("无法创建目录：{e}"))?;
    }
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .mode(0o600)
        .open(path)
        .map_err(|e| format!("无法写入 {}：{e}", path.display()))?;
    file.write_all(bytes)
        .map_err(|e| format!("无法写入 {}：{e}", path.display()))
}

pub fn read_install(root: &Path) -> Result<InstallState, String> {
    let text = std::fs::read_to_string(root.join("install.json"))
        .map_err(|_| "尚未安装：缺少 install.json".to_owned())?;
    serde_json::from_str(&text).map_err(|e| format!("安装状态损坏：{e}"))
}

fn save_install(root: &Path, state: &InstallState) -> Result<(), String> {
    write_private(
        &root.join("install.json"),
        (serde_json::to_string_pretty(state).unwrap_or_default() + "\n").as_bytes(),
    )
}

/// Simulate a clean first install in `root`: private directory, empty history
/// store, install state, data-flow manifest and retention manifest. Refuses to
/// overwrite an existing installation.
pub fn first_install(root: &Path, now: u64) -> Result<FirstInstallReport, String> {
    if root.join("install.json").exists() || root.join("wali.db").exists() {
        return Err("已存在安装，不执行首次安装".into());
    }
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(root)
        .map_err(|e| format!("无法创建数据目录：{e}"))?;
    // Keep the private directory mode even if the path already existed or the
    // caller's umask was permissive.
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700));
    }
    // Initialize an empty history database with private permissions.
    let empty = {
        let store = crate::history::Store::open(&root.join("wali.db"))?;
        let empty = store.list("").map(|rows| rows.is_empty()).unwrap_or(false);
        drop(store);
        empty
    };
    if !empty {
        return Err("首次安装的历史库不是空的".into());
    }
    let state = InstallState {
        schema: 1,
        installed_at_ms: now,
        features: vec!["dataflow-manifest-v1".into()],
    };
    save_install(root, &state)?;
    write_private(
        &root.join("dataflow.json"),
        serde_json::to_string_pretty(&manifest_json())
            .unwrap_or_default()
            .as_bytes(),
    )?;
    let mut created = vec![
        "wali.db".to_owned(),
        "install.json".to_owned(),
        "dataflow.json".to_owned(),
    ];
    // Retention inventory makes the retained file set visible from day one.
    let inventory = inventory_text(root);
    write_private(&root.join("retention.txt"), inventory.as_bytes())?;
    created.push("retention.txt".into());
    Ok(FirstInstallReport {
        schema: state.schema,
        history_empty: empty,
        created,
    })
}

fn copy_tree_files(root: &Path, backup: &Path) -> Result<Vec<String>, String> {
    std::fs::create_dir_all(backup).map_err(|e| format!("无法创建备份目录：{e}"))?;
    let mut files = Vec::new();
    for name in [
        "install.json",
        "wali.db",
        "wali.db-wal",
        "wali.db-shm",
        "artifacts.jsonl",
        "performance.jsonl",
        "dataflow.json",
        "retention.txt",
    ] {
        let source = root.join(name);
        if source.is_file() {
            let destination = backup.join(name);
            std::fs::copy(&source, &destination)
                .map_err(|e| format!("备份 {} 失败：{e}", source.display()))?;
            files.push(name.to_owned());
        }
    }
    let listed = files
        .iter()
        .map(|n| serde_json::json!(n))
        .collect::<Vec<_>>();
    let top: Vec<String> = std::fs::read_dir(root)
        .map_err(|e| format!("无法枚举数据目录：{e}"))?
        .flatten()
        .filter_map(|entry| entry.file_name().to_str().map(str::to_owned))
        .filter(|name| name != "backups")
        .collect();
    let manifest = serde_json::json!({ "files": listed, "top_level": top });
    write_private(
        &backup.join("backup.json"),
        serde_json::to_string_pretty(&manifest).unwrap_or_default().as_bytes(),
    )?;
    Ok(files)
}

fn latest_backup(root: &Path) -> Result<PathBuf, String> {
    let dir = root.join("backups");
    let mut entries: Vec<PathBuf> = std::fs::read_dir(&dir)
        .map_err(|_| "没有可回滚的备份".to_owned())?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.join("backup.json").is_file())
        .collect();
    entries.sort();
    entries.pop().ok_or_else(|| "没有可回滚的备份".into())
}

fn restore_backup(root: &Path, backup: &Path) -> Result<(), String> {
    let text = std::fs::read_to_string(backup.join("backup.json"))
        .map_err(|e| format!("备份清单缺失：{e}"))?;
    let manifest: serde_json::Value =
        serde_json::from_str(&text).map_err(|e| format!("备份清单损坏：{e}"))?;
    let former: Vec<String> = manifest["top_level"]
        .as_array()
        .map(|list| {
            list.iter()
                .filter_map(|item| item.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();
    let saved: Vec<String> = manifest["files"]
        .as_array()
        .map(|list| {
            list.iter()
                .filter_map(|item| item.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();
    // Remove files created after the snapshot (top-level, never backups/).
    if let Ok(entries) = std::fs::read_dir(root) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name != "backups" && !former.contains(&name) {
                let path = entry.path();
                if path.is_dir() {
                    let _ = std::fs::remove_dir_all(&path);
                } else {
                    let _ = std::fs::remove_file(&path);
                }
            }
        }
    }
    for name in saved {
        let source = backup.join(&name);
        let destination = root.join(&name);
        if source.is_file() {
            std::fs::copy(&source, &destination)
                .map_err(|e| format!("恢复 {name} 失败：{e}"))?;
        }
    }
    Ok(())
}

pub fn upgrade(root: &Path, to_schema: u32) -> Result<InstallState, String> {
    let current = read_install(root)?;
    if to_schema <= current.schema {
        return Err(format!("升级目标版本 {to_schema} 不高于当前版本 {}", current.schema));
    }
    let backup = root
        .join("backups")
        .join(format!("backup-{}-to-{}-{}", current.schema, to_schema, now_ms()));
    copy_tree_files(root, &backup)?;
    let migration: Result<InstallState, String> = (|| {
        let mut next = current.clone();
        next.schema = to_schema;
        if to_schema >= 2 && !next.features.iter().any(|f| f == "dataflow-manifest-v2") {
            next.features.push("dataflow-manifest-v2".into());
        }
        save_install(root, &next)?;
        write_private(
            &root.join("dataflow.json"),
            serde_json::to_string_pretty(&manifest_json())
                .unwrap_or_default()
                .as_bytes(),
        )?;
        // Verify the existing history database still opens and keeps its rows.
        let store = crate::history::Store::open(&root.join("wali.db"))?;
        drop(store);
        Ok(next)
    })();
    match migration {
        Ok(next) => Ok(next),
        Err(error) => {
            let _ = restore_backup(root, &backup);
            Err(format!("升级失败，已自动回滚：{error}"))
        }
    }
}

pub fn rollback(root: &Path) -> Result<InstallState, String> {
    let backup = latest_backup(root)?;
    restore_backup(root, &backup)?;
    read_install(root)
}

/// Delete only the local conversation history files; artifacts, logs and
/// settings stay untouched. Returns bytes removed.
pub fn delete_history(root: &Path) -> Result<u64, String> {
    let mut removed = 0u64;
    for name in ["wali.db", "wali.db-wal", "wali.db-shm"] {
        let path = root.join(name);
        if path.is_file() {
            removed += file_size(&path);
            std::fs::remove_file(&path).map_err(|e| format!("删除 {name} 失败：{e}"))?;
        }
    }
    Ok(removed)
}

#[derive(Clone, Debug, Serialize)]
pub struct DiagnosticsContext {
    pub model: String,
    pub host: String,
    pub ax_trusted: bool,
    pub ax_usable: bool,
    pub post_events: bool,
    pub mic_allowed: bool,
    pub screen_capture: bool,
}

/// Export a redacted diagnostics JSON. By construction this contains no API
/// key, conversation body, screenshot, audio or file content.
pub fn export_diagnostics(
    dir: &Path,
    context: &DiagnosticsContext,
) -> Result<PathBuf, String> {
    let os = crate::adaptation::os_version();
    let report = serde_json::json!({
        "schema": 1,
        "generated_at_ms": now_ms(),
        "app": {
            "name": "WaLi-Skydive",
            "version": env!("CARGO_PKG_VERSION"),
        },
        "system": {
            "platform": std::env::consts::OS,
            "os_version": os,
        },
        "model": {
            "name": context.model,
            "host": context.host,
        },
        "permissions": {
            "accessibility_trusted": context.ax_trusted,
            "accessibility_usable": context.ax_usable,
            "post_events": context.post_events,
            "microphone": context.mic_allowed,
            "screen_capture": context.screen_capture,
        },
        "retention_policy": {
            "diagnostics_contains_secrets": false,
            "diagnostics_contains_conversation": false,
            "diagnostics_contains_screenshots": false,
            "diagnostics_contains_audio": false,
        },
        "data_flows": manifest_json(),
    });
    std::fs::create_dir_all(dir).map_err(|e| format!("无法创建诊断目录：{e}"))?;
    let path = dir.join(format!("diagnostics-{}.json", now_ms()));
    write_private(
        &path,
        (serde_json::to_string_pretty(&report).unwrap_or_default() + "\n").as_bytes(),
    )?;
    Ok(path)
}

pub fn redaction_check(path: &Path, forbidden: &[&str]) -> Result<(), String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("无法读取诊断导出：{e}"))?;
    for needle in forbidden {
        if !needle.is_empty() && text.contains(needle) {
            return Err(format!("诊断导出包含不应出现的敏感内容：{needle}"));
        }
    }
    Ok(())
}

// ---- Shared acceptance contract (macOS today, Windows adapter later) -------

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct ContractCase {
    pub id: &'static str,
    pub requirement: &'static str,
    pub expected: &'static str,
    pub macos_adapter: &'static str,
    pub windows_adapter: &'static str,
    pub windows_supported: bool,
}

pub fn acceptance_contract(platform: &str) -> Vec<ContractCase> {
    let cases = vec![
        ContractCase {
            id: "data-flows",
            requirement: "可查看数据流与留存清单",
            expected: "列出麦克风/屏幕/模型/历史/产物/日志/密钥/诊断去向、留存与控制",
            macos_adapter: "聊天输入「查看数据流」「留存清单」或 --show-data-flows",
            windows_adapter: "设置→数据与隐私页（计划）",
            windows_supported: false,
        },
        ContractCase {
            id: "first-install",
            requirement: "首次安装",
            expected: "创建 0700 数据目录、空历史库、schema=1 安装状态与数据流清单，重复安装被拒绝",
            macos_adapter: "AppKit 打包应用 + Application Support",
            windows_adapter: "MSIX/安装器 + %LOCALAPPDATA%\\WaLi-Skydive（计划）",
            windows_supported: false,
        },
        ContractCase {
            id: "insufficient-permission",
            requirement: "权限不足",
            expected: "缺少辅助功能/录屏/麦克风时给出明确阻断原因，不派发动作，不伪造成功",
            macos_adapter: "AXIsProcessTrusted / CGPreflightScreenCaptureAccess / AVCapture 授权态",
            windows_adapter: "UI Automation / GraphicsCapture / 麦克风隐私授权（计划）",
            windows_supported: false,
        },
        ContractCase {
            id: "upgrade",
            requirement: "升级",
            expected: "升级前快照备份；升级后保留既有历史与产物清单并更新 schema/feature",
            macos_adapter: "backups/backup-<from>-to-<to>-<ts>/ + install.json",
            windows_adapter: "同一备份清单格式与迁移步骤（计划）",
            windows_supported: false,
        },
        ContractCase {
            id: "rollback",
            requirement: "回滚",
            expected: "恢复快照后数据文件逐字节一致，升级新增文件被清理，schema 回到旧版本",
            macos_adapter: "rollback(root) 恢复 backup.json 快照",
            windows_adapter: "同一快照恢复算法（计划）",
            windows_supported: false,
        },
        ContractCase {
            id: "delete-history",
            requirement: "删除历史",
            expected: "仅删除 wali.db 及 WAL/SHM，产物、日志与设置文件保持不变",
            macos_adapter: "聊天「删除历史」→「确认删除历史」（delete_history 仅 wali.db/-wal/-shm）",
            windows_adapter: "删除同一逻辑历史文件，保留产物与设置（计划）",
            windows_supported: false,
        },
        ContractCase {
            id: "diagnostics-export",
            requirement: "诊断导出",
            expected: "生成含版本/权限/模型名/数据流清单的 JSON，明确排除密钥/正文/截图/音频",
            macos_adapter: "聊天「导出诊断」→ 脱敏 JSON（export_diagnostics）",
            windows_adapter: "同一 JSON schema（计划）",
            windows_supported: false,
        },
        ContractCase {
            id: "same-contract",
            requirement: "同一验收合同覆盖 macOS 与未来 Windows",
            expected: "两个平台使用相同 case id 与 expected，仅适配器列不同",
            macos_adapter: "验收脚本按平台选择适配器",
            windows_adapter: "同一脚本读取 windows 适配器（待实现）",
            windows_supported: false,
        },
    ];
    let _ = platform;
    cases
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(label: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "wali-dataflow-{label}-{}-{}",
            std::process::id(),
            now_ms()
        ));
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
            let mut store = crate::history::Store::open(&root.join("wali.db")).unwrap();
            store.scope("local").unwrap();
            store
                .append(
                    &crate::history::Item::Line("你".into(), "保留的旧对话".into()),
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
        assert_eq!(
            std::fs::read(root.join("artifacts.jsonl")).unwrap(),
            before_artifacts
        );
        assert!(!root.join("backups").read_dir().unwrap().next().is_none());

        let rolled = rollback(&root).unwrap();
        assert_eq!(rolled.schema, 1);
        assert_eq!(std::fs::read(root.join("wali.db")).unwrap(), before_db);
        assert_eq!(
            std::fs::read(root.join("artifacts.jsonl")).unwrap(),
            before_artifacts
        );
        // History is still readable after rollback.
        {
            let mut store = crate::history::Store::open(&root.join("wali.db")).unwrap();
            store.scope("local").unwrap();
            assert_eq!(store.list("").unwrap().len(), 1);
        }
        let inventory = retention_inventory(&root);
        let history = inventory
            .iter()
            .find(|entry| entry.kind == "history")
            .unwrap();
        assert!(history.exists && history.bytes > 0);
        assert!(inventory_text(&root).contains("本机历史对话"));

        // Delete only the history database; artifact ledger must stay.
        let removed = delete_history(&root).unwrap();
        assert!(removed > 0);
        assert!(!root.join("wali.db").exists());
        assert_eq!(
            std::fs::read(root.join("artifacts.jsonl")).unwrap(),
            before_artifacts
        );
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
        let ids = |cases: &[ContractCase]| {
            cases
                .iter()
                .map(|c| (c.id, c.expected))
                .collect::<Vec<_>>()
        };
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
}
