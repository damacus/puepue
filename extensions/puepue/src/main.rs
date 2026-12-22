mod launcher;
mod logs;
mod operations;
mod queue;
mod source;
use nix::sys::signal::{Signal, killpg};
use nix::unistd::{Pid, setsid};
use serde::{Deserialize, Serialize};
use std::{
    env,
    fs::TryLockError,
    fs::{self, File},
    os::unix::{
        fs::{DirBuilderExt, OpenOptionsExt},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread::sleep,
    time::{Duration, Instant},
};
use uuid::Uuid;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
fn root() -> PathBuf {
    env::var_os("PUEPUE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(".swamp/puepue"))
}

#[derive(Serialize, Deserialize, PartialEq, Clone, Copy)]
#[serde(rename_all = "lowercase")]
enum State {
    Queued,
    Retrying,
    Blocked,
    #[serde(rename = "timedOut")]
    TimedOut,
    Running,
    Cancelling,
    Succeeded,
    Failed,
    Cancelled,
    Unknown,
}
#[derive(Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Command,
    Medtracker,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Job {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    schedule: Option<queue::Schedule>,
    schema_version: u8,
    job_id: Uuid,
    kind: Kind,
    state: State,
    exit_code: Option<i32>,
    failure: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    log_path: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    log_incomplete: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    log_available: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    recovered_from_launcher: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    callback_state: Option<String>,
}
impl Job {
    fn active(&self) -> bool {
        matches!(
            self.state,
            State::Queued | State::Retrying | State::Running | State::Cancelling
        )
    }
    fn publish(&self, dir: &Path) -> Result<()> {
        let bytes = serde_json::to_vec(self)?;
        if !self.active() {
            atomic_write(dir, "completion", &bytes)?;
        }
        atomic_write(dir, "state", &bytes)
    }
}

fn atomic_write(dir: &Path, name: &str, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    let tmp = dir.join(Uuid::new_v4().to_string());
    let mut file = File::options()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&tmp)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    fs::rename(tmp, dir.join(name))?;
    Ok(())
}
fn directory(id: Uuid) -> PathBuf {
    root().join(id.to_string())
}
fn decode(id: Uuid, bytes: &[u8]) -> Result<Job> {
    let job: Job = serde_json::from_slice(bytes)?;
    if job.job_id != id || job.schema_version != 1 {
        return Err("Invalid job identity".into());
    }
    Ok(job)
}
fn load(id: Uuid) -> Result<Job> {
    let dir = directory(id);
    let state = dir.join("state");
    let receipt = dir.join("completion");
    if receipt.try_exists()? {
        let bytes = fs::read(receipt)?;
        let job = decode(id, &bytes)?;
        if job.active() || job.state == State::Unknown {
            return Err("Invalid completion".into());
        }
        if fs::read(state).ok().as_ref() != Some(&bytes) {
            atomic_write(&dir, "state", &bytes)?;
        }
        return Ok(job);
    }
    decode(id, &fs::read(state)?)
}

const RETENTION: Duration = Duration::from_secs(7 * 86400);
fn expire(dir: &Path, id: Uuid) -> Result<()> {
    let receipt = dir.join("completion");
    let log = dir.join("output.log");
    if !receipt.try_exists()? || !log.try_exists()? {
        return Ok(());
    }
    let meta = receipt.symlink_metadata()?;
    if !meta.is_file() || meta.modified()?.elapsed().unwrap_or_default() < RETENTION {
        return Ok(());
    }
    let job = decode(id, &fs::read(receipt)?)?;
    if job.active() || job.state == State::Unknown || !log.symlink_metadata()?.is_file() {
        return Ok(());
    }
    let lock = File::open(dir.join("owner"))?;
    if lock.try_lock().is_ok() {
        fs::remove_file(log)?;
    }
    Ok(())
}
fn sweep() -> Result<()> {
    for entry in fs::read_dir(root())? {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let Ok(id) = entry.file_name().to_string_lossy().parse::<Uuid>() else {
            continue;
        };
        if expire(&entry.path(), id).is_err() {
            eprintln!("Could not expire log for {id}");
        }
    }
    Ok(())
}
fn snapshot(id: Uuid) -> Result<Job> {
    let mut job = load(id)?;
    if job
        .schedule
        .as_ref()
        .is_some_and(|s| s.opts.callback.is_some())
    {
        job.callback_state = fs::read_to_string(directory(id).join("callback")).ok();
    }
    if matches!(job.state, State::Running | State::Cancelling) {
        let owner = directory(id).join("owner");
        if owner.try_exists()? {
            let lock = File::open(owner)?;
            match lock.try_lock_shared() {
                Err(TryLockError::WouldBlock) => {
                    operations::overlay(&mut job)?;
                    return Ok(job);
                }
                Err(TryLockError::Error(e)) => return Err(e.into()),
                Ok(()) => job = load(id)?,
            }
        }
        if matches!(job.state, State::Running | State::Cancelling) {
            if job.kind == Kind::Medtracker
                && let Some(code) = launcher::recover(&directory(id))
            {
                job.exit_code = Some(code);
                job.recovered_from_launcher = Some(true);
                job.log_incomplete = Some(true);
                job.state = if code == 0 {
                    State::Succeeded
                } else {
                    State::Failed
                };
                job.failure = (code != 0).then(|| format!("Launcher exited with status {code}"));
                if job.schedule.is_some() {
                    queue::finish(&mut job)?;
                } else {
                    atomic_write(&directory(id), "state", &serde_json::to_vec(&job)?)?;
                }
                return Ok(job);
            }
            job.state = State::Unknown;
            job.failure = Some("Supervisor unavailable".into());
        }
    }
    operations::overlay(&mut job)?;
    Ok(job)
}

fn query(action: &str, id: Uuid) -> Result<Job> {
    let mut job = snapshot(id)?;
    let dir = directory(id);
    if action != "cancel" && matches!(job.state, State::Queued | State::Retrying) {
        let _lock = queue::guard()?;
        queue::wake()?;
    }
    let timeout = match action {
        "logs" | "attach" => {
            expire(&dir, id)?;
            let path = dir.join("output.log");
            let available = path.is_file();
            job.log_available = Some(available);
            if available {
                job.log_path = Some(env::current_dir()?.join(path));
            }
            return Ok(job);
        }
        "wait" => Duration::from_secs(30),
        "cancel" if job.active() => {
            if job.kind == Kind::Medtracker {
                return Err("Leave verification under launcher control".into());
            }
            let _gate = queue::guard()?;
            job = snapshot(id)?;
            if job.active() {
                operations::cancel_tree(id)?;
                if matches!(job.state, State::Queued | State::Retrying) {
                    queue::wake()?;
                }
            }
            Duration::from_millis(1500)
        }
        "cancel" | "status" | "result" => return Ok(job),
        _ => return Err("Invalid operation".into()),
    };
    let start = Instant::now();
    while job.active() && start.elapsed() < timeout {
        sleep(Duration::from_millis(100));
        job = snapshot(id)?;
    }
    Ok(job)
}

fn complete_attempt(mut job: Job, start: Instant) -> Result<()> {
    let dir = directory(job.job_id);
    let cancel = dir.join("cancel");
    let m = job.schedule.as_mut().ok_or("Missing schedule")?;
    m.run_ms += start.elapsed().as_millis() as u64;
    if matches!(job.state, State::TimedOut | State::Failed)
        && m.attempt <= m.opts.retries
        && !cancel.exists()
    {
        m.ready_ms = queue::now()
            + 1000 * (m.opts.backoff_seconds.unwrap_or(1) * 2_u64.pow(m.attempt - 1)).min(3600);
        job.state = State::Retrying;
        job.publish(&dir)?;
        let _gate = queue::guard()?;
        queue::wake()?;
        return Ok(());
    }
    queue::finish(&mut job)
}
fn supervise(mut job: Job, cwd: &str, args: &[String]) -> Result<()> {
    let dir = directory(job.job_id);
    let start = Instant::now();
    let m = job.schedule.as_ref().ok_or("Missing schedule")?;
    let timeout = m.opts.timeout_seconds;
    let grace = m.opts.grace_seconds.unwrap_or(5);
    let mut stopping = None;
    let mut timed_out = false;
    let log = File::options()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(dir.join("output.log"))?;
    let mut command = if job.kind == Kind::Medtracker {
        let mut fish = Command::new("fish");
        if let Some(thread) = m.opts.owner.get("threadId") {
            fish.env("CODEX_THREAD_ID", thread);
        }
        fish.args([
            "--no-config",
            "-c",
            "rtk proxy node ~/.local/lib/medtracker-verification/slots.mjs check",
        ]);
        fish
    } else {
        let (program, rest) = args.split_first().ok_or("Missing executable")?;
        // Some execution layers report ENOENT as a child exit of 127.
        // Preserve the distinction from a real command that returns 127.
        if !Path::new(program).is_file() || !Path::new(cwd).is_dir() {
            job.state = State::Failed;
            job.failure = Some("Could not start executable".into());
            return complete_attempt(job, start);
        }
        let mut cmd = Command::new(program);
        cmd.args(rest);
        cmd
    };
    let (reader, writer) = std::io::pipe()?;
    // A separate reader keeps the launcher's pipe open if the supervisor exits.
    let mut filter = Command::new(env::current_exe()?)
        .arg("filter")
        .stdin(reader)
        .stdout(log)
        .spawn()?;
    let Ok(mut child) = command
        .env_remove("PUEPUE_HOME")
        .current_dir(cwd)
        .process_group(0)
        .stdout(writer.try_clone()?)
        .stderr(writer)
        .spawn()
    else {
        job.state = State::Failed;
        job.failure = Some("Could not start executable".into());
        drop(command);
        let _ = filter.wait();
        return complete_attempt(job, start);
    };
    drop(command);
    let _ = atomic_write(&dir, "group", child.id().to_string().as_bytes());
    let mut heartbeat = Instant::now();
    let cancel = dir.join("cancel");
    loop {
        if heartbeat.elapsed() >= Duration::from_secs(5) {
            let _ = File::open(dir.join("owner"))
                .and_then(|f| f.set_modified(std::time::SystemTime::now()));
            heartbeat = Instant::now();
        }
        if let Some(status) = child.try_wait()? {
            let deadline = Instant::now() + Duration::from_secs(2);
            job.log_incomplete = Some(loop {
                if let Some(result) = filter.try_wait()? {
                    break !result.success();
                }
                if Instant::now() >= deadline {
                    break true;
                }
                sleep(Duration::from_millis(10));
            });
            job.exit_code = status.code();
            job.state = if timed_out {
                job.failure = Some(format!("Timed out after {timeout}s"));
                State::TimedOut
            } else if job.state == State::Cancelling {
                State::Cancelled
            } else if status.success() {
                State::Succeeded
            } else {
                job.failure = Some(match status.code() {
                    Some(126) => "Executable could not be invoked (126)".into(),
                    Some(127) => "Command not found (127)".into(),
                    Some(code) => format!(
                        "Exited with status {code} after {} attempt(s)",
                        job.schedule.as_ref().map_or(1, |m| m.attempt)
                    ),
                    None => format!("Stopped by {status}"),
                });
                State::Failed
            };
            return complete_attempt(job, start);
        }
        // Only this supervisor can signal the group. An unreaped child retains its PID.
        if let Some(t) = stopping
            && Instant::now() >= t
        {
            killpg(Pid::from_raw(child.id().try_into()?), Signal::SIGKILL)?;
            stopping = None;
        }
        if job.kind == Kind::Command
            && job.state == State::Running
            && (cancel.exists() || (timeout > 0 && start.elapsed().as_secs() >= timeout))
        {
            timed_out = !cancel.exists();
            stopping = Some(Instant::now() + Duration::from_secs(grace));
            killpg(Pid::from_raw(child.id().try_into()?), Signal::SIGTERM)?;
            job.state = State::Cancelling;
            job.publish(&dir)?;
        }
        sleep(Duration::from_millis(50));
    }
}

fn follow(id: Uuid) -> Result<()> {
    use std::io::{Seek, SeekFrom, Write};
    let mut offset = 0;
    let mut attempt = 0;
    loop {
        let j = snapshot(id)?;
        if let Some(m) = &j.schedule
            && m.attempt != attempt
        {
            attempt = m.attempt;
            offset = 0
        }
        if let Ok(mut log) = File::open(directory(id).join("output.log")) {
            log.seek(SeekFrom::Start(offset))?;
            let mut out = std::io::stdout().lock();
            offset += std::io::copy(&mut log, &mut out)?;
            out.flush()?;
        }
        if !j.active() {
            return Ok(());
        }
        sleep(Duration::from_millis(150))
    }
}
fn main() -> Result<()> {
    if env::var_os("PUEPUE_HOME").is_some() {
        operations::validate_home()?;
    }
    let args: Vec<_> = env::args().skip(1).collect();
    if operations::handle(&args)? {
        return Ok(());
    }
    let job = match args.as_slice() {
        [op] if op == "filter" => {
            let out = std::io::stdout();
            if logs::capture(std::io::stdin().lock(), out.lock(), logs::LIMIT)? {
                std::process::exit(2);
            }
            return Ok(());
        }
        [op, key] if op == "callback" => return queue::callback(key.parse()?),
        [op] if op == "drain" => return queue::drain(),
        [op, key, attempt] if op == "supervise" => {
            return queue::start(key.parse()?, attempt.parse()?);
        }
        [op, key] if op == "follow" => return follow(key.parse()?),
        [op, params]
            if matches!(
                op.as_str(),
                "pause" | "resume" | "configure" | "list" | "events" | "metrics"
            ) =>
        {
            println!("{}", queue::manage(op, serde_json::from_str(params)?)?);
            return Ok(());
        }
        [op, params, cwd, argv @ ..] if op == "submit" || op == "check" => {
            let mut request = vec![op.clone(), cwd.clone()];
            request.extend_from_slice(argv);
            queue::enqueue(&request, serde_json::from_str(params)?)?
        }
        [op, key] => query(op, key.parse()?)?,
        _ => return Err("Invalid arguments".into()),
    };
    println!("{}", serde_json::to_string(&job)?);
    Ok(())
}
