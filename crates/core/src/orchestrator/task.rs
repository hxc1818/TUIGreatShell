//! Background shell tasks with stable ids and captured logs.

use std::{collections::HashMap, path::Path, process::Stdio, sync::Arc, time::Duration};

use anyhow::{Context, Result};
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    process::Command,
    sync::{mpsc, Mutex},
};

use super::wake::WakeEvent;

/// Maximum characters kept per task log in memory.
const MAX_LOG_CHARS: usize = 200_000;

/// Status of a background task.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum TaskStatus {
    #[default]
    Running,
    Exited {
        code: Option<i32>,
    },
    TimedOut,
    Killed,
}

impl TaskStatus {
    pub fn is_running(&self) -> bool {
        matches!(self, TaskStatus::Running)
    }
}

impl std::fmt::Display for TaskStatus {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TaskStatus::Running => write!(formatter, "running"),
            TaskStatus::Exited { code: Some(code) } => write!(formatter, "exited({code})"),
            TaskStatus::Exited { code: None } => write!(formatter, "exited"),
            TaskStatus::TimedOut => write!(formatter, "timed out"),
            TaskStatus::Killed => write!(formatter, "killed"),
        }
    }
}

/// Shared log and status of one task.
#[derive(Debug, Default)]
struct TaskLog {
    output: String,
    status: TaskStatus,
    killed: bool,
}

impl TaskLog {
    fn append(&mut self, text: &str) {
        self.output.push_str(text);
        if self.output.len() > MAX_LOG_CHARS {
            let excess = self.output.len() - MAX_LOG_CHARS;
            let cut = self
                .output
                .char_indices()
                .find(|(index, _)| *index >= excess)
                .map(|(index, _)| index)
                .unwrap_or(self.output.len());
            self.output.drain(..cut);
        }
    }

    fn tail(&self, lines: usize) -> String {
        let all: Vec<&str> = self.output.lines().collect();
        let start = all.len().saturating_sub(lines);
        all[start..].join("\n")
    }
}

#[derive(Debug)]
struct TaskEntry {
    command: String,
    pid: u32,
    log: Arc<Mutex<TaskLog>>,
}

/// One task's public snapshot.
#[derive(Debug, Clone)]
pub struct TaskSnapshot {
    pub id: String,
    pub command: String,
    pub status: TaskStatus,
    pub output: String,
}

/// Registry of background tasks.
#[derive(Debug)]
pub struct TaskManager {
    next_id: u64,
    tasks: HashMap<String, TaskEntry>,
}

impl Default for TaskManager {
    fn default() -> Self {
        Self::new()
    }
}

impl TaskManager {
    pub fn new() -> Self {
        Self {
            next_id: 1,
            tasks: HashMap::new(),
        }
    }

    /// Start a command in the background and return its id.
    pub fn start(
        &mut self,
        command: &str,
        cwd: &Path,
        timeout: Option<Duration>,
        wake: Option<mpsc::UnboundedSender<WakeEvent>>,
    ) -> Result<String> {
        let id = format!("t{}", self.next_id);
        self.next_id += 1;

        let mut process = shell_command(command);
        process
            .current_dir(cwd)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .stdin(Stdio::null())
            .kill_on_drop(true);
        let mut child = process
            .spawn()
            .with_context(|| format!("spawning task {id}"))?;
        let pid = child.id().context("task has no pid")?;
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let log = Arc::new(Mutex::new(TaskLog::default()));

        tokio::spawn(monitor(
            id.clone(),
            child,
            stdout,
            stderr,
            log.clone(),
            timeout,
            wake,
        ));

        self.tasks.insert(
            id.clone(),
            TaskEntry {
                command: command.to_string(),
                pid,
                log,
            },
        );
        Ok(id)
    }

    /// Snapshot of one task.
    pub async fn log(&self, id: &str, lines: usize) -> Result<TaskSnapshot> {
        let entry = self
            .tasks
            .get(id)
            .ok_or_else(|| anyhow::anyhow!("unknown task `{id}`"))?;
        let log = entry.log.lock().await;
        Ok(TaskSnapshot {
            id: id.to_string(),
            command: entry.command.clone(),
            status: log.status.clone(),
            output: log.tail(lines),
        })
    }

    /// Kill a task's process tree.
    pub async fn kill(&self, id: &str) -> Result<()> {
        let entry = self
            .tasks
            .get(id)
            .ok_or_else(|| anyhow::anyhow!("unknown task `{id}`"))?;
        {
            let mut log = entry.log.lock().await;
            if !log.status.is_running() {
                return Ok(());
            }
            log.killed = true;
        }
        kill_process_tree(entry.pid)
    }

    /// All tasks with their current status.
    pub async fn list(&self) -> Vec<TaskSnapshot> {
        let mut out = Vec::new();
        for (id, entry) in &self.tasks {
            let log = entry.log.lock().await;
            out.push(TaskSnapshot {
                id: id.clone(),
                command: entry.command.clone(),
                status: log.status.clone(),
                output: String::new(),
            });
        }
        out.sort_by_key(|task| task.id.clone());
        out
    }

    /// Number of tasks still running.
    pub async fn running_count(&self) -> usize {
        let mut count = 0;
        for entry in self.tasks.values() {
            if entry.log.lock().await.status.is_running() {
                count += 1;
            }
        }
        count
    }
}

