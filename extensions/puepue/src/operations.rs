use super::*;
use queue::{Options, guard, jobs, now, wake};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Write,
    os::unix::fs::MetadataExt,
};

pub fn validate_home() -> Result<()> {
    let path = root();
    if !path.is_absolute() {
        return Err("PUEPUE_HOME requires an absolute path".into());
    }
    fs::DirBuilder::new()
        .mode(0o700)
        .recursive(true)
        .create(&path)?;
    let meta = path.symlink_metadata()?;
    if !meta.is_dir()
        || meta.mode() & 0o077 != 0
        || meta.uid() != nix::unistd::Uid::effective().as_raw()
    {
        return Err("Use a private, user-owned PUEPUE_HOME directory (0700)".into());
    }
    Ok(())
}
fn parent(j: &Job) -> Option<Uuid> {
    j.schedule
        .as_ref()?
        .opts
        .owner
        .get("parentJobId")?
        .parse()
        .ok()
}
pub fn inherit(opts: &mut Options) -> Result<()> {
    if let Some(key) = opts.owner.get("parentJobId").cloned() {
        let p = snapshot(key.parse()?)?;
        let Some(m) = p.schedule else {
            return Err("Parent has no ownership metadata".into());
        };
        let mut owner = m.opts.owner;
        if let Some(agent) = owner.get("agentId").cloned() {
            owner.insert("parentAgentId".into(), agent);
        }
        if let Some(thread) = owner.get("threadId").cloned() {
            owner.entry("rootThreadId".into()).or_insert(thread.clone());
            owner.insert("parentThreadId".into(), thread);
        }
        owner.remove("toolCallId");
        owner.append(&mut opts.owner);
        opts.owner = owner;
    }
    Ok(())
}
fn family(id: Uuid, all: &[Job]) -> BTreeSet<Uuid> {
    let mut ids = BTreeSet::from([id]);
    loop {
        let n = ids.len();
        for j in all {
            if parent(j).is_some_and(|p| ids.contains(&p)) {
                ids.insert(j.job_id);
            }
        }
        if n == ids.len() {
            return ids;
        }
    }
}
pub fn cancel_tree(id: Uuid) -> Result<()> {
    let all = jobs()?;
    let ids = family(id, &all);
    for j in all {
        if ids.contains(&j.job_id) && j.active() && j.kind == Kind::Command {
            fs::write(directory(j.job_id).join("cancel"), [])?;
        }
    }
    wake()
}
fn age(path: &Path) -> Option<u64> {
    Some(
        path.metadata()
            .ok()?
            .modified()
            .ok()?
            .elapsed()
            .ok()?
            .as_secs(),
    )
}
fn session_path(id: &str) -> PathBuf {
    root().join(format!("session-{}", source::digest(id.as_bytes())))
}
pub fn overlay(j: &mut Job) -> Result<()> {
    let Some(m) = &mut j.schedule else {
        return Ok(());
    };
    let dir = directory(j.job_id);
    if let Ok(bytes) = fs::read(dir.join("transfer")) {
        let patch: BTreeMap<String, String> = serde_json::from_slice(&bytes)?;
        m.opts.owner.extend(patch);
    }
    if let Some(session) = m.opts.owner.get("sessionId") {
        let file = session_path(session);
        if let Some(seconds) = age(&file) {
            let ended = fs::read_to_string(file)? == "ended";
            m.session_state = Some(
                if ended {
                    "ended"
                } else if seconds > 90 {
                    "stale"
                } else {
                    "live"
                }
                .into(),
            );
        }
    }
    if matches!(j.state, State::Running | State::Cancelling | State::Unknown) {
        m.heartbeat_age_seconds = age(&dir.join("owner"))
    }
    Ok(())
}
fn transfer(id: Uuid, owner: BTreeMap<String, String>) -> Result<Job> {
    let _gate = guard()?;
    let j = snapshot(id)?;
    if j.kind != Kind::Command || owner.is_empty() || owner.contains_key("parentJobId") {
        return Err("Transfer needs a generic job and cannot change ancestry".into());
    }
    let dir = directory(id);
    let mut patch: BTreeMap<String, String> = if dir.join("transfer").exists() {
        serde_json::from_slice(&fs::read(dir.join("transfer"))?)?
    } else {
        BTreeMap::new()
    };
    patch.extend(owner);
    atomic_write(&dir, "transfer", &serde_json::to_vec(&patch)?)?;
    wake()?;
    snapshot(id)
}
fn replay(op: &str, id: Uuid) -> Result<Job> {
    let j = snapshot(id)?;
    if j.active()
        || j.kind != Kind::Command
        || j.state == State::Unknown
        || op == "retry" && !matches!(j.state, State::Failed | State::TimedOut)
    {
        return Err("Retry requires failure. Requeue requires a known completed command.".into());
    }
    let m = j.schedule.ok_or("No schedule")?;
    if !m.opts.allow_replay || m.checkout != env::current_dir()? {
        return Err("Requires allowReplay at submission and the original checkout".into());
    }
    let (cwd, argv): (String, Vec<String>) =
        serde_json::from_slice(&fs::read(directory(id).join("replay"))?)?;
    let mut opts = m.opts;
    opts.idempotency_key = None;
    opts.deduplicate = Some(false);
    opts.labels.insert("replayOf".into(), id.to_string());
    let mut args = vec!["submit".into(), cwd];
    args.extend(argv);
    queue::enqueue(&args, opts)
}
fn prune(v: &Value) -> Result<Value> {
    let days = v["days"]
        .as_u64()
        .filter(|d| *d >= 1)
        .ok_or("Minimum age is one day")?;
    let gate = guard()?;
    let all = jobs()?;
    let mut keep = BTreeSet::new();
    for j in &all {
        if let Some(p) = parent(j) {
            keep.insert(p);
        }
        if let Some(m) = &j.schedule {
            keep.extend(m.opts.depends_on.iter().copied());
        }
    }
    let mut ids = vec![];
    for j in all {
        let Some(m) = j.schedule.as_ref() else {
            continue;
        };
        if j.active()
            || j.state == State::Unknown
            || keep.contains(&j.job_id)
            || m.opts.idempotency_key.is_some()
            || j.callback_state.as_deref() == Some("pending")
            || v["queue"].as_str().is_some_and(|q| q != m.opts.queue)
        {
            continue;
        }
        if !m
            .finished_ms
            .is_some_and(|t| now().saturating_sub(t) >= days.saturating_mul(86400000))
        {
            continue;
        }
        let dir = directory(j.job_id);
        if !dir.join("completion").is_file() {
            continue;
        }
        let owner = File::options()
            .create(true)
            .append(true)
            .open(dir.join("owner"))?;
        if owner.try_lock().is_err() {
            continue;
        }
        if v["apply"] == true {
            let trash = root().join(format!(".pruning-{}", j.job_id));
            fs::rename(&dir, &trash)?;
            fs::remove_dir_all(trash)?;
        }
        ids.push(j.job_id)
    }
    drop(gate);
    Ok(json!({"ids":ids,"applied":v["apply"]==true}))
}
fn tail(id: Uuid) -> Result<String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut log = File::open(directory(id).join("output.log"))?;
    let len = log.metadata()?.len();
    log.seek(SeekFrom::Start(len.saturating_sub(512)))?;
    let mut buf = Vec::new();
    log.take(512).read_to_end(&mut buf)?;
    let mut text = String::from_utf8_lossy(&buf);
    if len > 512 && !text.contains('\n') {
        return Ok(String::new());
    }
    if len > 512 {
        let Some((_, rest)) = text.split_once('\n') else {
            return Ok(String::new());
        };
        text = rest.to_owned().into()
    }
    Ok(text
        .lines()
        .last()
        .unwrap_or("")
        .escape_default()
        .take(96)
        .collect())
}
fn console(op: &str, filter: Value) -> Result<()> {
    let mut seen = BTreeMap::<Uuid, String>::new();
    let mut out = std::io::stdout();
    loop {
        let mut matches = queue::manage("list", filter.clone())?;
        let list = matches["jobs"].take();
        let list: Vec<Job> = serde_json::from_value(list)?;
        if op == "dashboard" {
            writeln!(
                out,
                "\x1b[2J\x1b[HQUEUE              STATE         AGENT             JOB"
            )?
        }
        for j in list {
            let state = serde_json::to_value(j.state)?;
            if op == "dashboard" {
                if let Some(m) = j.schedule {
                    let agent = m
                        .opts
                        .owner
                        .get("agentId")
                        .map_or("-", String::as_str)
                        .escape_default()
                        .to_string();
                    writeln!(
                        out,
                        "{:<18.18} {:<13} {:<17.17} {}",
                        m.opts.queue,
                        state.as_str().unwrap_or("?"),
                        agent,
                        j.job_id
                    )?;
                    if let Ok(line) = tail(j.job_id)
                        && !line.is_empty()
                    {
                        writeln!(out, "  {line}")?;
                    }
                }
            } else {
                let record = json!({
                    "jobId":j.job_id,
                    "state":state,
                    "exitCode":j.exit_code,
                    "attempt":j.schedule.as_ref().map(|m|m.attempt),
                    "owner":j.schedule.as_ref().map(|m|&m.opts.owner),
                    "callback":j.callback_state
                })
                .to_string();
                if seen.get(&j.job_id) != Some(&record) {
                    writeln!(out, "{record}")?;
                    seen.insert(j.job_id, record);
                }
            }
        }
        out.flush()?;
        if filter["once"] == true {
            return Ok(());
        }
        sleep(Duration::from_secs(1))
    }
}

