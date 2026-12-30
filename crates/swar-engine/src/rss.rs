use std::fs;

#[derive(Debug, Clone, Copy, Default)]
pub struct MemoryUsage {
    pub current_rss_kib: u64,
    pub peak_rss_kib: u64,
}

impl MemoryUsage {
    pub fn current_rss_mib(self) -> f64 {
        self.current_rss_kib as f64 / 1024.0
    }

    pub fn peak_rss_mib(self) -> f64 {
        self.peak_rss_kib as f64 / 1024.0
    }
}

/// Read current RSS (`VmRSS`) and peak RSS (`VmHWM` or `getrusage.ru_maxrss`) safely without unwrap.
pub fn current_memory_usage() -> MemoryUsage {
    let mut usage = MemoryUsage::default();
    if let Ok(status) = fs::read_to_string("/proc/self/status") {
        for line in status.lines() {
            if let Some(rest) = line.strip_prefix("VmRSS:")
                && let Some(val) = parse_kib(rest)
            {
                usage.current_rss_kib = val;
            } else if let Some(rest) = line.strip_prefix("VmHWM:")
                && let Some(val) = parse_kib(rest)
            {
                usage.peak_rss_kib = val;
            }
        }
    }
    if usage.peak_rss_kib == 0 {
        // SAFETY: zeroed rusage struct passed to POSIX getrusage(RUSAGE_SELF).
        let mut rusage: libc::rusage = unsafe { std::mem::zeroed() };
        let rc = unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut rusage) };
        if rc == 0 && rusage.ru_maxrss > 0 {
            usage.peak_rss_kib = rusage.ru_maxrss as u64;
        }
    }
    usage
}

fn parse_kib(field: &str) -> Option<u64> {
    field.split_whitespace().next()?.parse::<u64>().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_nonzero_memory_on_linux() {
        let mem = current_memory_usage();
        assert!(mem.peak_rss_kib > 0);
    }
}
