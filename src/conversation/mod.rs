// [INPUT]: 会话各子模块。
// [OUTPUT]: 汇集对话状态与输入规则。
// [POS]: 由 main.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

pub(crate) mod attention;
pub(crate) mod dialogue;
pub(crate) mod guidance;
pub(crate) mod history;
pub(crate) mod intent;
pub(crate) mod session;
pub(crate) mod stream;
