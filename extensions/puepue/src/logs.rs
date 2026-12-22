use regex::Regex;
use std::{
    io::{self, Read, Write},
    sync::LazyLock,
};

const MAX_LINE: usize = 64 * 1024;
pub const LIMIT: usize = 10 * 1024 * 1024;
const TRUNCATED: &[u8] = b"[LOG LIMIT REACHED]\n";
static SECRET: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
r#"(?ix)
(?:authorization|cookie|password|passwd|pwd|secret|token|api[-_]?key|access[-_]?key|credential|signature|private[-_]?key)["']?\s*(?:[:=]|\s+\S)
|\b(?:bearer|basic)\s+\S+
|://[^/\s]+@
|(?:gh[pousr]_|github_pat_|glpat-|xox[baprs]-|sk-|AKIA|ASIA)[a-z0-9_-]{8,}
|eyJ[\w-]+\.[\w-]+\.[\w-]+"#).expect("valid credential patterns")
});

#[derive(Default)]
struct Filter {
    private_key: bool,
    written: usize,
}
impl Filter {
    fn line(
        &mut self,
        raw: &[u8],
        oversized: bool,
        out: &mut impl Write,
        limit: usize,
    ) -> io::Result<()> {
        let text = String::from_utf8_lossy(raw);
        let begin = text.contains("-----BEGIN") && text.contains("PRIVATE KEY-----");
        let end = text.contains("-----END") && text.contains("PRIVATE KEY-----");
        let hide = begin
            || end
            || self.private_key
            || oversized
            || raw.contains(&0)
            || std::str::from_utf8(raw).is_err()
            || SECRET.is_match(&text);
        self.private_key = (self.private_key || begin) && !end;
        let bytes = if hide {
            b"[REDACTED]\n".as_slice()
        } else {
            raw
        };
        if self.written + bytes.len() + TRUNCATED.len() > limit {
            self.written = limit;
            return out.write_all(TRUNCATED);
        }
        self.written += bytes.len();
        out.write_all(bytes)
    }
}

// Keep draining the pipe after the cap or a disk error so logging cannot stall the job.
pub fn capture(mut input: impl Read, mut out: impl Write, limit: usize) -> io::Result<bool> {
    let mut buf = [0; 8192];
    let mut line = Vec::new();
    let mut filter = Filter::default();
    let mut oversized = false;
    let mut failed = false;
    loop {
        let n = input.read(&mut buf)?;
        if n == 0 {
            break;
        }
        for &byte in &buf[..n] {
            if filter.written >= limit || failed {
                break;
            }
            if line.len() < MAX_LINE {
                line.push(byte)
            } else {
                oversized = true
            }
            if byte == b'\n' {
                failed = filter.line(&line, oversized, &mut out, limit).is_err();
                line.clear();
                oversized = false;
            }
        }
    }
    if !line.is_empty() && !failed {
        filter.line(&line, oversized, &mut out, limit)?;
    }
    Ok(failed || filter.written >= limit)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cap_drains_input_and_marks_truncation() {
        let bytes = b"line\n".repeat(500);
        let mut input = bytes.as_slice();
        let mut output = Vec::new();
        assert!(capture(&mut input, &mut output, 64).unwrap());
        assert!(input.is_empty() && output.len() <= 64 && output.ends_with(TRUNCATED));
    }
    #[test]
    fn never_emit_partial_lines_or_binary_data() {
        let mut data = vec![b'x'; MAX_LINE + 1];
        data.extend_from_slice(b"\n\xffsecret\n{\"api_key\":\"fixture\"}\nsafe\nTOKEN=fixture");
        let mut output = Vec::new();
        assert!(!capture(&data[..], &mut output, LIMIT).unwrap());
        assert_eq!(
            output,
            b"[REDACTED]\n[REDACTED]\n[REDACTED]\nsafe\n[REDACTED]\n"
        );
    }
    #[test]
    fn masks_headers_assignments_and_recognisable_tokens() {
        for line in [
            "Authorization: Basic Zml4dHVyZQ==",
            "Cookie: session=fixture",
            "AWS_SECRET_ACCESS_KEY=fixture",
            "--password fixture",
            "https://user:fixture@example.invalid",
            "ghp_abcdefgh1234567890",
            "eyJhbGciOiJIUzI1NiJ9.eyJpZCI6MX0.dummy",
            "Bearer fixture",
        ] {
            let mut out = Vec::new();
            capture(line.as_bytes(), &mut out, LIMIT).unwrap();
            assert_eq!(out, b"[REDACTED]\n");
        }
    }
}
