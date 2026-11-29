use std::sync::Arc;
use std::time::Duration;

use tokio::sync::RwLock;
use tokio::task::JoinSet;
use uuid::Uuid;

use crate::error::SidecarError;
use crate::tmux::ansi::clean_terminal_text;
use crate::tmux::models::*;
use crate::tmux::runner::{TmuxOutput, TmuxRunner};

/// ASCII Unit Separator: guaranteed not to appear in normal pane titles, paths, or commands.
pub const FIELD_SEP: &str = "\x1f";
pub const TARGET_OPTION: &str = "@sidecar_active_target";
pub const DEFAULT_SUBPROCESS_TIMEOUT: Duration = Duration::from_secs(10);

const SESSION_FORMAT: &str = "#{session_id}\x1f#{session_name}\x1f#{session_windows}\x1f#{session_attached}\x1f#{session_created}";
const WINDOW_FORMAT: &str = "#{window_id}\x1f#{session_name}\x1f#{window_index}\x1f#{window_name}\x1f#{window_active}\x1f#{window_panes}\x1f#{window_layout}";
const PANE_FORMAT: &str = "#{pane_id}\x1f#{session_name}\x1f#{window_index}\x1f#{window_name}\x1f#{pane_index}\x1f#{pane_title}\x1f#{pane_current_command}\x1f#{pane_current_path}\x1f#{pane_width}\x1f#{pane_height}\x1f#{pane_active}\x1f#{pane_dead}\x1f#{pane_in_mode}\x1f#{pane_pid}";

pub struct TmuxClient<R: TmuxRunner> {
    runner: Arc<R>,
    fallback_target: Arc<RwLock<Option<String>>>,
    self_pane_id: Option<String>,
    subprocess_timeout: Duration,
}

impl<R: TmuxRunner> Clone for TmuxClient<R> {
    fn clone(&self) -> Self {
        Self {
            runner: Arc::clone(&self.runner),
            fallback_target: Arc::clone(&self.fallback_target),
            self_pane_id: self.self_pane_id.clone(),
            subprocess_timeout: self.subprocess_timeout,
        }
    }
}

impl<R: TmuxRunner> TmuxClient<R> {
    pub fn new(runner: R) -> Self {
        Self::with_self_pane(
            runner,
            std::env::var("TMUX_PANE").ok().filter(|s| !s.is_empty()),
        )
    }

    pub fn with_self_pane(runner: R, self_pane_id: Option<String>) -> Self {
        Self {
            runner: Arc::new(runner),
            fallback_target: Arc::new(RwLock::new(None)),
            self_pane_id,
            subprocess_timeout: DEFAULT_SUBPROCESS_TIMEOUT,
        }
    }

    pub fn with_subprocess_timeout(mut self, timeout: Duration) -> Self {
        self.subprocess_timeout = timeout;
        self
    }

    pub fn runner(&self) -> &Arc<R> {
        &self.runner
    }

    pub async fn run_raw(
        &self,
        args: Vec<String>,
        stdin: Option<Vec<u8>>,
    ) -> Result<TmuxOutput, SidecarError> {
        self.runner.run(args, stdin, self.subprocess_timeout).await
    }

    pub async fn run_checked(
        &self,
        args: Vec<String>,
        stdin: Option<Vec<u8>>,
    ) -> Result<String, SidecarError> {
        let out = self.run_raw(args.clone(), stdin).await?;
        if out.success() {
            Ok(out.stdout)
        } else {
            Err(SidecarError::classify_tmux_failure(
                &args,
                out.exit_code,
                &out.stderr,
            ))
        }
    }

    pub async fn list_sessions(&self) -> Result<Vec<SessionInfo>, SidecarError> {
        let args = vec![
            "list-sessions".to_string(),
            "-F".to_string(),
            SESSION_FORMAT.to_string(),
        ];
        match self.run_checked(args, None).await {
            Ok(raw) => parse_sessions(&raw),
            Err(SidecarError::NoServerRunning) => Ok(Vec::new()),
            Err(e) => Err(e),
        }
    }

