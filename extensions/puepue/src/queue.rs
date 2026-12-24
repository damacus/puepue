use super::*;
use crate::source::{self, Source};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    time::{SystemTime, UNIX_EPOCH},
};
pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

#[derive(Default, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Options {
    pub queue: String,
    pub cpu: u64,
    pub memory_mib: u64,
    pub allow_replay: bool,

    pub group: String,
    pub owner: BTreeMap<String, String>,
    pub labels: BTreeMap<String, String>,
    pub priority: i32,
    pub depends_on: Vec<Uuid>,
    pub timeout_seconds: u64,
    pub grace_seconds: Option<u64>,
    pub retries: u32,
    pub backoff_seconds: Option<u64>,
    pub callback: Option<String>,
    pub idempotency_key: Option<String>,
    pub deduplicate: Option<bool>,
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Schedule {
    #[serde(flatten)]
    pub opts: Options,
    pub source: Source,
    #[serde(default)]
    pub checkout: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    runner: Option<PathBuf>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution_source: Option<Source>,
    pub submitted_ms: u64,
    #[serde(default)]
    pub session_state: Option<String>,
    #[serde(default)]
    pub heartbeat_age_seconds: Option<u64>,
    pub sequence: u64,
    pub started_ms: Option<u64>,
    pub finished_ms: Option<u64>,
    pub attempt: u32,
    pub ready_ms: u64,
    pub signature: String,
    pub run_ms: u64,
}
#[derive(Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Policy {
    queue: String,
    paused: bool,
    cpu: Option<u64>,
    memory_mib: Option<u64>,
    per_agent: Option<usize>,
    age_seconds: Option<u64>,
    concurrency: Option<usize>,
    min_free_mib: Option<u64>,
    min_memory_percent: Option<u64>,
    max_load: Option<f64>,
}
#[derive(Serialize, Deserialize)]
struct Request {
    cwd: String,
    argv: Vec<String>,
    env: BTreeMap<String, String>,
}
pub(crate) fn valid(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.as_bytes()[0].is_ascii_alphanumeric()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b))
}
fn lock(name: &str) -> Result<File> {
    fs::DirBuilder::new()
        .mode(0o700)
        .recursive(true)
        .create(root())?;
    Ok(File::options()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(root().join(name))?)
}
pub fn guard() -> Result<File> {
    let f = lock("queue.lock")?;
    f.lock()?;
    Ok(f)
}
fn policy(name: &str) -> Result<Policy> {
    if !valid(name) {
        return Err("Invalid queue name".into());
    }
    let path = root().join(format!("policy-{name}"));
    if path.try_exists()? {
        return Ok(serde_json::from_slice(&fs::read(path)?)?);
    }
    Ok(Policy {
        queue: name.into(),
        ..Policy::default()
    })
}
pub(crate) fn jobs() -> Result<Vec<Job>> {
    let mut result = Vec::new();
    for e in fs::read_dir(root())? {
        let e = e?;
        if e.file_type()?.is_dir()
            && let Ok(id) = e.file_name().to_string_lossy().parse::<Uuid>()
        {
            if let Ok(j) = snapshot(id) {
                result.push(j)
            } else if e.path().join("request").exists() {
                eprintln!("Skipping unreadable scheduled job {id}");
            }
        }
    }
    Ok(result)
}
fn detached(schedule: Option<&Schedule>) -> Result<Command> {
    // The dispatcher may outlive its own checkout. Launch each job from
    // the runner that submitted it, including its completion callback.
    let executable = match schedule.and_then(|m| m.runner.as_ref()) {
        Some(path) => path.clone(),
        None => env::current_exe()?,
    };
    let mut c = Command::new(executable);
    c.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    Ok(c)
}
pub fn wake() -> Result<()> {
    let marker = lock("worker.lock")?;
    if marker.try_lock().is_ok() {
        drop(marker);
        detached(None)?.arg("drain").spawn()?;
    }
    Ok(())
}
// The original digest used serde field order and omitted environment and
// checkout. Only consult it for an explicit key on a pre-upgrade record.
fn legacy_key_matches(
    m: &Schedule,
    args: &[String],
    opts: &Options,
    source: &Source,
) -> Result<bool> {
    if !m.checkout.as_os_str().is_empty()
        || m.runner.is_some()
        || opts.cpu != 0
        || opts.memory_mib != 0
        || opts.allow_replay
        || opts.owner.get("parentJobId") != m.opts.owner.get("parentJobId")
    {
        return Ok(false);
    }
    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    struct LegacyOptions<'a> {
        queue: &'a str,
        group: &'a str,
        owner: BTreeMap<String, String>,
        labels: BTreeMap<String, String>,
        priority: i32,
        depends_on: &'a [Uuid],
        timeout_seconds: u64,
        grace_seconds: Option<u64>,
        retries: u32,
        backoff_seconds: Option<u64>,
        callback: Option<&'a str>,
        idempotency_key: Option<&'a str>,
        deduplicate: Option<bool>,
    }
    let legacy = LegacyOptions {
        queue: &opts.queue,
        group: &opts.group,
        owner: BTreeMap::new(),
        labels: BTreeMap::new(),
        priority: opts.priority,
        depends_on: &opts.depends_on,
        timeout_seconds: opts.timeout_seconds,
        grace_seconds: opts.grace_seconds,
        retries: opts.retries,
        backoff_seconds: opts.backoff_seconds,
        callback: opts.callback.as_deref(),
        idempotency_key: None,
        deduplicate: None,
    };
    let mut original = source.clone();
    if original.commit.is_none() {
        original.fingerprint = None;
    }
    Ok(source::digest(&serde_json::to_vec(&(args, legacy, original))?) == m.signature)
}

