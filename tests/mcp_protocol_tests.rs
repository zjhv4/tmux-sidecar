use std::time::Duration;

use rmcp::ServiceExt;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use tmux_sidecar::error::SidecarError;
use tmux_sidecar::mcp::TmuxSidecarServer;
use tmux_sidecar::tmux::client::{FIELD_SEP, TmuxClient};
use tmux_sidecar::tmux::runner::{BoxFuture, DynTmuxRunner, TmuxOutput, TmuxRunner};

struct StubRunner;

impl TmuxRunner for StubRunner {
    fn run(
        &self,
        args: Vec<String>,
        _stdin: Option<Vec<u8>>,
        _timeout: Duration,
    ) -> BoxFuture<'_, Result<TmuxOutput, SidecarError>> {
        Box::pin(async move {
            let cmd = args.first().map(String::as_str).unwrap_or("");
            match cmd {
                "list-panes" => {
                    let row = [
                        "%1",
                        "work",
                        "0",
                        "dev",
                        "0",
                        "zsh | host",
                        "zsh",
                        "/tmp",
                        "120",
                        "40",
                        "1",
                        "0",
                        "0",
                        "4242",
                    ]
                    .join(FIELD_SEP);
                    Ok(TmuxOutput {
                        stdout: row,
                        stderr: String::new(),
                        exit_code: Some(0),
                    })
                }
                "show-options" => Ok(TmuxOutput {
                    stdout: String::new(),
                    stderr: "unknown option".to_string(),
                    exit_code: Some(1),
                }),
                "capture-pane" => Ok(TmuxOutput {
                    stdout: "$ echo ready\nready\n".to_string(),
                    stderr: String::new(),
                    exit_code: Some(0),
                }),
                "set-option" => Ok(TmuxOutput {
                    stdout: String::new(),
                    stderr: String::new(),
                    exit_code: Some(0),
                }),
                _ => Ok(TmuxOutput {
                    stdout: String::new(),
                    stderr: String::new(),
                    exit_code: Some(0),
                }),
            }
        })
    }
}

async fn send_rpc(writer: &mut tokio::io::DuplexStream, msg: &Value) {
    let mut line = serde_json::to_string(msg).unwrap();
    line.push('\n');
    writer.write_all(line.as_bytes()).await.unwrap();
    writer.flush().await.unwrap();
}

async fn recv_rpc(reader: &mut BufReader<tokio::io::DuplexStream>) -> Value {
    let mut line = String::new();
    let n = reader.read_line(&mut line).await.unwrap();
    assert!(n > 0, "unexpected EOF from MCP server");
    serde_json::from_str(&line).unwrap()
}

#[tokio::test]
async fn mcp_handshake_lists_all_tools_and_executes_tool_calls() {
    let client = TmuxClient::with_self_pane(DynTmuxRunner::new(StubRunner), None);
    let server = TmuxSidecarServer::from_client(client);

    let (mut client_to_srv, srv_read) = tokio::io::duplex(64 * 1024);
    let (srv_write, client_from_srv) = tokio::io::duplex(64 * 1024);

    let server_task = tokio::spawn(async move {
        let running = server.serve((srv_read, srv_write)).await.unwrap();
        let _ = running.waiting().await;
    });

    let mut reader = BufReader::new(client_from_srv);

    // 1. Initialize handshake
    send_rpc(
        &mut client_to_srv,
        &json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-03-26",
                "capabilities": {},
                "clientInfo": { "name": "test-client", "version": "1.0.0" }
            }
        }),
    )
    .await;

    let init_resp = recv_rpc(&mut reader).await;
    assert_eq!(init_resp["id"], 1);
    assert_eq!(init_resp["result"]["serverInfo"]["name"], "tmux-sidecar");
    assert_eq!(
        init_resp["result"]["serverInfo"]["version"],
        env!("CARGO_PKG_VERSION")
    );
    assert!(init_resp["result"]["capabilities"]["tools"].is_object());

    // 2. Initialized notification
    send_rpc(
        &mut client_to_srv,
        &json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized"
        }),
    )
    .await;

    // 3. List tools -> verify complete tool catalog & schemas
    send_rpc(
        &mut client_to_srv,
        &json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/list"
        }),
    )
    .await;

    let list_resp = recv_rpc(&mut reader).await;
    let tools = list_resp["result"]["tools"].as_array().unwrap();
    let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();

    for expected in [
        "list_sessions",
        "list_windows",
        "list_panes",
        "set_active_target",
        "get_active_target",
        "clear_active_target",
        "run_command",
        "send_text",
        "send_keys",
        "send_signal",
        "capture_pane",
        "wait_for_output",
        "wait_for_idle",
        "clear_pane",
        "create_session",
        "kill_session",
        "create_window",
        "rename_window",
        "kill_window",
        "split_pane",
        "resize_pane",
        "select_layout",
        "rotate_window",
        "kill_pane",
    ] {
        assert!(names.contains(&expected), "missing MCP tool: {expected}");
    }
    for tool in tools {
        let desc = tool["description"].as_str().unwrap_or("");
        assert!(
            !desc.is_empty(),
            "tool {} missing description",
            tool["name"]
        );
    }

    // 4. Call list_panes
    send_rpc(
        &mut client_to_srv,
        &json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {
                "name": "list_panes",
                "arguments": { "preview_lines": 2 }
            }
        }),
    )
    .await;

    let panes_resp = recv_rpc(&mut reader).await;
    assert_eq!(panes_resp["result"]["isError"], false);
    let body = panes_resp["result"]["content"][0]["text"].as_str().unwrap();
    let parsed: Value = serde_json::from_str(body).unwrap();
    assert_eq!(parsed[0]["id"], "%1");
    assert_eq!(parsed[0]["title"], "zsh | host");

    // 5. Call run_command without locked target -> returns structured isError=true (does NOT crash server)
    send_rpc(
        &mut client_to_srv,
        &json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": {
                "name": "run_command",
                "arguments": { "command": "echo hi" }
            }
        }),
    )
    .await;

    let err_resp = recv_rpc(&mut reader).await;
    assert_eq!(err_resp["result"]["isError"], true);
    let err_text = err_resp["result"]["content"][0]["text"].as_str().unwrap();
    assert!(err_text.contains("no active target"));

    drop(client_to_srv);
    drop(reader);
    let _ = server_task.await;
}
