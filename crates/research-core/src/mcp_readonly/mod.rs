//! Private to the existing Core. No dispatcher operation, listener or grant API.
#![allow(dead_code)] // A verified native owner is not available in this candidate.
mod catalog;
mod framing;
mod memory;
mod protocol;
mod broker;
pub use broker::McpGate;

pub fn is_mcp_command(args: &[String]) -> bool {
    !matches!(protocol::classify(args), protocol::Route::NotMcp)
}

impl crate::Core {
    pub fn mcp_access_notice(&self) -> &'static str {
        "外部 MCP 读取已关闭。无法独立核实客户端的启动来源和通信管道的独占性，已拒绝授权。未共享项目或论文。"
    }
}