    pub async fn list_windows(
        &self,
        session: Option<&str>,
    ) -> Result<Vec<WindowInfo>, SidecarError> {
        let mut args = vec!["list-windows".to_string()];
        if let Some(sess) = session {
            validate_non_empty("session", sess)?;
            args.push("-t".to_string());
            args.push(sess.to_string());
        } else {
            args.push("-a".to_string());
        }
        args.push("-F".to_string());
        args.push(WINDOW_FORMAT.to_string());

        match self.run_checked(args, None).await {
            Ok(raw) => parse_windows(&raw),
            Err(SidecarError::NoServerRunning) => Ok(Vec::new()),
            Err(e) => Err(e),
        }
    }

    pub async fn list_panes(
        &self,
        session: Option<&str>,
        include_self: bool,
        preview_lines: Option<usize>,
    ) -> Result<Vec<PaneInfo>, SidecarError> {
        let mut args = vec!["list-panes".to_string()];
        if let Some(sess) = session {
            validate_non_empty("session", sess)?;
            args.push("-s".to_string());
            args.push("-t".to_string());
            args.push(sess.to_string());
        } else {
            args.push("-a".to_string());
        }
        args.push("-F".to_string());
        args.push(PANE_FORMAT.to_string());

        let raw = match self.run_checked(args, None).await {
            Ok(raw) => raw,
            Err(SidecarError::NoServerRunning) => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };

        let locked = self.read_raw_target_option().await;
        let mut panes = parse_panes(&raw, locked.as_deref())?;

        if !include_self && let Some(self_id) = &self.self_pane_id {
            panes.retain(|p| p.id != *self_id);
        }

        if let Some(lines) = preview_lines
            && lines > 0
            && !panes.is_empty()
        {
            let mut join_set = JoinSet::new();
            for (idx, pane) in panes.iter().enumerate() {
                let client = self.clone();
                let pane_id = pane.id.clone();
                join_set.spawn(async move {
                    let preview = client
                        .capture_pane_unchecked(&pane_id, lines, false, false, true)
                        .await
                        .ok()
                        .map(|cap| tail_non_empty_lines(&cap.content, lines));
                    (idx, preview)
                });
            }

            while let Some(res) = join_set.join_next().await {
                if let Ok((idx, preview)) = res
                    && let Some(slot) = panes.get_mut(idx)
                {
                    slot.preview = preview;
                }
            }
        }

        Ok(panes)
    }

    pub async fn get_pane(&self, pane_id: &str) -> Result<PaneInfo, SidecarError> {
        validate_non_empty("pane_id", pane_id)?;
        let panes = self.list_panes(None, true, None).await?;
        panes
            .into_iter()
            .find(|p| p.id == pane_id || p.target == pane_id)
            .ok_or_else(|| SidecarError::PaneNotFound(pane_id.to_string()))
    }

    async fn read_raw_target_option(&self) -> Option<String> {
        let args = vec![
            "show-options".to_string(),
            "-g".to_string(),
            "-v".to_string(),
            TARGET_OPTION.to_string(),
        ];
        if let Ok(out) = self.run_raw(args, None).await
            && out.success()
        {
            let val = out.stdout.trim();
            if !val.is_empty() {
                return Some(val.to_string());
            }
        }
        self.fallback_target.read().await.clone()
    }

    pub async fn set_active_target(&self, pane_id: &str) -> Result<PaneInfo, SidecarError> {
        let mut pane = self.get_pane(pane_id).await?;
        if pane.dead {
            return Err(SidecarError::PaneDead(pane.id));
        }

        let canonical_id = pane.id.clone();
        self.run_checked(
            vec![
                "set-option".to_string(),
                "-g".to_string(),
                TARGET_OPTION.to_string(),
                canonical_id.clone(),
            ],
            None,
        )
        .await?;

        *self.fallback_target.write().await = Some(canonical_id);
        pane.is_target = true;
        Ok(pane)
    }

    pub async fn clear_active_target(&self) -> Result<(), SidecarError> {
        let _ = self
            .run_raw(
                vec![
                    "set-option".to_string(),
                    "-gu".to_string(),
                    TARGET_OPTION.to_string(),
                ],
                None,
            )
            .await;
        *self.fallback_target.write().await = None;
        Ok(())
    }

