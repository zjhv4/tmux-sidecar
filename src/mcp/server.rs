use std::time::Duration;

use rmcp::{
    ErrorData as McpError, ServerHandler,
    handler::server::{router::tool::ToolRouter, wrapper::Parameters},
    model::{CallToolResult, ContentBlock, Implementation, ServerCapabilities, ServerConfig},
    tool, tool_handler, tool_router,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::error::SidecarError;
use crate::tmux::client::TmuxClient;
use crate::tmux::executor::{
    DEFAULT_EXEC_TIMEOUT_SECS, DEFAULT_MAX_OUTPUT_CHARS, ExecOptions, execute_command,
};
use crate::tmux::models::*;
use crate::tmux::runner::{DynTmuxRunner, TmuxRunner};
use crate::tmux::waiter::{
    DEFAULT_IDLE_MS, DEFAULT_WAIT_CONTEXT_LINES, DEFAULT_WAIT_SCAN_LINES,
    DEFAULT_WAIT_TIMEOUT_SECS, WaitOptions, wait_for_idle, wait_for_output,
};

#[derive(Clone)]
pub struct TmuxSidecarServer {
    client: TmuxClient<DynTmuxRunner>,
    tool_router: ToolRouter<Self>,
}

// ============================================================================
// Tool Parameter Schemas
// ============================================================================

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ListWindowsParams {
    /// Optional tmux session name or ID to filter windows. Omit to list across all sessions.
    pub session: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ListPanesParams {
    /// Optional tmux session name or ID to filter panes. Omit to list across all sessions.
    pub session: Option<String>,
    /// Include the pane hosting this MCP server (if running inside tmux). Defaults to false.
    #[serde(default)]
    pub include_self: bool,
    /// Number of trailing lines to include as a preview per pane (0 to omit preview). Defaults to 5.
    pub preview_lines: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SetActiveTargetParams {
    /// Pane ID (e.g. "%2") or tmux target (e.g. "work:0.1") to lock as the default target.
    pub pane_id: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct RunCommandParams {
    /// Shell command or multiline script to execute in the target pane.
    pub command: String,
    /// Target pane ID (e.g. "%2"). Omit to use the currently locked active target.
    pub pane_id: Option<String>,
    /// Maximum seconds to wait for command completion before returning partial output. Defaults to 30.
    pub timeout_secs: Option<u64>,
    /// Optional shell syntax hint ("posix", "fish", "csh"). Auto-detected from pane command if omitted.
    pub shell_hint: Option<ShellKind>,
    /// Send SIGINT (Ctrl-C) automatically if the command times out. Defaults to false.
    #[serde(default)]
    pub interrupt_on_timeout: bool,
    /// Automatically exit tmux copy-mode if active in the target pane. Defaults to true.
    pub exit_copy_mode: Option<bool>,
    /// Maximum characters of output to return before head+tail truncation (0 = unlimited). Defaults to 64000.
    pub max_output_chars: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SendTextParams {
    /// Literal text to send to the pane (no start/end markers added). Supports multiline text safely.
    pub text: String,
    /// Target pane ID. Omit to use the currently locked active target.
    pub pane_id: Option<String>,
    /// Press Enter after sending text. Defaults to true.
    pub enter: Option<bool>,
    /// Automatically exit tmux copy-mode if active. Defaults to true.
    pub exit_copy_mode: Option<bool>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SendKeysParams {
    /// Tmux key names to send in order, e.g. ["C-c"], ["Escape", ":wq", "Enter"], ["Up", "Enter"].
    pub keys: Vec<String>,
    /// Target pane ID. Omit to use the currently locked active target.
    pub pane_id: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SendSignalParams {
    /// Signal to send: "SIGINT" (Ctrl-C), "EOF" (Ctrl-D), "SIGTSTP" (Ctrl-Z), or "SIGQUIT" (Ctrl-\).
    pub signal: TerminalSignal,
    /// Target pane ID. Omit to use the currently locked active target.
    pub pane_id: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct CapturePaneParams {
    /// Target pane ID. Omit to use the currently locked active target.
    pub pane_id: Option<String>,
    /// Number of history lines to capture from the bottom (0 = entire scrollback history). Defaults to 100.
    pub lines: Option<usize>,
    /// Preserve ANSI color/style escape sequences instead of stripping them. Defaults to false.
    #[serde(default)]
    pub include_ansi: bool,
    /// Capture alternate screen buffer (for full-screen TUIs like vim, htop, less). Falls back cleanly if inactive. Defaults to false.
    #[serde(default)]
    pub include_alternate: bool,
    /// Join soft-wrapped lines (`capture-pane -J`) so long URLs/JSON aren't split across lines. Defaults to true.
    pub join_lines: Option<bool>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct WaitForOutputParams {
    /// Regular expression pattern to wait for in pane output.
    pub pattern: String,
    /// Optional regex pattern indicating failure/error; if matched, wait stops early with status "error_matched".
    pub error_pattern: Option<String>,
    /// Target pane ID. Omit to use the currently locked active target.
    pub pane_id: Option<String>,
    /// Maximum seconds to wait before timing out. Defaults to 60.
    pub timeout_secs: Option<u64>,
    /// Only match NEW lines produced after this call starts (prevents stale scrollback matches). Defaults to true.
    pub from_now: Option<bool>,
    /// Number of surrounding context lines to return around the matching line. Defaults to 5.
    pub context_lines: Option<usize>,
    /// Maximum recent scrollback lines scanned per poll. Defaults to 500.
    pub scan_lines: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct WaitForIdleParams {
    /// Target pane ID. Omit to use the currently locked active target.
    pub pane_id: Option<String>,
    /// Required milliseconds of unchanged output before considering the pane idle. Defaults to 1500.
    pub idle_ms: Option<u64>,
    /// Maximum seconds to wait for output to stabilize. Defaults to 30.
    pub timeout_secs: Option<u64>,
    /// Number of trailing lines to return once idle or timed out. Defaults to 30.
    pub tail_lines: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ClearPaneParams {
    /// Target pane ID. Omit to use the currently locked active target.
    pub pane_id: Option<String>,
    /// Also clear tmux scrollback history (`clear-history`). Defaults to false.
    #[serde(default)]
    pub clear_history: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct CreateSessionParams {
    /// Optional session name. Tmux assigns a numeric name if omitted.
    pub name: Option<String>,
    /// Optional initial window name.
    pub window_name: Option<String>,
    /// Optional working directory for the new session.
    pub start_directory: Option<String>,
    /// Optional initial shell command to run inside the session.
    pub command: Option<String>,
    /// Automatically lock the newly created pane as the active target. Defaults to false.
    #[serde(default)]
    pub lock_target: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct TargetParams {
    /// Target session, window, or pane identifier (e.g. "work", "work:1", "@2", "%3").
    pub target: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct CreateWindowParams {
    /// Target session name or ID where the window will be created.
    pub session: String,
    /// Optional name for the new window.
    pub name: Option<String>,
    /// Optional working directory for the new window.
    pub start_directory: Option<String>,
    /// Optional startup command for the new window.
    pub command: Option<String>,
    /// Automatically lock the new window's pane as the active target. Defaults to false.
    #[serde(default)]
    pub lock_target: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct RenameWindowParams {
    /// Target window identifier (e.g. "work:0", "@1").
    pub target: String,
    /// New window name.
    pub new_name: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SplitPaneParams {
    /// Pane ID to split. Omit to split the currently locked active target.
    pub pane_id: Option<String>,
    /// Split direction: "horizontal" (side-by-side, -h) or "vertical" (top-bottom, -v). Defaults to "horizontal".
    pub direction: Option<SplitDirection>,
    /// Optional size percentage for the new pane (1..=99).
    pub percentage: Option<u8>,
    /// Optional working directory for the new pane.
    pub start_directory: Option<String>,
    /// Optional command to launch in the new pane.
    pub command: Option<String>,
    /// Automatically lock the newly created pane as the active target. Defaults to false.
    #[serde(default)]
    pub lock_target: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ResizePaneParams {
    /// Pane ID to resize. Omit to resize the currently locked active target.
    pub pane_id: Option<String>,
    /// Resize direction: "up", "down", "left", or "right" (also accepts U/D/L/R).
    pub direction: ResizeDirection,
    /// Number of cells to resize by. Defaults to 5.
    pub amount: Option<u16>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SelectLayoutParams {
    /// Target window identifier (e.g. "work:0" or "@1").
    pub target_window: String,
    /// Tmux preset layout: "even-horizontal", "even-vertical", "main-horizontal", "main-vertical", or "tiled".
    pub layout: TmuxLayout,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct RotateWindowParams {
    /// Target window identifier (e.g. "work:0" or "@1").
    pub target_window: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct KillPaneParams {
    /// Pane ID to kill. Omit to kill the currently locked active target.
    pub pane_id: Option<String>,
}

// ============================================================================
// Response Helpers
// ============================================================================

#[derive(Serialize)]
struct OkAck {
    ok: bool,
    message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pane_id: Option<String>,
}

fn json_ok<T: Serialize>(value: &T) -> Result<CallToolResult, McpError> {
    let text = serde_json::to_string_pretty(value).map_err(|e| {
        McpError::internal_error(format!("failed to serialize tool response: {e}"), None)
    })?;
    Ok(CallToolResult::success(vec![ContentBlock::text(text)]))
}

fn tool_err(err: SidecarError) -> Result<CallToolResult, McpError> {
    Ok(CallToolResult::error(vec![ContentBlock::text(
        err.to_string(),
    )]))
}

fn from_result<T: Serialize>(res: Result<T, SidecarError>) -> Result<CallToolResult, McpError> {
    match res {
        Ok(val) => json_ok(&val),
        Err(err) => tool_err(err),
    }
}

// ============================================================================
// Tool Implementation
// ============================================================================

#[tool_router]
impl TmuxSidecarServer {
    pub fn new<R: TmuxRunner>(runner: R) -> Self {
        Self::from_client(TmuxClient::new(DynTmuxRunner::new(runner)))
    }

    pub fn from_client(client: TmuxClient<DynTmuxRunner>) -> Self {
        Self {
            client,
            tool_router: Self::tool_router(),
        }
    }

    #[tool(
        description = "List all running tmux sessions with window counts, attached state, and creation timestamps."
    )]
    async fn list_sessions(&self) -> Result<CallToolResult, McpError> {
        from_result(self.client.list_sessions().await)
    }

    #[tool(
        description = "List tmux windows across all sessions or within a specific session, including active state, pane count, and layout."
    )]
    async fn list_windows(
        &self,
        Parameters(params): Parameters<ListWindowsParams>,
    ) -> Result<CallToolResult, McpError> {
        from_result(self.client.list_windows(params.session.as_deref()).await)
    }

    #[tool(
        description = "List tmux panes with full metadata (pane ID, target, title, current command, cwd, dimensions, active/dead/copy-mode flags, lock status) and optional trailing output preview. Call this first to discover panes."
    )]
    async fn list_panes(
        &self,
        Parameters(params): Parameters<ListPanesParams>,
    ) -> Result<CallToolResult, McpError> {
        let preview = match params.preview_lines {
            Some(0) => None,
            Some(n) => Some(n),
            None => Some(5),
        };
        from_result(
            self.client
                .list_panes(params.session.as_deref(), params.include_self, preview)
                .await,
        )
    }

    #[tool(
        description = "Validate that a pane exists and is alive, then lock it as the active default target for subsequent tool calls (run_command, capture_pane, send_text, wait_for_output, etc.)."
    )]
    async fn set_active_target(
        &self,
        Parameters(params): Parameters<SetActiveTargetParams>,
    ) -> Result<CallToolResult, McpError> {
        from_result(self.client.set_active_target(&params.pane_id).await)
    }

    #[tool(
        description = "Inspect the currently locked active target pane and verify whether it is still alive, idle, or stale (closed)."
    )]
    async fn get_active_target(&self) -> Result<CallToolResult, McpError> {
        from_result(self.client.get_active_target().await)
    }

    #[tool(description = "Unlock and clear the currently locked active target pane.")]
    async fn clear_active_target(&self) -> Result<CallToolResult, McpError> {
        match self.client.clear_active_target().await {
            Ok(()) => json_ok(&OkAck {
                ok: true,
                message: "Cleared active target lock.".to_string(),
                pane_id: None,
            }),
            Err(e) => tool_err(e),
        }
    }

    #[tool(
        description = "Execute a shell command or multiline script inside a tmux pane (defaults to locked target) using split-marker isolation. Returns structured exit_code, clean output, duration_ms, and partial output on timeout. Works across SSH sessions, bastions, containers, POSIX shells, fish, and csh."
    )]
    async fn run_command(
        &self,
        Parameters(params): Parameters<RunCommandParams>,
    ) -> Result<CallToolResult, McpError> {
        let options = ExecOptions {
            timeout: Duration::from_secs(params.timeout_secs.unwrap_or(DEFAULT_EXEC_TIMEOUT_SECS)),
            shell_hint: params.shell_hint,
            interrupt_on_timeout: params.interrupt_on_timeout,
            exit_copy_mode: params.exit_copy_mode.unwrap_or(true),
            max_output_chars: params.max_output_chars.unwrap_or(DEFAULT_MAX_OUTPUT_CHARS),
        };
        from_result(
            execute_command(
                &self.client,
                params.pane_id.as_deref(),
                &params.command,
                options,
            )
            .await,
        )
    }

    #[tool(
        description = "Send literal text directly to a pane without waiting for completion or injecting markers. Ideal for interactive prompts, REPLs, editors, or launching background/long-running processes before calling wait_for_output."
    )]
    async fn send_text(
        &self,
        Parameters(params): Parameters<SendTextParams>,
    ) -> Result<CallToolResult, McpError> {
        let pane = match self.client.resolve_pane(params.pane_id.as_deref()).await {
            Ok(p) => p,
            Err(e) => return tool_err(e),
        };
        let enter = params.enter.unwrap_or(true);
        let exit_copy_mode = params.exit_copy_mode.unwrap_or(true);
        match self
            .client
            .send_text(&pane.id, &params.text, enter, exit_copy_mode)
            .await
        {
            Ok(pid) => json_ok(&OkAck {
                ok: true,
                message: format!("Sent text to pane {pid} (enter={enter})."),
                pane_id: Some(pid),
            }),
            Err(e) => tool_err(e),
        }
    }

    #[tool(
        description = "Send tmux keystrokes (e.g. [\"C-c\"], [\"Escape\", \":q!\", \"Enter\"], [\"Up\", \"Enter\"]) to control interactive applications or terminal sessions."
    )]
    async fn send_keys(
        &self,
        Parameters(params): Parameters<SendKeysParams>,
    ) -> Result<CallToolResult, McpError> {
        let pane = match self.client.resolve_pane(params.pane_id.as_deref()).await {
            Ok(p) => p,
            Err(e) => return tool_err(e),
        };
        match self.client.send_keys(&pane.id, &params.keys).await {
            Ok(pid) => json_ok(&OkAck {
                ok: true,
                message: format!("Sent keys {:?} to pane {pid}.", params.keys),
                pane_id: Some(pid),
            }),
            Err(e) => tool_err(e),
        }
    }

    #[tool(
        description = "Send a standard terminal signal (SIGINT/Ctrl-C, EOF/Ctrl-D, SIGTSTP/Ctrl-Z, SIGQUIT/Ctrl-\\) to a pane."
    )]
    async fn send_signal(
        &self,
        Parameters(params): Parameters<SendSignalParams>,
    ) -> Result<CallToolResult, McpError> {
        let pane = match self.client.resolve_pane(params.pane_id.as_deref()).await {
            Ok(p) => p,
            Err(e) => return tool_err(e),
        };
        match self.client.send_signal(&pane.id, params.signal).await {
            Ok(pid) => json_ok(&OkAck {
                ok: true,
                message: format!(
                    "Sent {:?} ({}) to pane {pid}.",
                    params.signal,
                    params.signal.as_tmux_key()
                ),
                pane_id: Some(pid),
            }),
            Err(e) => tool_err(e),
        }
    }

    #[tool(
        description = "Capture pane terminal content and scrollback. Strips ANSI codes and joins wrapped lines by default; set lines=0 for full history or include_alternate=true for full-screen TUIs (vim, htop, less)."
    )]
    async fn capture_pane(
        &self,
        Parameters(params): Parameters<CapturePaneParams>,
    ) -> Result<CallToolResult, McpError> {
        let pane = match self.client.resolve_pane(params.pane_id.as_deref()).await {
            Ok(p) => p,
            Err(e) => return tool_err(e),
        };
        from_result(
            self.client
                .capture_pane(
                    &pane.id,
                    params.lines.unwrap_or(100),
                    params.include_ansi,
                    params.include_alternate,
                    params.join_lines.unwrap_or(true),
                )
                .await,
        )
    }

    #[tool(
        description = "Sentinel watcher: wait until a regex pattern appears in pane output (with optional error_pattern for fast failure detection). Uses from_now=true baseline diffing by default so old scrollback does not trigger false positives."
    )]
    async fn wait_for_output(
        &self,
        Parameters(params): Parameters<WaitForOutputParams>,
    ) -> Result<CallToolResult, McpError> {
        let options = WaitOptions {
            error_pattern: params.error_pattern,
            timeout: Duration::from_secs(params.timeout_secs.unwrap_or(DEFAULT_WAIT_TIMEOUT_SECS)),
            from_now: params.from_now.unwrap_or(true),
            context_lines: params.context_lines.unwrap_or(DEFAULT_WAIT_CONTEXT_LINES),
            scan_lines: params.scan_lines.unwrap_or(DEFAULT_WAIT_SCAN_LINES),
        };
        from_result(
            wait_for_output(
                &self.client,
                params.pane_id.as_deref(),
                &params.pattern,
                options,
            )
            .await,
        )
    }

    #[tool(
        description = "Wait until a pane's output stops changing for idle_ms milliseconds (useful for SSH logins, interactive REPLs, and streaming builds when no fixed prompt pattern is known)."
    )]
    async fn wait_for_idle(
        &self,
        Parameters(params): Parameters<WaitForIdleParams>,
    ) -> Result<CallToolResult, McpError> {
        let idle = Duration::from_millis(params.idle_ms.unwrap_or(DEFAULT_IDLE_MS));
        let timeout = Duration::from_secs(params.timeout_secs.unwrap_or(DEFAULT_EXEC_TIMEOUT_SECS));
        let tail_lines = params.tail_lines.unwrap_or(30);
        from_result(
            wait_for_idle(
                &self.client,
                params.pane_id.as_deref(),
                idle,
                timeout,
                tail_lines,
            )
            .await,
        )
    }

    #[tool(
        description = "Clear the visible screen (Ctrl-L) and optionally purge the tmux scrollback buffer."
    )]
    async fn clear_pane(
        &self,
        Parameters(params): Parameters<ClearPaneParams>,
    ) -> Result<CallToolResult, McpError> {
        let pane = match self.client.resolve_pane(params.pane_id.as_deref()).await {
            Ok(p) => p,
            Err(e) => return tool_err(e),
        };
        match self.client.clear_pane(&pane.id, params.clear_history).await {
            Ok(pid) => json_ok(&OkAck {
                ok: true,
                message: format!(
                    "Cleared pane {pid} (clear_history={}).",
                    params.clear_history
                ),
                pane_id: Some(pid),
            }),
            Err(e) => tool_err(e),
        }
    }

    #[tool(
        description = "Create a new detached tmux session and return its session_name, window_id, and pane_id. Optionally lock the new pane immediately."
    )]
    async fn create_session(
        &self,
        Parameters(params): Parameters<CreateSessionParams>,
    ) -> Result<CallToolResult, McpError> {
        from_result(
            self.client
                .create_session(
                    params.name.as_deref(),
                    params.window_name.as_deref(),
                    params.start_directory.as_deref(),
                    params.command.as_deref(),
                    params.lock_target,
                )
                .await,
        )
    }

    #[tool(description = "Kill a tmux session by name or ID.")]
    async fn kill_session(
        &self,
        Parameters(params): Parameters<TargetParams>,
    ) -> Result<CallToolResult, McpError> {
        match self.client.kill_session(&params.target).await {
            Ok(()) => json_ok(&OkAck {
                ok: true,
                message: format!("Killed session '{}'.", params.target),
                pane_id: None,
            }),
            Err(e) => tool_err(e),
        }
    }

    #[tool(
        description = "Create a new window inside an existing tmux session and return its window_id and pane_id."
    )]
    async fn create_window(
        &self,
        Parameters(params): Parameters<CreateWindowParams>,
    ) -> Result<CallToolResult, McpError> {
        from_result(
            self.client
                .create_window(
                    &params.session,
                    params.name.as_deref(),
                    params.start_directory.as_deref(),
                    params.command.as_deref(),
                    params.lock_target,
                )
                .await,
        )
    }

    #[tool(description = "Rename a tmux window safely.")]
    async fn rename_window(
        &self,
        Parameters(params): Parameters<RenameWindowParams>,
    ) -> Result<CallToolResult, McpError> {
        match self
            .client
            .rename_window(&params.target, &params.new_name)
            .await
        {
            Ok(()) => json_ok(&OkAck {
                ok: true,
                message: format!(
                    "Renamed window '{}' to '{}'.",
                    params.target, params.new_name
                ),
                pane_id: None,
            }),
            Err(e) => tool_err(e),
        }
    }

    #[tool(description = "Close/kill a tmux window.")]
    async fn kill_window(
        &self,
        Parameters(params): Parameters<TargetParams>,
    ) -> Result<CallToolResult, McpError> {
        match self.client.kill_window(&params.target).await {
            Ok(()) => json_ok(&OkAck {
                ok: true,
                message: format!("Killed window '{}'.", params.target),
                pane_id: None,
            }),
            Err(e) => tool_err(e),
        }
    }

    #[tool(
        description = "Split a pane horizontally (side-by-side) or vertically (top-bottom) and return the new pane_id. Optionally set size percentage, cwd, command, and lock_target."
    )]
    async fn split_pane(
        &self,
        Parameters(params): Parameters<SplitPaneParams>,
    ) -> Result<CallToolResult, McpError> {
        let pane = match self.client.resolve_pane(params.pane_id.as_deref()).await {
            Ok(p) => p,
            Err(e) => return tool_err(e),
        };
        from_result(
            self.client
                .split_pane(
                    &pane.id,
                    params.direction.unwrap_or(SplitDirection::Horizontal),
                    params.percentage,
                    params.start_directory.as_deref(),
                    params.command.as_deref(),
                    params.lock_target,
                )
                .await,
        )
    }

    #[tool(
        description = "Resize a pane in the specified direction (up, down, left, right) by N cells."
    )]
    async fn resize_pane(
        &self,
        Parameters(params): Parameters<ResizePaneParams>,
    ) -> Result<CallToolResult, McpError> {
        let pane = match self.client.resolve_pane(params.pane_id.as_deref()).await {
            Ok(p) => p,
            Err(e) => return tool_err(e),
        };
        let amount = params.amount.unwrap_or(5);
        match self
            .client
            .resize_pane(&pane.id, params.direction, amount)
            .await
        {
            Ok(pid) => json_ok(&OkAck {
                ok: true,
                message: format!(
                    "Resized pane {pid} {:?} by {amount} cells.",
                    params.direction
                ),
                pane_id: Some(pid),
            }),
            Err(e) => tool_err(e),
        }
    }

    #[tool(
        description = "Apply a tmux layout preset (even-horizontal, even-vertical, main-horizontal, main-vertical, tiled) to a window."
    )]
    async fn select_layout(
        &self,
        Parameters(params): Parameters<SelectLayoutParams>,
    ) -> Result<CallToolResult, McpError> {
        match self
            .client
            .select_layout(&params.target_window, params.layout)
            .await
        {
            Ok(()) => json_ok(&OkAck {
                ok: true,
                message: format!(
                    "Applied layout '{}' to window '{}'.",
                    params.layout.as_str(),
                    params.target_window
                ),
                pane_id: None,
            }),
            Err(e) => tool_err(e),
        }
    }

    #[tool(description = "Rotate the positions of panes within a tmux window.")]
    async fn rotate_window(
        &self,
        Parameters(params): Parameters<RotateWindowParams>,
    ) -> Result<CallToolResult, McpError> {
        match self.client.rotate_window(&params.target_window).await {
            Ok(()) => json_ok(&OkAck {
                ok: true,
                message: format!("Rotated window '{}'.", params.target_window),
                pane_id: None,
            }),
            Err(e) => tool_err(e),
        }
    }

    #[tool(
        description = "Kill/close a tmux pane. Automatically clears the active target lock if the killed pane was locked."
    )]
    async fn kill_pane(
        &self,
        Parameters(params): Parameters<KillPaneParams>,
    ) -> Result<CallToolResult, McpError> {
        let pane = match self.client.resolve_pane(params.pane_id.as_deref()).await {
            Ok(p) => p,
            Err(e) => return tool_err(e),
        };
        match self.client.kill_pane(&pane.id).await {
            Ok(pid) => json_ok(&OkAck {
                ok: true,
                message: format!("Killed pane {pid}."),
                pane_id: Some(pid),
            }),
            Err(e) => tool_err(e),
        }
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for TmuxSidecarServer {
    fn get_info(&self) -> ServerConfig {
        let mut info = ServerConfig::new(ServerCapabilities::builder().enable_tools().build());
        info.server_info = Implementation::new("tmux-sidecar", env!("CARGO_PKG_VERSION"));
        info.instructions = Some(
            "Tmux Sidecar lets you inspect, control, and execute commands inside local or SSH-attached tmux panes. \
             Start with `list_panes` to discover panes, optionally lock one with `set_active_target`, \
             use `run_command` for synchronous shell execution with exit codes, `send_text`/`send_keys`/`send_signal` for interactive TUIs, \
             and `wait_for_output` / `wait_for_idle` to watch long-running tasks."
                .to_string(),
        );
        info
    }
}
