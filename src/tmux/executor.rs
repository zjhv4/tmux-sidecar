use std::time::{Duration, Instant};

use regex::Regex;
use uuid::Uuid;

use crate::error::SidecarError;
use crate::tmux::client::TmuxClient;
use crate::tmux::models::*;
use crate::tmux::runner::TmuxRunner;

pub const DEFAULT_EXEC_TIMEOUT_SECS: u64 = 30;
pub const DEFAULT_MAX_OUTPUT_CHARS: usize = 64_000;

#[derive(Debug, Clone)]
pub struct ExecOptions {
    pub timeout: Duration,
    pub shell_hint: Option<ShellKind>,
    pub interrupt_on_timeout: bool,
    pub exit_copy_mode: bool,
    pub max_output_chars: usize,
}

impl Default for ExecOptions {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(DEFAULT_EXEC_TIMEOUT_SECS),
            shell_hint: None,
            interrupt_on_timeout: false,
            exit_copy_mode: true,
            max_output_chars: DEFAULT_MAX_OUTPUT_CHARS,
        }
    }
}

/// Build a shell payload that prints unique start and end markers WITHOUT the
/// literal marker strings ever appearing in the echoed command line itself.
///
/// Key properties:
/// - Uses `printf '\n__TS_S_%s__\n' '<id>'` so the echoed command never matches `__TS_S_<id>__`.
/// - Preserves working directory / env changes (`cd`, `export`) in the current shell.
/// - Handles multiline scripts and trailing `#` comments safely by wrapping in a
///   shell compound block (`{ ... }` for POSIX, `begin ... end` for fish) so the
///   entire input is echoed BEFORE the start marker executes.
pub fn build_wrapped_command(command: &str, run_id: &str, shell: ShellKind) -> String {
    let trimmed = command.trim();
    let needs_multiline_block = trimmed.contains('\n') || trimmed.contains('#');

    match shell {
        ShellKind::Posix => {
            if needs_multiline_block {
                format!(
                    "{{\n printf '\\n__TS_S_%s__\\n' '{run_id}'\n{trimmed}\n printf '\\n__TS_E_%s_%s__\\n' '{run_id}' \"$?\"\n}}"
                )
            } else {
                let clean = trimmed.trim_end_matches(';').trim_end();
                format!(
                    " printf '\\n__TS_S_%s__\\n' '{run_id}'; {clean}; printf '\\n__TS_E_%s_%s__\\n' '{run_id}' \"$?\""
                )
            }
        }
        ShellKind::Fish => {
            if needs_multiline_block {
                format!(
                    "begin\n printf '\\n__TS_S_%s__\\n' '{run_id}'\n{trimmed}\n printf '\\n__TS_E_%s_%s__\\n' '{run_id}' $status\nend"
                )
            } else {
                let clean = trimmed.trim_end_matches(';').trim_end();
                format!(
                    " begin; printf '\\n__TS_S_%s__\\n' '{run_id}'; {clean}; printf '\\n__TS_E_%s_%s__\\n' '{run_id}' $status; end"
                )
            }
        }
        ShellKind::Csh => {
            let clean = trimmed.trim_end_matches(';').trim_end();
            format!(
                " printf '\\n__TS_S_%s__\\n' '{run_id}'; {clean}; printf '\\n__TS_E_%s_%s__\\n' '{run_id}' $status"
            )
        }
    }
}

/// Extract command output and exit code between `__TS_S_<id>__` and `__TS_E_<id>_<code>__`.
/// Returns `Some((output, exit_code))` once the end marker has been observed.
pub fn extract_completed_output(captured: &str, run_id: &str) -> Option<(String, i32)> {
    let start_marker = format!("__TS_S_{run_id}__");
    let end_pattern = format!(r"(?m)^__TS_E_{}_(-?\d+)__\s*$", regex::escape(run_id));
    let end_re = Regex::new(&end_pattern).ok()?;

    // Use the LAST occurrence of end marker in case of any unexpected replay.
    let end_match = end_re.captures_iter(captured).last()?;
    let end_full = end_match.get(0)?;
    let exit_code: i32 = end_match.get(1)?.as_str().parse().ok()?;

    let before_end = &captured[..end_full.start()];
    let raw_output = if let Some(start_idx) = before_end.rfind(&start_marker) {
        let after_start = start_idx + start_marker.len();
        &before_end[after_start..]
    } else {
        // Start marker scrolled out of history; return everything prior to end marker.
        before_end
    };

    Some((trim_marker_boundary_newlines(raw_output), exit_code))
}

