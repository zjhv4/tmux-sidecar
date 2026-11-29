use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tmux_sidecar::error::SidecarError;
use tmux_sidecar::tmux::client::{FIELD_SEP, TARGET_OPTION, TmuxClient};
use tmux_sidecar::tmux::executor::{ExecOptions, execute_command};
use tmux_sidecar::tmux::models::*;
use tmux_sidecar::tmux::runner::{BoxFuture, TmuxOutput, TmuxRunner};
use tmux_sidecar::tmux::waiter::{WaitOptions, wait_for_idle, wait_for_output};

#[derive(Debug, Clone)]
struct FakePane {
    id: String,
    session_name: String,
    window_index: usize,
    window_name: String,
    pane_index: usize,
    title: String,
    current_command: String,
    current_path: String,
    width: u32,
    height: u32,
    active: bool,
    dead: bool,
    in_mode: bool,
    pid: u32,
    screen: String,
    has_alternate: bool,
}

impl FakePane {
    fn new(id: &str, session: &str, title: &str, cmd: &str) -> Self {
        Self {
            id: id.to_string(),
            session_name: session.to_string(),
            window_index: 0,
            window_name: "main".to_string(),
            pane_index: 0,
            title: title.to_string(),
            current_command: cmd.to_string(),
            current_path: "/home/dev".to_string(),
            width: 120,
            height: 40,
            active: true,
            dead: false,
            in_mode: false,
            pid: 1234,
            screen: "$ ".to_string(),
            has_alternate: false,
        }
    }

    fn format_row(&self) -> String {
        [
            self.id.as_str(),
            self.session_name.as_str(),
            &self.window_index.to_string(),
            self.window_name.as_str(),
            &self.pane_index.to_string(),
            self.title.as_str(),
            self.current_command.as_str(),
            self.current_path.as_str(),
            &self.width.to_string(),
            &self.height.to_string(),
            if self.active { "1" } else { "0" },
            if self.dead { "1" } else { "0" },
            if self.in_mode { "1" } else { "0" },
            &self.pid.to_string(),
        ]
        .join(FIELD_SEP)
    }
}

#[derive(Default)]
struct FakeTmuxState {
    panes: Vec<FakePane>,
    options: HashMap<String, String>,
    buffers: HashMap<String, String>,
    invocations: Vec<Vec<String>>,
    /// Optional scripted screen snapshots popped on successive `capture-pane` calls.
    scripted_captures: Vec<String>,
    /// Optional simulated execution response: (output, exit_code) when wrapped command arrives.
    next_exec_result: Option<(String, i32)>,
    /// If true, wrapped command will only print start marker + partial output and never finish.
    simulate_hang_output: Option<String>,
    next_pane_num: usize,
}

#[derive(Clone, Default)]
struct MockTmuxRunner {
    state: Arc<Mutex<FakeTmuxState>>,
}

impl MockTmuxRunner {
    fn with_panes(panes: Vec<FakePane>) -> Self {
        let next_pane_num = panes.len() + 10;
        Self {
            state: Arc::new(Mutex::new(FakeTmuxState {
                panes,
                next_pane_num,
                ..Default::default()
            })),
        }
    }

    fn invocations(&self) -> Vec<Vec<String>> {
        self.state.lock().unwrap().invocations.clone()
    }
}

fn ok(stdout: impl Into<String>) -> TmuxOutput {
    TmuxOutput {
        stdout: stdout.into(),
        stderr: String::new(),
        exit_code: Some(0),
    }
}

fn err(stderr: impl Into<String>) -> TmuxOutput {
    TmuxOutput {
        stdout: String::new(),
        stderr: stderr.into(),
        exit_code: Some(1),
    }
}

fn extract_run_id_from_payload(payload: &str) -> Option<String> {
    // Matches `printf '\n__TS_S_%s__\n' '<run_id>'`
    let needle = "__TS_S_%s__\\n' '";
    let idx = payload.find(needle)?;
    let rest = &payload[idx + needle.len()..];
    let end = rest.find('\'')?;
    Some(rest[..end].to_string())
}

