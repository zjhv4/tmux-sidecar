# Changelog

All notable changes to `tmux-sidecar` are documented in this file.

## [2.0.0] - 2026-11-29

### Added
- Complete native **Rust** rewrite built on `rmcp` and `tokio`, distributed as a single zero-runtime binary.
- **24 typed MCP tools** with complete JSON Schemas and agent-friendly descriptions across discovery, context locking, command execution, interactive input, observation/waiting, and session/window/pane lifecycle management.
- **Split-marker execution engine**: isolates command output and exit codes without echoed command pollution; supports POSIX (`sh`/`bash`/`zsh`), `fish`, and `csh`/`tcsh`, multiline scripts, `#` comments, automatic copy-mode exit, dead-pane detection, adaptive polling, and partial output on timeout.
- **Interactive terminal control**: `send_text` (safe `load-buffer` + `paste-buffer` for multiline/long payloads), `send_keys`, `send_signal` (`SIGINT`, `EOF`, `SIGTSTP`, `SIGQUIT`), and alternate-screen capture (`capture_pane -a`).
- **Enhanced Sentinel waiting**: `wait_for_output` with `from_now` baseline diffing, `error_pattern` early failure detection, and surrounding context; plus `wait_for_idle` quiescence detection.
- **CLI socket options**: `-L/--socket`, `-S/--socket-path`, `--tmux-bin`, and `--log-level` (logging strictly to `stderr`).
- Unit tests, stateful mock engine tests, MCP JSON-RPC 2.0 protocol tests, live headless `tmux` integration tests, and GitHub Actions CI + cross-platform Release workflows.

### Fixed
- Fixed `list_panes` hiding the user's active pane when running outside tmux.
- Fixed pane parsing crashes when titles or paths contain `|`.
- Fixed wrapped lines breaking output/marker parsing by enabling `capture-pane -J`.
- Fixed stale target locks not being detected when a locked pane is closed.
