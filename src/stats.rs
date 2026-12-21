use std::ffi::c_void;
use std::mem::size_of_val;
use std::ptr::{null, null_mut};
use std::time::{SystemTime, UNIX_EPOCH};

use libloading::os::windows::Library;
use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, WAIT_ABANDONED, WAIT_OBJECT_0};
use windows_sys::Win32::System::{
    LibraryLoader::LOAD_LIBRARY_SEARCH_SYSTEM32,
    Memory::{
        FILE_MAP_READ, MEM_COMMIT, MEMORY_BASIC_INFORMATION, MapViewOfFile, OpenFileMappingW,
        UnmapViewOfFile, VirtualQuery,
    },
    Power::{CallNtPowerInformation, PROCESSOR_POWER_INFORMATION, ProcessorInformation},
    SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX},
    Threading::{
        ALL_PROCESSOR_GROUPS, GetActiveProcessorCount, GetSystemTimes, MUTEX_MODIFY_STATE,
        OpenMutexW, ReleaseMutex, SYNCHRONIZATION_SYNCHRONIZE, WaitForSingleObject,
    },
};
use windows_sys::core::w;

pub struct Sensors {
    previous: Option<CpuTimes>,
    processors: Vec<PROCESSOR_POWER_INFORMATION>,
    gpu: Option<Nvml>,
}

#[derive(Default)]
pub struct Stats {
    pub cpu_temp: Option<f32>,
    pub cpu_load: Option<f32>,
    pub cpu_mhz: Option<f32>,
    pub gpu_temp: Option<f32>,
    pub gpu_load: Option<f32>,
    pub gpu_mhz: Option<f32>,
    pub ram_load: Option<f32>,
}

impl Sensors {
    pub fn new() -> Self {
        let threads = unsafe { GetActiveProcessorCount(ALL_PROCESSOR_GROUPS) };
        let gpu = if cfg!(feature = "experimental-nvml") {
            Nvml::open()
        } else {
            None
        };
        Self {
            previous: CpuTimes::read(),
            processors: vec![PROCESSOR_POWER_INFORMATION::default(); threads as usize],
            gpu,
        }
    }

    pub fn sample(&mut self) -> Stats {
        let now = CpuTimes::read();
        let mut stats = Stats {
            cpu_load: now.zip(self.previous).and_then(|(n, p)| n.load_since(p)),
            cpu_mhz: processor_mhz(&mut self.processors),
            cpu_temp: hwinfo(),
            ram_load: physical_memory().map(|(total, used)| 100.0 * used as f32 / total as f32),
            ..Default::default()
        };
        self.previous = now;
        if let Some(gpu) = &self.gpu {
            gpu.sample(&mut stats);
        }
        stats
    }
}

#[derive(Clone, Copy)]
struct CpuTimes {
    idle: u64,
    total: u64,
}

impl CpuTimes {
    fn read() -> Option<Self> {
        let [mut idle, mut kernel, mut user] = [FILETIME::default(); 3];
        if unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) } == 0 {
            return None;
        }
        let ticks = |t: FILETIME| ((t.dwHighDateTime as u64) << 32) | t.dwLowDateTime as u64;
        // GetSystemTimes includes idle time in kernel time.
        Some(Self {
            idle: ticks(idle),
            total: ticks(kernel) + ticks(user),
        })
    }

    fn load_since(self, before: Self) -> Option<f32> {
        let elapsed = self.total.checked_sub(before.total)?;
        let busy = elapsed.checked_sub(self.idle.checked_sub(before.idle)?)?;
        (elapsed != 0).then(|| 100.0 * busy as f32 / elapsed as f32)
    }
}

fn processor_mhz(info: &mut [PROCESSOR_POWER_INFORMATION]) -> Option<f32> {
    if info.is_empty() {
        return None;
    }
    let status = unsafe {
        CallNtPowerInformation(
            ProcessorInformation,
            null(),
            0,
            info.as_mut_ptr().cast(),
            size_of_val(info) as u32,
        )
    };
    if status != 0 {
        return None;
    }
    // Mean Windows-reported P-state frequency, not a measured boost peak.
    let sum = info.iter().map(|p| p.CurrentMhz as u64).sum::<u64>();
    (sum > 0).then(|| sum as f32 / info.len() as f32)
}

fn physical_memory() -> Option<(u64, u64)> {
    let mut m = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    if unsafe { GlobalMemoryStatusEx(&mut m) } == 0 || m.ullTotalPhys == 0 {
        return None;
    }
    Some((m.ullTotalPhys, m.ullTotalPhys.checked_sub(m.ullAvailPhys)?))
}