impl TmuxRunner for MockTmuxRunner {
    fn run(
        &self,
        args: Vec<String>,
        stdin: Option<Vec<u8>>,
        _timeout: Duration,
    ) -> BoxFuture<'_, Result<TmuxOutput, SidecarError>> {
        let state = Arc::clone(&self.state);
        Box::pin(async move {
            let mut st = state.lock().unwrap();
            st.invocations.push(args.clone());

            let cmd = args.first().map(String::as_str).unwrap_or("");
            match cmd {
                "list-sessions" => {
                    if st.panes.is_empty() {
                        return Ok(err("no server running on /tmp/tmux-1000/default"));
                    }
                    let mut seen = Vec::new();
                    let mut rows = Vec::new();
                    for p in &st.panes {
                        if !seen.contains(&p.session_name) {
                            seen.push(p.session_name.clone());
                            rows.push(
                                ["$0", &p.session_name, "1", "1", "1700000000"].join(FIELD_SEP),
                            );
                        }
                    }
                    Ok(ok(rows.join("\n")))
                }
                "list-windows" => {
                    if st.panes.is_empty() {
                        return Ok(err("no server running on /tmp/tmux-1000/default"));
                    }
                    let rows: Vec<String> = st
                        .panes
                        .iter()
                        .map(|p| {
                            [
                                "@0",
                                &p.session_name,
                                &p.window_index.to_string(),
                                &p.window_name,
                                "1",
                                "1",
                                "tiled",
                            ]
                            .join(FIELD_SEP)
                        })
                        .collect();
                    Ok(ok(rows.join("\n")))
                }
                "list-panes" => {
                    if st.panes.is_empty() {
                        return Ok(err("no server running on /tmp/tmux-1000/default"));
                    }
                    let session_filter =
                        args.windows(2).find(|w| w[0] == "-t").map(|w| w[1].clone());
                    let rows: Vec<String> = st
                        .panes
                        .iter()
                        .filter(|p| {
                            session_filter
                                .as_deref()
                                .map(|s| p.session_name == s)
                                .unwrap_or(true)
                        })
                        .map(FakePane::format_row)
                        .collect();
                    Ok(ok(rows.join("\n")))
                }
                "show-options" => {
                    let key = args.last().cloned().unwrap_or_default();
                    if let Some(val) = st.options.get(&key) {
                        Ok(ok(val.clone()))
                    } else {
                        Ok(err("unknown option"))
                    }
                }
                "set-option" => {
                    if args.iter().any(|a| a == "-gu") {
                        let key = args.last().cloned().unwrap_or_default();
                        st.options.remove(&key);
                    } else if args.len() >= 4 {
                        let key = args[args.len() - 2].clone();
                        let val = args[args.len() - 1].clone();
                        st.options.insert(key, val);
                    }
                    Ok(ok(""))
                }
                "copy-mode" => {
                    if let Some(target) =
                        args.windows(2).find(|w| w[0] == "-t").map(|w| w[1].clone())
                        && let Some(p) = st.panes.iter_mut().find(|p| p.id == target)
                    {
                        p.in_mode = false;
                        return Ok(ok(""));
                    }
                    Ok(err("can't find pane"))
                }
                "load-buffer" => {
                    let buf_name = args
                        .windows(2)
                        .find(|w| w[0] == "-b")
                        .map(|w| w[1].clone())
                        .unwrap_or_default();
                    let data = stdin
                        .map(|b| String::from_utf8_lossy(&b).into_owned())
                        .unwrap_or_default();
                    st.buffers.insert(buf_name, data);
                    Ok(ok(""))
                }
                "paste-buffer" => {
                    let buf_name = args
                        .windows(2)
                        .find(|w| w[0] == "-b")
                        .map(|w| w[1].clone())
                        .unwrap_or_default();
                    let target = args
                        .windows(2)
                        .find(|w| w[0] == "-t")
                        .map(|w| w[1].clone())
                        .unwrap_or_default();
                    let text = st.buffers.remove(&buf_name).unwrap_or_default();
                    apply_input_to_pane(&mut st, &target, &text);
                    Ok(ok(""))
                }
                "send-keys" => {
                    let target = args
                        .windows(2)
                        .find(|w| w[0] == "-t")
                        .map(|w| w[1].clone())
                        .unwrap_or_default();
                    if args.iter().any(|a| a == "-l")
                        && let Some(text) = args.last().cloned()
                    {
                        apply_input_to_pane(&mut st, &target, &text);
                    }
                    Ok(ok(""))
                }
                "capture-pane" => {
                    let target = args
                        .windows(2)
                        .find(|w| w[0] == "-t")
                        .map(|w| w[1].clone())
                        .unwrap_or_default();
                    let wants_alt = args.iter().any(|a| a == "-a");
                    if !st.scripted_captures.is_empty() {
                        let next = st.scripted_captures.remove(0);
                        return Ok(ok(next));
                    }
                    let Some(p) = st.panes.iter().find(|p| p.id == target) else {
                        return Ok(err(format!("can't find pane: {target}")));
                    };
                    if wants_alt && !p.has_alternate {
                        return Ok(err("no alternate screen"));
                    }
                    Ok(ok(p.screen.clone()))
                }
                "clear-history" => {
                    let target = args
                        .windows(2)
                        .find(|w| w[0] == "-t")
                        .map(|w| w[1].clone())
                        .unwrap_or_default();
                    if let Some(p) = st.panes.iter_mut().find(|p| p.id == target) {
                        p.screen.clear();
                    }
                    Ok(ok(""))
                }
                "new-session" => {
                    let name = args
                        .windows(2)
                        .find(|w| w[0] == "-s")
                        .map(|w| w[1].clone())
                        .unwrap_or_else(|| "0".to_string());
                    st.next_pane_num += 1;
                    let pid = format!("%{}", st.next_pane_num);
                    st.panes.push(FakePane::new(&pid, &name, "shell", "bash"));
                    Ok(ok([name.as_str(), "@1", pid.as_str()].join(FIELD_SEP)))
                }
                "split-window" => {
                    st.next_pane_num += 1;
                    let pid = format!("%{}", st.next_pane_num);
                    st.panes.push(FakePane::new(&pid, "work", "split", "bash"));
                    Ok(ok(["work", "@0", pid.as_str()].join(FIELD_SEP)))
                }
                "kill-pane" => {
                    let target = args
                        .windows(2)
                        .find(|w| w[0] == "-t")
                        .map(|w| w[1].clone())
                        .unwrap_or_default();
                    st.panes.retain(|p| p.id != target);
                    Ok(ok(""))
                }
                "rename-window" | "resize-pane" | "select-layout" | "rotate-window"
                | "kill-window" | "kill-session" => Ok(ok("")),
                other => Ok(err(format!("unexpected mock command: {other}"))),
            }
        })
    }
}