/// Extract partial output produced so far (used on timeout or dead-pane).
pub fn extract_partial_output(captured: &str, run_id: &str) -> String {
    let start_marker = format!("__TS_S_{run_id}__");
    if let Some(start_idx) = captured.rfind(&start_marker) {
        let after_start = start_idx + start_marker.len();
        trim_marker_boundary_newlines(&captured[after_start..])
    } else {
        // Command hasn't even printed start marker (e.g., pane was busy running something else);
        // return the last 40 lines so the caller can diagnose what is occupying the pane.
        let lines: Vec<&str> = captured.lines().collect();
        let start = lines.len().saturating_sub(40);
        lines[start..].join("\n")
    }
}

fn trim_marker_boundary_newlines(raw: &str) -> String {
    // Strip the newline emitted at the end of the start marker.
    let s = raw.strip_prefix('\n').unwrap_or(raw);
    // Strip the leading newline emitted before the end marker.
    let s = s.strip_suffix('\n').unwrap_or(s);
    // Strip one standard trailing newline from newline-terminated command output (e.g. `echo`).
    let s = s.strip_suffix('\n').unwrap_or(s);
    s.to_string()
}

pub fn truncate_output(output: String, max_chars: usize) -> (String, bool, usize) {
    let total_chars = output.chars().count();
    if max_chars == 0 || total_chars <= max_chars {
        return (output, false, total_chars);
    }

    // Keep 30% head and 70% tail so both initial headers and final errors/summaries stay visible.
    let head_budget = (max_chars as f64 * 0.30) as usize;
    let tail_budget = max_chars.saturating_sub(head_budget);
    let head: String = output.chars().take(head_budget).collect();
    let tail: String = output
        .chars()
        .skip(total_chars.saturating_sub(tail_budget))
        .collect();
    let omitted = total_chars.saturating_sub(head_budget + tail_budget);

    let truncated_str =
        format!("{head}\n\n... [output truncated: {omitted} chars omitted] ...\n\n{tail}");
    (truncated_str, true, total_chars)
}

pub fn next_poll_interval(attempt: u32) -> Duration {
    match attempt {
        0..=2 => Duration::from_millis(50),
        3..=6 => Duration::from_millis(100),
        7..=12 => Duration::from_millis(200),
        _ => Duration::from_millis(250),
    }
}

