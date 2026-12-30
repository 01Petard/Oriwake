// [INPUT]: native::run。
// [OUTPUT]: 启动应用并装配业务模块。
// [POS]: Rust 可执行入口，交由 native 启动主循环。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

mod conversation;
mod desktop;
mod diagnostics;
mod documents;
mod harness;
mod native;
mod realtime;
mod services;
mod task;

fn main() {
    native::run()
}
