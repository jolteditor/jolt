//! How much memory and disk space is in use, by the computer and by Jolt's own processes.

use std::collections::HashSet;
use std::path::Path;

/// Of the memory or of a disk, in bytes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Space {
    pub used: u64,
    pub total: u64,
}

impl Space {
    fn with_free(total: u64, free: u64) -> Option<Self> {
        (total > 0).then(|| Self { used: total.saturating_sub(free), total })
    }
}

/// The computer's memory. What only speeds things up, and is given back when it is needed, doesn't count as used.
pub fn memory() -> Option<Space> {
    system::memory()
}

/// The disk that `path` is on.
pub fn disk(path: &Path) -> Option<Space> {
    system::disk(path)
}

/// The processes that there are.
pub struct Processes(system::Processes);

impl Processes {
    pub fn now() -> Self {
        Self(system::Processes::now())
    }

    /// The memory of a process and of all that it started, in bytes. None for one that has ended.
    pub fn memory(&self, process: u32) -> u64 {
        let (mut seen, mut left, mut sum) = (HashSet::new(), vec![process], 0);
        while let Some(process) = left.pop() {
            if seen.insert(process) {
                sum += system::process_memory(process).unwrap_or_default();
                left.extend(self.0.children(process));
            }
        }
        sum
    }
}

#[cfg(unix)]
fn mounted(path: &Path) -> Option<Space> {
    use std::os::unix::ffi::OsStrExt as _;
    let path = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut stat = std::mem::MaybeUninit::<libc::statvfs>::zeroed();
    // SAFETY: the path ends with a zero, and the call fills the structure if it returns 0.
    let stat = unsafe { (libc::statvfs(path.as_ptr(), stat.as_mut_ptr()) == 0).then(|| stat.assume_init())? };
    #[allow(clippy::unnecessary_cast, reason = "the types differ between systems")]
    let bytes = |blocks| blocks as u64 * stat.f_frsize as u64;
    Space::with_free(bytes(stat.f_blocks), bytes(stat.f_bavail))
}

#[cfg(target_os = "macos")]
mod system {
    use std::mem::{MaybeUninit, size_of};

    use super::Space;
    pub(super) use super::mounted as disk;

    /// As "Memory Used" in Activity Monitor: what apps have, without what they can do without, the kernel's, and what is compressed.
    pub fn memory() -> Option<Space> {
        let mut total = 0u64;
        let mut size = size_of::<u64>();
        // SAFETY: the name ends with a zero, and `size` is that of `total`.
        let has_total =
            unsafe { libc::sysctlbyname(c"hw.memsize".as_ptr(), (&raw mut total).cast(), &mut size, std::ptr::null_mut(), 0) == 0 };
        let mut pages = MaybeUninit::<libc::vm_statistics64>::zeroed();
        let mut count = libc::HOST_VM_INFO64_COUNT;
        // SAFETY: `count` is how many integers the structure has room for.
        #[allow(deprecated, reason = "libc has it, and no other dependency of this crate")]
        let has_pages = unsafe {
            libc::host_statistics64(libc::mach_host_self(), libc::HOST_VM_INFO64, pages.as_mut_ptr().cast(), &mut count)
                == libc::KERN_SUCCESS
        };
        if !has_total || !has_pages {
            return None;
        }
        // SAFETY: it is filled, or zero where an older system knows less.
        let pages = unsafe { pages.assume_init() };
        // SAFETY: it only reads a number.
        let page = u64::try_from(unsafe { libc::sysconf(libc::_SC_PAGESIZE) }).ok()?;
        let apps = u64::from(pages.internal_page_count).saturating_sub(pages.purgeable_count.into());
        let used = (apps + u64::from(pages.wire_count) + u64::from(pages.compressor_page_count)) * page;
        Some(Space { used: used.min(total), total })
    }

