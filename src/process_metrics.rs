use windows_sys::Win32::{
    Foundation::FILETIME,
    System::{
        ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS},
        Threading::{GetCurrentProcess, GetProcessTimes},
    },
};

pub struct ResourceUse {
    pub cpu_ms: f64,
    pub peak_working_set: usize,
    pub working_set: usize,
}

pub fn resource_use() -> Result<ResourceUse, String> {
    let mut created = FILETIME::default();
    let mut exited = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    let mut memory = PROCESS_MEMORY_COUNTERS::default();
    let size = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
    memory.cb = size;
    // All pointers refer to initialized, writable structures of the Win32 sizes.
    // GetCurrentProcess returns a pseudo-handle that is valid for these calls.
    unsafe {
        let process = GetCurrentProcess();
        if GetProcessTimes(process, &mut created, &mut exited, &mut kernel, &mut user) == 0
            || K32GetProcessMemoryInfo(process, &mut memory, size) == 0
        {
            return Err(std::io::Error::last_os_error().to_string());
        }
    }
    let ticks =
        |time: FILETIME| (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime);
    Ok(ResourceUse {
        cpu_ms: (ticks(kernel) + ticks(user)) as f64 / 10_000.,
        peak_working_set: memory.PeakWorkingSetSize,
        working_set: memory.WorkingSetSize,
    })
}
