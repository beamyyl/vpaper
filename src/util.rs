//! Small things: processes, time.

use std::os::unix::fs::MetadataExt;
use std::process::{Command, Stdio};

pub fn uid() -> u32 {
    std::fs::metadata("/proc/self").map(|m| m.uid()).unwrap_or(u32::MAX)
}

/// Is a process with this name running, as this user?
pub fn running(name: &str) -> bool {
    let me = uid();
    let Ok(dir) = std::fs::read_dir("/proc") else { return false };
    dir.flatten().any(|e| {
        e.file_name().to_str().is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit()))
            && e.metadata().is_ok_and(|m| m.uid() == me)
            && std::fs::read_to_string(e.path().join("comm")).is_ok_and(|c| c.trim_end() == &name[..name.len().min(15)])
    })
}

/// Run a command quietly; did it work?
pub fn run_quiet(cmd: &[&str]) -> bool {
    let Some((first, rest)) = cmd.split_first() else { return false };
    let mut c = Command::new(first);
    c.args(rest).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    // pkill: only this user's processes
    if *first == "pkill" {
        c.arg("-U").arg(uid().to_string());
    }
    c.status().is_ok_and(|s| s.success())
}

/// seconds since 1970
pub fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// 2026-11-23 14:05:09 (UTC: no time zone database needed)
pub fn stamp(secs: u64) -> String {
    let days = (secs / 86400) as i64;
    let rem = secs % 86400;
    // civil from days (Howard Hinnant)
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02}", rem / 3600, rem % 3600 / 60, rem % 60)
}

#[cfg(test)]
mod tests {
    #[test]
    fn stamps() {
        assert_eq!(super::stamp(0), "1970-01-01 00:00:00");
        assert_eq!(super::stamp(1795436709), "2026-11-23 12:25:09");
    }
}