pub fn enqueue(args: &[String], mut opts: Options) -> Result<Job> {
    let check = args[0] == "check";
    if !Path::new(&args[1]).is_absolute()
        || (!check && !args.get(2).is_some_and(|p| Path::new(p).is_absolute()))
    {
        return Err("Absolute paths required".into());
    }
    if opts.queue.is_empty() {
        opts.queue = "default".into()
    }
    if check {
        opts.queue = "medtracker".into();
        opts.timeout_seconds = 0;
        opts.retries = 0;
        opts.depends_on.clear()
    }
    if !valid(&opts.queue)
        || (!check && opts.queue == "medtracker")
        || opts.callback.as_deref().is_some_and(|s| !valid(s))
        || opts.retries > 10
        || opts.timeout_seconds > 604800
        || opts.grace_seconds.unwrap_or(5) > 300
        || opts.backoff_seconds.unwrap_or(1) > 3600
    {
        return Err("Invalid scheduling parameters".into());
    }
    if opts.cpu > 1000000 || opts.memory_mib > 1000000000 {
        return Err("Invalid reservations".into());
    }
    let source = source::identify(&args[1]);
    let _guard = guard()?;
    operations::inherit(&mut opts)?;
    let mut identity = opts.clone();
    identity.owner.clear();
    identity.labels.clear();
    identity.idempotency_key = None;
    identity.deduplicate = None;
    let req = Request {
        cwd: args[1].clone(),
        argv: args[2..].to_vec(),
        env: ["PATH", "HOME", "USER", "LANG", "TMPDIR"]
            .into_iter()
            .filter_map(|k| env::var(k).ok().map(|v| (k.into(), v)))
            .collect(),
    };
    if let Some(parent) = opts.owner.get("parentJobId") {
        identity.owner.insert("parentJobId".into(), parent.clone());
    }
    let signature = source::digest(&serde_json::to_vec(&(
        args,
        &identity,
        &source,
        &req.env,
        env::current_dir()?,
    ))?);
    sweep()?;
    let all = jobs()?;
    for j in &all {
        let Some(m) = &j.schedule else { continue };
        let same_key = opts.idempotency_key.is_some()
            && m.opts.queue == opts.queue
            && m.opts.idempotency_key == opts.idempotency_key;
        if same_key && signature != m.signature && !legacy_key_matches(m, args, &opts, &source)? {
            return Err("Idempotency key already has a different request".into());
        }
        if same_key
            || ((j.active() || j.state == State::Unknown)
                && opts.deduplicate != Some(false)
                && signature == m.signature
                && opts.idempotency_key.is_none())
        {
            wake()?;
            return snapshot(j.job_id);
        }
    }
    for id in &opts.depends_on {
        if !all.iter().any(|j| j.job_id == *id) {
            return Err("Unknown dependency".into());
        }
    }
    let id = Uuid::new_v4();
    // Only UUID directories are visible to the dispatcher. Publish both files together.
    let dir = root().join(format!(".submitting-{id}"));
    fs::DirBuilder::new().mode(0o700).create(&dir)?;

    let sequence = all
        .iter()
        .filter_map(|j| j.schedule.as_ref().map(|s| s.sequence))
        .max()
        .unwrap_or(0)
        + 1;
    let job = Job {
        schema_version: 1,
        job_id: id,
        kind: if check {
            Kind::Medtracker
        } else {
            Kind::Command
        },
        state: State::Queued,
        exit_code: None,
        failure: None,
        log_path: None,
        log_incomplete: None,
        log_available: None,
        recovered_from_launcher: None,
        callback_state: None,
        schedule: Some(Schedule {
            opts,
            source,
            checkout: env::current_dir()?,
            runner: Some(env::current_exe()?),
            execution_source: None,
            sequence,
            session_state: None,
            heartbeat_age_seconds: None,
            signature,
            attempt: 0,
            ready_ms: 0,
            submitted_ms: now(),
            started_ms: None,
            finished_ms: None,
            run_ms: 0,
        }),
    };
    atomic_write(&dir, "request", &serde_json::to_vec(&req)?)?;
    if job.schedule.as_ref().is_some_and(|m| m.opts.allow_replay) && !check {
        atomic_write(&dir, "replay", &serde_json::to_vec(&(&req.cwd, &req.argv))?)?;
    }
    job.publish(&dir)?;
    fs::rename(&dir, directory(id))?;
    wake()?;
    drop(_guard);
    for _ in 0..if check { 100 } else { 10 } {
        sleep(Duration::from_millis(10));
        let j = snapshot(id)?;
        if j.state != State::Queued {
            return Ok(j);
        }
    }
    snapshot(id)
}
fn read_number(program: &str, args: &[&str], index: usize) -> Option<f64> {
    let out = Command::new(program).args(args).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8(out.stdout).ok()?;
    let line = text.lines().last()?;
    let word = if index == usize::MAX {
        line.split_whitespace().last()?
    } else {
        line.split_whitespace().nth(index)?
    };
    word.trim_end_matches('%').parse().ok()
}
#[cfg(target_os = "linux")]
fn capacity(p: &Policy, cwd: &str) -> bool {
    let load = fs::read_to_string("/proc/loadavg")
        .ok()
        .and_then(|s| s.split_whitespace().next()?.parse::<f64>().ok());
    let mem = fs::read_to_string("/proc/meminfo").unwrap_or_default();
    let kb = |k: &str| {
        mem.lines()
            .find(|l| l.starts_with(k))?
            .split_whitespace()
            .nth(1)?
            .parse::<u64>()
            .ok()
    };
    p.max_load.is_none_or(|n| load.is_some_and(|v| v <= n))
        && p.min_memory_percent.is_none_or(|n| {
            kb("MemAvailable:")
                .zip(kb("MemTotal:"))
                .is_some_and(|(a, t)| a * 100 >= n * t)
        })
        && p.min_free_mib.is_none_or(|n| {
            read_number("/bin/df", &["-Pk", cwd], 3).is_some_and(|v| v >= n as f64 * 1024.)
        })
}
#[cfg(not(target_os = "linux"))]
fn capacity(p: &Policy, cwd: &str) -> bool {
    p.max_load.is_none_or(|v| {
        read_number("/usr/sbin/sysctl", &["-n", "vm.loadavg"], 1).is_some_and(|n| n <= v)
    }) && p.min_memory_percent.is_none_or(|v| {
        read_number("/usr/bin/memory_pressure", &["-Q"], usize::MAX).is_some_and(|n| n >= v as f64)
    }) && p.min_free_mib.is_none_or(|v| {
        read_number("/bin/df", &["-Pk", cwd], 3).is_some_and(|n| n >= v as f64 * 1024.)
    })
}
fn pending(j: &Job) -> bool {
    matches!(j.state, State::Queued | State::Retrying)
}
fn terminal(j: &mut Job, state: State, reason: &str) -> Result<()> {
    j.state = state;
    j.failure = Some(reason.into());
    finish(j)
}
pub fn finish(job: &mut Job) -> Result<()> {
    let dir = directory(job.job_id);
    if let Some(m) = job.schedule.as_mut() {
        m.finished_ms = Some(now())
    }
    job.publish(&dir)?;
    let _ = fs::remove_file(dir.join("request"));
    // The completion receipt doubles as the persistent local event.
    if job
        .schedule
        .as_ref()
        .is_some_and(|m| m.opts.callback.is_some())
    {
        let claim = File::options()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(dir.join("callback-claimed"));
        match claim {
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => return Ok(()),
            Err(e) => return Err(e.into()),
        }
        atomic_write(&dir, "callback", b"pending")?;
        if detached(job.schedule.as_ref())?
            .current_dir(checkout(
                job.schedule.as_ref().ok_or("Missing callback checkout")?,
            ))
            .arg("callback")
            .arg(job.job_id.to_string())
            .spawn()
            .is_err()
        {
            atomic_write(&dir, "callback", b"failed")?;
        }
    }
    Ok(())
}

