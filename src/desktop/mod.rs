// [INPUT]: 桌面规则子模块。
// [OUTPUT]: 汇集任务状态和目标判断规则。
// [POS]: 由 main.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

pub(crate) mod adaptation;
pub(crate) mod approval;
pub(crate) mod binding;
pub(crate) mod coordinator;
pub(crate) mod navigation;
pub(crate) mod outcome;
pub(crate) mod resume;
pub(crate) mod scene;
pub(crate) mod vision_targets;
