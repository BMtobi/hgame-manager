//! Win32 Real-Time Process Memory Scanner, RGSS Fixnum (2x+1) Scanner & Value Freezer.

use std::collections::HashMap;
use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE, STILL_ACTIVE};
use windows_sys::Win32::System::Diagnostics::Debug::{ReadProcessMemory, WriteProcessMemory};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Memory::{
    VirtualQueryEx, MEMORY_BASIC_INFORMATION, MEM_COMMIT, PAGE_EXECUTE_READWRITE,
    PAGE_EXECUTE_WRITECOPY, PAGE_GUARD, PAGE_READWRITE, PAGE_WRITECOPY,
};
use windows_sys::Win32::System::Threading::{
    GetExitCodeProcess, OpenProcess, PROCESS_QUERY_INFORMATION, PROCESS_VM_OPERATION,
    PROCESS_VM_READ, PROCESS_VM_WRITE,
};

use crate::error::{CheatError, CheatResult};

const PROCESS_ALL_RW: u32 =
    PROCESS_QUERY_INFORMATION | PROCESS_VM_OPERATION | PROCESS_VM_READ | PROCESS_VM_WRITE;

const WRITABLE_MASKS: u32 =
    PAGE_READWRITE | PAGE_WRITECOPY | PAGE_EXECUTE_READWRITE | PAGE_EXECUTE_WRITECOPY;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScanValueType {
    Int32,
    RgssFixnum,
    Int16,
    Int64,
    Float,
    Double,
}

impl ScanValueType {
    pub fn from_str_key(s: &str) -> Self {
        match s {
            "rgss_fixnum" => Self::RgssFixnum,
            "int16" => Self::Int16,
            "int64" => Self::Int64,
            "float" => Self::Float,
            "double" => Self::Double,
            _ => Self::Int32,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Int32 => "Int32 (4 bytes)",
            Self::RgssFixnum => "RGSS Fixnum (2x+1)",
            Self::Int16 => "Int16 (2 bytes)",
            Self::Int64 => "Int64 (8 bytes)",
            Self::Float => "Float (4 bytes)",
            Self::Double => "Double (8 bytes)",
        }
    }

    pub fn size(self) -> usize {
        match self {
            Self::Int16 => 2,
            Self::Int64 | Self::Double => 8,
            Self::Int32 | Self::RgssFixnum | Self::Float => 4,
        }
    }

    pub fn pack(self, val: f64) -> Vec<u8> {
        match self {
            Self::RgssFixnum => {
                let raw_i = ((val as i64) << 1) | 1;
                (raw_i as i32).to_le_bytes().to_vec()
            }
            Self::Int32 => (val as i32).to_le_bytes().to_vec(),
            Self::Int16 => (val as i16).to_le_bytes().to_vec(),
            Self::Int64 => (val as i64).to_le_bytes().to_vec(),
            Self::Float => (val as f32).to_le_bytes().to_vec(),
            Self::Double => val.to_le_bytes().to_vec(),
        }
    }

    pub fn unpack(self, raw: &[u8]) -> Option<f64> {
        match self {
            Self::RgssFixnum if raw.len() >= 4 => {
                let v = i32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]);
                Some((v >> 1) as f64)
            }
            Self::Int32 if raw.len() >= 4 => {
                let v = i32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]);
                Some(v as f64)
            }
            Self::Int16 if raw.len() >= 2 => {
                let v = i16::from_le_bytes([raw[0], raw[1]]);
                Some(v as f64)
            }
            Self::Int64 if raw.len() >= 8 => {
                let v = i64::from_le_bytes([
                    raw[0], raw[1], raw[2], raw[3], raw[4], raw[5], raw[6], raw[7],
                ]);
                Some(v as f64)
            }
            Self::Float if raw.len() >= 4 => {
                let v = f32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]);
                Some(((v as f64) * 10000.0).round() / 10000.0)
            }
            Self::Double if raw.len() >= 8 => {
                let v = f64::from_le_bytes([
                    raw[0], raw[1], raw[2], raw[3], raw[4], raw[5], raw[6], raw[7],
                ]);
                Some((v * 10000.0).round() / 10000.0)
            }
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScanComparison {
    Exact,
    Increased,
    Decreased,
    Changed,
    Unchanged,
}