pub fn callback(id: Uuid) -> Result<()> {
    setsid()?;
    let dir = directory(id);
    let j = load(id)?;
    let name = j
        .schedule
        .as_ref()
        .and_then(|m| m.opts.callback.as_deref())
        .ok_or("Missing callback")?;
    if !valid(name) || j.active() {
        return Err("Invalid callback".into());
    }
    File::options()
        .create_new(true)
        .write(true)
        .open(dir.join("callback-started"))?;
    let result = Command::new("swamp")
        .args([
            "workflow",
            "run",
            name,
            "--no-telemetry",
            "--input",
            &format!("jobId={id}"),
            "--input",
            &format!(
                "state={}",
                serde_json::to_value(j.state)?.as_str().ok_or("state")?
            ),
        ])
        .status();
    atomic_write(
        &dir,
        "callback",
        if result.is_ok_and(|r| r.success()) {
            b"succeeded"
        } else {
            b"failed"
        },
    )
}
fn still_running(id: Uuid) -> bool {
    let Ok(s) = fs::read_to_string(directory(id).join("group")) else {
        return false;
    };
    let Ok(pid) = s.parse::<i32>() else {
        return true;
    };
    pid > 1 && killpg(Pid::from_raw(pid), None) != Err(nix::errno::Errno::ESRCH)
}
fn checkout(m: &Schedule) -> &Path {
    if m.checkout.is_absolute() {
        &m.checkout
    } else {
        Path::new(".")
    }
}
#[derive(Default)]
struct Usage {
    count: usize,
    cpu: u64,
    memory: u64,
    agents: BTreeMap<String, usize>,
}
fn agent(m: &Schedule) -> String {
    let owner = &m.opts.owner;
    ["agentId", "threadId", "sessionId"]
        .iter()
        .find_map(|k| owner.get(*k))
        .cloned()
        .unwrap_or_default()
}
impl Usage {
    fn add(&mut self, m: &Schedule) {
        self.count += 1;
        self.cpu += m.opts.cpu.max(1);
        self.memory += m.opts.memory_mib;
        *self.agents.entry(agent(m)).or_default() += 1;
    }
    fn hold(&self, p: &Policy, m: &Schedule) -> Option<&'static str> {
        if self.count >= p.concurrency.unwrap_or(1) {
            return Some("concurrency");
        }
        if p.per_agent
            .is_some_and(|n| self.agents.get(&agent(m)).copied().unwrap_or(0) >= n)
        {
            return Some("agent quota");
        }
        if p.cpu.is_some_and(|n| self.cpu + m.opts.cpu.max(1) > n) {
            return Some("CPU reservation");
        }
        if p.memory_mib
            .is_some_and(|n| self.memory + m.opts.memory_mib > n)
        {
            return Some("memory reservation");
        }
        None
    }
}
fn priority(s: &Schedule, p: &Policy, time: u64) -> i64 {
    let seconds = p.age_seconds.unwrap_or(60);
    let boost = (time.saturating_sub(s.submitted_ms) / 1000)
        .checked_div(seconds)
        .unwrap_or(0);
    i64::from(s.opts.priority) + boost as i64
}
fn occupies(j: &Job) -> bool {
    matches!(j.state, State::Running | State::Cancelling)
        || (j.state == State::Unknown && still_running(j.job_id))
}
pub fn explain(id: Uuid) -> Result<Value> {
    let _gate = guard()?;
    let job = snapshot(id)?;
    let m = job.schedule.as_ref().ok_or("Missing schedule")?;
    let p = policy(&m.opts.queue)?;
    let all = jobs()?;
    let time = now();
    let mut usage = Usage::default();
    let (mut ahead, mut samples, mut runtime) = (0_u64, 0_u64, 0_u64);
    let rank = |m: &Schedule| (std::cmp::Reverse(priority(m, &p, time)), m.sequence);
    for j in &all {
        let Some(s) = &j.schedule else { continue };
        if s.opts.queue != m.opts.queue {
            continue;
        }
        if occupies(j) {
            usage.add(s)
        }
        if pending(j) && rank(s) < rank(m) {
            ahead += 1
        }
        if s.finished_ms.is_some() && s.run_ms > 0 {
            runtime += s.run_ms;
            samples += 1
        }
    }
    let mut reasons = Vec::new();
    if pending(&job) {
        if p.paused {
            reasons.push("paused")
        }
        if time < m.ready_ms {
            reasons.push("backoff")
        }
        if m.opts.depends_on.iter().any(|dep| {
            !all.iter()
                .any(|j| j.job_id == *dep && j.state == State::Succeeded)
        }) {
            reasons.push("dependency")
        }
        if job.kind != Kind::Medtracker {
            if let Some(reason) = usage.hold(&p, m) {
                reasons.push(reason)
            }
            if let Ok(bytes) = fs::read(directory(id).join("request")) {
                let req: Request = serde_json::from_slice(&bytes)?;
                if !capacity(&p, &req.cwd) {
                    reasons.push("host resources")
                }
            }
        }
    }
    let eta = if pending(&job)
        && samples > 0
        && reasons
            .iter()
            .all(|s| matches!(*s, "concurrency" | "backoff"))
    {
        Some(m.ready_ms.max(
            time + (usage.count as u64 + ahead) / p.concurrency.unwrap_or(1).max(1) as u64
                * (runtime / samples),
        ))
    } else {
        None
    };
    Ok(
        json!({"decision":{"state":job.state,"ahead":ahead,"reasons":reasons,"effectivePriority":priority(m,&p,time),"estimatedStartMs":eta,"samples":samples}}),
    )
}
fn step() -> Result<bool> {
    let mut all = jobs()?;
    // An unowned launcher can still publish a validated result.
    let recovering: std::collections::BTreeSet<_> = all
        .iter()
        .filter(|j| j.kind == Kind::Medtracker && j.state == State::Unknown)
        .map(|j| j.job_id)
        .collect();
    let states: BTreeMap<_, _> = all.iter().map(|j| (j.job_id, j.state)).collect();
    let mut used = BTreeMap::<String, Usage>::new();
    for j in &all {
        if let Some(m) = &j.schedule
            && occupies(j)
        {
            used.entry(m.opts.queue.clone()).or_default().add(m);
        }
    }
    all.retain(|j| pending(j) && j.schedule.is_some());
    let mut policies = BTreeMap::new();
    for j in &all {
        if let Some(m) = &j.schedule {
            policies.insert(m.opts.queue.clone(), policy(&m.opts.queue)?);
        }
    }
    let time = now();
    all.sort_by_key(|j| {
        j.schedule.as_ref().map(|s| {
            (
                std::cmp::Reverse(priority(s, &policies[&s.opts.queue], time)),
                s.sequence,
            )
        })
    });
    let mut watch = false;
    for mut j in all {
        let Some(m) = &j.schedule else { continue };
        let dir = directory(j.job_id);
        if dir.join("cancel").exists() {
            terminal(&mut j, State::Cancelled, "Cancelled before start")?;
            continue;
        }
        let p = policy(&m.opts.queue)?;
        if p.paused {
            continue;
        }
        let deps = &m.opts.depends_on;
        if deps.iter().any(|k| {
            !recovering.contains(k)
                && matches!(
                    states.get(k),
                    None | Some(
                        State::Failed
                            | State::Cancelled
                            | State::TimedOut
                            | State::Blocked
                            | State::Unknown
                    )
                )
        }) {
            terminal(&mut j, State::Blocked, "Dependency did not succeed")?;
            watch = true;
            continue;
        }
        watch = true;
        if m.ready_ms > now()
            || deps
                .iter()
                .any(|k| states.get(k) != Some(&State::Succeeded))
        {
            continue;
        }
        if !checkout(m).is_dir() {
            terminal(&mut j, State::Failed, "Submitting checkout unavailable")?;
            continue;
        }
        let count = used.entry(m.opts.queue.clone()).or_default();
        let Some(req) = fs::read(dir.join("request"))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Request>(&bytes).ok())
        else {
            terminal(&mut j, State::Failed, "Missing or invalid queued request")?;
            continue;
        };
        if j.kind == Kind::Command && (count.hold(&p, m).is_some() || !capacity(&p, &req.cwd)) {
            continue;
        }
        let attempt = m.attempt;
        let mut worker = detached(Some(m))?;
        worker
            .env_clear()
            .envs(req.env)
            .envs(env::var("PUEPUE_HOME").map(|v| ("PUEPUE_HOME", v)))
            .current_dir(checkout(m))
            .arg("supervise")
            .arg(j.job_id.to_string())
            .arg(attempt.to_string());
        let Ok(mut child) = worker.spawn() else {
            terminal(&mut j, State::Failed, "Supervisor or checkout unavailable")?;
            continue;
        };
        count.add(m);
        for _ in 0..200 {
            if !pending(&load(j.job_id)?) || child.try_wait()?.is_some() {
                break;
            }
            sleep(Duration::from_millis(5));
        }
    }
    Ok(watch)
}

