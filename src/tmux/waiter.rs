use std::time::{Duration, Instant};

use regex::Regex;

use crate::error::SidecarError;
use crate::tmux::client::TmuxClient;
use crate::tmux::models::*;
use crate::tmux::runner::TmuxRunner;

pub const DEFAULT_WAIT_TIMEOUT_SECS: u64 = 60;
pub const DEFAULT_WAIT_CONTEXT_LINES: usize = 5;
pub const DEFAULT_WAIT_SCAN_LINES: usize = 500;
pub const DEFAULT_IDLE_MS: u64 = 1500;

#[derive(Debug, Clone)]
pub struct WaitOptions {
    pub error_pattern: Option<String>,
    pub timeout: Duration,
    pub from_now: bool,
    pub context_lines: usize,
    pub scan_lines: usize,
}

impl Default for WaitOptions {
    fn default() -> Self {
        Self {
            error_pattern: None,
            timeout: Duration::from_secs(DEFAULT_WAIT_TIMEOUT_SECS),
            from_now: true,
            context_lines: DEFAULT_WAIT_CONTEXT_LINES,
            scan_lines: DEFAULT_WAIT_SCAN_LINES,
        }
    }
}

/// Compute lines appended to `current` relative to a `baseline` snapshot.
/// Uses an overlap suffix/prefix match so scrollback eviction at the top still works accurately.
pub fn compute_new_lines<'a>(baseline: &[&str], current: &[&'a str]) -> Vec<&'a str> {
    if baseline.is_empty() {
        return current.to_vec();
    }
    if current == baseline {
        return Vec::new();
    }

    // Find the longest suffix of `baseline` that matches a prefix of `current`.
    let max_overlap = baseline.len().min(current.len());
    for overlap in (1..=max_overlap).rev() {
        if baseline[baseline.len() - overlap..] == current[..overlap] {
            return current[overlap..].to_vec();
        }
    }

    // If the entire window scrolled past the baseline, treat all current lines as new.
    current.to_vec()
}

fn find_match_with_context(
    lines: &[&str],
    regex: &Regex,
    context_lines: usize,
) -> Option<(String, String)> {
    for (idx, line) in lines.iter().enumerate() {
        if regex.is_match(line) {
            let start = idx.saturating_sub(context_lines);
            let end = (idx + context_lines + 1).min(lines.len());
            let context = lines[start..end].join("\n");
            return Some(((*line).to_string(), context));
        }
    }
    None
}

fn tail_context(content: &str, max_lines: usize) -> String {
    let lines: Vec<&str> = content.lines().collect();
    let start = lines.len().saturating_sub(max_lines);
    lines[start..].join("\n")
}

