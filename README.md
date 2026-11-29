# Tmux Sidecar (`tmux-sidecar`)

[![CI](https://github.com/zjhv4/tmux-sidecar/actions/workflows/ci.yml/badge.svg)](https://github.com/zjhv4/tmux-sidecar/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)
[![Rust 1.88+](https://img.shields.io/badge/rust-1.88%2B-orange.svg)](Cargo.toml)

https://github.com/user-attachments/assets/d7e3a640-6b22-48b6-a3d1-8fe70d10a0bc

**Tmux Sidecar** is a native **Rust** [Model Context Protocol (MCP)](https://modelcontextprotocol.io/) server that turns your local or SSH-attached `tmux` sessions into a reliable AI-native workspace.

Built as a single zero-runtime binary on top of the official Rust MCP SDK (`rmcp`) and `tokio`.

---

## Why Sidecar?

Most remote AI coding setups require installing Node.js, Python, or IDE servers on every host you touch. Tmux Sidecar takes a **Zero Remote Infrastructure** approach:

- **Works over any SSH / bastion / container**: The MCP server runs locally and drives whichever shell is live inside your `tmux` pane — legacy production boxes, jump hosts, Docker containers, or embedded devices.
- **Reliable Command Execution**: Uses split-marker `printf` isolation (`__TS_S_*__` / `__TS_E_*_<code>__`) so terminal command echoes never trigger false positives. Handles multiline scripts, `#` comments, wrapped lines (`capture-pane -J`), `bash`/`zsh`/`sh`/`fish`/`csh`, automatic copy-mode exit, dead-pane detection, and partial output on timeout.
- **Full Interactive Control**: Send literal text (`load-buffer` + `paste-buffer` for safe multiline delivery), raw keystrokes (`C-c`, `Escape`, `:wq`, `Up`), and terminal signals (`SIGINT`, `EOF`, `SIGTSTP`, `SIGQUIT`), plus alternate-screen capture for `vim`/`htop`/`less`.
- **Smart Sentinel Watching**: `wait_for_output` diffs against a live `from_now` baseline so stale scrollback never causes false matches, supports `error_pattern` for fast failure detection, and returns surrounding context; `wait_for_idle` detects when streaming output settles.
- **Context Locking**: Lock the agent to a verified pane (`set_active_target`) with automatic stale-lock detection if the pane closes.

---

## Installation

### From Source (Cargo)

Requires Rust 1.88+ and `tmux`:

```bash
cargo install --git https://github.com/zjhv4/tmux-sidecar.git
```

Or build locally:

```bash
git clone https://github.com/zjhv4/tmux-sidecar.git
cd tmux-sidecar
cargo build --release
# Binary is at ./target/release/tmux-sidecar
```

### Prebuilt Binaries

Download the latest release archive for Linux (`x86_64` / `aarch64`) or macOS (`x86_64` / `aarch64`) from [GitHub Releases](https://github.com/zjhv4/tmux-sidecar/releases) and place `tmux-sidecar` in your `PATH`.

---

## MCP Client Configuration

Add `tmux-sidecar` to your MCP client configuration (Claude Desktop, Cursor, Claude Code, Antigravity, etc.):

```json
{
  "mcpServers": {
    "tmux-sidecar": {
      "command": "tmux-sidecar",
      "args": []
    }
  }
}
```

### CLI Options

`tmux-sidecar` communicates over `stdio` (all logs are written strictly to `stderr`):

| Flag | Env Var | Description |
| :--- | :--- | :--- |
| `-L, --socket <NAME>` | `TMUX_SIDECAR_SOCKET` | Target a specific tmux socket name (`tmux -L <name>`) |
| `-S, --socket-path <PATH>` | `TMUX_SIDECAR_SOCKET_PATH` | Target an explicit tmux socket path (`tmux -S <path>`) |
| `--tmux-bin <PATH>` | `TMUX_SIDECAR_BIN` | Custom `tmux` executable path (default: `tmux`) |
| `--log-level <LEVEL>` | `TMUX_SIDECAR_LOG` | Log filter on stderr (`error`, `warn`, `info`, `debug`, `trace`) |

---

## Available MCP Tools (24)

### Discovery & Context Locking
| Tool | Description |
| :--- | :--- |
| `list_sessions` | List all running tmux sessions, window counts, and attached state. |
| `list_windows` | List windows across all sessions or a specific session. |
| `list_panes` | List panes with ID, target, title, command, cwd, size, active/dead/copy-mode flags, lock state, and optional preview. |
| `set_active_target` | Validate a pane exists & is alive, then lock it as the default target. |
| `get_active_target` | Inspect the locked target and detect if it became stale/closed. |
| `clear_active_target` | Unlock the active target pane. |

### Command Execution & Interactive Input
| Tool | Description |
| :--- | :--- |
| `run_command` | Execute a command or multiline script with exit code, clean ANSI-stripped output, adaptive polling, and partial output on timeout (with optional `interrupt_on_timeout`). |
| `send_text` | Send literal text without marker wrapping (uses `load-buffer` + `paste-buffer` for multiline/long payloads). |
| `send_keys` | Send tmux keystrokes (e.g. `["Escape", ":q!", "Enter"]`, `["Up", "Enter"]`). |
| `send_signal` | Send `SIGINT` (`C-c`), `EOF` (`C-d`), `SIGTSTP` (`C-z`), or `SIGQUIT` (`C-\`). |

### Observation & Waiting
| Tool | Description |
| :--- | :--- |
| `capture_pane` | Capture scrollback (`lines=0` for full history), optional ANSI retention, line unwrapping (`-J`), and alternate screen (`-a`). |
| `wait_for_output` | Wait for a regex `pattern` (plus optional `error_pattern`) with `from_now` baseline diffing and surrounding context lines. |
| `wait_for_idle` | Wait until pane output stops changing for `idle_ms` milliseconds. |
| `clear_pane` | Send `C-l` and optionally clear tmux scrollback history. |

### Session, Window & Pane Lifecycle
| Tool | Description |
| :--- | :--- |
| `create_session` | Create a detached session (optional name, window name, cwd, command, `lock_target`). |
| `kill_session` | Destroy a session. |
| `create_window` | Create a window in a session (optional name, cwd, command, `lock_target`). |
| `rename_window` | Rename a window safely. |
| `kill_window` | Close a window. |
| `split_pane` | Split horizontal (`-h`) or vertical (`-v`) with optional percentage (`1..99`), cwd, command, and `lock_target`. |
| `resize_pane` | Resize a pane (`up`, `down`, `left`, `right`) by N cells. |
| `select_layout` | Apply a preset layout (`even-horizontal`, `even-vertical`, `main-horizontal`, `main-vertical`, `tiled`). |
| `rotate_window` | Rotate panes within a window. |
| `kill_pane` | Kill a pane and auto-clear the active target lock if it was locked. |

---

## Development & Testing

```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

The test suite includes:
- Unit tests for ANSI stripping, carriage-return progress-bar normalization, split-marker wrapping/extraction, and baseline diffing.
- Stateful mock tmux engine tests covering pipe-containing titles, copy-mode exit, timeouts, `error_pattern`, idle detection, and stale locks.
- End-to-end MCP JSON-RPC 2.0 protocol tests over duplex streams.
- Live headless `tmux` integration tests (automatically run on Linux/macOS against an isolated `-L` socket).

## License

MIT