pub fn drain() -> Result<()> {
    setsid()?;
    let worker = lock("worker.lock")?;
    if worker.try_lock().is_err() {
        return Ok(());
    }
    loop {
        // Reap finished supervisors while a queue remains busy.
        use nix::sys::wait::{WaitPidFlag, WaitStatus, waitpid};
        while let Ok(status) = waitpid(None, Some(WaitPidFlag::WNOHANG)) {
            if matches!(status, WaitStatus::StillAlive) {
                break;
            }
        }
        let gate = guard()?;
        if !step()? {
            drop(worker);
            drop(gate);
            return Ok(());
        }
        drop(gate);
        sleep(Duration::from_millis(200));
    }
}

pub fn start(id: Uuid, attempt: u32) -> Result<()> {
    setsid()?;
    let dir = directory(id);
    let owner = File::options()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(dir.join("owner"))?;
    owner.try_lock()?;
    let mut job = load(id)?;
    if !pending(&job) || job.schedule.as_ref().is_none_or(|m| m.attempt != attempt) {
        return Ok(());
    }
    let req: Request = serde_json::from_slice(&fs::read(dir.join("request"))?)?;
    if let Some(m) = job.schedule.as_mut() {
        m.attempt += 1;
        m.started_ms = Some(now());
    }
    // Replace the inode before publishing the new attempt. An earlier filter may still be draining.
    atomic_write(&dir, "output.log", b"")?;
    job.state = State::Running;

    job.failure = None;
    job.exit_code = None;
    job.publish(&dir)?;
    if job
        .schedule
        .as_ref()
        .is_some_and(|m| m.attempt > m.opts.retries)
    {
        let _ = fs::remove_file(dir.join("request"));
    }
    if dir.join("cancel").exists() {
        return terminal(&mut job, State::Cancelled, "Cancelled before start");
    }
    if let Some(m) = job.schedule.as_mut()
        && (m.source.commit.is_some() || m.source.fingerprint.is_some())
    {
        let actual = source::identify(&req.cwd);
        m.execution_source = (actual != m.source).then_some(actual);
        if m.execution_source.is_some() {
            job.publish(&dir)?;
        }
    }
    supervise(job, &req.cwd, &req.argv)
}