// NVML enumerates NVIDIA adapters only, so an AMD iGPU cannot displace the discrete GPU.
type Device = *mut c_void;
type Operation = unsafe extern "C" fn() -> u32;
type Reading = unsafe extern "C" fn(Device, u32, *mut u32) -> u32;

#[repr(C)]
#[derive(Default)]
struct Utilization {
    gpu: u32,
    memory: u32,
}

struct Nvml {
    _library: Library,
    device: Device,
    shutdown: Operation,
    temperature: Reading,
    clock: Reading,
    utilization: unsafe extern "C" fn(Device, *mut Utilization) -> u32,
}

impl Nvml {
    fn open() -> Option<Self> {
        // DCH drivers install NVML in System32. Never search the CWD or PATH.
        // The module owns all these NVML C entry points until after shutdown.
        unsafe {
            let library =
                Library::load_with_flags("nvml.dll", LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
            let init: Operation = *library.get(b"nvmlInit_v2").ok()?;
            let shutdown: Operation = *library.get(b"nvmlShutdown").ok()?;
            let by_index: unsafe extern "C" fn(u32, *mut Device) -> u32 =
                *library.get(b"nvmlDeviceGetHandleByIndex_v2").ok()?;
            let temperature = *library.get(b"nvmlDeviceGetTemperature").ok()?;
            let clock = *library.get(b"nvmlDeviceGetClockInfo").ok()?;
            let utilization = *library.get(b"nvmlDeviceGetUtilizationRates").ok()?;
            if init() != 0 {
                return None;
            }
            let mut device = null_mut();
            if by_index(0, &mut device) != 0 {
                shutdown();
                return None;
            }
            Some(Self {
                _library: library,
                device,
                shutdown,
                temperature,
                clock,
                utilization,
            })
        }
    }

    fn sample(&self, stats: &mut Stats) {
        let mut value = 0;
        let mut utilization = Utilization::default();
        // Both NVML_TEMPERATURE_GPU and NVML_CLOCK_GRAPHICS are selector 0.
        unsafe {
            stats.gpu_temp =
                ((self.temperature)(self.device, 0, &mut value) == 0).then_some(value as f32);
            stats.gpu_mhz = ((self.clock)(self.device, 0, &mut value) == 0).then_some(value as f32);
            stats.gpu_load = ((self.utilization)(self.device, &mut utilization) == 0
                && utilization.gpu <= 100)
                .then_some(utilization.gpu as f32);
        }
    }
}

impl Drop for Nvml {
    fn drop(&mut self) {
        unsafe { (self.shutdown)() };
    }
}

// HWiNFO Shared Memory Interface v2 (hwisenssm2.h). Reopen each poll so enabling
// sharing, restarting the provider, or disabling sharing takes effect without a restart.
fn hwinfo() -> Option<f32> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
    unsafe {
        let file = OpenFileMappingW(FILE_MAP_READ, 0, w!("Global\\HWiNFO_SENS_SM2"));
        if file.is_null() {
            return None;
        }
        let view = MapViewOfFile(file, FILE_MAP_READ, 0, 0, 0);
        CloseHandle(file);
        if view.Value.is_null() {
            return None;
        }
        let mut region = MEMORY_BASIC_INFORMATION::default();
        let result = if VirtualQuery(view.Value, &mut region, size_of_val(&region)) != 0
            && region.State == MEM_COMMIT
        {
            let sm = SharedMemory {
                base: view.Value.cast(),
                len: region.RegionSize,
            };
            let mutex = OpenMutexW(
                SYNCHRONIZATION_SYNCHRONIZE | MUTEX_MODIFY_STATE,
                0,
                w!("Global\\HWiNFO_SM2_MUTEX"),
            );
            if mutex.is_null() {
                // Elevated providers can grant read-only mapping access but deny mutex access.
                sm.package(now)
            } else {
                let result = match WaitForSingleObject(mutex, 10) {
                    WAIT_OBJECT_0 | WAIT_ABANDONED => {
                        let reading = sm.package(now);
                        ReleaseMutex(mutex);
                        reading
                    }
                    _ => None,
                };
                CloseHandle(mutex);
                result
            }
        } else {
            None
        };
        UnmapViewOfFile(view);
        result
    }
}

struct SharedMemory {
    base: *const u8,
    len: usize,
}

