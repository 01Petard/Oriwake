// [INPUT]: 模型及检索子模块。
// [OUTPUT]: 汇集外部接口和请求构造。
// [POS]: 由 main.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

pub(crate) mod agent;
pub(crate) mod browser_research;
pub(crate) mod calculator;
pub(crate) mod connection;
pub(crate) mod model;
pub(crate) mod research;
