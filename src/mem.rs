pub fn init() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    unsafe {
        libc::mallopt(libc::M_ARENA_MAX, 1);
        libc::mallopt(libc::M_TRIM_THRESHOLD, 32 * 1024);
        libc::mallopt(libc::M_MMAP_THRESHOLD, 64 * 1024);
    }
}

pub fn trim() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    unsafe {
        libc::malloc_trim(0);
    }
    #[cfg(target_os = "macos")]
    unsafe {
        unsafe extern "C" {
            fn malloc_zone_pressure_relief(zone: *mut libc::c_void, goal: libc::size_t) -> libc::size_t;
        }
        malloc_zone_pressure_relief(std::ptr::null_mut(), 0);
    }
}

pub fn usage() -> (u64, u64) {
    let cpu_ms = unsafe {
        let mut usage = std::mem::MaybeUninit::<libc::rusage>::uninit();
        if libc::getrusage(libc::RUSAGE_SELF, usage.as_mut_ptr()) != 0 {
            0
        } else {
            let usage = usage.assume_init();
            let seconds = usage.ru_utime.tv_sec as u64 + usage.ru_stime.tv_sec as u64;
            let micros = usage.ru_utime.tv_usec as u64 + usage.ru_stime.tv_usec as u64;
            seconds * 1000 + micros / 1000
        }
    };
    (resident_kb(), cpu_ms)
}

#[cfg(target_os = "linux")]
fn resident_kb() -> u64 {
    use std::{fs::File, io::BufReader};

    File::open("/proc/self/smaps_rollup")
        .or_else(|_| File::open("/proc/self/smaps"))
        .and_then(|file| pss_from_smaps(BufReader::new(file)))
        .unwrap_or_default()
}

#[cfg(target_os = "linux")]
fn pss_from_smaps(mut reader: impl std::io::BufRead) -> std::io::Result<u64> {
    let mut total = 0u64;
    let mut line = String::new();
    while reader.read_line(&mut line)? != 0 {
        if let Some(value) = line.strip_prefix("Pss:").and_then(|line| line.split_ascii_whitespace().next())
            && let Ok(kb) = value.parse::<u64>()
        {
            total += kb;
        }
        line.clear();
    }
    Ok(total)
}

#[cfg(target_os = "macos")]
fn resident_kb() -> u64 {
    unsafe {
        let mut usage = std::mem::MaybeUninit::<libc::rusage_info_v0>::uninit();
        if libc::proc_pid_rusage(libc::getpid(), libc::RUSAGE_INFO_V0, usage.as_mut_ptr().cast()) == 0 {
            usage.assume_init().ri_phys_footprint / 1024
        } else {
            0
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn sums_proportional_not_total_or_dirty_resident_memory() {
        let smaps = &b"Rss: 18 kB\nPss:  7 kB\nPss_Dirty: 6 kB\nPss: 4 kB\n"[..];
        assert_eq!(pss_from_smaps(smaps).unwrap(), 11);
    }
}
