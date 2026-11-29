# Contributing to tmux-sidecar

Thanks for your interest in contributing!

## Development setup

Requirements:
- Rust 1.88+ (`rustup` with `clippy` and `rustfmt`)
- `tmux` (optional for unit/protocol tests, required for end-to-end integration tests)

```bash
git clone https://github.com/zjhv4/tmux-sidecar.git
cd tmux-sidecar
cargo build
```

## Running checks & tests

```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

When `tmux` is available in `PATH` (Linux/macOS), `cargo test` automatically runs the end-to-end integration test suite against an isolated tmux socket (`tmux -L tmux-sidecar-it-*`) without touching your running sessions.

## Submitting changes

1. Fork the repository and create a feature branch.
2. Make your changes with clear, focused commits.
3. Run `cargo fmt`, `cargo clippy`, and `cargo test` before pushing.
4. Open a pull request describing what you changed and why.

## Questions

Open a [Discussion](https://github.com/zjhv4/tmux-sidecar/discussions) or [Issue](https://github.com/zjhv4/tmux-sidecar/issues) before large changes.
