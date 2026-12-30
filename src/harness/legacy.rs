// [INPUT]: 显式验收请求。
// [OUTPUT]: 保存兼容场景的交付条件和进度。
// [POS]: 由 harness/mod.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

// Explicit compatibility/acceptance executor. Never selected by the normal input route.
// Shared tool loop. Planning belongs to the model; execution guards use real receipts.
use super::*;

// Compatibility entry for explicit CLI acceptance fixtures only.
pub(crate) fn run_fixture<B: Brain, T: Tools>(
    brain: &mut B,
    tools: &mut T,
    goal: &str,
    context: Option<&str>,
    browser_answer: Option<&crate::services::research::BrowserAnswer>,
    source: Option<&crate::services::research::SearchMaterial>,
    cancel: &Cancel,
    inbox: &mut dyn FnMut() -> Option<String>,
    log: &mut dyn FnMut(&str, &str),
) -> Result<TaskAnswer, String> {
    Fixture::prepare(tools, goal, context, browser_answer, source, cancel, log)?
        .run(brain, tools, goal, cancel, inbox, log)
}

mod finish;
mod setup;

// 显式验收场景保留旧版交付约束，普通会话始终使用 runtime。
struct Fixture<'a> {
    chart: bool,
    table_delivery: bool,
    deck_delivery: bool,
    word_delivery: bool,
    chart_created: bool,
    open_powerpoint: bool,
    compact_tools: bool,
    scoped_lookup: bool,
    require_file: bool,
    markdown: bool,
    wrote_file: bool,
    verification_requested: bool,
    nudged: bool,
    delivered_task: bool,
    browser_first: bool,
    browser_used: bool,
    browser_evidence: bool,
    browser_finish_nudged: bool,
    enter_observed: bool,
    delivery_finish_nudged: bool,
    enter_claim_nudged: bool,
    browser_answer: Option<&'a crate::services::research::BrowserAnswer>,
    bound: Option<(&'static str, &'a crate::services::research::SearchMaterial)>,
    example: Option<Value>,
    messages: Vec<Value>,
    tools_schema: Value,
    browser_seed: Option<Call>,
    ui_error: Option<String>,
    research_queries: Vec<String>,
    research_material: String,
    delivered_texts: Vec<String>,
    block: Option<BlockState>,
}

mod execution;