    pub async fn get_active_target(&self) -> Result<ActiveTargetStatus, SidecarError> {
        let Some(target_id) = self.read_raw_target_option().await else {
            return Ok(ActiveTargetStatus {
                state: TargetLockState::Idle,
                pane_id: None,
                pane: None,
                note: Some("No active target pane is locked.".to_string()),
            });
        };

        match self.get_pane(&target_id).await {
            Ok(mut pane) => {
                pane.is_target = true;
                let note = if pane.dead {
                    Some("Locked pane exists, but its process has exited (dead).".to_string())
                } else if pane.in_mode {
                    Some("Locked pane is currently in copy-mode.".to_string())
                } else {
                    None
                };
                Ok(ActiveTargetStatus {
                    state: TargetLockState::Locked,
                    pane_id: Some(pane.id.clone()),
                    pane: Some(pane),
                    note,
                })
            }
            Err(SidecarError::PaneNotFound(_)) | Err(SidecarError::NoServerRunning) => {
                let _ = self.clear_active_target().await;
                Ok(ActiveTargetStatus {
                    state: TargetLockState::Stale,
                    pane_id: Some(target_id.clone()),
                    pane: None,
                    note: Some(format!(
                        "Previously locked pane {target_id} no longer exists and has been unlocked."
                    )),
                })
            }
            Err(e) => Err(e),
        }
    }

    /// Resolve an explicit `pane_id` or fall back to the locked active target,
    /// returning the validated `PaneInfo`.
    pub async fn resolve_pane(&self, pane_id: Option<&str>) -> Result<PaneInfo, SidecarError> {
        if let Some(id) = pane_id.map(str::trim).filter(|s| !s.is_empty()) {
            return self.get_pane(id).await;
        }

        let Some(locked_id) = self.read_raw_target_option().await else {
            return Err(SidecarError::NoActiveTarget);
        };

        match self.get_pane(&locked_id).await {
            Ok(pane) => Ok(pane),
            Err(SidecarError::PaneNotFound(_)) => {
                let _ = self.clear_active_target().await;
                Err(SidecarError::ActiveTargetStale(locked_id))
            }
            Err(e) => Err(e),
        }
    }

    pub async fn exit_copy_mode_if_needed(&self, pane_id: &str) -> Result<bool, SidecarError> {
        let pane = self.get_pane(pane_id).await?;
        if !pane.in_mode {
            return Ok(false);
        }
        self.run_checked(
            vec![
                "copy-mode".to_string(),
                "-q".to_string(),
                "-t".to_string(),
                pane.id,
            ],
            None,
        )
        .await?;
        Ok(true)
    }

    /// Capture pane contents.
    /// `lines == 0` captures the entire scrollback history (`-S -`).
    pub async fn capture_pane(
        &self,
        pane_id: &str,
        lines: usize,
        include_ansi: bool,
        include_alternate: bool,
        join_lines: bool,
    ) -> Result<CaptureResult, SidecarError> {
        let pane = self.get_pane(pane_id).await?;
        self.capture_pane_unchecked(&pane.id, lines, include_ansi, include_alternate, join_lines)
            .await
    }

    /// Capture pane contents directly without re-querying `list-panes` (avoids recursion and
    /// extra subprocess calls when the caller already has a verified pane ID).
    pub(crate) async fn capture_pane_unchecked(
        &self,
        pane_id: &str,
        lines: usize,
        include_ansi: bool,
        include_alternate: bool,
        join_lines: bool,
    ) -> Result<CaptureResult, SidecarError> {
        let mut args = vec![
            "capture-pane".to_string(),
            "-t".to_string(),
            pane_id.to_string(),
            "-p".to_string(),
        ];

        if join_lines {
            args.push("-J".to_string());
        }
        if include_ansi {
            args.push("-e".to_string());
        }
        if include_alternate {
            args.push("-a".to_string());
        }

        args.push("-S".to_string());
        if lines == 0 {
            args.push("-".to_string());
        } else {
            args.push(format!("-{lines}"));
        }

        let (raw, used_alt) = match self.run_raw(args.clone(), None).await? {
            out if out.success() => (out.stdout, include_alternate),
            out if include_alternate
                && out.stderr.to_ascii_lowercase().contains("no alternate") =>
            {
                // Pane is not currently using an alternate screen; retry without -a.
                let fallback_args: Vec<String> = args.into_iter().filter(|a| a != "-a").collect();
                (self.run_checked(fallback_args, None).await?, false)
            }
            out => {
                return Err(SidecarError::classify_tmux_failure(
                    &args,
                    out.exit_code,
                    &out.stderr,
                ));
            }
        };

        let content = if include_ansi {
            raw.replace("\r\n", "\n")
        } else {
            clean_terminal_text(&raw)
        };

        // Trim trailing empty lines produced by empty rows below the cursor.
        let trimmed = content.trim_end_matches('\n').to_string();
        let line_count = if trimmed.is_empty() {
            0
        } else {
            trimmed.lines().count()
        };

        Ok(CaptureResult {
            pane_id: pane_id.to_string(),
            line_count,
            alternate_screen: used_alt,
            ansi_included: include_ansi,
            content: trimmed,
        })
    }