impl SharedMemory {
    fn read<const N: usize>(&self, offset: usize) -> Option<[u8; N]> {
        if offset.checked_add(N)? > self.len {
            return None;
        }
        // The view stays mapped throughout package(). Avoid references to mutable
        // external memory. Byte arrays have alignment 1, including packed doubles.
        Some(unsafe { self.base.add(offset).cast::<[u8; N]>().read_volatile() })
    }

    fn package(&self, now: u64) -> Option<f32> {
        let header = self.read::<48>(0)?;
        let word = |i: usize| u32::from_le_bytes(header[i..i + 4].try_into().unwrap()) as usize;
        if &header[..4] != b"HWiS" || !matches!(word(4), 1 | 2) {
            return None;
        }
        let polled = u64::from_le_bytes(header[12..20].try_into().unwrap());
        let period_ms = if word(8) >= 1 { word(44) as u64 } else { 0 };
        if now.abs_diff(polled) > (3 * period_ms).div_ceil(1000).clamp(10, 120) {
            return None;
        }
        let (sensors, sensor_size, sensor_count) = (word(20), word(24), word(28));
        let (rows, stride, count) = (word(32), word(36), word(40));
        // Validate both variable-stride tables before walking the mapping. v2 appends
        // localized strings; the original English labels stay at the v1 offsets.
        if sensors < 44
            || sensor_size < 264
            || stride < 316
            || sensors.checked_add(sensor_count.checked_mul(sensor_size)?)? > rows
            || rows.checked_add(count.checked_mul(stride)?)? > self.len
        {
            return None;
        }
        for index in 0..count {
            let row = rows + index * stride;
            let kind = u32::from_le_bytes(self.read(row)?);
            if kind != 1 {
                continue;
            }
            let owner = u32::from_le_bytes(self.read(row + 4)?) as usize;
            if owner >= sensor_count
                || &self.read::<8>(sensors + owner * sensor_size + 8)? != b"CPU [#0]"
            {
                continue;
            }
            let label = self.read::<32>(row + 12)?;
            let label = label.split(|&b| b == 0).next()?;
            if !matches!(label, b"CPU (Tctl/Tdie)" | b"CPU Package") {
                continue;
            }
            let unit = self.read::<16>(row + 268)?;
            let unit = unit.split(|&b| b == 0).next()?;
            let raw = self.read::<8>(row + 284)?;
            let value = f64::from_le_bytes(raw) as f32;
            if !value.is_finite() || self.read::<8>(row + 284)? != raw {
                continue;
            }
            let c = match unit.last() {
                Some(b'C') => value,
                Some(b'F') => (value - 32.0) / 1.8,
                _ => continue,
            };
            if (-273.15..=200.0).contains(&c) {
                return (self.read::<48>(0)? == header).then_some(c);
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_load_handles_idle_intervals_and_counter_discontinuities() {
        let start = CpuTimes {
            idle: 20,
            total: 100,
        };
        let load = |idle, total| CpuTimes { idle, total }.load_since(start);
        assert_eq!(load(95, 200), Some(25.0));
        assert_eq!(load(120, 200), Some(0.0));
        assert_eq!(load(20, 100), None);
        assert_eq!(load(19, 150), None);
        assert_eq!(load(120, 150), None);
    }

    #[test]
    fn hwinfo_checks_owner_freshness_units_and_bounds() {
        let mut buf = [0u8; 48 + 392 + 460];
        buf[..4].copy_from_slice(b"HWiS");
        for (offset, word) in [
            (4, 2u32),
            (12, 100),
            (20, 48),
            (24, 392),
            (28, 1),
            (32, 440),
            (36, 460),
            (40, 1),
            (440, 1),
        ] {
            buf[offset..offset + 4].copy_from_slice(&word.to_le_bytes());
        }
        buf[56..64].copy_from_slice(b"CPU [#0]");
        let label = b"CPU (Tctl/Tdie)";
        buf[452..452 + label.len()].copy_from_slice(label);
        buf[708..710].copy_from_slice(b"\xb0F");
        buf[724..732].copy_from_slice(&140f64.to_le_bytes());
        let read = |buf: &[u8], now| {
            SharedMemory {
                base: buf.as_ptr(),
                len: buf.len(),
            }
            .package(now)
        };
        assert_eq!(read(&buf, 102), Some(60.0));
        assert_eq!(read(&buf, 200), None);
        assert_eq!(read(&buf[..899], 102), None);
        buf[56] = b'G';
        assert_eq!(read(&buf, 102), None);
        buf[56] = b'C';
        buf[40..44].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(read(&buf, 102), None);
    }
}
