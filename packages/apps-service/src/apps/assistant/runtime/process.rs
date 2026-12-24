//! Starting, reading from and stopping the DSH child process.
//!
//! Everything here works on one child: its arguments and environment, the
//! newline-delimited JSON-RPC framing of its stdout, the tail of its stderr,
//! and the process group that is killed when it is stopped.

use super::{dispatch_frame, RunningDsh, RuntimeKey, SharedState};
use crate::apps::assistant::{
    config::ResolvedRuntimeConfig,
    protocol::{InitializeCapabilities, InitializeParams},
};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    env,
    ffi::OsString,
    io,
    path::Path,
    process::Stdio,
    sync::{atomic::AtomicU64, Arc},
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, BufReader},
    process::{Child, ChildStderr, ChildStdout, Command},
    sync::Mutex,
};

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(20);
const MAX_STDERR_BYTES: usize = 2048;
/// How long one stdout frame may be before it is dropped instead of buffered.
const MAX_FRAME_BYTES: usize = 8 * 1024 * 1024;

/// The PATH DSH runs with: the directory holding the configured binary first,
/// so the `dsh` it finds is the one the user picked.
fn build_child_path(dsh_bin: &Path) -> Option<OsString> {
    let parent = dsh_bin.parent()?;
    let mut dirs = vec![parent.to_path_buf()];
    if let Some(current) = env::var_os("PATH") {
        dirs.extend(env::split_paths(&current));
    }
    env::join_paths(dirs).ok()
}

/// Make the child die with this process, so a service that is killed cannot
/// leave a DSH turn running unattended.
///
/// Linux only: `PR_SET_PDEATHSIG` has no macOS counterpart, so there DSH is
/// only stopped by this service handling SIGTERM and running
/// `ShutdownRegistry::run` (`supervisor.shutdown`), or by a `stop_session` /
/// idle-reaper terminate. DSH leads its own process group, so a signal sent to
/// this service's group, or to this service alone, does not reach it.
///
/// `PR_SET_PDEATHSIG` fires when the parent *thread* exits, not the parent
/// process. That is the behaviour we want only because apps-service runs one
/// tokio runtime for its whole life and spawns from its worker threads, which
/// live as long as the process.
#[cfg(target_os = "linux")]
fn die_with_parent(command: &mut Command) {
    let parent_pid = std::process::id() as libc::pid_t;
    let signal = libc::SIGKILL as libc::c_ulong;
    // `prctl` is variadic in C; name the type of every argument it takes.
    let unused: libc::c_ulong = 0;
    // SAFETY: the closure runs in the child between fork and exec and calls
    // only async-signal-safe libc functions.
    unsafe {
        command.pre_exec(move || {
            if libc::prctl(libc::PR_SET_PDEATHSIG, signal, unused, unused, unused) != 0 {
                return Err(io::Error::last_os_error());
            }
            // The process that started us may have died before the request
            // above took effect; in that case no signal will ever arrive.
            if libc::getppid() != parent_pid {
                libc::_exit(1);
            }
            Ok(())
        });
    }
}

/// Read DSH's stderr for as long as it runs and keep the last few kilobytes,
/// so a start-up failure can quote what DSH said. Without a reader the child
/// would block once the pipe fills up.
fn spawn_stderr_drain(stderr: Option<ChildStderr>) -> Arc<Mutex<Vec<u8>>> {
    let tail = Arc::new(Mutex::new(Vec::new()));
    let dest = tail.clone();
    tokio::spawn(async move {
        let Some(mut reader) = stderr else {
            return;
        };
        let mut buf = [0u8; 512];
        while let Ok(n) = reader.read(&mut buf).await {
            if n == 0 {
                break;
            }
            let mut guard = dest.lock().await;
            guard.extend_from_slice(&buf[..n]);
            if guard.len() > MAX_STDERR_BYTES {
                let overflow = guard.len() - MAX_STDERR_BYTES;
                guard.drain(..overflow);
            }
        }
    });
    tail
}

/// One frame read from the child's stdout, or a frame too long to keep.
enum Frame {
    Line(String),
    TooLong(usize),
}