pub async fn wait_for_output<R: TmuxRunner>(
    client: &TmuxClient<R>,
    pane_id: Option<&str>,
    pattern: &str,
    options: WaitOptions,
) -> Result<WaitResult, SidecarError> {
    if pattern.is_empty() {
        return Err(SidecarError::InvalidArgument(
            "pattern must not be empty".to_string(),
        ));
    }

    let success_re = Regex::new(pattern).map_err(|source| SidecarError::InvalidRegex {
        pattern: pattern.to_string(),
        source,
    })?;

    let error_re = match &options.error_pattern {
        Some(pat) if !pat.is_empty() => Some((
            pat.clone(),
            Regex::new(pat).map_err(|source| SidecarError::InvalidRegex {
                pattern: pat.clone(),
                source,
            })?,
        )),
        _ => None,
    };

    let pane = client.resolve_pane(pane_id).await?;
    let started = Instant::now();

    let baseline_content = if options.from_now {
        client
            .capture_pane(&pane.id, options.scan_lines, false, false, true)
            .await?
            .content
    } else {
        String::new()
    };
    let baseline_lines: Vec<String> = if options.from_now {
        baseline_content.lines().map(ToOwned::to_owned).collect()
    } else {
        Vec::new()
    };
    let baseline_refs: Vec<&str> = baseline_lines.iter().map(String::as_str).collect();

    let mut attempt: u32 = 0;

    loop {
        let cap = client
            .capture_pane(&pane.id, options.scan_lines, false, false, true)
            .await?;
        let last_content = cap.content;
        let current_lines: Vec<&str> = last_content.lines().collect();

        let search_lines: Vec<&str> = if options.from_now {
            compute_new_lines(&baseline_refs, &current_lines)
        } else {
            current_lines.clone()
        };

        // Check error_pattern first if both match in the same batch? Actually check success_re
        // and error_re; check error_re first if it appears on an earlier line, or check line order.
        if let Some((err_pat, err_regex)) = &error_re {
            let err_pos = search_lines.iter().position(|l| err_regex.is_match(l));
            let ok_pos = search_lines.iter().position(|l| success_re.is_match(l));

            match (ok_pos, err_pos) {
                (Some(oi), Some(ei)) if ei < oi => {
                    let (matched_line, context) =
                        find_match_with_context(&search_lines, err_regex, options.context_lines)
                            .unwrap();
                    return Ok(WaitResult {
                        status: WaitStatus::ErrorMatched,
                        pane_id: pane.id,
                        matched_pattern: Some(err_pat.clone()),
                        matched_line: Some(matched_line),
                        context,
                        elapsed_ms: started.elapsed().as_millis() as u64,
                    });
                }
                (Some(_), _) => {
                    let (matched_line, context) =
                        find_match_with_context(&search_lines, &success_re, options.context_lines)
                            .unwrap();
                    return Ok(WaitResult {
                        status: WaitStatus::Matched,
                        pane_id: pane.id,
                        matched_pattern: Some(pattern.to_string()),
                        matched_line: Some(matched_line),
                        context,
                        elapsed_ms: started.elapsed().as_millis() as u64,
                    });
                }
                (None, Some(_)) => {
                    let (matched_line, context) =
                        find_match_with_context(&search_lines, err_regex, options.context_lines)
                            .unwrap();
                    return Ok(WaitResult {
                        status: WaitStatus::ErrorMatched,
                        pane_id: pane.id,
                        matched_pattern: Some(err_pat.clone()),
                        matched_line: Some(matched_line),
                        context,
                        elapsed_ms: started.elapsed().as_millis() as u64,
                    });
                }
                (None, None) => {}
            }
        } else if let Some((matched_line, context)) =
            find_match_with_context(&search_lines, &success_re, options.context_lines)
        {
            return Ok(WaitResult {
                status: WaitStatus::Matched,
                pane_id: pane.id,
                matched_pattern: Some(pattern.to_string()),
                matched_line: Some(matched_line),
                context,
                elapsed_ms: started.elapsed().as_millis() as u64,
            });
        }

        if let Ok(live_pane) = client.get_pane(&pane.id).await
            && live_pane.dead
        {
            return Ok(WaitResult {
                status: WaitStatus::PaneDead,
                pane_id: pane.id,
                matched_pattern: None,
                matched_line: None,
                context: tail_context(&last_content, options.context_lines.max(10)),
                elapsed_ms: started.elapsed().as_millis() as u64,
            });
        }

        if started.elapsed() >= options.timeout {
            return Ok(WaitResult {
                status: WaitStatus::Timeout,
                pane_id: pane.id,
                matched_pattern: None,
                matched_line: None,
                context: tail_context(&last_content, options.context_lines.max(15)),
                elapsed_ms: started.elapsed().as_millis() as u64,
            });
        }

        let sleep_dur = match attempt {
            0..=3 => Duration::from_millis(100),
            4..=10 => Duration::from_millis(250),
            _ => Duration::from_millis(500),
        };
        attempt = attempt.saturating_add(1);
        tokio::time::sleep(sleep_dur).await;
    }
}

pub async fn wait_for_idle<R: TmuxRunner>(
    client: &TmuxClient<R>,
    pane_id: Option<&str>,
    idle_duration: Duration,
    timeout: Duration,
    tail_lines: usize,
) -> Result<IdleWaitResult, SidecarError> {
    let pane = client.resolve_pane(pane_id).await?;
    let started = Instant::now();
    let scan_lines = tail_lines.max(100);

    let mut last_snapshot = client
        .capture_pane(&pane.id, scan_lines, false, false, true)
        .await?
        .content;
    let mut last_change = Instant::now();

    let poll_interval = Duration::from_millis(200)
        .min(idle_duration / 3)
        .max(Duration::from_millis(50));

    loop {
        tokio::time::sleep(poll_interval).await;

        let current = client
            .capture_pane(&pane.id, scan_lines, false, false, true)
            .await?
            .content;

        if current != last_snapshot {
            last_snapshot = current;
            last_change = Instant::now();
        } else if last_change.elapsed() >= idle_duration {
            return Ok(IdleWaitResult {
                status: IdleStatus::Idle,
                pane_id: pane.id,
                elapsed_ms: started.elapsed().as_millis() as u64,
                tail: tail_context(&last_snapshot, tail_lines),
            });
        }

        if let Ok(live_pane) = client.get_pane(&pane.id).await
            && live_pane.dead
        {
            return Ok(IdleWaitResult {
                status: IdleStatus::PaneDead,
                pane_id: pane.id,
                elapsed_ms: started.elapsed().as_millis() as u64,
                tail: tail_context(&last_snapshot, tail_lines),
            });
        }

        if started.elapsed() >= timeout {
            return Ok(IdleWaitResult {
                status: IdleStatus::Timeout,
                pane_id: pane.id,
                elapsed_ms: started.elapsed().as_millis() as u64,
                tail: tail_context(&last_snapshot, tail_lines),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compute_new_lines_ignores_old_scrollback_and_handles_shift() {
        let base = vec!["line1", "line2", "Server Ready", "line4"];
        let curr = vec!["line2", "Server Ready", "line4", "building...", "Done!"];
        let diff = compute_new_lines(&base, &curr);
        assert_eq!(diff, vec!["building...", "Done!"]);
    }

    #[test]
    fn compute_new_lines_returns_empty_when_unchanged() {
        let base = vec!["a", "b", "c"];
        assert!(compute_new_lines(&base, &base).is_empty());
    }
}