fn apply_input_to_pane(st: &mut FakeTmuxState, target: &str, text: &str) {
    let run_id = extract_run_id_from_payload(text);
    let next_exec = st.next_exec_result.take();
    let hang_out = st.simulate_hang_output.take();

    if let Some(p) = st.panes.iter_mut().find(|p| p.id == target) {
        // Echo the typed command (which must NOT cause premature match!)
        p.screen.push_str(text);
        p.screen.push('\n');

        if let Some(rid) = run_id {
            if let Some(partial) = hang_out {
                p.screen.push_str(&format!("\n__TS_S_{rid}__\n{partial}"));
            } else if let Some((out, code)) = next_exec {
                p.screen.push_str(&format!(
                    "\n__TS_S_{rid}__\n{out}\n__TS_E_{rid}_{code}__\n$ "
                ));
            }
        }
    }
}

#[tokio::test]
async fn list_panes_handles_pipes_in_titles_and_does_not_hide_active_pane_outside_tmux() {
    let runner = MockTmuxRunner::with_panes(vec![
        FakePane::new("%1", "dev", "vim | main.rs | ~/proj", "nvim"),
        FakePane::new("%2", "dev", "ssh prod | bastion", "ssh"),
    ]);

    // Running outside tmux -> self_pane_id is None, BOTH panes must be visible!
    let client = TmuxClient::with_self_pane(runner, None);
    let panes = client.list_panes(None, false, Some(3)).await.unwrap();
    assert_eq!(panes.len(), 2);
    assert_eq!(panes[0].title, "vim | main.rs | ~/proj");
    assert_eq!(panes[1].title, "ssh prod | bastion");
    assert!(panes[0].preview.is_some());

    // Running inside tmux pane %1 -> %1 is hidden unless include_self=true.
    let runner2 = MockTmuxRunner::with_panes(vec![
        FakePane::new("%1", "dev", "agent", "claude"),
        FakePane::new("%2", "dev", "target", "bash"),
    ]);
    let client2 = TmuxClient::with_self_pane(runner2, Some("%1".to_string()));
    let hidden = client2.list_panes(None, false, None).await.unwrap();
    assert_eq!(hidden.len(), 1);
    assert_eq!(hidden[0].id, "%2");

    let all = client2.list_panes(None, true, None).await.unwrap();
    assert_eq!(all.len(), 2);
}