/// Read one newline-delimited frame, keeping at most `limit` bytes of it. A
/// longer frame is drained to its newline and reported by length, so a runaway
/// child cannot grow this process's memory.
async fn read_frame(
    reader: &mut BufReader<ChildStdout>,
    limit: usize,
) -> io::Result<Option<Frame>> {
    let mut buf: Vec<u8> = Vec::new();
    let mut dropped = 0usize;
    loop {
        let available = reader.fill_buf().await?;
        if available.is_empty() {
            if dropped > 0 {
                return Ok(Some(Frame::TooLong(dropped)));
            }
            if buf.is_empty() {
                return Ok(None);
            }
            return Ok(Some(Frame::Line(
                String::from_utf8_lossy(&buf).into_owned(),
            )));
        }
        let newline = available.iter().position(|byte| *byte == b'\n');
        let content_len = newline.unwrap_or(available.len());
        if dropped == 0 && buf.len() + content_len <= limit {
            buf.extend_from_slice(&available[..content_len]);
        } else {
            if dropped == 0 {
                dropped = buf.len();
                buf.clear();
            }
            dropped += content_len;
        }
        let consumed = newline.map_or(available.len(), |pos| pos + 1);
        reader.consume(consumed);
        if newline.is_some() {
            if dropped > 0 {
                return Ok(Some(Frame::TooLong(dropped)));
            }
            return Ok(Some(Frame::Line(
                String::from_utf8_lossy(&buf).into_owned(),
            )));
        }
    }
}