    /// Safely deliver text to a pane. Uses `load-buffer` + `paste-buffer -d` for
    /// multiline or long payloads, and `send-keys -l --` for short single-line text.
    pub async fn send_text(
        &self,
        pane_id: &str,
        text: &str,
        enter: bool,
        exit_copy_mode: bool,
    ) -> Result<String, SidecarError> {
        let pane = self.get_pane(pane_id).await?;
        if pane.dead {
            return Err(SidecarError::PaneDead(pane.id));
        }
        if pane.in_mode {
            if exit_copy_mode {
                self.exit_copy_mode_if_needed(&pane.id).await?;
            } else {
                return Err(SidecarError::PaneInCopyMode(pane.id));
            }
        }

        if !text.is_empty() {
            let use_buffer = text.contains('\n') || text.contains('\r') || text.len() > 256;
            if use_buffer {
                let buf_name = format!("sidecar_{}", &Uuid::new_v4().simple().to_string()[..10]);
                self.run_checked(
                    vec![
                        "load-buffer".to_string(),
                        "-b".to_string(),
                        buf_name.clone(),
                        "-".to_string(),
                    ],
                    Some(text.as_bytes().to_vec()),
                )
                .await?;
                self.run_checked(
                    vec![
                        "paste-buffer".to_string(),
                        "-d".to_string(),
                        "-b".to_string(),
                        buf_name,
                        "-t".to_string(),
                        pane.id.clone(),
                    ],
                    None,
                )
                .await?;
            } else {
                self.run_checked(
                    vec![
                        "send-keys".to_string(),
                        "-t".to_string(),
                        pane.id.clone(),
                        "-l".to_string(),
                        "--".to_string(),
                        text.to_string(),
                    ],
                    None,
                )
                .await?;
            }
        }

        if enter {
            self.run_checked(
                vec![
                    "send-keys".to_string(),
                    "-t".to_string(),
                    pane.id.clone(),
                    "Enter".to_string(),
                ],
                None,
            )
            .await?;
        }

        Ok(pane.id)
    }

    pub async fn send_keys(&self, pane_id: &str, keys: &[String]) -> Result<String, SidecarError> {
        if keys.is_empty() {
            return Err(SidecarError::InvalidArgument(
                "keys must contain at least one key name".to_string(),
            ));
        }
        let pane = self.get_pane(pane_id).await?;
        if pane.dead {
            return Err(SidecarError::PaneDead(pane.id));
        }

        let mut args = vec![
            "send-keys".to_string(),
            "-t".to_string(),
            pane.id.clone(),
            "--".to_string(),
        ];
        for key in keys {
            let trimmed = key.trim();
            if trimmed.is_empty() {
                return Err(SidecarError::InvalidArgument(
                    "key entries cannot be empty".to_string(),
                ));
            }
            args.push(trimmed.to_string());
        }
        self.run_checked(args, None).await?;
        Ok(pane.id)
    }

    pub async fn send_signal(
        &self,
        pane_id: &str,
        signal: TerminalSignal,
    ) -> Result<String, SidecarError> {
        let key = signal.as_tmux_key().to_string();
        self.send_keys(pane_id, &[key]).await
    }

