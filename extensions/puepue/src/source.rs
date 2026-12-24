use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{ffi::OsStr, fs::File, io, os::unix::ffi::OsStrExt, path::Path, process::Command};

#[derive(Serialize, Deserialize, Clone, PartialEq)]
pub struct Source {
    pub repository: String,
    pub commit: Option<String>,
    pub fingerprint: Option<String>,
}

pub fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn git(dir: &Path, args: &[&str]) -> Option<Vec<u8>> {
    let out = Command::new("/usr/bin/git")
        .args(args)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .current_dir(dir)
        .output()
        .ok()?;
    out.status.success().then_some(out.stdout)
}
fn fingerprint(root: &Path, commit: &str) -> Option<String> {
    let mut hash = Sha256::new();
    hash.update(commit);
    hash.update(git(root, &["ls-files", "--stage", "-z"])?);
    let files = git(root, &["ls-files", "-moz", "--exclude-standard"])?;
    for name in files.split(|b| *b == 0).filter(|v| !v.is_empty()) {
        let path = root.join(OsStr::from_bytes(name));
        hash.update(name);
        hash.update([0]);
        match path.symlink_metadata() {
            Ok(m) if m.is_file() => {
                let mut part = Sha256::new();
                io::copy(&mut File::open(path).ok()?, &mut part).ok()?;
                hash.update(part.finalize());
            }
            Ok(m) if m.is_symlink() => hash.update(path.read_link().ok()?.as_os_str().as_bytes()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => hash.update(b"removed"),
            _ => return None,
        }
    }
    Some(format!("{:x}", hash.finalize()))
}
pub fn identify(dir: &str) -> Source {
    let path = Path::new(dir);
    let repository = git(path, &["rev-parse", "--show-toplevel"])
        .and_then(|b| String::from_utf8(b).ok())
        .map(|v| v.trim_end().to_owned())
        .unwrap_or_else(|| dir.to_owned());
    let commit = git(path, &["rev-parse", "--verify", "HEAD"])
        .and_then(|b| String::from_utf8(b).ok())
        .map(|v| v.trim_end().to_owned());
    let fingerprint = fingerprint(
        Path::new(&repository),
        commit.as_deref().unwrap_or("unborn"),
    );
    Source {
        repository,
        commit,
        fingerprint,
    }
}
