Run a shell command in the working directory (PowerShell on Windows, sh elsewhere) and return its exit code, stdout and stderr.

- `command`: the command line to run.
- `cwd`: optional working directory for the command.
- `timeout_secs`: optional timeout (default 120s); the process is killed when it expires.

Commands that need approval are shown to the user first. Long-running work should use the `task` tool once it is available.