    pub async fn clear_pane(
        &self,
        pane_id: &str,
        clear_history: bool,
    ) -> Result<String, SidecarError> {
        let pane = self.get_pane(pane_id).await?;
        if pane.in_mode {
            self.exit_copy_mode_if_needed(&pane.id).await?;
        }
        self.run_checked(
            vec![
                "send-keys".to_string(),
                "-t".to_string(),
                pane.id.clone(),
                "C-l".to_string(),
            ],
            None,
        )
        .await?;
        if clear_history {
            self.run_checked(
                vec![
                    "clear-history".to_string(),
                    "-t".to_string(),
                    pane.id.clone(),
                ],
                None,
            )
            .await?;
        }
        Ok(pane.id)
    }

    pub async fn create_session(
        &self,
        name: Option<&str>,
        window_name: Option<&str>,
        start_directory: Option<&str>,
        command: Option<&str>,
        lock_target: bool,
    ) -> Result<CreatedTarget, SidecarError> {
        let mut args = vec![
            "new-session".to_string(),
            "-d".to_string(),
            "-P".to_string(),
            "-F".to_string(),
            "#{session_name}\x1f#{window_id}\x1f#{pane_id}".to_string(),
        ];
        if let Some(n) = name.map(str::trim).filter(|s| !s.is_empty()) {
            args.push("-s".to_string());
            args.push(n.to_string());
        }
        if let Some(wn) = window_name.map(str::trim).filter(|s| !s.is_empty()) {
            args.push("-n".to_string());
            args.push(wn.to_string());
        }
        if let Some(dir) = start_directory.map(str::trim).filter(|s| !s.is_empty()) {
            args.push("-c".to_string());
            args.push(dir.to_string());
        }
        if let Some(cmd) = command.map(str::trim).filter(|s| !s.is_empty()) {
            args.push("--".to_string());
            args.push(cmd.to_string());
        }

        let out = self.run_checked(args, None).await?;
        let mut target = parse_created_target(&out)?;
        if lock_target {
            let _ = self.set_active_target(&target.pane_id).await?;
            target.locked = true;
        }
        Ok(target)
    }

    pub async fn kill_session(&self, target: &str) -> Result<(), SidecarError> {
        validate_non_empty("target", target)?;
        self.run_checked(
            vec![
                "kill-session".to_string(),
                "-t".to_string(),
                target.to_string(),
            ],
            None,
        )
        .await?;
        Ok(())
    }

    pub async fn create_window(
        &self,
        target_session: &str,
        name: Option<&str>,
        start_directory: Option<&str>,
        command: Option<&str>,
        lock_target: bool,
    ) -> Result<CreatedTarget, SidecarError> {
        validate_non_empty("target_session", target_session)?;
        let mut args = vec![
            "new-window".to_string(),
            "-t".to_string(),
            target_session.to_string(),
            "-P".to_string(),
            "-F".to_string(),
            "#{session_name}\x1f#{window_id}\x1f#{pane_id}".to_string(),
        ];
        if let Some(n) = name.map(str::trim).filter(|s| !s.is_empty()) {
            args.push("-n".to_string());
            args.push(n.to_string());
        }
        if let Some(dir) = start_directory.map(str::trim).filter(|s| !s.is_empty()) {
            args.push("-c".to_string());
            args.push(dir.to_string());
        }
        if let Some(cmd) = command.map(str::trim).filter(|s| !s.is_empty()) {
            args.push("--".to_string());
            args.push(cmd.to_string());
        }

        let out = self.run_checked(args, None).await?;
        let mut target = parse_created_target(&out)?;
        if lock_target {
            let _ = self.set_active_target(&target.pane_id).await?;
            target.locked = true;
        }
        Ok(target)
    }

    pub async fn rename_window(&self, target: &str, new_name: &str) -> Result<(), SidecarError> {
        validate_non_empty("target", target)?;
        validate_non_empty("new_name", new_name)?;
        self.run_checked(
            vec![
                "rename-window".to_string(),
                "-t".to_string(),
                target.to_string(),
                "--".to_string(),
                new_name.to_string(),
            ],
            None,
        )
        .await?;
        Ok(())
    }

