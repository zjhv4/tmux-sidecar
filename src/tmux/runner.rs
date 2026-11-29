use std::future::Future;
use std::pin::Pin;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use tokio::io::AsyncWriteExt;
use tokio::process::Command;

use crate::error::SidecarError;

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum TmuxSocket {
    #[default]
    Default,
    /// Socket name (`tmux -L <name>`)
    Name(String),
    /// Explicit socket path (`tmux -S <path>`)
    Path(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TmuxOutput {
    pub stdout: String,
    pub stderr: String,
    pub exit_code: Option<i32>,
}

impl TmuxOutput {
    pub fn success(&self) -> bool {
        self.exit_code == Some(0)
    }
}

pub trait TmuxRunner: Send + Sync + 'static {
    fn run(
        &self,
        args: Vec<String>,
        stdin: Option<Vec<u8>>,
        timeout: Duration,
    ) -> BoxFuture<'_, Result<TmuxOutput, SidecarError>>;
}

/// Type-erased runner wrapper so MCP server types stay concrete while remaining
/// fully mockable in tests.
#[derive(Clone)]
pub struct DynTmuxRunner(Arc<dyn TmuxRunner>);

impl DynTmuxRunner {
    pub fn new<R: TmuxRunner>(runner: R) -> Self {
        Self(Arc::new(runner))
    }
}

impl TmuxRunner for DynTmuxRunner {
    fn run(
        &self,
        args: Vec<String>,
        stdin: Option<Vec<u8>>,
        timeout: Duration,
    ) -> BoxFuture<'_, Result<TmuxOutput, SidecarError>> {
        self.0.run(args, stdin, timeout)
    }
}

#[derive(Debug, Clone)]
pub struct SystemTmuxRunner {
    binary: String,
    socket: TmuxSocket,
}

impl SystemTmuxRunner {
    pub fn new(socket: TmuxSocket) -> Self {
        Self {
            binary: "tmux".to_string(),
            socket,
        }
    }

    pub fn with_binary(mut self, binary: impl Into<String>) -> Self {
        self.binary = binary.into();
        self
    }

    fn build_full_args(&self, args: &[String]) -> Vec<String> {
        let mut full = Vec::with_capacity(args.len() + 2);
        match &self.socket {
            TmuxSocket::Default => {}
            TmuxSocket::Name(name) => {
                full.push("-L".to_string());
                full.push(name.clone());
            }
            TmuxSocket::Path(path) => {
                full.push("-S".to_string());
                full.push(path.clone());
            }
        }
        full.extend(args.iter().cloned());
        full
    }
}

impl TmuxRunner for SystemTmuxRunner {
    fn run(
        &self,
        args: Vec<String>,
        stdin_bytes: Option<Vec<u8>>,
        timeout: Duration,
    ) -> BoxFuture<'_, Result<TmuxOutput, SidecarError>> {
        let binary = self.binary.clone();
        let full_args = self.build_full_args(&args);

        Box::pin(async move {
            let mut cmd = Command::new(&binary);
            cmd.args(&full_args)
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .stdin(if stdin_bytes.is_some() {
                    Stdio::piped()
                } else {
                    Stdio::null()
                })
                .kill_on_drop(true);

            let mut child = cmd.spawn().map_err(|err| {
                if err.kind() == std::io::ErrorKind::NotFound {
                    SidecarError::TmuxNotInstalled
                } else {
                    SidecarError::Io(err)
                }
            })?;

            if let Some(bytes) = stdin_bytes
                && let Some(mut child_stdin) = child.stdin.take()
            {
                child_stdin.write_all(&bytes).await?;
                child_stdin.shutdown().await?;
            }

            let output = tokio::time::timeout(timeout, child.wait_with_output())
                .await
                .map_err(|_| SidecarError::SubprocessTimeout {
                    args: full_args.join(" "),
                    timeout_secs: timeout.as_secs(),
                })??;

            Ok(TmuxOutput {
                stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
                stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
                exit_code: output.status.code(),
            })
        })
    }
}