pub async fn execute_command<R: TmuxRunner>(
    client: &TmuxClient<R>,
    pane_id: Option<&str>,
    command: &str,
    options: ExecOptions,
) -> Result<ExecutionResult, SidecarError> {
    if command.trim().is_empty() {
        return Err(SidecarError::InvalidArgument(
            "command must not be empty".to_string(),
        ));
    }

    let pane = client.resolve_pane(pane_id).await?;
    if pane.dead {
        return Err(SidecarError::PaneDead(pane.id));
    }
    if pane.in_mode {
        if options.exit_copy_mode {
            client.exit_copy_mode_if_needed(&pane.id).await?;
        } else {
            return Err(SidecarError::PaneInCopyMode(pane.id));
        }
    }

    let shell = options
        .shell_hint
        .unwrap_or_else(|| ShellKind::detect(&pane.current_command));
    let run_id = Uuid::new_v4().simple().to_string()[..12].to_string();
    let wrapped = build_wrapped_command(command, &run_id, shell);

    let started = Instant::now();
    client
        .send_text(&pane.id, &wrapped, true, options.exit_copy_mode)
        .await?;

    let mut attempt: u32 = 0;

    loop {
        tokio::time::sleep(next_poll_interval(attempt)).await;
        attempt = attempt.saturating_add(1);

        let cap = client.capture_pane(&pane.id, 0, false, false, true).await?;
        let last_capture = cap.content;

        if let Some((raw_out, exit_code)) = extract_completed_output(&last_capture, &run_id) {
            let (output, truncated, total_output_chars) =
                truncate_output(raw_out, options.max_output_chars);
            return Ok(ExecutionResult {
                status: ExecutionStatus::Completed,
                pane_id: pane.id,
                exit_code: Some(exit_code),
                duration_ms: started.elapsed().as_millis() as u64,
                output,
                truncated,
                total_output_chars,
                interrupted: false,
                hint: None,
            });
        }

        // Check if pane died mid-execution (e.g., user ran `exit`).
        if let Ok(live_pane) = client.get_pane(&pane.id).await
            && live_pane.dead
        {
            let partial = extract_partial_output(&last_capture, &run_id);
            let (output, truncated, total_output_chars) =
                truncate_output(partial, options.max_output_chars);
            return Ok(ExecutionResult {
                status: ExecutionStatus::PaneDead,
                pane_id: pane.id,
                exit_code: None,
                duration_ms: started.elapsed().as_millis() as u64,
                output,
                truncated,
                total_output_chars,
                interrupted: false,
                hint: Some("Pane exited while the command was running.".to_string()),
            });
        }

        if started.elapsed() >= options.timeout {
            let mut interrupted = false;
            if options.interrupt_on_timeout {
                interrupted = client
                    .send_signal(&pane.id, TerminalSignal::Sigint)
                    .await
                    .is_ok();
            }

            let partial = extract_partial_output(&last_capture, &run_id);
            let (output, truncated, total_output_chars) =
                truncate_output(partial, options.max_output_chars);

            let hint = if interrupted {
                "Command timed out and SIGINT (Ctrl-C) was sent. Inspect pane to confirm prompt returned."
            } else {
                "Command is still running in the pane. Use wait_for_output / wait_for_idle to monitor it, capture_pane to inspect progress, or send_signal(SIGINT) to cancel it."
            };

            return Ok(ExecutionResult {
                status: ExecutionStatus::Timeout,
                pane_id: pane.id,
                exit_code: None,
                duration_ms: started.elapsed().as_millis() as u64,
                output,
                truncated,
                total_output_chars,
                interrupted,
                hint: Some(hint.to_string()),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrapped_command_never_contains_literal_markers() {
        let rid = "abcdef123456";
        for shell in [ShellKind::Posix, ShellKind::Fish, ShellKind::Csh] {
            let single = build_wrapped_command("echo hello", rid, shell);
            assert!(!single.contains(&format!("__TS_S_{rid}__")));
            assert!(!single.contains(&format!("__TS_E_{rid}_")));

            let multi = build_wrapped_command("echo a # comment\necho b", rid, shell);
            assert!(!multi.contains(&format!("__TS_S_{rid}__")));
            assert!(!multi.contains(&format!("__TS_E_{rid}_")));
        }
    }

    #[test]
    fn extracts_clean_output_ignoring_echoed_command() {
        let rid = "001122334455";
        let pane_dump = format!(
            "$  printf '\\n__TS_S_%s__\\n' '{rid}'; ls -la; printf '\\n__TS_E_%s_%s__\\n' '{rid}' \"$?\"\n\
             \n\
             __TS_S_{rid}__\n\
             file1.txt\n\
             file2.txt\n\
             __TS_E_{rid}_0__\n\
             $ "
        );
        let (out, code) = extract_completed_output(&pane_dump, rid).expect("should match");
        assert_eq!(code, 0);
        assert_eq!(out, "file1.txt\nfile2.txt");
    }

    #[test]
    fn extracts_nonzero_exit_code_and_handles_both_echo_and_printf_newlines() {
        let rid = "ff00aa11bb22";
        // `printf 'permission denied'` (no trailing newline) + end marker's leading `\n`
        let printf_dump = format!(
            "__TS_S_{rid}__\n\
             permission denied\n\
             __TS_E_{rid}_126__\n"
        );
        let (out, code) = extract_completed_output(&printf_dump, rid).expect("should match");
        assert_eq!(code, 126);
        assert_eq!(out, "permission denied");

        // `echo boom` (emits its own `\n`) + end marker's leading `\n` -> double `\n` before end marker
        let echo_dump = format!("__TS_S_{rid}__\nboom\n\n__TS_E_{rid}_42__\n");
        let (out2, code2) = extract_completed_output(&echo_dump, rid).expect("should match");
        assert_eq!(code2, 42);
        assert_eq!(out2, "boom");
    }

    #[test]
    fn does_not_match_prematurely_on_echo_only() {
        let rid = "1234567890ab";
        let echo_only = format!(
            "$  printf '\\n__TS_S_%s__\\n' '{rid}'; sleep 10; printf '\\n__TS_E_%s_%s__\\n' '{rid}' \"$?\"\n\
             __TS_S_{rid}__\n\
             still running..."
        );
        assert!(extract_completed_output(&echo_only, rid).is_none());
        assert_eq!(extract_partial_output(&echo_only, rid), "still running...");
    }

    #[test]
    fn truncates_large_output_preserving_head_and_tail() {
        let big = format!("{}MIDDLE{}", "A".repeat(100), "Z".repeat(100));
        let (out, truncated, total) = truncate_output(big, 50);
        assert!(truncated);
        assert_eq!(total, 206);
        assert!(out.starts_with("AAAA"));
        assert!(out.ends_with("ZZZZ"));
        assert!(out.contains("output truncated"));
    }
}
