use clap::Parser;
use rmcp::{ServiceExt, transport::stdio};
use tracing_subscriber::EnvFilter;

use tmux_sidecar::mcp::TmuxSidecarServer;
use tmux_sidecar::tmux::{SystemTmuxRunner, TmuxSocket};

#[derive(Debug, Parser)]
#[command(
    name = "tmux-sidecar",
    version,
    about = "Native Rust Tmux MCP server for AI agents"
)]
struct Cli {
    /// Target a specific tmux server socket name (`tmux -L <name>`).
    #[arg(
        short = 'L',
        long = "socket",
        env = "TMUX_SIDECAR_SOCKET",
        conflicts_with = "socket_path"
    )]
    socket: Option<String>,

    /// Target an explicit tmux server socket path (`tmux -S <path>`).
    #[arg(short = 'S', long = "socket-path", env = "TMUX_SIDECAR_SOCKET_PATH")]
    socket_path: Option<String>,

    /// Path to the tmux binary (defaults to `tmux` in PATH).
    #[arg(long = "tmux-bin", env = "TMUX_SIDECAR_BIN", default_value = "tmux")]
    tmux_bin: String,

    /// Log level filter written strictly to stderr (e.g. error, warn, info, debug, trace).
    #[arg(long = "log-level", env = "TMUX_SIDECAR_LOG", default_value = "info")]
    log_level: String,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let cli = Cli::parse();

    // MCP stdio transport owns stdout exclusively; all logs MUST go to stderr.
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new(cli.log_level.clone())),
        )
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .init();

    let socket = if let Some(path) = cli.socket_path {
        TmuxSocket::Path(path)
    } else if let Some(name) = cli.socket {
        TmuxSocket::Name(name)
    } else {
        TmuxSocket::Default
    };

    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        socket = ?socket,
        "starting tmux-sidecar MCP server on stdio"
    );

    let runner = SystemTmuxRunner::new(socket).with_binary(cli.tmux_bin);
    let server = TmuxSidecarServer::new(runner);

    let service = server.serve(stdio()).await?;
    service.waiting().await?;

    Ok(())
}
