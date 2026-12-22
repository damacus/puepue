// Read-only recovery for the local launcher. Never follow a path supplied by a log.
use serde::Deserialize;
use std::{
    fs::File,
    io::{BufRead, BufReader, Read},
    path::Path,
};

const SLOTS: &str = "/Volumes/Mini-external/DeveloperCaches/damacus/rust/verification-slots";

#[derive(Deserialize)]
struct Run {
    ticket: Option<u64>,
    slot: String,
    head: String,
    id: String,
    task: String,
    validated: bool,
    status: Option<i32>,
}

fn lookup(header: &str, slot: &str, records: impl BufRead) -> Option<i32> {
    let field = |name: &str| {
        let prefix = format!("  {name}: ");
        header
            .lines()
            .find_map(|line| line.strip_prefix(&prefix))?
            .strip_suffix(',')
            .map(|s| s.trim_matches('\''))
    };
    let ticket = field("ticket")?.parse::<u64>().ok()?;
    let head = field("head")?;
    let id = field("id")?;
    if field("slot")? != slot
        || field("task")? != "check"
        || head.len() != 40
        || id.len() != 64
        || !head
            .bytes()
            .chain(id.bytes())
            .all(|b| b.is_ascii_hexdigit())
    {
        return None;
    }
    let mut found = None;
    for line in records.lines() {
        let line = line.ok()?;
        let run: Run = serde_json::from_str(&line).ok()?;
        if run.ticket != Some(ticket) {
            continue;
        }
        if found.is_some()
            || run.slot != slot
            || run.task != "check"
            || run.head != head
            || run.id != id
            || !run.validated
        {
            return None;
        }
        found = Some(run.status?);
    }
    found
}

pub fn recover(dir: &Path) -> Option<i32> {
    let mut bytes = Vec::new();
    File::open(dir.join("output.log"))
        .ok()?
        .take(16384)
        .read_to_end(&mut bytes)
        .ok()?;
    let text = String::from_utf8_lossy(&bytes);
    let (header, _) = text.split_once("\n}\n")?;
    for n in 1..=3 {
        let slot = format!("{SLOTS}/slot-{n}");
        if header
            .lines()
            .any(|line| line == format!("  slot: '{slot}',"))
        {
            let records = File::open(Path::new(&slot).join("runs.jsonl")).ok()?;
            return lookup(header, &slot, BufReader::new(records));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_accept_one_validated_source_match() {
        let head = "a".repeat(40);
        let id = "b".repeat(64);
        let header = format!(
            "  ticket: 5,\n  slot: 'test',\n  task: 'check',\n  head: '{head}',\n  id: '{id}',"
        );
        let row = serde_json::json!({
            "ticket":5,
            "slot":"test",
            "head":head,
            "id":id,
            "task":"check",
            "status":7,
            "validated":true
        })
        .to_string();
        let legacy = row.replace("\"ticket\":5", "\"ticket\":null");
        assert_eq!(
            lookup(&header, "test", format!("{legacy}\n{row}").as_bytes()),
            Some(7)
        );

        assert_eq!(lookup(&header, "test", row.as_bytes()), Some(7));
        for invalid in [
            row.replace("true", "false"),
            row.replace(&head, "wrong"),
            row.replace(&id, "wrong"),
            format!("{row}\n{row}"),
            "bad".to_string(),
        ] {
            assert_eq!(lookup(&header, "test", invalid.as_bytes()), None);
        }
    }
}