#[tokio::test]
async fn target_locking_validates_pane_and_detects_stale_lock() {
    let runner = MockTmuxRunner::with_panes(vec![FakePane::new("%2", "work", "sh", "bash")]);
    let client = TmuxClient::with_self_pane(runner.clone(), None);

    // Locking non-existent pane fails cleanly
    let err = client.set_active_target("%99").await.unwrap_err();
    assert!(matches!(err, SidecarError::PaneNotFound(_)));

    // Locking existing pane succeeds and stores option
    let locked = client.set_active_target("%2").await.unwrap();
    assert!(locked.is_target);
    assert_eq!(
        runner
            .state
            .lock()
            .unwrap()
            .options
            .get(TARGET_OPTION)
            .map(String::as_str),
        Some("%2")
    );

    let status = client.get_active_target().await.unwrap();
    assert_eq!(status.state, TargetLockState::Locked);
    assert_eq!(status.pane_id.as_deref(), Some("%2"));

    // Simulate pane closing externally -> get_active_target detects Stale and clears it
    runner.state.lock().unwrap().panes.clear();
    let stale = client.get_active_target().await.unwrap();
    assert_eq!(stale.state, TargetLockState::Stale);
    assert!(
        !runner
            .state
            .lock()
            .unwrap()
            .options
            .contains_key(TARGET_OPTION)
    );
}

#[tokio::test]
async fn execute_command_exits_copy_mode_captures_clean_output_and_exit_code() {
    let mut pane = FakePane::new("%5", "work", "bash", "bash");
    pane.in_mode = true;
    let runner = MockTmuxRunner::with_panes(vec![pane]);
    runner.state.lock().unwrap().next_exec_result =
        Some(("\x1b[32mhello\x1b[0m\nworld".to_string(), 0));

    let client = TmuxClient::with_self_pane(runner.clone(), None);
    let res = execute_command(
        &client,
        Some("%5"),
        "echo hello && echo world",
        ExecOptions::default(),
    )
    .await
    .unwrap();

    assert_eq!(res.status, ExecutionStatus::Completed);
    assert_eq!(res.exit_code, Some(0));
    assert_eq!(res.output, "hello\nworld");
    // Verify copy-mode -q was sent before executing
    assert!(
        runner
            .invocations()
            .iter()
            .any(|args| args.starts_with(&["copy-mode".to_string(), "-q".to_string()]))
    );
}

#[tokio::test]
async fn execute_command_timeout_returns_partial_output_and_optional_sigint() {
    let runner = MockTmuxRunner::with_panes(vec![FakePane::new("%3", "work", "build", "bash")]);
    runner.state.lock().unwrap().simulate_hang_output =
        Some("Compiling crate 1/10...\nCompiling crate 2/10...".to_string());

    let client = TmuxClient::with_self_pane(runner.clone(), None);
    let res = execute_command(
        &client,
        Some("%3"),
        "cargo build",
        ExecOptions {
            timeout: Duration::from_millis(120),
            interrupt_on_timeout: true,
            ..Default::default()
        },
    )
    .await
    .unwrap();

    assert_eq!(res.status, ExecutionStatus::Timeout);
    assert_eq!(res.exit_code, None);
    assert!(res.interrupted);
    assert!(res.output.contains("Compiling crate 2/10"));
    assert!(
        runner
            .invocations()
            .iter()
            .any(|args| args.contains(&"C-c".to_string()))
    );
}