    /// As "Memory" in Activity Monitor.
    pub fn process_memory(process: u32) -> Option<u64> {
        let mut usage = MaybeUninit::<libc::rusage_info_v0>::zeroed();
        // SAFETY: the structure is the one that this version of the call fills if it returns 0.
        unsafe {
            let read = libc::proc_pid_rusage(process.try_into().ok()?, libc::RUSAGE_INFO_V0, usage.as_mut_ptr().cast());
            (read == 0).then(|| usage.assume_init().ri_phys_footprint)
        }
    }

    pub struct Processes;

    impl Processes {
        pub fn now() -> Self {
            Self
        }

        pub fn children(&self, process: u32) -> Vec<u32> {
            let Ok(process) = process.try_into() else { return Vec::new() };
            let mut children = vec![0i32; 256];
            loop {
                let size = (children.len() * size_of::<i32>()) as i32;
                // SAFETY: `size` is that of the list.
                let count = unsafe { libc::proc_listchildpids(process, children.as_mut_ptr().cast(), size) };
                let count = usize::try_from(count).unwrap_or_default();
                // There may be more than it had room for.
                if count < children.len() {
                    children.truncate(count);
                    return children.into_iter().filter_map(|child| child.try_into().ok()).filter(|child| *child > 0).collect();
                }
                children.resize(children.len() * 2, 0);
            }
        }
    }
}

#[cfg(target_os = "linux")]
mod system {
    use std::collections::HashMap;
    use std::fs;

    use super::Space;
    pub(super) use super::mounted as disk;

    pub fn memory() -> Option<Space> {
        let text = fs::read_to_string("/proc/meminfo").ok()?;
        let bytes = |name: &str| {
            let line = text.lines().find_map(|line| line.strip_prefix(name)?.strip_prefix(':'))?;
            Some(line.trim().trim_end_matches(" kB").parse::<u64>().ok()? * 1024)
        };
        Space::with_free(bytes("MemTotal")?, bytes("MemAvailable")?)
    }

    /// As in GNOME's System Monitor: without what is shared with others.
    pub fn process_memory(process: u32) -> Option<u64> {
        let text = fs::read_to_string(format!("/proc/{process}/statm")).ok()?;
        let mut pages = text.split(' ').skip(1).map(|pages| pages.parse::<u64>().ok());
        let own = pages.next()??.saturating_sub(pages.next()??);
        // SAFETY: it only reads a number.
        Some(own * u64::try_from(unsafe { libc::sysconf(libc::_SC_PAGESIZE) }).ok()?)
    }

    pub struct Processes(HashMap<u32, Vec<u32>>);

    impl Processes {
        pub fn now() -> Self {
            let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
            for entry in fs::read_dir("/proc").into_iter().flatten().flatten() {
                let Some(process) = entry.file_name().to_str().and_then(|name| name.parse().ok()) else { continue };
                if let Some(parent) = fs::read_to_string(entry.path().join("stat")).ok().and_then(|text| parent(&text)) {
                    children.entry(parent).or_default().push(process);
                }
            }
            Self(children)
        }

        pub fn children(&self, process: u32) -> Vec<u32> {
            self.0.get(&process).cloned().unwrap_or_default()
        }
    }

    /// The program's name is in parentheses, and may have some and spaces too.
    fn parent(stat: &str) -> Option<u32> {
        stat.rsplit_once(") ")?.1.split(' ').nth(1)?.parse().ok()
    }

    #[test]
    fn parents() {
        assert_eq!(parent("12 (a (b) c) S 7 12 12 0 -1"), Some(7));
        assert_eq!(parent("12"), None);
    }
}