fn shell_command(command: &str) -> Command {
    if cfg!(windows) {
        let mut process = Command::new("powershell");
        process.args(["-NoProfile", "-NonInteractive", "-Command"]);
        process.arg(format!(
            "[Console]::OutputEncoding = [System.Text.Encoding]::UTF8; $OutputEncoding = [System.Text.Encoding]::UTF8; {command}"
        ));
        process
    } else {
        let mut process = Command::new("sh");
        process.args(["-c", command]);
        process
    }
}

async fn monitor(
    id: String,
    mut child: tokio::process::Child,
    stdout: Option<tokio::process::ChildStdout>,
    stderr: Option<tokio::process::ChildStderr>,
    log: Arc<Mutex<TaskLog>>,
    timeout: Option<Duration>,
    wake: Option<mpsc::UnboundedSender<WakeEvent>>,
) {
    if let Some(stdout) = stdout {
        tokio::spawn(read_stream(stdout, log.clone(), false));
    }
    if let Some(stderr) = stderr {
        tokio::spawn(read_stream(stderr, log.clone(), true));
    }

    let (status, timed_out) = match timeout {
        Some(duration) => match tokio::time::timeout(duration, child.wait()).await {
            Ok(result) => (
                TaskStatus::Exited {
                    code: result.ok().and_then(|exit| exit.code()),
                },
                false,
            ),
            Err(_) => {
                let _ = child.start_kill();
                let _ = child.wait().await;
                (TaskStatus::TimedOut, true)
            }
        },
        None => {
            let result = child.wait().await;
            (
                TaskStatus::Exited {
                    code: result.ok().and_then(|exit| exit.code()),
                },
                false,
            )
        }
    };

    let (code, killed) = {
        let mut log = log.lock().await;
        let killed = log.killed;
        let status = if killed { TaskStatus::Killed } else { status };
        log.status = status.clone();
        let code = match status {
            TaskStatus::Exited { code } => code,
            _ => None,
        };
        (code, killed)
    };

    if let Some(wake) = wake {
        let _ = wake.send(WakeEvent::TaskExited {
            id,
            code,
            timed_out,
            killed,
        });
    }
}

async fn read_stream<R>(mut stream: R, log: Arc<Mutex<TaskLog>>, is_stderr: bool)
where
    R: AsyncRead + Unpin,
{
    let mut buffer = [0u8; 8192];
    loop {
        match stream.read(&mut buffer).await {
            Ok(0) => break,
            Ok(bytes) => {
                let text = String::from_utf8_lossy(&buffer[..bytes]);
                let mut log = log.lock().await;
                if is_stderr {
                    log.append("\n[stderr] ");
                }
                log.append(&text);
            }
            Err(_) => break,
        }
    }
}

fn kill_process_tree(pid: u32) -> Result<()> {
    if cfg!(windows) {
        std::process::Command::new("taskkill")
            .args(["/T", "/F", "/PID"])
            .arg(pid.to_string())
            .status()
            .context("running taskkill")?;
    } else {
        let _ = std::process::Command::new("kill")
            .args(["-9"])
            .arg(pid.to_string())
            .status();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn wait_until_done(manager: &TaskManager, id: &str) -> TaskSnapshot {
        for _ in 0..200 {
            let snapshot = manager.log(id, 50).await.expect("log");
            if !snapshot.status.is_running() {
                return snapshot;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("task {id} did not finish in time");
    }

    #[tokio::test]
    async fn captures_output_and_exit() {
        let mut manager = TaskManager::new();
        let cwd = std::env::current_dir().expect("cwd");
        let id = manager
            .start("echo hello-task", &cwd, Some(Duration::from_secs(30)), None)
            .expect("start");
        let snapshot = wait_until_done(&manager, &id).await;
        assert!(
            snapshot.output.contains("hello-task"),
            "output: {}",
            snapshot.output
        );
        assert!(matches!(snapshot.status, TaskStatus::Exited { .. }));
    }

    #[tokio::test]
    async fn kill_stops_a_long_task() {
        let mut manager = TaskManager::new();
        let cwd = std::env::current_dir().expect("cwd");
        let command = if cfg!(windows) {
            "Start-Sleep -Seconds 60"
        } else {
            "sleep 60"
        };
        let id = manager.start(command, &cwd, None, None).expect("start");
        tokio::time::sleep(Duration::from_millis(300)).await;
        manager.kill(&id).await.expect("kill");
        let snapshot = wait_until_done(&manager, &id).await;
        assert!(!snapshot.status.is_running());
    }

    #[tokio::test]
    async fn wake_event_is_sent_on_exit() {
        let mut manager = TaskManager::new();
        let cwd = std::env::current_dir().expect("cwd");
        let (tx, mut rx) = mpsc::unbounded_channel();
        let id = manager
            .start("echo wake", &cwd, Some(Duration::from_secs(30)), Some(tx))
            .expect("start");
        let event = tokio::time::timeout(Duration::from_secs(30), rx.recv())
            .await
            .expect("timeout")
            .expect("event");
        match event {
            WakeEvent::TaskExited { id: woke, .. } => assert_eq!(woke, id),
            other => panic!("unexpected event: {other:?}"),
        }
    }
}
