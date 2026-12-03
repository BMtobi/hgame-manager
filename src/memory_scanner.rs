//! Win32 Real-Time Process Memory Scanner, RGSS Fixnum (2x+1) Scanner & Value Freezer.

use std::collections::HashMap;
use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Diagnostics::Debug::{ReadProcessMemory, WriteProcessMemory};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Memory::{
    VirtualQueryEx, MEMORY_BASIC_INFORMATION, MEM_COMMIT, PAGE_EXECUTE_READWRITE,
    PAGE_EXECUTE_WRITECOPY, PAGE_GUARD, PAGE_READWRITE, PAGE_WRITECOPY,
};
use windows_sys::Win32::System::Threading::{
    OpenProcess, PROCESS_QUERY_INFORMATION, PROCESS_VM_OPERATION, PROCESS_VM_READ, PROCESS_VM_WRITE,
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

struct HandleGuard(HANDLE);

impl Drop for HandleGuard {
    fn drop(&mut self) {
        if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

fn open_process_rw(pid: u32) -> CheatResult<HandleGuard> {
    let h = unsafe { OpenProcess(PROCESS_ALL_RW, 0, pid) };
    if h.is_null() || h == INVALID_HANDLE_VALUE {
        return Err(CheatError::Memory(format!(
            "無法開啟處理程序 PID={pid} (請確認程式正在執行且權限足夠)"
        )));
    }
    Ok(HandleGuard(h))
}

pub fn list_running_processes(filter_games_only: bool) -> Vec<ProcessInfo> {
    let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snap.is_null() || snap == INVALID_HANDLE_VALUE {
        return Vec::new();
    }
    let _guard = HandleGuard(snap);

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

fn write_value_direct(pid: u32, address: usize, value: f64, vtype: ScanValueType) -> bool {
    let Ok(hproc) = open_process_rw(pid) else {
        return false;
    };
    let payload = vtype.pack(value);
    let mut written: usize = 0;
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
    frozen: Arc<Mutex<HashMap<usize, FrozenEntry>>>,
    stop_flag: Arc<AtomicBool>,
    freeze_thread: Option<JoinHandle<()>>,
}

impl MemoryScanner {
    pub fn new(pid: u32, value_type: ScanValueType) -> Self {
        let frozen: Arc<Mutex<HashMap<usize, FrozenEntry>>> = Arc::new(Mutex::new(HashMap::new()));
        let stop_flag = Arc::new(AtomicBool::new(false));

        let frozen_bg = Arc::clone(&frozen);
        let stop_bg = Arc::clone(&stop_flag);
        let handle = thread::spawn(move || {
            while !stop_bg.load(Ordering::Relaxed) {
                let snapshot: Vec<(usize, ScanValueType, f64)> = match frozen_bg.lock() {
                    Ok(map) => map
                        .iter()
                        .map(|(&addr, e)| (addr, e.value_type, e.value))
                        .collect(),
                    Err(_) => Vec::new(),
                };
                for (addr, vt, val) in snapshot {
                    let _ = write_value_direct(pid, addr, val, vt);
                }
                thread::sleep(Duration::from_millis(100));
            }
        });

        Self {
            pid,
            value_type,
            candidates: Vec::new(),
            frozen,
            stop_flag,
            freeze_thread: Some(handle),
        }
    }

    pub fn first_scan(
        &mut self,
        target_value: f64,
        value_type: Option<ScanValueType>,
        aligned: bool,
        max_results: usize,
    ) -> CheatResult<usize> {
        if let Some(vt) = value_type {
            self.value_type = vt;
        }
        self.candidates.clear();
        let pattern = self.value_type.pack(target_value);
        let step = if aligned { self.value_type.size() } else { 1 };

        let hproc = open_process_rw(self.pid)?;
        let mut addr: usize = 0;
        let max_addr: usize = 0x7FFF_FFFF_FFFF;
        let mut mbi: MEMORY_BASIC_INFORMATION = unsafe { zeroed() };
        let mbi_size = size_of::<MEMORY_BASIC_INFORMATION>();

        while addr < max_addr && self.candidates.len() < max_results {
            let res = unsafe { VirtualQueryEx(hproc.0, addr as *const c_void, &mut mbi, mbi_size) };
            if res == 0 {
                break;
            }
            let base = mbi.BaseAddress as usize;
            let size = mbi.RegionSize;
            if mbi.State == MEM_COMMIT
                && (mbi.Protect & WRITABLE_MASKS) != 0
                && (mbi.Protect & PAGE_GUARD) == 0
                && size > 0
                && size <= 64 * 1024 * 1024
            {
                let mut buf = vec![0u8; size];
                let mut bytes_read: usize = 0;
                let ok = unsafe {
                    ReadProcessMemory(
                        hproc.0,
                        base as *const c_void,
                        buf.as_mut_ptr() as *mut c_void,
                        size,
                        &mut bytes_read,
                    )
                };
                if ok != 0 && bytes_read >= pattern.len() {
                    let slice = &buf[..bytes_read];
                    let mut i = 0usize;
                    while i + pattern.len() <= slice.len() {
                        if &slice[i..i + pattern.len()] == pattern.as_slice() {
                            self.candidates.push(ScanCandidate {
                                address: base + i,
                                prev_value: target_value,
                                current_value: target_value,
                            });
                            if self.candidates.len() >= max_results {
                                break;
                            }
                        }
                        i += step;
                    }
                }
            }
            let next_addr = base.saturating_add(size);
            if next_addr <= addr {
                break;
            }
            addr = next_addr;
        }

        Ok(self.candidates.len())
    }

    pub fn next_scan(
        &mut self,
        target_value: Option<f64>,
        comparison: ScanComparison,
    ) -> CheatResult<usize> {
        if self.candidates.is_empty() {
            return Ok(0);
        }
        let sz = self.value_type.size();
        let hproc = open_process_rw(self.pid)?;
        let mut buf = vec![0u8; sz];
        let mut kept = Vec::new();

        for mut cand in self.candidates.drain(..) {
            let mut bytes_read: usize = 0;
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
                if self.value_type == ScanValueType::RgssFixnum {
                    let raw_int = i32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]);
                    if (raw_int & 1) == 0 {
                        continue;
                    }
                }
                if let Some(cur) = self.value_type.unpack(&buf) {
                    let matched = match comparison {
                        ScanComparison::Exact => {
                            if let Some(tv) = target_value {
                                match self.value_type {
                                    ScanValueType::Float | ScanValueType::Double => {
                                        (cur - tv).abs() < 0.01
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

        self.candidates = kept;
        Ok(self.candidates.len())
    }

    #[allow(dead_code)]
    pub fn read_value(&self, address: usize, vtype: Option<ScanValueType>) -> Option<f64> {
        let vt = vtype.unwrap_or(self.value_type);
        let sz = vt.size();
        let hproc = open_process_rw(self.pid).ok()?;
        let mut buf = vec![0u8; sz];
        let mut bytes_read: usize = 0;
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
        write_value_direct(self.pid, address, value, vtype.unwrap_or(self.value_type))
    }

    pub fn freeze_address(
        &self,
        address: usize,
        value: f64,
        label: String,
        vtype: Option<ScanValueType>,
    ) {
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
        let _ = write_value_direct(self.pid, address, value, vt);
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
        self.stop_flag.store(true, Ordering::Relaxed);
        if let Some(handle) = self.freeze_thread.take() {
            let _ = handle.join();
        }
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