#[derive(Debug, Clone)]
pub struct ProcessInfo {
    pub pid: u32,
    pub name: String,
    pub is_game: bool,
}

#[derive(Debug, Clone)]
pub struct ScanCandidate {
    pub address: usize,
    pub prev_value: f64,
    pub current_value: f64,
}

#[derive(Debug, Clone)]
pub struct FrozenEntry {
    pub value_type: ScanValueType,
    pub value: f64,
    pub label: String,
}

pub(crate) struct SafeHandle(HANDLE);

// SAFETY: Win32 kernel process/snapshot HANDLEs are process-wide opaque tokens safe to share
// across threads for concurrent ReadProcessMemory/WriteProcessMemory/GetExitCodeProcess calls;
// CloseHandle is invoked exactly once when the owning SafeHandle/Arc is dropped.
unsafe impl Send for SafeHandle {}
unsafe impl Sync for SafeHandle {}

impl Drop for SafeHandle {
    fn drop(&mut self) {
        if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
            // SAFETY: Handle is owned exclusively by this SafeHandle and valid until drop.
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

fn is_process_alive(hproc: &SafeHandle) -> bool {
    let mut exit_code: u32 = 0;
    // SAFETY: `hproc.0` is a valid process handle opened with PROCESS_QUERY_INFORMATION.
    let ok = unsafe { GetExitCodeProcess(hproc.0, &mut exit_code) };
    ok != 0 && exit_code == STILL_ACTIVE as u32
}

fn open_process_rw(pid: u32) -> CheatResult<SafeHandle> {
    let h = unsafe { OpenProcess(PROCESS_ALL_RW, 0, pid) };
    if h.is_null() || h == INVALID_HANDLE_VALUE {
        return Err(CheatError::Memory(format!(
            "無法開啟處理程序 PID={pid} (請確認程式正在執行且權限足夠)"
        )));
    }
    Ok(SafeHandle(h))
}

pub fn list_running_processes(filter_games_only: bool) -> Vec<ProcessInfo> {
    let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snap.is_null() || snap == INVALID_HANDLE_VALUE {
        return Vec::new();
    }
    let _guard = SafeHandle(snap);

    let game_keywords = [
        "game.exe",
        "stdrt.exe",
        "lostlife",
        "nw.exe",
        "startup.exe",
        "castle_of_temptation",
        "enkofantasy",
        "guns of succubus",
        "hospital seduction",
        "hroom",
        "imperialharem",
        "witch",
        "何でも屋",
        "万事屋",
    ];

    let mut pe: PROCESSENTRY32W = unsafe { zeroed() };
    pe.dwSize = size_of::<PROCESSENTRY32W>() as u32;

    let mut procs = Vec::new();
    let mut ok = unsafe { Process32FirstW(snap, &mut pe) };
    while ok != 0 {
        let nul_pos = pe
            .szExeFile
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(pe.szExeFile.len());
        let name = String::from_utf16_lossy(&pe.szExeFile[..nul_pos]);
        let nl = name.to_lowercase();
        let is_game = game_keywords.iter().any(|k| nl.contains(k));
        if !filter_games_only || is_game {
            procs.push(ProcessInfo {
                pid: pe.th32ProcessID,
                name,
                is_game,
            });
        }
        ok = unsafe { Process32NextW(snap, &mut pe) };
    }

    procs.sort_by(|a, b| {
        (!a.is_game)
            .cmp(&(!b.is_game))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    procs
}

fn write_value_with_handle(
    hproc: &SafeHandle,
    address: usize,
    value: f64,
    vtype: ScanValueType,
) -> bool {
    if !value.is_finite() {
        return false;
    }
    let payload = vtype.pack(value);
    let mut written: usize = 0;
    // SAFETY: `hproc.0` is a valid persistent process handle; `payload` lives for the call.
    let ok = unsafe {
        WriteProcessMemory(
            hproc.0,
            address as *const c_void,
            payload.as_ptr() as *const c_void,
            payload.len(),
            &mut written,
        )
    };
    ok != 0 && written == payload.len()
}

pub struct MemoryScanner {
    pub pid: u32,
    pub value_type: ScanValueType,
    pub candidates: Vec<ScanCandidate>,
    proc_handle: Option<Arc<SafeHandle>>,
    frozen: Arc<Mutex<HashMap<usize, FrozenEntry>>>,
    stop_flag: Arc<AtomicBool>,
    freeze_started: AtomicBool,
}

impl MemoryScanner {
    pub fn new(pid: u32, value_type: ScanValueType) -> Self {
        let proc_handle = open_process_rw(pid).ok().map(Arc::new);
        Self {
            pid,
            value_type,
            candidates: Vec::new(),
            proc_handle,
            frozen: Arc::new(Mutex::new(HashMap::new())),
            stop_flag: Arc::new(AtomicBool::new(false)),
            freeze_started: AtomicBool::new(false),
        }
    }

    fn ensure_handle(&self) -> CheatResult<Arc<SafeHandle>> {
        if let Some(ref h) = self.proc_handle {
            if is_process_alive(h) {
                return Ok(Arc::clone(h));
            }
            return Err(CheatError::Memory(format!(
                "目標進程 (PID={}) 已結束，請重新選擇進程",
                self.pid
            )));
        }
        Err(CheatError::Memory(format!(
            "無法開啟目標進程 (PID={})，請確認權限或進程是否仍在執行",
            self.pid
        )))
    }

    fn ensure_freeze_worker(&self) {
        if self
            .freeze_started
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }
        let Ok(hproc) = self.ensure_handle() else {
            self.freeze_started.store(false, Ordering::Release);
            return;
        };
        let frozen_bg = Arc::clone(&self.frozen);
        let stop_bg = Arc::clone(&self.stop_flag);
        thread::spawn(move || {
            while !stop_bg.load(Ordering::Relaxed) {
                if !is_process_alive(&hproc) {
                    // Target exited: clear freezes and terminate worker to guarantee zero PID reuse risk
                    if let Ok(mut map) = frozen_bg.lock() {
                        map.clear();
                    }
                    break;
                }
                let snapshot: Vec<(usize, ScanValueType, f64)> = match frozen_bg.lock() {
                    Ok(map) => map
                        .iter()
                        .map(|(&addr, e)| (addr, e.value_type, e.value))
                        .collect(),
                    Err(_) => Vec::new(),
                };
                for (addr, vt, val) in snapshot {
                    let _ = write_value_with_handle(&hproc, addr, val, vt);
                }
                thread::sleep(Duration::from_millis(100));
            }
        });
    }

    pub fn first_scan(
        &mut self,
        target_value: f64,
        value_type: Option<ScanValueType>,
        aligned: bool,
        max_results: usize,
    ) -> CheatResult<usize> {
        if !target_value.is_finite() {
            return Err(CheatError::Memory(
                "掃描數值必須為有限實數（不可為 NaN 或 Infinity）".to_string(),
            ));
        }
        if let Some(vt) = value_type {
            self.value_type = vt;
        }
        self.candidates.clear();
        let hproc = self.ensure_handle()?;
        let found = Self::run_first_scan_on_handle(
            &hproc,
            target_value,
            self.value_type,
            aligned,
            max_results,
        );
        self.candidates = found;
        Ok(self.candidates.len())
    }

    /// Run a chunked (4 MB) first scan on a persistent handle; safe to invoke on a background thread.
    pub(crate) fn run_first_scan_on_handle(
        hproc: &SafeHandle,
        target_value: f64,
        vtype: ScanValueType,
        aligned: bool,
        max_results: usize,
    ) -> Vec<ScanCandidate> {
        const CHUNK_SIZE: usize = 4 * 1024 * 1024;
        let pattern = vtype.pack(target_value);
        let pat_len = pattern.len();
        let step = if aligned { vtype.size() } else { 1 };
        let is_float = matches!(vtype, ScanValueType::Float | ScanValueType::Double);

        let mut results = Vec::new();
        let mut buf = vec![0u8; CHUNK_SIZE];
        let mut addr: usize = 0;
        let max_addr: usize = 0x7FFF_FFFF_FFFF;
        // SAFETY: MEMORY_BASIC_INFORMATION is plain-old-data.
        let mut mbi: MEMORY_BASIC_INFORMATION = unsafe { zeroed() };
        let mbi_size = size_of::<MEMORY_BASIC_INFORMATION>();

        while addr < max_addr && results.len() < max_results {
            // SAFETY: `hproc.0` is a valid persistent process handle.
            let res = unsafe { VirtualQueryEx(hproc.0, addr as *const c_void, &mut mbi, mbi_size) };
            if res == 0 {
                break;
            }
            let base = mbi.BaseAddress as usize;
            let size = mbi.RegionSize;
            if mbi.State == MEM_COMMIT
                && (mbi.Protect & WRITABLE_MASKS) != 0
                && (mbi.Protect & PAGE_GUARD) == 0
                && size >= pat_len
            {
                let mut offset = 0usize;
                while offset < size && results.len() < max_results {
                    let chunk_len = (size - offset).min(CHUNK_SIZE);
                    let mut bytes_read: usize = 0;
                    // SAFETY: `buf` has length `CHUNK_SIZE >= chunk_len`.
                    let ok = unsafe {
                        ReadProcessMemory(
                            hproc.0,
                            (base + offset) as *const c_void,
                            buf.as_mut_ptr() as *mut c_void,
                            chunk_len,
                            &mut bytes_read,
                        )
                    };
                    if ok != 0 && bytes_read >= pat_len {
                        let slice = &buf[..bytes_read];
                        let mut i = 0usize;
                        while i + pat_len <= slice.len() {
                            let matched = if is_float {
                                vtype.unpack(&slice[i..i + pat_len]).is_some_and(|v| {
                                    v.is_finite() && (v - target_value).abs() < 0.01
                                })
                            } else {
                                &slice[i..i + pat_len] == pattern.as_slice()
                            };
                            if matched {
                                results.push(ScanCandidate {
                                    address: base + offset + i,
                                    prev_value: target_value,
                                    current_value: target_value,
                                });
                                if results.len() >= max_results {
                                    break;
                                }
                            }
                            i += step;
                        }
                    }
                    offset += chunk_len;
                }
            }
            let next_addr = base.saturating_add(size);
            if next_addr <= addr {
                break;
            }
            addr = next_addr;
        }
        results
    }

    pub(crate) fn clone_handle(&self) -> CheatResult<Arc<SafeHandle>> {
        self.ensure_handle()
    }

    pub fn next_scan(
        &mut self,
        target_value: Option<f64>,
        comparison: ScanComparison,
    ) -> CheatResult<usize> {
        if let Some(tv) = target_value {
            if !tv.is_finite() {
                return Err(CheatError::Memory("掃描數值必須為有限實數".to_string()));
            }
        }
        if self.candidates.is_empty() {
            return Ok(0);
        }
        let hproc = self.ensure_handle()?;
        let prev = std::mem::take(&mut self.candidates);
        self.candidates =
            Self::run_next_scan_on_handle(&hproc, prev, self.value_type, target_value, comparison);
        Ok(self.candidates.len())
    }

    pub(crate) fn run_next_scan_on_handle(
        hproc: &SafeHandle,
        candidates: Vec<ScanCandidate>,
        vtype: ScanValueType,
        target_value: Option<f64>,
        comparison: ScanComparison,
    ) -> Vec<ScanCandidate> {
        let sz = vtype.size();
        let mut buf = vec![0u8; sz];
        let mut kept = Vec::new();

        for mut cand in candidates {
            let mut bytes_read: usize = 0;
            // SAFETY: `hproc.0` is a valid persistent process handle.
            let ok = unsafe {
                ReadProcessMemory(
                    hproc.0,
                    cand.address as *const c_void,
                    buf.as_mut_ptr() as *mut c_void,
                    sz,
                    &mut bytes_read,
                )
            };
            if ok != 0 && bytes_read == sz {
                if vtype == ScanValueType::RgssFixnum {
                    let raw_int = i32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]);
                    if (raw_int & 1) == 0 {
                        continue;
                    }
                }
                if let Some(cur) = vtype.unpack(&buf) {
                    let matched = match comparison {
                        ScanComparison::Exact => {
                            if let Some(tv) = target_value {
                                match vtype {
                                    ScanValueType::Float | ScanValueType::Double => {
                                        cur.is_finite() && (cur - tv).abs() < 0.01
                                    }
                                    _ => (cur as i64) == (tv as i64),
                                }
                            } else {
                                false
                            }
                        }
                        ScanComparison::Increased => cur > cand.current_value,
                        ScanComparison::Decreased => cur < cand.current_value,
                        ScanComparison::Changed => (cur - cand.current_value).abs() > f64::EPSILON,
                        ScanComparison::Unchanged => {
                            (cur - cand.current_value).abs() <= f64::EPSILON
                        }
                    };
                    if matched {
                        cand.prev_value = cand.current_value;
                        cand.current_value = cur;
                        kept.push(cand);
                    }
                }
            }
        }
        kept
    }

    #[allow(dead_code)]
    pub fn read_value(&self, address: usize, vtype: Option<ScanValueType>) -> Option<f64> {
        let vt = vtype.unwrap_or(self.value_type);
        let sz = vt.size();
        let hproc = self.ensure_handle().ok()?;
        let mut buf = vec![0u8; sz];
        let mut bytes_read: usize = 0;
        // SAFETY: `hproc.0` is a valid persistent process handle.
        let ok = unsafe {
            ReadProcessMemory(
                hproc.0,
                address as *const c_void,
                buf.as_mut_ptr() as *mut c_void,
                sz,
                &mut bytes_read,
            )
        };
        if ok != 0 && bytes_read == sz {
            vt.unpack(&buf)
        } else {
            None
        }
    }

    pub fn write_value(&self, address: usize, value: f64, vtype: Option<ScanValueType>) -> bool {
        let Ok(hproc) = self.ensure_handle() else {
            return false;
        };
        write_value_with_handle(&hproc, address, value, vtype.unwrap_or(self.value_type))
    }

    pub fn freeze_address(
        &self,
        address: usize,
        value: f64,
        label: String,
        vtype: Option<ScanValueType>,
    ) {
        if !value.is_finite() {
            return;
        }
        let vt = vtype.unwrap_or(self.value_type);
        if let Ok(mut map) = self.frozen.lock() {
            map.insert(
                address,
                FrozenEntry {
                    value_type: vt,
                    value,
                    label,
                },
            );
        }
        let _ = self.write_value(address, value, Some(vt));
        self.ensure_freeze_worker();
    }

    pub fn unfreeze_address(&self, address: usize) {
        if let Ok(mut map) = self.frozen.lock() {
            map.remove(&address);
        }
    }

    pub fn frozen_list(&self) -> Vec<(usize, FrozenEntry)> {
        match self.frozen.lock() {
            Ok(map) => {
                let mut v: Vec<_> = map.iter().map(|(&k, e)| (k, e.clone())).collect();
                v.sort_by_key(|(k, _)| *k);
                v
            }
            Err(_) => Vec::new(),
        }
    }
}

impl Drop for MemoryScanner {
    fn drop(&mut self) {
        // Non-blocking signal: background freeze worker exits cleanly on next tick without stalling UI
        self.stop_flag.store(true, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_self_process_memory_scan_and_write() {
        let mut target: i32 = 135_792_468;
        let ptr = &mut target as *mut i32 as usize;
        let pid = std::process::id();

        let mut scanner = MemoryScanner::new(pid, ScanValueType::Int32);
        let n1 = scanner
            .first_scan(135_792_468.0, None, true, 50_000)
            .unwrap();
        assert!(n1 >= 1);

        // Mutate target and narrow down with next_scan
        unsafe {
            std::ptr::write_volatile(&mut target, 246_813_579);
        }
        let n2 = scanner
            .next_scan(Some(246_813_579.0), ScanComparison::Exact)
            .unwrap();
        assert!(n2 >= 1);
        assert!(scanner.candidates.iter().any(|c| c.address == ptr));

        assert!(scanner.write_value(ptr, 999_999.0, None));
        let after = unsafe { std::ptr::read_volatile(&target) };
        assert_eq!(after, 999_999);
    }
}
