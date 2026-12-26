//! Model Context Protocol feature.
//!
//! MCP transport, tools, resources, and protocol adapters belong in this module.

#[path = "impls/server.rs"]
mod server;
#[path = "impls/tools.rs"]
mod tools;

#[path = "impls/http.rs"]
mod http;
#[path = "impls/oauth.rs"]
mod oauth;

#[path = "impls/webui.rs"]
mod webui;

pub(crate) fn run(args: &[String]) -> anyhow::Result<()> {
    let known = |arg: &String| arg == "--allow-config-import" || arg == "--allow-remote-delete";
    let allow_config_import = args.iter().any(|arg| arg == "--allow-config-import");
    let allow_remote_delete = args.iter().any(|arg| arg == "--allow-remote-delete");
    if let Some(index) = args.iter().position(|arg| arg == "--http-config") {
        anyhow::ensure!(index + 2 == args.len(), "--http-config requires one config path and must be last");
        anyhow::ensure!(args[3..index].iter().all(known), "unknown MCP argument");
        http::run(&args[index + 1], allow_config_import, allow_remote_delete)
    } else {
        anyhow::ensure!(args[3..].iter().all(known), "unknown MCP argument; use --http-config <path> for authenticated HTTP");
        server::run_stdio()
    }
}