#[cfg(windows)]
mod system {
    use std::collections::HashMap;
    use std::mem::size_of;
    use std::os::windows::ffi::OsStrExt as _;
    use std::path::Path;

    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE, STILL_ACTIVE};
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX};
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    use windows_sys::Win32::System::Threading::{GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};

    use super::Space;

    pub fn memory() -> Option<Space> {
        let mut status = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
        // SAFETY: the structure says how large it is.
        (unsafe { GlobalMemoryStatusEx(&mut status) } != 0).then(|| Space::with_free(status.ullTotalPhys, status.ullAvailPhys))?
    }

    pub fn disk(path: &Path) -> Option<Space> {
        let path: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        let (mut free, mut total) = (0, 0);
        // SAFETY: the path ends with a zero.
        let read = unsafe { GetDiskFreeSpaceExW(path.as_ptr(), &mut free, &mut total, std::ptr::null_mut()) };
        (read != 0).then(|| Space::with_free(total, free))?
    }

    /// What it has for itself, in the memory or not.
    pub fn process_memory(process: u32) -> Option<u64> {
        let size = size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
        let mut counters = PROCESS_MEMORY_COUNTERS_EX { cb: size, ..Default::default() };
        let mut exit_code = 0;
        // SAFETY: the handle is open until it is closed here, and the structure is as large as the call is told.
        let read = unsafe {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, process);
            if handle.is_null() {
                return None;
            }
            let read = K32GetProcessMemoryInfo(handle, (&raw mut counters).cast::<PROCESS_MEMORY_COUNTERS>(), size);
            // One that has ended is there for as long as anybody has a handle to it, with some memory.
            let runs = GetExitCodeProcess(handle, &mut exit_code) != 0 && exit_code == STILL_ACTIVE as u32;
            CloseHandle(handle);
            read != 0 && runs
        };
        read.then_some(counters.PrivateUsage as u64)
    }

    pub struct Processes(HashMap<u32, Vec<u32>>);

    impl Processes {
        pub fn now() -> Self {
            let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
            // SAFETY: the snapshot is open until it is closed here, and the entry says how large it is.
            unsafe {
                let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
                if snapshot == INVALID_HANDLE_VALUE {
                    return Self(children);
                }
                let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
                let mut has_entry = Process32FirstW(snapshot, &mut entry) != 0;
                while has_entry {
                    children.entry(entry.th32ParentProcessID).or_default().push(entry.th32ProcessID);
                    has_entry = Process32NextW(snapshot, &mut entry) != 0;
                }
                CloseHandle(snapshot);
            }
            Self(children)
        }

        pub fn children(&self, process: u32) -> Vec<u32> {
            self.0.get(&process).cloned().unwrap_or_default()
        }
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
mod system {
    use super::Space;
    pub(super) use super::mounted as disk;

    pub fn memory() -> Option<Space> {
        None
    }

    pub fn process_memory(_: u32) -> Option<u64> {
        None
    }

    pub struct Processes;

    impl Processes {
        pub fn now() -> Self {
            Self
        }

        pub fn children(&self, _: u32) -> Vec<u32> {
            Vec::new()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_this_computer() {
        for space in [memory(), disk(&std::env::temp_dir())] {
            let Space { used, total } = space.expect("it is known");
            assert!(used > 0 && used <= total && total > 1 << 28, "{used} of {total}");
        }
    }

    #[test]
    fn counts_what_a_process_started() {
        let own = std::process::id();
        let before = Processes::now().memory(own);
        assert!(before > 1 << 18, "{before}");
        // One that waits for its input, which starts another.
        let mut command = if cfg!(windows) { std::process::Command::new("cmd") } else { std::process::Command::new("sh") };
        let command = if cfg!(windows) { command.args(["/c", "cmd /c set /p text="]) } else { command.args(["-c", "cat; true"]) };
        let mut child = command.stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::null()).spawn().expect("it starts");
        let children = |process| Processes::now().0.children(process);
        let start = std::time::Instant::now();
        while children(child.id()).is_empty() && start.elapsed().as_secs() < 10 {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(children(own).contains(&child.id()));
        assert_eq!(children(child.id()).len(), 1);
        let processes = Processes::now();
        assert!(processes.memory(child.id()) > system::process_memory(child.id()).expect("it runs"));
        drop(child.stdin.take());
        child.wait().expect("it ends");
        assert_eq!(Processes::now().memory(child.id()), 0);
    }
}