/// Kill the child and every process it started. The child leads its own
/// process group, so a signal to that group also reaches the tool shells and
/// MCP servers DSH spawned.
pub(super) async fn kill_process_tree(pid: Option<u32>, child: &mut Child) {
    match pid {
        #[cfg(unix)]
        Some(pid) => {
            // SAFETY: `pid` is this child's process id and, because the child
            // leads its own process group, also that group's id.
            unsafe {
                libc::kill(-(pid as i32), libc::SIGKILL);
            }
        }
        #[cfg(windows)]
        Some(pid) => {
            let _ = Command::new("taskkill")
                .args(["/PID", &pid.to_string(), "/T", "/F"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .await;
        }
        #[cfg(not(any(unix, windows)))]
        Some(_) => {}
        None => {}
    }
    let _ = child.kill().await;
    let _ = child.wait().await;
}

/// Environment variables DSH must not inherit. `APPS_SERVICE_TOKEN` is this
/// service's bearer token: every tool shell and MCP server DSH starts inherits
/// the child's environment, so leaving it in would let a `printenv` in a turn
/// put the token into the model context and the persisted event payload. The
/// `DSH_*` entries are the session context of whatever app launched this
/// service; DSH must run as the SDK profile configured here instead.
const SCRUBBED_ENV: &[&str] = &[
    "APPS_SERVICE_TOKEN",
    "DSH_PROFILE",
    "DSH_PROFILE_DIR",
    "DSH_SESSION_ID",
    "DSH_SHELL",
    "DSH_WEB_URL",
];

/// The command that starts DSH with the configured profile, patch file and
/// working directory. Kept separate from the spawn so a test can inspect the
/// environment the child would inherit.
fn child_command(key: &RuntimeKey, cfg: &ResolvedRuntimeConfig) -> Command {
    let mut command = Command::new(&key.dsh_bin);
    command
        .args(["--profile", "sdk", "--patch"])
        .arg(&cfg.patch_path)
        .current_dir(&cfg.workspace_dir)
        .env("DSH_HOME", &cfg.dsh_home)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    for var in SCRUBBED_ENV {
        command.env_remove(var);
    }
    if let Some(path) = build_child_path(&key.dsh_bin) {
        command.env("PATH", path);
    }
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    // Lead a new process group so that stopping the runtime also stops
    // everything DSH started.
    #[cfg(unix)]
    command.process_group(0);
    #[cfg(target_os = "linux")]
    die_with_parent(&mut command);
    command
}

/// Start DSH, wire up its pipes and complete the `initialize` handshake.
pub(super) async fn spawn_and_initialize(
    key: RuntimeKey,
    cfg: &ResolvedRuntimeConfig,
    shared: Arc<SharedState>,
) -> Result<Arc<RunningDsh>, String> {
    let mut child = child_command(&key, cfg)
        .spawn()
        .map_err(|err| format!("failed to start DSH ({}): {err}", key.dsh_bin.display()))?;
    let pid = child.id();
    let stdin = child
        .stdin
        .take()
        .ok_or_else(|| "DSH process missing stdin".to_string())?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "DSH process missing stdout".to_string())?;
    let stderr_tail = spawn_stderr_drain(child.stderr.take());

    let rt = Arc::new(RunningDsh {
        key: key.clone(),
        stdin: Arc::new(Mutex::new(stdin)),
        child: Mutex::new(child),
        pid,
        pending_rpc: Arc::new(Mutex::new(HashMap::new())),
        next_id: AtomicU64::new(1),
        active_dsh_sessions: Mutex::new(HashSet::new()),
        last_used: Mutex::new(Instant::now()),
        _stderr_tail: stderr_tail,
        reader_task: Mutex::new(None),
    });

    let rt_weak = Arc::downgrade(&rt);
    let shared_for_reader = shared.clone();
    let reader_handle = tokio::spawn(async move {
        let mut reader = BufReader::new(stdout);
        while let Ok(Some(frame)) = read_frame(&mut reader, MAX_FRAME_BYTES).await {
            let frame = match frame {
                Frame::Line(line) => line,
                Frame::TooLong(len) => {
                    eprintln!(
                        "apps-service: DSH wrote a {len}-byte frame, over the {MAX_FRAME_BYTES}-byte limit; it was dropped"
                    );
                    continue;
                }
            };
            let trimmed = frame.trim();
            if trimmed.is_empty() {
                continue;
            }
            let frame = match serde_json::from_str::<Value>(trimmed) {
                Ok(frame) => frame,
                Err(err) => {
                    eprintln!(
                        "apps-service: DSH wrote a {}-byte line that is not JSON: {err}",
                        trimmed.len()
                    );
                    continue;
                }
            };
            let Some(rt_strong) = rt_weak.upgrade() else {
                break;
            };
            dispatch_frame(&rt_strong, &shared_for_reader, frame).await;
        }
        shared_for_reader.close_event_taps().await;
        if let Some(rt_strong) = rt_weak.upgrade() {
            let mut pending = rt_strong.pending_rpc.lock().await;
            for (_, tx) in pending.drain() {
                let _ = tx.send(Err("DSH stdout closed".to_string()));
            }
            let is_current = {
                let mut guard = shared_for_reader.runtime.lock().await;
                if guard
                    .as_ref()
                    .is_some_and(|cur| Arc::ptr_eq(cur, &rt_strong))
                {
                    guard.take();
                    true
                } else {
                    false
                }
            };
            if is_current {
                let stderr = rt_strong.stderr_summary().await;
                let msg = if stderr.is_empty() {
                    "DSH runtime exited unexpectedly".to_string()
                } else {
                    format!("DSH runtime exited unexpectedly: {stderr}")
                };
                shared_for_reader.settle_running_sessions(Some(&msg)).await;
            }
        }
    });
    *rt.reader_task.lock().await = Some(reader_handle);

    let init_params = InitializeParams {
        cwd: cfg.workspace_dir.to_string_lossy().to_string(),
        approval_requests: true,
        provider: key.provider.clone(),
        model: key.model.clone(),
        capabilities: InitializeCapabilities {
            user_questions: true,
        },
    };
    let init_val = serde_json::to_value(init_params).map_err(|err| err.to_string())?;
    if let Err(err) = rt.request("initialize", init_val, HANDSHAKE_TIMEOUT).await {
        let stderr = rt.stderr_summary().await;
        rt.terminate().await;
        return Err(if stderr.is_empty() {
            format!("DSH initialize failed: {err}")
        } else {
            format!("DSH initialize failed: {err} ({stderr})")
        });
    }
    Ok(rt)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[cfg(unix)]
    #[test]
    fn dsh_child_does_not_inherit_the_service_bearer_token() {
        // Make sure the variable would be inherited if the command did not
        // remove it, so the assertion below cannot pass vacuously.
        unsafe {
            env::set_var("APPS_SERVICE_TOKEN", "secret-token-for-this-test");
        }
        let cfg = ResolvedRuntimeConfig {
            dsh_bin: Some(PathBuf::from("/nonexistent/dsh")),
            dsh_home: PathBuf::from("/nonexistent/dsh-home"),
            workspace_dir: PathBuf::from("/nonexistent/workspace"),
            patch_path: PathBuf::from("/nonexistent/patch.yml"),
            provider: "provider".into(),
            model: "model".into(),
            providers: Vec::new(),
        };
        let key = RuntimeKey {
            dsh_bin: PathBuf::from("/nonexistent/dsh"),
            provider: "provider".into(),
            model: "model".into(),
        };
        let command = child_command(&key, &cfg);
        let envs: Vec<(String, Option<String>)> = command
            .as_std()
            .get_envs()
            .map(|(key, value)| {
                (
                    key.to_string_lossy().into_owned(),
                    value.map(|v| v.to_string_lossy().into_owned()),
                )
            })
            .collect();
        let token = envs.iter().find(|(name, _)| name == "APPS_SERVICE_TOKEN");
        // `env_remove` records an explicit unset, which is what the child sees.
        assert_eq!(token, Some(&("APPS_SERVICE_TOKEN".to_string(), None)));
        // Variables that are not secrets keep their inherited value.
        assert!(envs.iter().all(|(name, _)| name != "APPS_SERVICE_DATA_DIR"));
        unsafe {
            env::remove_var("APPS_SERVICE_TOKEN");
        }
    }
}
