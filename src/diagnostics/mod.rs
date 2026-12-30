// [INPUT]: 验收、留存和计时模块。
// [OUTPUT]: 汇集诊断入口。
// [POS]: 由 main.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

pub(crate) mod acceptance;
pub(crate) mod dataflow;
pub(crate) mod onset;
pub(crate) mod performance;