    pub async fn kill_window(&self, target: &str) -> Result<(), SidecarError> {
        validate_non_empty("target", target)?;
        self.run_checked(
            vec![
                "kill-window".to_string(),
                "-t".to_string(),
                target.to_string(),
            ],
            None,
        )
        .await?;
        Ok(())
    }

    pub async fn split_pane(
        &self,
        pane_id: &str,
        direction: SplitDirection,
        percentage: Option<u8>,
        start_directory: Option<&str>,
        command: Option<&str>,
        lock_target: bool,
    ) -> Result<CreatedTarget, SidecarError> {
        let pane = self.get_pane(pane_id).await?;
        if let Some(pct) = percentage
            && !(1..=99).contains(&pct)
        {
            return Err(SidecarError::InvalidArgument(
                "percentage must be between 1 and 99".to_string(),
            ));
        }

        let dir_flag = match direction {
            SplitDirection::Horizontal => "-h",
            SplitDirection::Vertical => "-v",
        };

        let mut args = vec![
            "split-window".to_string(),
            dir_flag.to_string(),
            "-t".to_string(),
            pane.id,
            "-P".to_string(),
            "-F".to_string(),
            "#{session_name}\x1f#{window_id}\x1f#{pane_id}".to_string(),
        ];

        if let Some(pct) = percentage {
            args.push("-l".to_string());
            args.push(format!("{pct}%"));
        }
        if let Some(dir) = start_directory.map(str::trim).filter(|s| !s.is_empty()) {
            args.push("-c".to_string());
            args.push(dir.to_string());
        }
        if let Some(cmd) = command.map(str::trim).filter(|s| !s.is_empty()) {
            args.push("--".to_string());
            args.push(cmd.to_string());
        }

        let out = self.run_checked(args, None).await?;
        let mut target = parse_created_target(&out)?;
        if lock_target {
            let _ = self.set_active_target(&target.pane_id).await?;
            target.locked = true;
        }
        Ok(target)
    }

    pub async fn resize_pane(
        &self,
        pane_id: &str,
        direction: ResizeDirection,
        amount: u16,
    ) -> Result<String, SidecarError> {
        if amount == 0 {
            return Err(SidecarError::InvalidArgument(
                "amount must be greater than 0".to_string(),
            ));
        }
        let pane = self.get_pane(pane_id).await?;
        self.run_checked(
            vec![
                "resize-pane".to_string(),
                "-t".to_string(),
                pane.id.clone(),
                direction.as_tmux_flag().to_string(),
                amount.to_string(),
            ],
            None,
        )
        .await?;
        Ok(pane.id)
    }

    pub async fn select_layout(
        &self,
        target_window: &str,
        layout: TmuxLayout,
    ) -> Result<(), SidecarError> {
        validate_non_empty("target_window", target_window)?;
        self.run_checked(
            vec![
                "select-layout".to_string(),
                "-t".to_string(),
                target_window.to_string(),
                layout.as_str().to_string(),
            ],
            None,
        )
        .await?;
        Ok(())
    }

    pub async fn rotate_window(&self, target_window: &str) -> Result<(), SidecarError> {
        validate_non_empty("target_window", target_window)?;
        self.run_checked(
            vec![
                "rotate-window".to_string(),
                "-t".to_string(),
                target_window.to_string(),
            ],
            None,
        )
        .await?;
        Ok(())
    }

    pub async fn kill_pane(&self, pane_id: &str) -> Result<String, SidecarError> {
        let pane = self.get_pane(pane_id).await?;
        let was_locked = self.read_raw_target_option().await.as_deref() == Some(pane.id.as_str());

        self.run_checked(
            vec!["kill-pane".to_string(), "-t".to_string(), pane.id.clone()],
            None,
        )
        .await?;

        if was_locked {
            let _ = self.clear_active_target().await;
        }
        Ok(pane.id)
    }
}

fn validate_non_empty(field: &str, value: &str) -> Result<(), SidecarError> {
    if value.trim().is_empty() {
        return Err(SidecarError::InvalidArgument(format!(
            "{field} must not be empty"
        )));
    }
    Ok(())
}

fn tail_non_empty_lines(content: &str, max_lines: usize) -> Vec<String> {
    let lines: Vec<String> = content.lines().map(|l| l.to_string()).collect();
    let start = lines.len().saturating_sub(max_lines);
    lines[start..].to_vec()
}

