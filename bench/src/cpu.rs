//! Reading process CPU from `/proc` and timing the CPU clock.

#![expect(
    unsafe_code,
    reason = "clock_gettime and sysconf are the Linux APIs for the CPU clock and its tick rate"
)]

use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result, bail};

/// Reads the calling thread's CPU clock once, in nanoseconds.
fn thread_cpu_ns() -> u64 {
    let mut time = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: `time` is a valid, uniquely borrowed write destination and
    // `CLOCK_THREAD_CPUTIME_ID` is a supported clock on Linux.
    unsafe {
        libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &raw mut time);
    }
    time.tv_sec.cast_unsigned() * 1_000_000_000 + time.tv_nsec.cast_unsigned()
}

/// The CPU time one `CLOCK_THREAD_CPUTIME_ID` read costs, from a loop of `reads`.
pub(crate) fn clock_read_cost(reads: u64) -> Result<Duration> {
    if reads == 0 {
        bail!("the clock read loop needs at least one read");
    }
    for _ in 0..1_000 {
        std::hint::black_box(thread_cpu_ns());
    }
    let started = thread_cpu_ns();
    let mut sink = 0u64;
    for _ in 0..reads {
        sink = sink.wrapping_add(thread_cpu_ns());
    }
    let ended = thread_cpu_ns();
    std::hint::black_box(sink);
    Ok(Duration::from_nanos(ended.saturating_sub(started) / reads))
}

/// The kernel's `CLK_TCK`: how many `/proc` CPU ticks make one second.
pub(crate) fn clock_ticks_per_second() -> Result<u64> {
    // SAFETY: `sysconf` with `_SC_CLK_TCK` only reads a constant.
    let ticks = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
    u64::try_from(ticks)
        .ok()
        .filter(|ticks| *ticks > 0)
        .context("sysconf(_SC_CLK_TCK) returned no positive tick rate")
}

/// The fields of `/proc/<pid>/stat` the Benchmark reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ProcStat {
    pub(crate) ppid: u32,
    pub(crate) utime: u64,
    pub(crate) stime: u64,
    pub(crate) cutime: u64,
    pub(crate) cstime: u64,
}

impl ProcStat {
    fn self_ticks(self) -> u64 {
        self.utime.saturating_add(self.stime)
    }

    fn total_with_cutime(self) -> u64 {
        self.self_ticks()
            .saturating_add(self.cutime)
            .saturating_add(self.cstime)
    }
}

/// Parses the fields after the command name from `/proc/<pid>/stat`.
pub(crate) fn parse_proc_stat(text: &str) -> Result<ProcStat> {
    let (_, after_comm) = text
        .rsplit_once(')')
        .context("a /proc/<pid>/stat line has a closing command parenthesis")?;
    let fields: Vec<&str> = after_comm.split_whitespace().collect();
    let field = |index: usize, name: &str| -> Result<&str> {
        fields
            .get(index)
            .copied()
            .with_context(|| format!("a /proc/<pid>/stat line has no {name} field"))
    };
    let parse = |index: usize, name: &str| -> Result<u64> {
        field(index, name)?
            .parse()
            .with_context(|| format!("the /proc/<pid>/stat {name} field is not a whole number"))
    };
    let ppid = field(1, "ppid")?
        .parse::<u32>()
        .context("the /proc/<pid>/stat ppid field is not a process id")?;
    Ok(ProcStat {
        ppid,
        utime: parse(11, "utime")?,
        stime: parse(12, "stime")?,
        cutime: parse(13, "cutime")?,
        cstime: parse(14, "cstime")?,
    })
}

async fn read_proc_stat(pid: u32) -> Result<ProcStat> {
    let path = format!("/proc/{pid}/stat");
    let text = tokio::fs::read_to_string(&path)
        .await
        .with_context(|| format!("reading {path}"))?;
    parse_proc_stat(&text).with_context(|| format!("parsing {path}"))
}

/// The `utime` + `stime` ticks of one process.
pub(crate) async fn process_cpu_ticks(pid: u32) -> Result<u64> {
    Ok(read_proc_stat(pid).await?.self_ticks())
}

/// The postmaster's CPU ticks, its children's CPU ticks, and its waited-for children's ticks.
pub(crate) async fn postgres_cpu_ticks(postmaster_pid: u32) -> Result<u64> {
    let postmaster = read_proc_stat(postmaster_pid).await?;
    let mut total = postmaster.total_with_cutime();
    let mut entries = tokio::fs::read_dir("/proc")
        .await
        .context("reading /proc to find Postgres children")?;
    while let Some(entry) = entries
        .next_entry()
        .await
        .context("reading a /proc entry")?
    {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse::<u32>().ok())
        else {
            continue;
        };
        if pid == postmaster_pid {
            continue;
        }
        // A process can exit between readdir and reading its stat; its CPU then
        // moves into the postmaster's cutime/cstime.
        let Ok(stat) = read_proc_stat(pid).await else {
            continue;
        };
        if stat.ppid == postmaster_pid {
            total = total.saturating_add(stat.self_ticks());
        }
    }
    Ok(total)
}

/// The postmaster pid, from the first line of `$PGDATA/postmaster.pid`.
pub(crate) async fn postmaster_pid(pgdata: &Path) -> Result<u32> {
    let path = pgdata.join("postmaster.pid");
    let text = tokio::fs::read_to_string(&path)
        .await
        .with_context(|| format!("reading the postmaster pid from {}", path.display()))?;
    let first = text
        .lines()
        .next()
        .with_context(|| format!("{} is empty", path.display()))?;
    first
        .trim()
        .parse()
        .with_context(|| format!("the first line of {} is not a pid", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_proc_stat_fields_after_a_command_name_with_spaces_and_parens() {
        let stat = parse_proc_stat(
            "42 (postgres worker (x)) S 7 42 42 0 -1 4194304 100 0 0 0 11 22 33 44 20 0",
        )
        .unwrap();
        assert_eq!(
            stat,
            ProcStat {
                ppid: 7,
                utime: 11,
                stime: 22,
                cutime: 33,
                cstime: 44,
            }
        );
    }

    #[test]
    fn rejects_a_proc_stat_line_without_the_needed_fields() {
        assert!(parse_proc_stat("42 (runway-api) S 7 42").is_err());
    }

    #[test]
    fn clock_ticks_are_positive() {
        assert!(clock_ticks_per_second().unwrap() > 0);
    }

    #[test]
    fn one_clock_read_has_a_positive_cost() {
        assert!(!clock_read_cost(10_000).unwrap().is_zero());
    }
}
