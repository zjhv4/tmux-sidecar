use thiserror::Error;

#[derive(Debug, Error)]
pub enum SidecarError {
    #[error("tmux executable not found in PATH; install tmux and ensure it is accessible")]
    TmuxNotInstalled,

    #[error("no tmux server is currently running; start one or call create_session first")]
    NoServerRunning,

    #[error("pane not found: {0}")]
    PaneNotFound(String),

    #[error("session not found: {0}")]
    SessionNotFound(String),

    #[error("window not found: {0}")]
    WindowNotFound(String),

    #[error(
        "no active target pane is locked; pass pane_id explicitly or call set_active_target first"
    )]
    NoActiveTarget,

    #[error("locked target pane {0} no longer exists (it was closed); lock a new pane")]
    ActiveTargetStale(String),

    #[error("target pane {0} is dead (its command has exited)")]
    PaneDead(String),

    #[error("target pane {0} is currently in copy-mode; exit copy-mode before sending commands")]
    PaneInCopyMode(String),

    #[error("invalid argument: {0}")]
    InvalidArgument(String),

    #[error("invalid regex pattern '{pattern}': {source}")]
    InvalidRegex {
        pattern: String,
        #[source]
        source: regex::Error,
    },

    #[error("tmux subprocess timed out after {timeout_secs}s while running: tmux {args}")]
    SubprocessTimeout { args: String, timeout_secs: u64 },

    #[error("tmux command failed (exit={exit_code:?}): tmux {args}: {stderr}")]
    TmuxCommandFailed {
        args: String,
        exit_code: Option<i32>,
        stderr: String,
    },

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

impl SidecarError {
    pub fn classify_tmux_failure(args: &[String], exit_code: Option<i32>, stderr: &str) -> Self {
        let trimmed = stderr.trim();
        let lower = trimmed.to_ascii_lowercase();

        if lower.contains("no server running")
            || lower.contains("failed to connect to server")
            || lower.contains("error connecting to")
        {
            return Self::NoServerRunning;
        }
        if lower.contains("can't find pane") {
            return Self::PaneNotFound(trimmed.to_string());
        }
        if lower.contains("can't find session") {
            return Self::SessionNotFound(trimmed.to_string());
        }
        if lower.contains("can't find window") {
            return Self::WindowNotFound(trimmed.to_string());
        }

        Self::TmuxCommandFailed {
            args: args.join(" "),
            exit_code,
            stderr: trimmed.to_string(),
        }
    }
}