pub fn handle(args: &[String]) -> Result<bool> {
    let [op, param] = args else { return Ok(false) };
    let value = match op.as_str() {
        "retry" | "requeue" => serde_json::to_value(replay(op, param.parse()?)?)?,
        "dashboard" | "watch" => {
            console(op, serde_json::from_str(param)?)?;
            return Ok(true);
        }
        "transfer" | "session" | "tree" | "prune" | "explain" | "template" | "cancelTree" => {
            let v: Value = serde_json::from_str(param)?;
            let key =
                || -> Result<Uuid> { Ok(v["jobId"].as_str().ok_or("Missing jobId")?.parse()?) };
            match op.as_str() {
                "prune" => prune(&v)?,
                "transfer" => serde_json::to_value(transfer(
                    key()?,
                    serde_json::from_value(v["owner"].clone())?,
                )?)?,
                "template" => {
                    let name = v["name"].as_str().ok_or("Missing name")?;
                    let templates: Value =
                        serde_json::from_slice(&fs::read(".swamp/puepue-templates.json")?)?;
                    let argv: Vec<String> =
                        serde_json::from_value(templates[name]["argv"].clone())?;
                    let cwd = templates[name]["cwd"]
                        .as_str()
                        .ok_or("Missing template cwd")?;
                    let mut args = vec!["submit".into(), cwd.into()];
                    args.extend(argv);
                    serde_json::to_value(queue::enqueue(
                        &args,
                        serde_json::from_value(v["options"].clone())?,
                    )?)?
                }
                "session" => {
                    let _gate = guard()?;
                    let session = v["sessionId"].as_str().ok_or("Missing sessionId")?;
                    let state = if v["ended"] == true { "ended" } else { "live" };
                    atomic_write(
                        &root(),
                        session_path(session)
                            .file_name()
                            .and_then(|s| s.to_str())
                            .ok_or("session")?,
                        state.as_bytes(),
                    )?;
                    json!({"sessionState":state})
                }
                "explain" => queue::explain(key()?)?,
                "cancelTree" => {
                    let _gate = guard()?;
                    let id = key()?;
                    if snapshot(id)?.kind == Kind::Medtracker {
                        return Err("Leave verification under launcher control".into());
                    }
                    cancel_tree(id)?;
                    json!({"ids":family(id,&jobs()?)})
                }
                _ => {
                    let _gate = guard()?;
                    let all = jobs()?;
                    let ids = family(key()?, &all);
                    json!({"jobs":all.into_iter().filter(|j|ids.contains(&j.job_id)).collect::<Vec<_>>()})
                }
            }
        }
        _ => return Ok(false),
    };
    println!("{value}");
    Ok(true)
}
