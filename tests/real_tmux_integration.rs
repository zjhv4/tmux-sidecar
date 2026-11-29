use std::process::Command;
use std::time::Duration;

use uuid::Uuid;

use tmux_sidecar::tmux::client::TmuxClient;
use tmux_sidecar::tmux::executor::{ExecOptions, execute_command};
use tmux_sidecar::tmux::models::*;
use tmux_sidecar::tmux::runner::{SystemTmuxRunner, TmuxSocket};
use tmux_sidecar::tmux::waiter::{WaitOptions, wait_for_idle, wait_for_output};

fn has_tmux() -> bool {
    Command::new("tmux")
        .arg("-V")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

struct IsolatedTmuxGuard {
    socket: String,
}

impl Drop for IsolatedTmuxGuard {
    fn drop(&mut self) {
        let _ = Command::new("tmux")
            .args(["-L", &self.socket, "kill-server"])
            .output();
    }
}

/// End-to-end integration test against a real isolated tmux daemon (runs on Linux/macOS CI).
#[tokio::test]
async fn real_tmux_end_to_end_workflow() {
    if !has_tmux() {
        eprintln!("skipping real_tmux_end_to_end_workflow: tmux binary not found in PATH");
        return;
    }

    let socket = format!(
        "tmux-sidecar-it-{}",
        &Uuid::new_v4().simple().to_string()[..8]
    );
    let _guard = IsolatedTmuxGuard {
        socket: socket.clone(),
    };

    let runner = SystemTmuxRunner::new(TmuxSocket::Name(socket));
    let client = TmuxClient::with_self_pane(runner, None);

    // 1. Create isolated session and lock its pane
    let created = client
        .create_session(Some("it"), Some("main"), Some("/tmp"), None, true)
        .await
        .expect("create_session should succeed");
    assert_eq!(created.session_name, "it");
    assert!(created.locked);

    // Give shell a brief moment to initialize prompt
    let _ = wait_for_idle(
        &client,
        Some(&created.pane_id),
        Duration::from_millis(300),
        Duration::from_secs(5),
        10,
    )
    .await;

    // 2. Simple command + exit code 0 + clean output (no echoed marker pollution)
    let r1 = execute_command(
        &client,
        None,
        "printf 'hello-sidecar'",
        ExecOptions::default(),
    )
    .await
    .unwrap();
    assert_eq!(r1.status, ExecutionStatus::Completed);
    assert_eq!(r1.exit_code, Some(0));
    assert_eq!(r1.output, "hello-sidecar");

    // 3. Non-zero exit code
    let r2 = execute_command(
        &client,
        None,
        "echo boom; (exit 42)",
        ExecOptions::default(),
    )
    .await
    .unwrap();
    assert_eq!(r2.status, ExecutionStatus::Completed);
    assert_eq!(r2.exit_code, Some(42));
    assert_eq!(r2.output, "boom");

    // 4. Multiline command with `#` comment + stateful `cd`
    let r3 = execute_command(
        &client,
        None,
        "cd /tmp # switch directory\npwd",
        ExecOptions::default(),
    )
    .await
    .unwrap();
    assert_eq!(r3.status, ExecutionStatus::Completed);
    assert_eq!(r3.exit_code, Some(0));
    assert!(r3.output.ends_with("/tmp"));

    // 5. send_text + wait_for_output (from_now=true ignores prior output)
    client
        .send_text(
            &created.pane_id,
            "(sleep 0.4 && echo 'SENTINEL_OK_99') &",
            true,
            true,
        )
        .await
        .unwrap();

    let wait_res = wait_for_output(
        &client,
        None,
        "SENTINEL_OK_99",
        WaitOptions {
            timeout: Duration::from_secs(5),
            from_now: true,
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(wait_res.status, WaitStatus::Matched);
    assert!(
        wait_res
            .matched_line
            .as_deref()
            .unwrap_or("")
            .contains("SENTINEL_OK_99")
    );

    // 6. Split pane + list_panes + kill_pane
    let split = client
        .split_pane(
            &created.pane_id,
            SplitDirection::Horizontal,
            Some(50),
            None,
            None,
            false,
        )
        .await
        .unwrap();
    let panes = client.list_panes(Some("it"), true, Some(3)).await.unwrap();
    assert_eq!(panes.len(), 2);

    client.kill_pane(&split.pane_id).await.unwrap();
    let panes_after = client.list_panes(Some("it"), true, None).await.unwrap();
    assert_eq!(panes_after.len(), 1);
}
