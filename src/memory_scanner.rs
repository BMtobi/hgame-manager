//! Win32 Real-Time Process Memory Scanner, RGSS Fixnum (2x+1) Scanner & Value Freezer.

use std::collections::HashMap;
use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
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

    pub fn to_str_key(self) -> &'static str {
        match self {
            Self::Int32 => "int32",
            Self::RgssFixnum => "rgss_fixnum",
            Self::Int16 => "int16",
            Self::Int64 => "int64",
            Self::Float => "float",
            Self::Double => "double",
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

    pub fn try_pack(self, val: f64) -> Option<([u8; 8], usize)> {
        if !val.is_finite() {
            return None;
        }
        let t = val.trunc();
        let mut out = [0u8; 8];
        match self {
            Self::RgssFixnum => {
                let min_v = -(1_i64 << 30);
                let max_v = (1_i64 << 30) - 1;
                if t < min_v as f64 || t > max_v as f64 {
                    return None;
                }
                let raw_i = ((t as i64) << 1) | 1;
                out[..4].copy_from_slice(&(raw_i as i32).to_le_bytes());
                Some((out, 4))
            }
            Self::Int16 => {
                if t < i16::MIN as f64 || t > i16::MAX as f64 {
                    return None;
                }
                out[..2].copy_from_slice(&(t as i16).to_le_bytes());
                Some((out, 2))
            }
            Self::Int32 => {
                if t < i32::MIN as f64 || t > i32::MAX as f64 {
                    return None;
                }
                out[..4].copy_from_slice(&(t as i32).to_le_bytes());
                Some((out, 4))
            }
            Self::Int64 => {
                if t < i64::MIN as f64 || t > 9223372036854774784.0_f64 {
                    return None;
                }
                out.copy_from_slice(&(t as i64).to_le_bytes());
                Some((out, 8))
            }
            Self::Float => {
                let f = val as f32;
                if !f.is_finite() {
                    return None;
                }
                out[..4].copy_from_slice(&f.to_le_bytes());
                Some((out, 4))
            }
            Self::Double => {
                out.copy_from_slice(&val.to_le_bytes());
                Some((out, 8))
            }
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
                Some(v as f64)
            }
            Self::Double if raw.len() >= 8 => {
                let v = f64::from_le_bytes([
                    raw[0], raw[1], raw[2], raw[3], raw[4], raw[5], raw[6], raw[7],
                ]);
                Some(v)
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
    let Some((pat_buf, pat_len)) = vtype.try_pack(value) else {
        return false;
    };
    let mut written: usize = 0;
    // SAFETY: `hproc.0` is a valid persistent process handle; `pat_buf` lives for the call.
    let ok = unsafe {
        WriteProcessMemory(
            hproc.0,
            address as *const c_void,
            pat_buf.as_ptr() as *const c_void,
            pat_len,
            &mut written,
        )
    };
    ok != 0 && written == pat_len
}

pub struct MemoryScanner {
    pub pid: u32,
    pub value_type: ScanValueType,
    pub candidates: Vec<ScanCandidate>,
    proc_handle: Option<Arc<SafeHandle>>,
    frozen: Arc<Mutex<HashMap<usize, FrozenEntry>>>,
    freeze_cvar: Arc<Condvar>,
    stop_flag: Arc<AtomicBool>,
    freeze_started: AtomicBool,
}

impl MemoryScanner {
    pub fn try_new(
        pid: u32,
        expected_exe: Option<&str>,
        value_type: ScanValueType,
    ) -> CheatResult<Self> {
        if let Some(exp) = expected_exe {
            let procs = list_running_processes(false);
            let matched = procs
                .iter()
                .find(|p| p.pid == pid && p.name.eq_ignore_ascii_case(exp));
            if matched.is_none() {
                return Err(CheatError::Memory(format!(
                    "目標進程 PID={pid} ({exp}) 已結束或已被替換，請重新整理進程清單"
                )));
            }
        }
        let handle = open_process_rw(pid)?;
        Ok(Self {
            pid,
            value_type,
            candidates: Vec::new(),
            proc_handle: Some(Arc::new(handle)),
            frozen: Arc::new(Mutex::new(HashMap::new())),
            freeze_cvar: Arc::new(Condvar::new()),
            stop_flag: Arc::new(AtomicBool::new(false)),
            freeze_started: AtomicBool::new(false),
        })
    }

    pub fn new(pid: u32, value_type: ScanValueType) -> Self {
        Self::try_new(pid, None, value_type).unwrap_or_else(|_| Self {
            pid,
            value_type,
            candidates: Vec::new(),
            proc_handle: None,
            frozen: Arc::new(Mutex::new(HashMap::new())),
            freeze_cvar: Arc::new(Condvar::new()),
            stop_flag: Arc::new(AtomicBool::new(false)),
            freeze_started: AtomicBool::new(false),
        })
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

    fn ensure_freeze_worker(&self) -> bool {
        if self
            .freeze_started
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return self
                .proc_handle
                .as_ref()
                .is_some_and(|h| is_process_alive(h));
        }
        let Ok(hproc) = self.ensure_handle() else {
            self.freeze_started.store(false, Ordering::Release);
            return false;
        };
        let frozen_bg = Arc::clone(&self.frozen);
        let cvar_bg = Arc::clone(&self.freeze_cvar);
        let stop_bg = Arc::clone(&self.stop_flag);
        thread::spawn(move || {
            let mut snapshot: Vec<(usize, ScanValueType, f64)> = Vec::new();
            loop {
                let Ok(mut map) = frozen_bg.lock() else {
                    break;
                };
                while map.is_empty() && !stop_bg.load(Ordering::Acquire) {
                    map = match cvar_bg.wait(map) {
                        Ok(g) => g,
                        Err(_) => return,
                    };
                }
                if stop_bg.load(Ordering::Acquire) {
                    break;
                }
                snapshot.clear();
                snapshot.extend(map.iter().map(|(&addr, e)| (addr, e.value_type, e.value)));
                drop(map);

                if !is_process_alive(&hproc) {
                    // Target exited: clear freezes and terminate worker to guarantee zero PID reuse risk
                    if let Ok(mut map) = frozen_bg.lock() {
                        map.clear();
                    }
                    break;
                }
                for &(addr, vt, val) in &snapshot {
                    if stop_bg.load(Ordering::Relaxed) {
                        break;
                    }
                    let _ = write_value_with_handle(&hproc, addr, val, vt);
                }
                if let Ok(map) = frozen_bg.lock() {
                    if !stop_bg.load(Ordering::Relaxed) {
                        let _ = cvar_bg.wait_timeout(map, Duration::from_millis(100));
                    }
                }
            }
        });
        true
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
        let Some((pat_buf, pat_len)) = vtype.try_pack(target_value) else {
            return Vec::new();
        };
        let pattern = &pat_buf[..pat_len];
        let step = if aligned { vtype.size() } else { 1 };
        let overlap = if aligned {
            0
        } else {
            pat_len.saturating_sub(1)
        };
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
                    let Some(chunk_addr) = base.checked_add(offset) else {
                        break;
                    };
                    let chunk_len = (size - offset).min(CHUNK_SIZE);
                    let mut bytes_read: usize = 0;
                    // SAFETY: `buf` has length `CHUNK_SIZE >= chunk_len`.
                    let _ = unsafe {
                        ReadProcessMemory(
                            hproc.0,
                            chunk_addr as *const c_void,
                            buf.as_mut_ptr() as *mut c_void,
                            chunk_len,
                            &mut bytes_read,
                        )
                    };
                    let valid_len = bytes_read.min(chunk_len);
                    if valid_len >= pat_len {
                        let slice = &buf[..valid_len];
                        let mut i = 0usize;
                        while i + pat_len <= slice.len() {
                            let matched_val = if is_float {
                                vtype
                                    .unpack(&slice[i..i + pat_len])
                                    .filter(|&v| v.is_finite() && (v - target_value).abs() < 0.01)
                            } else if &slice[i..i + pat_len] == pattern {
                                Some(target_value)
                            } else {
                                None
                            };
                            if let Some(actual_val) = matched_val {
                                if let Some(cand_addr) = chunk_addr.checked_add(i) {
                                    results.push(ScanCandidate {
                                        address: cand_addr,
                                        prev_value: actual_val,
                                        current_value: actual_val,
                                    });
                                    if results.len() >= max_results {
                                        break;
                                    }
                                }
                            }
                            i += step;
                        }
                    }
                    let adv = if offset + chunk_len >= size || bytes_read <= overlap {
                        chunk_len
                    } else {
                        bytes_read.saturating_sub(overlap).max(step)
                    };
                    offset = offset.saturating_add(adv);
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
        mut candidates: Vec<ScanCandidate>,
        vtype: ScanValueType,
        target_value: Option<f64>,
        comparison: ScanComparison,
    ) -> Vec<ScanCandidate> {
        let mut kept = Vec::new();
        Self::read_candidates_coalesced(hproc, &mut candidates, vtype, |mut cand, cur| {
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
                ScanComparison::Unchanged => (cur - cand.current_value).abs() <= f64::EPSILON,
            };
            if matched {
                cand.prev_value = cand.current_value;
                cand.current_value = cur;
                kept.push(cand);
            }
        });
        kept
    }

    pub(crate) fn run_refresh_on_handle(
        hproc: &SafeHandle,
        mut candidates: Vec<ScanCandidate>,
        vtype: ScanValueType,
    ) -> Vec<ScanCandidate> {
        let mut refreshed = Vec::with_capacity(candidates.len());
        Self::read_candidates_coalesced(hproc, &mut candidates, vtype, |mut cand, cur| {
            cand.prev_value = cand.current_value;
            cand.current_value = cur;
            refreshed.push(cand);
        });
        refreshed
    }

    fn read_candidates_coalesced<F>(
        hproc: &SafeHandle,
        candidates: &mut [ScanCandidate],
        vtype: ScanValueType,
        mut on_val: F,
    ) where
        F: FnMut(ScanCandidate, f64),
    {
        const COALESCE_WINDOW: usize = 16 * 1024;
        if candidates.is_empty() {
            return;
        }
        candidates.sort_by_key(|c| c.address);
        let sz = vtype.size();
        let mut cluster_buf = vec![0u8; COALESCE_WINDOW];
        let mut single_buf = vec![0u8; sz];
        let mut i = 0;

        while i < candidates.len() {
            let start_addr = candidates[i].address;
            let mut end_idx = i + 1;
            let mut max_end = start_addr.saturating_add(sz);
            while end_idx < candidates.len() {
                let next_end = candidates[end_idx].address.saturating_add(sz);
                if next_end.saturating_sub(start_addr) <= COALESCE_WINDOW {
                    max_end = max_end.max(next_end);
                    end_idx += 1;
                } else {
                    break;
                }
            }

            let span = max_end.saturating_sub(start_addr);
            let mut bytes_read: usize = 0;
            // SAFETY: `hproc.0` is a valid persistent process handle; `cluster_buf.len() >= span`.
            if end_idx - i > 1 && span <= COALESCE_WINDOW {
                unsafe {
                    ReadProcessMemory(
                        hproc.0,
                        start_addr as *const c_void,
                        cluster_buf.as_mut_ptr() as *mut c_void,
                        span,
                        &mut bytes_read,
                    );
                }
            }

            for cand in &candidates[i..end_idx] {
                let rel = cand.address - start_addr;
                let slice_opt = if bytes_read > 0 && rel.saturating_add(sz) <= bytes_read {
                    Some(&cluster_buf[rel..rel + sz])
                } else {
                    let mut one_read: usize = 0;
                    // SAFETY: `hproc.0` is valid and `single_buf` has length `sz`.
                    let ok = unsafe {
                        ReadProcessMemory(
                            hproc.0,
                            cand.address as *const c_void,
                            single_buf.as_mut_ptr() as *mut c_void,
                            sz,
                            &mut one_read,
                        )
                    };
                    if ok != 0 && one_read == sz {
                        Some(single_buf.as_slice())
                    } else {
                        None
                    }
                };

                if let Some(raw) = slice_opt {
                    if vtype == ScanValueType::RgssFixnum {
                        let raw_int = i32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]);
                        if (raw_int & 1) == 0 {
                            continue;
                        }
                    }
                    if let Some(cur) = vtype.unpack(raw) {
                        on_val(cand.clone(), cur);
                    }
                }
            }
            i = end_idx;
        }
    }

    pub fn write_many(
        &self,
        addresses: &[usize],
        value: f64,
        vtype: Option<ScanValueType>,
    ) -> usize {
        if !value.is_finite() {
            return 0;
        }
        let Ok(hproc) = self.ensure_handle() else {
            return 0;
        };
        let vt = vtype.unwrap_or(self.value_type);
        let mut ok_cnt = 0usize;
        for &addr in addresses {
            if write_value_with_handle(&hproc, addr, value, vt) {
                ok_cnt += 1;
            }
        }
        ok_cnt
    }

    pub fn read_value(&self, address: usize, vtype: Option<ScanValueType>) -> Option<f64> {
        let hproc = self.ensure_handle().ok()?;
        let vt = vtype.unwrap_or(self.value_type);
        let sz = vt.size();
        let mut buf = [0u8; 8];
        let mut read = 0usize;
        let ok = unsafe {
            ReadProcessMemory(
                hproc.0,
                address as *const c_void,
                buf.as_mut_ptr() as *mut c_void,
                sz,
                &mut read,
            )
        };
        if ok != 0 && read == sz {
            vt.unpack(&buf[..sz])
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
    ) -> bool {
        if !value.is_finite() {
            return false;
        }
        let vt = vtype.unwrap_or(self.value_type);
        if vt.try_pack(value).is_none() {
            return false;
        }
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
        let wrote = self.write_value(address, value, Some(vt));
        if !wrote || !self.ensure_freeze_worker() {
            if let Ok(mut map) = self.frozen.lock() {
                map.remove(&address);
            }
            return false;
        }
        // Hold `self.frozen` across notify to prevent a lost wakeup with the condvar wait loop.
        if let Ok(_guard) = self.frozen.lock() {
            self.freeze_cvar.notify_all();
        }
        true
    }

    pub fn unfreeze_address(&self, address: usize) {
        if let Ok(mut map) = self.frozen.lock() {
            map.remove(&address);
        }
    }

    pub fn frozen_count(&self) -> usize {
        self.frozen.lock().map(|g| g.len()).unwrap_or(0)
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
        // Non-blocking signal: hold `self.frozen` while notifying to prevent a lost wakeup.
        self.stop_flag.store(true, Ordering::Release);
        if let Ok(_guard) = self.frozen.lock() {
            self.freeze_cvar.notify_all();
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

    #[test]
    fn test_coalesced_next_scan_and_refresh() {
        let mut vals: [i32; 4] = [111_222_333, 444_555_666, 111_222_333, 777_888_999];
        let a0 = &vals[0] as *const i32 as usize;
        let a2 = &vals[2] as *const i32 as usize;
        let scanner = MemoryScanner::new(std::process::id(), ScanValueType::Int32);
        let hproc = scanner.ensure_handle().unwrap();

        let cands = vec![
            ScanCandidate {
                address: a2,
                prev_value: 111_222_333.0,
                current_value: 111_222_333.0,
            },
            ScanCandidate {
                address: a0,
                prev_value: 111_222_333.0,
                current_value: 111_222_333.0,
            },
        ];

        unsafe {
            std::ptr::write_volatile(&mut vals[0], 111_222_400);
            std::ptr::write_volatile(&mut vals[2], 111_222_333);
        }
        let refreshed = MemoryScanner::run_refresh_on_handle(&hproc, cands, ScanValueType::Int32);
        assert_eq!(refreshed.len(), 2);
        assert_eq!(refreshed[0].address, a0);
        assert_eq!(refreshed[0].current_value, 111_222_400.0);

        let increased = MemoryScanner::run_next_scan_on_handle(
            &hproc,
            vec![ScanCandidate {
                address: a0,
                prev_value: 111_222_333.0,
                current_value: 111_222_333.0,
            }],
            ScanValueType::Int32,
            None,
            ScanComparison::Increased,
        );
        assert_eq!(increased.len(), 1);
        assert_eq!(scanner.write_many(&[a0, a2], 42.0, None), 2);
        unsafe {
            assert_eq!(std::ptr::read_volatile(&vals[0]), 42);
            assert_eq!(std::ptr::read_volatile(&vals[2]), 42);
        }
    }
}