pub fn parse_sessions(raw: &str) -> Result<Vec<SessionInfo>, SidecarError> {
    let mut sessions = Vec::new();
    for line in raw.lines().filter(|l| !l.trim().is_empty()) {
        let parts: Vec<&str> = line.split(FIELD_SEP).collect();
        if parts.len() < 5 {
            return Err(SidecarError::TmuxCommandFailed {
                args: "list-sessions".to_string(),
                exit_code: Some(0),
                stderr: format!("unexpected list-sessions output format: {line}"),
            });
        }
        sessions.push(SessionInfo {
            id: parts[0].to_string(),
            name: parts[1].to_string(),
            windows: parts[2].parse().unwrap_or(0),
            attached: parts[3] != "0",
            created: parts[4].parse().unwrap_or(0),
        });
    }
    Ok(sessions)
}

pub fn parse_windows(raw: &str) -> Result<Vec<WindowInfo>, SidecarError> {
    let mut windows = Vec::new();
    for line in raw.lines().filter(|l| !l.trim().is_empty()) {
        let parts: Vec<&str> = line.split(FIELD_SEP).collect();
        if parts.len() < 7 {
            return Err(SidecarError::TmuxCommandFailed {
                args: "list-windows".to_string(),
                exit_code: Some(0),
                stderr: format!("unexpected list-windows output format: {line}"),
            });
        }
        windows.push(WindowInfo {
            id: parts[0].to_string(),
            session_name: parts[1].to_string(),
            index: parts[2].parse().unwrap_or(0),
            name: parts[3].to_string(),
            active: parts[4] == "1",
            panes: parts[5].parse().unwrap_or(0),
            layout: parts[6].to_string(),
        });
    }
    Ok(windows)
}

pub fn parse_panes(raw: &str, locked_target: Option<&str>) -> Result<Vec<PaneInfo>, SidecarError> {
    let mut panes = Vec::new();
    for line in raw.lines().filter(|l| !l.trim().is_empty()) {
        let parts: Vec<&str> = line.split(FIELD_SEP).collect();
        if parts.len() < 14 {
            return Err(SidecarError::TmuxCommandFailed {
                args: "list-panes".to_string(),
                exit_code: Some(0),
                stderr: format!("unexpected list-panes output format: {line}"),
            });
        }
        let id = parts[0].to_string();
        let session_name = parts[1].to_string();
        let window_index: usize = parts[2].parse().unwrap_or(0);
        let window_name = parts[3].to_string();
        let pane_index: usize = parts[4].parse().unwrap_or(0);
        let target = format!("{session_name}:{window_index}.{pane_index}");

        panes.push(PaneInfo {
            is_target: locked_target == Some(id.as_str()),
            id,
            target,
            session_name,
            window_index,
            window_name,
            pane_index,
            title: parts[5].to_string(),
            current_command: parts[6].to_string(),
            current_path: parts[7].to_string(),
            width: parts[8].parse().unwrap_or(0),
            height: parts[9].parse().unwrap_or(0),
            active: parts[10] == "1",
            dead: parts[11] == "1",
            in_mode: parts[12] == "1",
            pid: parts[13].parse().unwrap_or(0),
            preview: None,
        });
    }
    Ok(panes)
}

fn parse_created_target(raw: &str) -> Result<CreatedTarget, SidecarError> {
    let line = raw.lines().find(|l| !l.trim().is_empty()).ok_or_else(|| {
        SidecarError::TmuxCommandFailed {
            args: "create".to_string(),
            exit_code: Some(0),
            stderr: "tmux returned empty target info".to_string(),
        }
    })?;
    let parts: Vec<&str> = line.split(FIELD_SEP).collect();
    if parts.len() < 3 {
        return Err(SidecarError::TmuxCommandFailed {
            args: "create".to_string(),
            exit_code: Some(0),
            stderr: format!("unexpected tmux created target output: {line}"),
        });
    }
    Ok(CreatedTarget {
        session_name: parts[0].to_string(),
        window_id: parts[1].to_string(),
        pane_id: parts[2].to_string(),
        locked: false,
    })
}
