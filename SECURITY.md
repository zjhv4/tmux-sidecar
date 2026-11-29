# Security Policy

## Reporting a Vulnerability

If you discover a security issue in `tmux-sidecar`, please **do not open a public issue**.

Report it privately by opening a security advisory at:

https://github.com/zjhv4/tmux-sidecar/security/advisories/new

We aim to acknowledge reports within 48 hours and will coordinate disclosure once a fix is available.

## Scope

- The `tmux-sidecar` Rust MCP server source code
- Command delivery, escaping, and shell isolation logic
- Bundled configuration examples and CI workflows

Out-of-scope: vulnerabilities in `tmux` itself or in the AI clients that connect to the server.