#[tokio::test]
async fn send_text_uses_buffer_for_multiline_and_literal_flag_for_single_line() {
    let runner = MockTmuxRunner::with_panes(vec![FakePane::new("%1", "work", "sh", "bash")]);
    let client = TmuxClient::with_self_pane(runner.clone(), None);

    // Leading dash single-line must use `-l --`
    client
        .send_text("%1", "-n hello", true, true)
        .await
        .unwrap();
    let invs = runner.invocations();
    assert!(
        invs.iter()
            .any(|a| { a == &["send-keys", "-t", "%1", "-l", "--", "-n hello"] })
    );

    // Multiline must use load-buffer + paste-buffer -d
    client
        .send_text("%1", "line1\nline2", true, true)
        .await
        .unwrap();
    let invs = runner.invocations();
    assert!(
        invs.iter()
            .any(|a| a.first().map(String::as_str) == Some("load-buffer"))
    );
    assert!(
        invs.iter()
            .any(|a| a.first().map(String::as_str) == Some("paste-buffer"))
    );
}

#[tokio::test]
async fn capture_pane_falls_back_when_alternate_screen_not_active() {
    let mut pane = FakePane::new("%1", "work", "sh", "bash");
    pane.screen = "\x1b[33mnormal screen\x1b[0m\n".to_string();
    pane.has_alternate = false;

    let runner = MockTmuxRunner::with_panes(vec![pane]);
    let client = TmuxClient::with_self_pane(runner, None);
    let cap = client
        .capture_pane("%1", 50, false, true, true)
        .await
        .unwrap();
    assert!(!cap.alternate_screen);
    assert_eq!(cap.content, "normal screen");
}

#[tokio::test]
async fn wait_for_output_ignores_stale_baseline_and_catches_error_pattern() {
    let runner = MockTmuxRunner::with_panes(vec![FakePane::new("%1", "work", "srv", "node")]);
    {
        let mut st = runner.state.lock().unwrap();
        // 1st capture = baseline (already contains old "READY")
        // 2nd capture = still only old output
        // 3rd capture = new fatal error line appears
        st.scripted_captures = vec![
            "old boot\nREADY\n$ npm start".to_string(),
            "old boot\nREADY\n$ npm start\nstarting...".to_string(),
            "old boot\nREADY\n$ npm start\nstarting...\nFATAL: EADDRINUSE".to_string(),
        ];
    }

    let client = TmuxClient::with_self_pane(runner, None);
    let res = wait_for_output(
        &client,
        Some("%1"),
        "READY",
        WaitOptions {
            error_pattern: Some("FATAL|EADDRINUSE".to_string()),
            timeout: Duration::from_secs(2),
            from_now: true,
            context_lines: 2,
            scan_lines: 100,
        },
    )
    .await
    .unwrap();

    assert_eq!(res.status, WaitStatus::ErrorMatched);
    assert_eq!(res.matched_line.as_deref(), Some("FATAL: EADDRINUSE"));
}

#[tokio::test]
async fn wait_for_idle_succeeds_after_output_stabilizes() {
    let runner = MockTmuxRunner::with_panes(vec![FakePane::new("%1", "work", "sh", "bash")]);
    {
        let mut st = runner.state.lock().unwrap();
        st.scripted_captures = vec![
            "step 1".to_string(),
            "step 1\nstep 2".to_string(),
            "step 1\nstep 2\n$ ".to_string(),
        ];
        st.panes[0].screen = "step 1\nstep 2\n$ ".to_string();
    }

    let client = TmuxClient::with_self_pane(runner, None);
    let res = wait_for_idle(
        &client,
        Some("%1"),
        Duration::from_millis(120),
        Duration::from_secs(2),
        10,
    )
    .await
    .unwrap();

    assert_eq!(res.status, IdleStatus::Idle);
    assert!(res.tail.contains("step 2"));
}

#[tokio::test]
async fn kill_pane_auto_clears_active_target_lock() {
    let runner = MockTmuxRunner::with_panes(vec![FakePane::new("%7", "work", "sh", "bash")]);
    let client = TmuxClient::with_self_pane(runner, None);

    client.set_active_target("%7").await.unwrap();
    client.kill_pane("%7").await.unwrap();

    let status = client.get_active_target().await.unwrap();
    assert_eq!(status.state, TargetLockState::Idle);
}