pub fn manage(op: &str, v: Value) -> Result<Value> {
    let _gate = guard()?;
    let name = v["queue"].as_str().unwrap_or("default");
    if matches!(op, "configure" | "pause" | "resume") {
        if name == "medtracker" {
            return Err("MedTracker is managed by its launcher".into());
        }
        let mut p = policy(name)?;
        match op {
            "pause" => p.paused = true,
            "resume" => p.paused = false,
            _ => {
                let paused = p.paused;
                p = serde_json::from_value(v.clone())?;
                p.queue = name.into();
                p.paused = paused;
                if p.concurrency == Some(0) || p.cpu == Some(0) || p.per_agent == Some(0) {
                    return Err("Concurrency must be positive".into());
                }
            }
        }
        atomic_write(&root(), &format!("policy-{name}"), &serde_json::to_vec(&p)?)?;
        wake()?;
        return Ok(json!({"policy":p}));
    }
    let mut all = jobs()?;
    if all.iter().any(pending) {
        wake()?
    }
    all.retain(|j| {
        if op == "events" && !directory(j.job_id).join("completion").is_file() {
            return false;
        }
        let Some(m) = &j.schedule else {
            return v.as_object().is_none_or(|o| o.is_empty());
        };
        let same = |k: &str, x: &str| v[k].as_str().is_none_or(|s| s == x);
        same("queue", &m.opts.queue)
            && same("group", &m.opts.group)
            && same("repository", &m.source.repository)
            && v.get("state")
                .is_none_or(|s| serde_json::to_value(j.state).ok().as_ref() == Some(s))
            && [
                "threadId",
                "rootThreadId",
                "parentThreadId",
                "agentId",
                "subagentId",
                "parentAgentId",
                "parentJobId",
                "workflowRunId",
                "role",
                "agentPath",
                "agentName",
                "task",
                "toolCallId",
                "sessionId",
            ]
            .iter()
            .all(|k| same(k, m.opts.owner.get(*k).map_or("", String::as_str)))
    });
    all.sort_by_key(|j| {
        std::cmp::Reverse(j.schedule.as_ref().map(|m| {
            if op == "events" {
                m.finished_ms.unwrap_or(0)
            } else {
                m.sequence
            }
        }))
    });
    if op == "metrics" {
        let mut counters = BTreeMap::<String, u64>::new();
        counters.insert("total".into(), all.len() as u64);
        for job in all {
            *counters
                .entry(
                    serde_json::to_value(job.state)?
                        .as_str()
                        .ok_or("state")?
                        .into(),
                )
                .or_default() += 1;
            if let Some(m) = job.schedule {
                *counters.entry("runMs".into()).or_default() += m.run_ms;
                *counters.entry("retries".into()).or_default() +=
                    m.attempt.saturating_sub(1) as u64;
                if let Some(t) = m.finished_ms {
                    *counters.entry("queueMs".into()).or_default() +=
                        t.saturating_sub(m.submitted_ms + m.run_ms)
                }
            }
        }
        return Ok(json!({"metrics":counters}));
    }
    all.truncate(v["limit"].as_u64().unwrap_or(100).min(1000) as usize);
    Ok(json!({"jobs":all}))
}
