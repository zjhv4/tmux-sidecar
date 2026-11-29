use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SessionInfo {
    pub id: String,
    pub name: String,
    pub windows: usize,
    pub attached: bool,
    pub created: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WindowInfo {
    pub id: String,
    pub session_name: String,
    pub index: usize,
    pub name: String,
    pub active: bool,
    pub panes: usize,
    pub layout: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PaneInfo {
    pub id: String,
    pub target: String,
    pub session_name: String,
    pub window_index: usize,
    pub window_name: String,
    pub pane_index: usize,
    pub title: String,
    pub current_command: String,
    pub current_path: String,
    pub width: u32,
    pub height: u32,
    pub active: bool,
    pub dead: bool,
    pub in_mode: bool,
    pub pid: u32,
    pub is_target: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preview: Option<Vec<String>>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TargetLockState {
    Locked,
    Idle,
    Stale,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ActiveTargetStatus {
    pub state: TargetLockState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pane_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pane: Option<PaneInfo>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ShellKind {
    Posix,
    Fish,
    Csh,
}

impl ShellKind {
    pub fn detect(current_command: &str) -> Self {
        let cmd = current_command
            .rsplit('/')
            .next()
            .unwrap_or(current_command)
            .trim_start_matches('-')
            .to_ascii_lowercase();
        match cmd.as_str() {
            "fish" => Self::Fish,
            "csh" | "tcsh" => Self::Csh,
            _ => Self::Posix,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionStatus {
    Completed,
    Timeout,
    PaneDead,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ExecutionResult {
    pub status: ExecutionStatus,
    pub pane_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    pub duration_ms: u64,
    pub output: String,
    pub truncated: bool,
    pub total_output_chars: usize,
    pub interrupted: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum WaitStatus {
    Matched,
    ErrorMatched,
    Timeout,
    PaneDead,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WaitResult {
    pub status: WaitStatus,
    pub pane_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub matched_pattern: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub matched_line: Option<String>,
    pub context: String,
    pub elapsed_ms: u64,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum IdleStatus {
    Idle,
    Timeout,
    PaneDead,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct IdleWaitResult {
    pub status: IdleStatus,
    pub pane_id: String,
    pub elapsed_ms: u64,
    pub tail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CaptureResult {
    pub pane_id: String,
    pub line_count: usize,
    pub alternate_screen: bool,
    pub ansi_included: bool,
    pub content: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CreatedTarget {
    pub session_name: String,
    pub window_id: String,
    pub pane_id: String,
    pub locked: bool,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum SplitDirection {
    /// Split side-by-side (left/right, tmux -h)
    Horizontal,
    /// Split top-and-bottom (tmux -v)
    Vertical,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ResizeDirection {
    #[serde(alias = "U", alias = "u")]
    Up,
    #[serde(alias = "D", alias = "d")]
    Down,
    #[serde(alias = "L", alias = "l")]
    Left,
    #[serde(alias = "R", alias = "r")]
    Right,
}

impl ResizeDirection {
    pub fn as_tmux_flag(self) -> &'static str {
        match self {
            Self::Up => "-U",
            Self::Down => "-D",
            Self::Left => "-L",
            Self::Right => "-R",
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum TmuxLayout {
    EvenHorizontal,
    EvenVertical,
    MainHorizontal,
    MainVertical,
    Tiled,
}

impl TmuxLayout {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::EvenHorizontal => "even-horizontal",
            Self::EvenVertical => "even-vertical",
            Self::MainHorizontal => "main-horizontal",
            Self::MainVertical => "main-vertical",
            Self::Tiled => "tiled",
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "UPPERCASE")]
pub enum TerminalSignal {
    /// Ctrl-C (interrupt foreground process)
    #[serde(alias = "sigint", alias = "int", alias = "ctrl-c", alias = "c-c")]
    Sigint,
    /// Ctrl-D (end-of-file / close shell or REPL)
    #[serde(alias = "eof", alias = "ctrl-d", alias = "c-d")]
    Eof,
    /// Ctrl-Z (suspend foreground process)
    #[serde(alias = "sigtstp", alias = "tstp", alias = "ctrl-z", alias = "c-z")]
    Sigtstp,
    /// Ctrl-\ (quit with core dump)
    #[serde(alias = "sigquit", alias = "quit")]
    Sigquit,
}

impl TerminalSignal {
    pub fn as_tmux_key(self) -> &'static str {
        match self {
            Self::Sigint => "C-c",
            Self::Eof => "C-d",
            Self::Sigtstp => "C-z",
            Self::Sigquit => r"C-\",
        }
    }
}
