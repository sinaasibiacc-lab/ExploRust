use std::{
    collections::VecDeque,
    env,
    ffi::c_void,
    fs,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::Command,
    ptr::{copy_nonoverlapping, null_mut},
    sync::{
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
        Arc, Condvar, Mutex,
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use windows::{
    core::{w, Interface, PCWSTR},
    Win32::{
        Foundation::{FILETIME, GlobalFree, HANDLE, HWND, LPARAM, WPARAM},
        Graphics::Direct2D::Common::D2D1_COLOR_F,
        Storage::FileSystem::*,
        System::{
            Com::{CoInitializeEx, COINIT_APARTMENTTHREADED},
            DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData},
            Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE},
        },
        UI::{
            Shell::{
                Common::ITEMIDLIST, BHID_DataObject, ILCreateFromPathW, ILFree,
                SHCreateItemFromParsingName, SHCreateShellItemArrayFromIDLists, SHFileOperationW,
                ShellExecuteW, FOF_ALLOWUNDO, FO_DELETE, IShellItem, IShellItemArray,
                SHFILEOPSTRUCTW,
            },
            WindowsAndMessaging::{PostMessageW, SW_SHOWNORMAL},
        },
    },
};

use crate::config::{
    civil_from_days, extract_ext, filetime_parts, filetime_to_secs, format_size, rgba,
    utf16_buf_to_string, SortBy, CF_UNICODETEXT_FMT, IC_DESKTOP, IC_DOC, IC_DOWNLOAD, IC_DRIVE,
    IC_HOME, IC_MUSIC, IC_PICTURE, IC_VIDEO, THIS_PC_PATH, WM_SEARCH_DONE, WM_SEARCH_UPDATE,
};

const MAX_UNDO: usize = 32;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
pub const WM_REFRESH_VIEW: u32 = 0x8000 + 5;
#[allow(dead_code)]
pub const WM_DROPFILES_MSG: u32 = 0x0233;

#[repr(C)]
struct RawOverlapped {
    internal: usize,
    internal_high: usize,
    offset: u32,
    offset_high: u32,
    h_event: isize,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn FileTimeToLocalFileTime(lp_file_time: *const FILETIME, lp_local_file_time: *mut FILETIME) -> i32;
    fn CreateEventW(attrs: *const c_void, manual_reset: i32, initial_state: i32, name: *const u16) -> isize;
    fn SetEvent(h_event: isize) -> i32;
    fn WaitForSingleObject(h_handle: isize, millis: u32) -> u32;
    fn CloseHandle(h_object: isize) -> i32;
    fn CancelIoEx(h_file: isize, lp_overlapped: *const RawOverlapped) -> i32;
    fn GetOverlappedResult(h_file: isize, lp_overlapped: *const RawOverlapped, transferred: *mut u32, wait: i32) -> i32;
    fn ReadDirectoryChangesW(
        h_directory: isize,
        lp_buffer: *mut c_void,
        n_buffer_length: u32,
        b_watch_subtree: i32,
        dw_notify_filter: u32,
        lp_bytes_returned: *mut u32,
        lp_overlapped: *mut RawOverlapped,
        lp_completion_routine: *const c_void,
    ) -> i32;
    fn CreateFileW(
        lp_file_name: *const u16,
        dw_desired_access: u32,
        dw_share_mode: u32,
        lp_security_attributes: *const c_void,
        dw_creation_disposition: u32,
        dw_flags_and_attributes: u32,
        h_template_file: isize,
    ) -> isize;
}

#[link(name = "shell32")]
unsafe extern "system" {
    fn SHFormatDrive(hwnd: isize, drive: u32, fmt_id: u32, options: u32) -> u32;
    fn DragAcceptFiles(hwnd: HWND, f_accept: i32);
    fn DragQueryFileW(h_drop: isize, i_file: u32, lpsz_file: *mut u16, cch: u32) -> u32;
    fn DragFinish(h_drop: isize);
    fn SHDoDragDrop(
        hwnd: HWND,
        pdtobj: *mut c_void,
        pdsrc: *mut c_void,
        dw_effect: u32,
        pdw_effect: *mut u32,
    ) -> i32;
}

// ===== Auto-Refresh Directory Watcher (ReadDirectoryChangesW) =====
#[allow(dead_code)]
pub struct DirWatcher {
    watched_path: String,
    stop_flag: Option<Arc<AtomicBool>>,
    stop_event: isize,
    join: Option<thread::JoinHandle<()>>,
}

#[allow(dead_code)]
impl DirWatcher {
    pub fn new() -> Self {
        Self {
            watched_path: String::new(),
            stop_flag: None,
            stop_event: 0,
            join: None,
        }
    }

    pub fn stop(&mut self) {
        if let Some(flag) = self.stop_flag.take() {
            flag.store(true, Ordering::Release);
        }
        if self.stop_event != 0 {
            unsafe { let _ = SetEvent(self.stop_event); }
        }
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
        if self.stop_event != 0 {
            unsafe { let _ = CloseHandle(self.stop_event); }
            self.stop_event = 0;
        }
        self.watched_path.clear();
    }

    pub fn watch(&mut self, hwnd: HWND, path: &str) {
        if path.eq_ignore_ascii_case(&self.watched_path) {
            return;
        }
        self.stop();
        if path.is_empty() || path == THIS_PC_PATH || path == "Settings" || !Path::new(path).exists() {
            return;
        }

        let stop_ev = unsafe { CreateEventW(null_mut(), 1, 0, null_mut()) };
        if stop_ev == 0 {
            return;
        }
        let stop_flag = Arc::new(AtomicBool::new(false));
        let flag_cl = Arc::clone(&stop_flag);
        let dir_path = path.to_string();
        let hwnd_raw = hwnd.0 as isize;

        self.watched_path = path.to_string();
        self.stop_flag = Some(stop_flag);
        self.stop_event = stop_ev;
        self.join = Some(thread::spawn(move || unsafe {
            let mut wide: Vec<u16> = dir_path.encode_utf16().collect();
            wide.push(0);
let dir_raw = CreateFileW(
                wide.as_ptr(),
                0x0001,                       // FILE_LIST_DIRECTORY
                0x01 | 0x02 | 0x04,           // FILE_SHARE_READ | WRITE | DELETE
                null_mut(),
                3,                            // OPEN_EXISTING
                0x0200_0000 | 0x4000_0000,    // FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OVERLAPPED
                0,
            );
            if dir_raw == -1 || dir_raw == 0 {
                return;
            }
            let io_ev = CreateEventW(null_mut(), 1, 0, null_mut());
            if io_ev == 0 {
                let _ = CloseHandle(dir_raw);
                return;
            }

            let mut buf = vec![0u8; 16 * 1024];
            let filter = FILE_NOTIFY_CHANGE_FILE_NAME.0
                | FILE_NOTIFY_CHANGE_DIR_NAME.0
                | FILE_NOTIFY_CHANGE_SIZE.0
                | FILE_NOTIFY_CHANGE_LAST_WRITE.0;

            while !flag_cl.load(Ordering::Acquire) {
                let mut ov = RawOverlapped {
                    internal: 0,
                    internal_high: 0,
                    offset: 0,
                    offset_high: 0,
                    h_event: io_ev,
                };
                let mut bytes = 0u32;
                let ok = ReadDirectoryChangesW(
                    dir_raw,
                    buf.as_mut_ptr() as *mut c_void,
                    buf.len() as u32,
                    0,
                    filter,
                    &mut bytes,
                    &mut ov,
                    null_mut(),
                );
                if ok == 0 {
                    break;
                }
                loop {
                    if flag_cl.load(Ordering::Acquire) {
                        let _ = CancelIoEx(dir_raw, &ov);
                        let _ = WaitForSingleObject(io_ev, 100);
                        let _ = CloseHandle(io_ev);
                        let _ = CloseHandle(dir_raw);
                        return;
                    }
                    let w = WaitForSingleObject(io_ev, 120);
                    if w == 0 {
                        let mut tr = 0u32;
                        if GetOverlappedResult(dir_raw, &ov, &mut tr, 0) != 0 && tr > 0 {
                            thread::sleep(Duration::from_millis(160));
                            if !flag_cl.load(Ordering::Acquire) {
                                let _ = PostMessageW(
                                    Some(HWND(hwnd_raw as _)),
                                    WM_REFRESH_VIEW,
                                    WPARAM(0),
                                    LPARAM(0),
                                );
                            }
                        }
                        break;
                    }
                }
            }

            let _ = CloseHandle(io_ev);
            let _ = CloseHandle(dir_raw);
        }));
    }
}

impl Drop for DirWatcher {
    fn drop(&mut self) {
        self.stop();
    }
}

// ===== Group by Date/Time =====
fn utc_to_local_days(utc_secs: i64) -> i64 {
    let raw = utc_secs.saturating_mul(10_000_000).saturating_add(116_444_736_000_000_000);
    if raw <= 0 {
        return utc_secs.div_euclid(86_400);
    }
    let ft = FILETIME {
        dwLowDateTime: (raw as u64 & 0xFFFF_FFFF) as u32,
        dwHighDateTime: ((raw as u64 >> 32) & 0xFFFF_FFFF) as u32,
    };
    let mut lft = FILETIME::default();
    let secs = if unsafe { FileTimeToLocalFileTime(&ft, &mut lft) } != 0 {
        filetime_to_secs(lft)
    } else {
        utc_secs
    };
    secs.div_euclid(86_400)
}

#[allow(dead_code)]
pub fn date_group_label(modified_secs: i64) -> &'static str {
    if modified_secs <= 0 {
        return "Earlier";
    }
    let now_secs = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    let now_day = utc_to_local_days(now_secs);
    let item_day = utc_to_local_days(modified_secs);
    let diff = now_day - item_day;

    if diff <= 0 {
        return "Today";
    }
    if diff == 1 {
        return "Yesterday";
    }
    let (ny, nm, _) = civil_from_days(now_day);
    let (iy, im, _) = civil_from_days(item_day);
    let now_wd = (now_day + 3).rem_euclid(7); // Monday = 0 .. Sunday = 6
    if diff <= now_wd {
        return "Earlier this week";
    }
    if diff <= now_wd + 7 {
        return "Last week";
    }
    if iy == ny && im == nm {
        return "Earlier this month";
    }
    if (iy == ny && im + 1 == nm) || (iy + 1 == ny && nm == 1 && im == 12) {
        return "Last month";
    }
    if iy == ny {
        return "Earlier this year";
    }
    "A long time ago"
}

// ===== Drag & Drop Helpers =====
#[allow(dead_code)]
pub fn enable_file_drop(hwnd: HWND) {
    unsafe { DragAcceptFiles(hwnd, 1); }
}

#[allow(dead_code)]
pub fn extract_hdrop_paths(hdrop: isize) -> Vec<String> {
    let mut out = Vec::new();
    unsafe {
        let count = DragQueryFileW(hdrop, u32::MAX, null_mut(), 0);
        for i in 0..count {
            let len = DragQueryFileW(hdrop, i, null_mut(), 0);
            if len == 0 { continue; }
            let mut buf = vec![0u16; len as usize + 1];
            if DragQueryFileW(hdrop, i, buf.as_mut_ptr(), buf.len() as u32) > 0 {
                out.push(String::from_utf16_lossy(&buf[..len as usize]));
            }
        }
        DragFinish(hdrop);
    }
    out
}

#[allow(dead_code)]
pub fn start_ole_drag(hwnd: HWND, paths: &[String]) -> u32 {
    if paths.is_empty() {
        return 0;
    }
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let data_obj: Option<windows::core::IUnknown> = if paths.len() == 1 {
            let mut wide: Vec<u16> = paths[0].encode_utf16().collect();
            wide.push(0);
            SHCreateItemFromParsingName::<_, _, IShellItem>(PCWSTR(wide.as_ptr()), None)
                .ok()
                .and_then(|item| item.BindToHandler(None, &BHID_DataObject).ok())
        } else {
            let mut pidls: Vec<*const ITEMIDLIST> = Vec::with_capacity(paths.len());
            for p in paths {
                let mut wide: Vec<u16> = p.encode_utf16().collect();
                wide.push(0);
                let pidl = ILCreateFromPathW(PCWSTR(wide.as_ptr()));
                if !pidl.is_null() {
                    pidls.push(pidl as *const ITEMIDLIST);
                }
            }
            if pidls.is_empty() {
                None
            } else {
                let arr_res = SHCreateShellItemArrayFromIDLists(&pidls);
                for pidl in pidls {
                    ILFree(Some(pidl));
                }
                arr_res
                    .ok()
                    .and_then(|arr: IShellItemArray| arr.BindToHandler(None, &BHID_DataObject).ok())
            }
        };

        let Some(obj) = data_obj else { return 0 };
        let mut effect = 0u32;
        // DROPEFFECT_COPY (1) | DROPEFFECT_MOVE (2) | DROPEFFECT_LINK (4)
        let _ = SHDoDragDrop(hwnd, obj.as_raw(), null_mut(), 1 | 2 | 4, &mut effect);
        effect
    }
}

pub struct SidebarEntry {
    pub label: &'static str,
    pub path: String,
    pub icon: &'static str,
    pub accent: D2D1_COLOR_F,
}

pub struct QuickFolder {
    pub label: &'static str,
    pub path: String,
    pub icon: &'static str,
    pub accent: D2D1_COLOR_F,
}

pub struct DriveInfo {
    pub label: String,
    pub path: String,
    pub total: u64,
    pub free: u64,
}

#[derive(Clone)]
pub struct FileEntry {
    pub name: String,
    pub full_path: String,
    pub is_dir: bool,
    pub ext: String,
    pub size_bytes: u64,
    pub size_text: String,
    pub modified_secs: i64,
    pub modified_text: String,
}

pub struct SearchBuffer {
    pub generation: u64,
    pub tab_idx: usize,
    pub entries: Vec<FileEntry>,
    pub done: bool,
}

pub static SEARCH_GEN: AtomicU64 = AtomicU64::new(1);
pub static SEARCH_BUF: Mutex<Option<SearchBuffer>> = Mutex::new(None);

#[derive(Clone)]
pub enum UndoOp {
    Rename { old_path: String, new_path: String },
    Move { pairs: Vec<(String, String)> },
    Copy { pairs: Vec<(String, String)> },
    NewFolder { path: String },
}

pub struct UndoStack {
    undo: VecDeque<UndoOp>,
    redo: Vec<UndoOp>,
}

impl UndoStack {
    pub fn new() -> Self {
        Self {
            undo: VecDeque::new(),
            redo: Vec::new(),
        }
    }

    pub fn push(&mut self, op: UndoOp) {
        self.redo.clear();
        if self.undo.len() >= MAX_UNDO {
            self.undo.pop_front();
        }
        self.undo.push_back(op);
    }

    pub fn undo(&mut self) -> Option<&'static str> {
        let op = self.undo.pop_back()?;
        let (ok, label) = match &op {
            UndoOp::Rename { old_path, new_path } => {
                let (s, d) = (Path::new(new_path), Path::new(old_path));
                (s.exists() && !d.exists() && fs::rename(s, d).is_ok(), "Undid rename")
            }
            UndoOp::Move { pairs } => {
                let mut any = false;
                for (src, dst) in pairs.iter().rev() {
                    if move_item(Path::new(dst), Path::new(src)) {
                        any = true;
                    }
                }
                (any, "Undid move")
            }
            UndoOp::Copy { pairs } => {
                let mut any = false;
                for (_, dst) in pairs.iter().rev() {
                    let p = Path::new(dst);
                    if !p.exists() { continue; }
                    let ok = if p.is_dir() { fs::remove_dir_all(p).is_ok() } else { fs::remove_file(p).is_ok() };
                    if ok { any = true; }
                }
                (any, "Undid copy")
            }
            UndoOp::NewFolder { path } => {
                let p = Path::new(path);
                (p.is_dir() && fs::remove_dir(p).is_ok(), "Undid new folder")
            }
        };
        if ok {
            self.redo.push(op);
            Some(label)
        } else {
            None
        }
    }

    pub fn redo(&mut self) -> Option<&'static str> {
        let op = self.redo.pop()?;
        let (ok, label) = match &op {
            UndoOp::Rename { old_path, new_path } => {
                let (s, d) = (Path::new(old_path), Path::new(new_path));
                (s.exists() && !d.exists() && fs::rename(s, d).is_ok(), "Redid rename")
            }
            UndoOp::Move { pairs } => {
                let mut any = false;
                for (src, dst) in pairs {
                    if move_item(Path::new(src), Path::new(dst)) {
                        any = true;
                    }
                }
                (any, "Redid move")
            }
            UndoOp::Copy { pairs } => {
                let mut any = false;
                for (src, dst) in pairs {
                    let (s, d) = (Path::new(src), Path::new(dst));
                    if !s.exists() || d.exists() { continue; }
                    let ok = if s.is_dir() { copy_dir_recursive(s, d).is_ok() } else { fs::copy(s, d).is_ok() };
                    if ok { any = true; }
                }
                (any, "Redid copy")
            }
            UndoOp::NewFolder { path } => {
                let p = Path::new(path);
                (!p.exists() && fs::create_dir(p).is_ok(), "Redid new folder")
            }
        };
        if ok {
            self.undo.push_back(op);
            Some(label)
        } else {
            None
        }
    }
}

pub fn sort_entries(entries: &mut [FileEntry], by: SortBy, asc: bool) {
    entries.sort_by(|a, b| {
        match (a.is_dir, b.is_dir) {
            (true, false) => return std::cmp::Ordering::Less,
            (false, true) => return std::cmp::Ordering::Greater,
            _ => {}
        }
        let ord = match by {
            SortBy::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
            SortBy::Date => a.modified_secs.cmp(&b.modified_secs),
            SortBy::Type => a
                .ext
                .cmp(&b.ext)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())),
            SortBy::Size => a.size_bytes.cmp(&b.size_bytes),
        };
        if asc { ord } else { ord.reverse() }
    });
}

pub fn drive_root_of(path: &str) -> String {
    let bytes = path.as_bytes();
    if bytes.len() >= 2 && bytes[1] == b':' {
        format!("{}:\\", bytes[0] as char)
    } else {
        r"C:\".to_string()
    }
}

pub fn query_drive_space(path: &str) -> (u64, u64) {
    let mut wide: Vec<u16> = path.encode_utf16().collect();
    wide.push(0);
    let (mut a, mut t, mut f) = (0u64, 0u64, 0u64);
    unsafe {
        if GetDiskFreeSpaceExW(PCWSTR(wide.as_ptr()), Some(&mut a), Some(&mut t), Some(&mut f)).is_ok() {
            return (t, a);
        }
    }
    (0, 0)
}

pub fn query_cluster_size(root: &str) -> (u64, u32, u32) {
    let mut wide: Vec<u16> = root.encode_utf16().collect();
    wide.push(0);
    let (mut spc, mut bps, mut fc, mut tc) = (0u32, 0u32, 0u32, 0u32);
    unsafe {
        if GetDiskFreeSpaceW(
            PCWSTR(wide.as_ptr()),
            Some(&mut spc),
            Some(&mut bps),
            Some(&mut fc),
            Some(&mut tc),
        )
        .is_ok()
            && spc > 0
            && bps > 0
        {
            return ((spc as u64) * (bps as u64), spc, bps);
        }
    }
    (4096, 8, 512)
}

pub fn query_volume_info(root: &str) -> (String, String, String, String, u32) {
    let mut wide: Vec<u16> = root.encode_utf16().collect();
    wide.push(0);
    let drive_type = unsafe {
        match GetDriveTypeW(PCWSTR(wide.as_ptr())) {
            2 => "Removable Disk",
            3 => "Local Disk",
            4 => "Network Drive",
            5 => "Optical Drive",
            6 => "RAM Disk",
            _ => "Disk Drive",
        }
        .to_string()
    };
    let mut vol_name = vec![0u16; 260];
    let mut fs_name = vec![0u16; 64];
    let (mut serial, mut max_comp, mut flags) = (0u32, 0u32, 0u32);
    let ok = unsafe {
        GetVolumeInformationW(
            PCWSTR(wide.as_ptr()),
            Some(&mut vol_name),
            Some(&mut serial),
            Some(&mut max_comp),
            Some(&mut flags),
            Some(&mut fs_name),
        )
        .is_ok()
    };
    if ok {
        let label = utf16_buf_to_string(&vol_name);
        let fs = utf16_buf_to_string(&fs_name);
        let serial_s = format!("{:04X}-{:04X}", serial >> 16, serial & 0xFFFF);
        (
            drive_type,
            label,
            if fs.is_empty() { "Unknown".to_string() } else { fs },
            serial_s,
            max_comp,
        )
    } else {
        (drive_type, String::new(), "Unknown".to_string(), "—".to_string(), 255)
    }
}

pub fn win32_enum_dir(dir: &str, mut on_item: impl FnMut(&str, bool, u64, FILETIME)) {
    let pattern = if dir.ends_with('\\') {
        format!("{dir}*")
    } else {
        format!("{dir}\\*")
    };
    let mut wide: Vec<u16> = pattern.encode_utf16().collect();
    wide.push(0);
    let mut data = WIN32_FIND_DATAW::default();
    unsafe {
        let Ok(handle) = FindFirstFileExW(
            PCWSTR(wide.as_ptr()),
            FindExInfoBasic,
            &mut data as *mut _ as *mut _,
            FindExSearchNameMatch,
            None,
            FIND_FIRST_EX_LARGE_FETCH,
        ) else {
            return;
        };
        loop {
            let len = data.cFileName.iter().position(|&c| c == 0).unwrap_or(data.cFileName.len());
            let name = String::from_utf16_lossy(&data.cFileName[..len]);
            if name != "." && name != ".." {
                on_item(
                    &name,
                    (data.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY.0) != 0,
                    ((data.nFileSizeHigh as u64) << 32) | (data.nFileSizeLow as u64),
                    data.ftLastWriteTime,
                );
            }
            if FindNextFileW(handle, &mut data).is_err() {
                break;
            }
        }
        let _ = FindClose(handle);
    }
}

fn should_skip_dir_on_root_scan(lower_name: &str) -> bool {
    matches!(
        lower_name,
        "$recycle.bin"
            | "system volume information"
            | "$windows.~bt"
            | "$windows.~ws"
            | "recovery"
            | "winsxs"
            | "servicing"
            | "installer"
            | "config.msi"
    )
}

pub fn spawn_parallel_search(hwnd: HWND, tab_idx: usize, root: String, query: String) {
    let generation = SEARCH_GEN.fetch_add(1, Ordering::Relaxed) + 1;
    let hwnd_raw = hwnd.0 as isize;
    let q_lower = Arc::new(query.to_lowercase());
    let is_root_scan = root == THIS_PC_PATH || root.len() <= 3;
    let mut initial_dirs: VecDeque<(String, usize)> = VecDeque::new();
    if root == THIS_PC_PATH {
        let mask = unsafe { GetLogicalDrives() };
        for i in 0..26u8 {
            if (mask & (1u32 << i)) == 0 {
                continue;
            }
            let l = (b'A' + i) as char;
            let p = format!(r"{l}:\");
            let mut wide: Vec<u16> = p.encode_utf16().collect();
            wide.push(0);
            let dt = unsafe { GetDriveTypeW(PCWSTR(wide.as_ptr())) };
            if matches!(dt, 2 | 3 | 6) && Path::new(&p).exists() {
                initial_dirs.push_back((p, 0));
            }
        }
    } else {
        initial_dirs.push_back((root.clone(), 0));
    }
    if let Ok(mut buf) = SEARCH_BUF.lock() {
        *buf = Some(SearchBuffer {
            generation,
            tab_idx,
            entries: Vec::new(),
            done: false,
        });
    }
    let workers = thread::available_parallelism()
        .map(|n| n.get().clamp(2, 8))
        .unwrap_or(4);
    let queue = Arc::new((Mutex::new((initial_dirs, 0usize)), Condvar::new()));
    let hit_count = Arc::new(AtomicUsize::new(0));
    let root_arc = Arc::new(root);

    thread::spawn(move || {
        let mut handles = Vec::new();
        for _ in 0..workers {
            let (q, q_lower, hit_count, root_arc) = (
                Arc::clone(&queue),
                Arc::clone(&q_lower),
                Arc::clone(&hit_count),
                Arc::clone(&root_arc),
            );
            handles.push(thread::spawn(move || {
                let (mut local_hits, mut last_flush) = (Vec::new(), Instant::now());
                loop {
                    if SEARCH_GEN.load(Ordering::Relaxed) != generation
                        || hit_count.load(Ordering::Relaxed) >= 400
                    {
                        break;
                    }
                    let next_dir = {
                        let (lock, cv) = &*q;
                        let mut guard = match lock.lock() {
                            Ok(g) => g,
                            Err(_) => break,
                        };
                        loop {
                            if SEARCH_GEN.load(Ordering::Relaxed) != generation
                                || hit_count.load(Ordering::Relaxed) >= 400
                            {
                                cv.notify_all();
                                return;
                            }
                            if let Some(item) = guard.0.pop_front() {
                                guard.1 += 1;
                                break Some(item);
                            }
                            if guard.1 == 0 {
                                cv.notify_all();
                                break None;
                            }
                            guard = match cv.wait(guard) {
                                Ok(g) => g,
                                Err(_) => return,
                            };
                        }
                    };
                    let Some((dir, depth)) = next_dir else { break };
                    let mut subdirs = Vec::new();
                    win32_enum_dir(&dir, |name, is_dir, size, ft| {
                        let lower = name.to_lowercase();
                        if is_dir && is_root_scan && should_skip_dir_on_root_scan(&lower) {
                            return;
                        }
                        let full = if dir.ends_with('\\') {
                            format!("{dir}{name}")
                        } else {
                            format!("{dir}\\{name}")
                        };
                        if lower.contains(q_lower.as_str())
                            && hit_count.fetch_add(1, Ordering::Relaxed) < 400
                        {
                            let display = if root_arc.as_str() == THIS_PC_PATH {
                                full.clone()
                            } else {
                                full.strip_prefix(root_arc.as_str())
                                    .map(|s| s.trim_start_matches('\\').to_string())
                                    .unwrap_or_else(|| name.to_string())
                            };
                            let (secs, modified_text) = filetime_parts(ft);
                            local_hits.push(FileEntry {
                                name: display,
                                full_path: full.clone(),
                                is_dir,
                                ext: extract_ext(name, is_dir),
                                size_bytes: if is_dir { 0 } else { size },
                                size_text: if is_dir { String::new() } else { format_size(size) },
                                modified_secs: secs,
                                modified_text,
                            });
                        }
                        if is_dir && depth < 7 && hit_count.load(Ordering::Relaxed) < 400 {
                            subdirs.push((full, depth + 1));
                        }
                    });
                    if !local_hits.is_empty()
                        && (local_hits.len() >= 12 || last_flush.elapsed().as_millis() >= 60)
                    {
                        if SEARCH_GEN.load(Ordering::Relaxed) == generation {
                            if let Ok(mut buf) = SEARCH_BUF.lock() {
                                if let Some(b) = buf.as_mut() {
                                    if b.generation == generation {
                                        b.entries.append(&mut local_hits);
                                    }
                                }
                            }
                            unsafe {
                                let _ = PostMessageW(
                                    Some(HWND(hwnd_raw as _)),
                                    WM_SEARCH_UPDATE,
                                    WPARAM(0),
                                    LPARAM(0),
                                );
                            }
                            last_flush = Instant::now();
                        } else {
                            local_hits.clear();
                        }
                    }
                    let (lock, cv) = &*q;
                    if let Ok(mut guard) = lock.lock() {
                        guard.1 = guard.1.saturating_sub(1);
                        for s in subdirs {
                            guard.0.push_back(s);
                        }
                        cv.notify_all();
                    }
                }
                if !local_hits.is_empty() && SEARCH_GEN.load(Ordering::Relaxed) == generation {
                    if let Ok(mut buf) = SEARCH_BUF.lock() {
                        if let Some(b) = buf.as_mut() {
                            if b.generation == generation {
                                b.entries.append(&mut local_hits);
                            }
                        }
                    }
                    unsafe {
                        let _ = PostMessageW(
                            Some(HWND(hwnd_raw as _)),
                            WM_SEARCH_UPDATE,
                            WPARAM(0),
                            LPARAM(0),
                        );
                    }
                }
            }));
        }
        for h in handles {
            let _ = h.join();
        }
        if SEARCH_GEN.load(Ordering::Relaxed) == generation {
            if let Ok(mut buf) = SEARCH_BUF.lock() {
                if let Some(b) = buf.as_mut() {
                    if b.generation == generation {
                        b.done = true;
                    }
                }
            }
            unsafe {
                let _ = PostMessageW(
                    Some(HWND(hwnd_raw as _)),
                    WM_SEARCH_DONE,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }
    });
}

pub fn load_drives() -> Vec<DriveInfo> {
    load_drives_opts(false)
}

pub fn load_drives_opts(hide_empty: bool) -> Vec<DriveInfo> {
    let mask = unsafe { GetLogicalDrives() };
    let mut v = Vec::new();
    for i in 0..26u8 {
        if (mask & (1u32 << i)) == 0 {
            continue;
        }
        let l = (b'A' + i) as char;
        let p = format!(r"{l}:\");
        let (t, f) = query_drive_space(&p);
        if hide_empty && t == 0 {
            continue;
        }
        let (_, vol_label, _, _, _) = query_volume_info(&p);
        let label = if !vol_label.is_empty() {
            format!("{vol_label} ({l}:)")
        } else if l == 'C' {
            format!("Local Disk ({l}:)")
        } else {
            format!("New Volume ({l}:)")
        };
        v.push(DriveInfo { label, path: p, total: t, free: f });
    }
    v
}

pub fn build_quick_folders() -> Vec<QuickFolder> {
    let profile = env::var("USERPROFILE").unwrap_or_else(|_| r"C:\".to_string());
    let join = |s: &str| Path::new(&profile).join(s).to_string_lossy().into_owned();
    vec![
        QuickFolder { label: "Desktop", path: join("Desktop"), icon: IC_DESKTOP, accent: rgba(0.32, 0.72, 1.0, 1.0) },
        QuickFolder { label: "Downloads", path: join("Downloads"), icon: IC_DOWNLOAD, accent: rgba(0.24, 0.84, 0.70, 1.0) },
        QuickFolder { label: "Documents", path: join("Documents"), icon: IC_DOC, accent: rgba(0.68, 0.76, 0.90, 1.0) },
        QuickFolder { label: "Pictures", path: join("Pictures"), icon: IC_PICTURE, accent: rgba(0.36, 0.70, 1.0, 1.0) },
        QuickFolder { label: "Music", path: join("Music"), icon: IC_MUSIC, accent: rgba(0.98, 0.56, 0.42, 1.0) },
        QuickFolder { label: "Videos", path: join("Videos"), icon: IC_VIDEO, accent: rgba(0.76, 0.52, 0.98, 1.0) },
    ]
}

#[allow(dead_code)]
pub fn build_sidebar(quick: &[QuickFolder], drives: &[DriveInfo]) -> Vec<SidebarEntry> {
    let mut list = Vec::new();
    for q in quick {
        list.push(SidebarEntry {
            label: q.label,
            path: q.path.clone(),
            icon: q.icon,
            accent: q.accent,
        });
    }
    list.push(SidebarEntry {
        label: "This PC",
        path: THIS_PC_PATH.to_string(),
        icon: IC_HOME,
        accent: rgba(0.86, 0.60, 1.0, 0.95),
    });
    for d in drives {
        let leaked: &'static str = Box::leak(d.label.clone().into_boxed_str());
        list.push(SidebarEntry {
            label: leaked,
            path: d.path.clone(),
            icon: IC_DRIVE,
            accent: rgba(0.55, 0.78, 1.0, 0.95),
        });
    }
    list
}

pub fn is_app_file(path: &str, is_dir: bool) -> bool {
    if is_dir {
        return false;
    }
    let ext = Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    matches!(ext.as_str(), "exe" | "bat" | "cmd" | "com" | "msi" | "scr" | "ps1")
}

pub fn find_winrar() -> Option<String> {
    find_existing(&[
        r"C:\Program Files\WinRAR\WinRAR.exe",
        r"C:\Program Files (x86)\WinRAR\WinRAR.exe",
    ])
}

pub fn find_7zip_gui() -> Option<String> {
    find_existing(&[
        r"C:\Program Files\7-Zip\7zG.exe",
        r"C:\Program Files (x86)\7-Zip\7zG.exe",
    ])
}

pub fn find_7zip_fm() -> Option<String> {
    find_existing(&[
        r"C:\Program Files\7-Zip\7zFM.exe",
        r"C:\Program Files (x86)\7-Zip\7zFM.exe",
    ])
}

pub fn find_git_gui() -> Option<String> {
    find_existing(&[
        r"C:\Program Files\Git\cmd\git-gui.exe",
        r"C:\Program Files (x86)\Git\cmd\git-gui.exe",
    ])
}

pub fn find_git_bash() -> Option<String> {
    find_existing(&[
        r"C:\Program Files\Git\git-bash.exe",
        r"C:\Program Files (x86)\Git\git-bash.exe",
    ])
}

pub fn find_vs() -> Option<String> {
    let base = Path::new(r"C:\Program Files\Microsoft Visual Studio");
    if let Ok(years) = fs::read_dir(base) {
        let mut found = Vec::new();
        for y in years.flatten() {
            if let Ok(editions) = fs::read_dir(y.path()) {
                for ed in editions.flatten() {
                    let cand = ed.path().join("Common7").join("IDE").join("devenv.exe");
                    if cand.exists() {
                        found.push(cand.to_string_lossy().into_owned());
                    }
                }
            }
        }
        found.sort();
        if let Some(last) = found.pop() {
            return Some(last);
        }
    }
    None
}

pub fn find_notepad() -> Option<String> {
    find_existing(&[
        r"C:\Windows\System32\notepad.exe",
        r"C:\Windows\notepad.exe",
    ])
}

fn find_existing(cands: &[&str]) -> Option<String> {
    for c in cands {
        if Path::new(c).exists() {
            return Some((*c).to_string());
        }
    }
    None
}

pub fn open_with_windows(hwnd: HWND, path: &str) {
    let mut w: Vec<u16> = path.encode_utf16().collect();
    w.push(0);
    unsafe {
        let _ = ShellExecuteW(Some(hwnd), w!("open"), PCWSTR(w.as_ptr()), None, None, SW_SHOWNORMAL);
    }
}

pub fn run_as_admin(hwnd: HWND, path: &str) {
    let mut w: Vec<u16> = path.encode_utf16().collect();
    w.push(0);
    unsafe {
        let _ = ShellExecuteW(Some(hwnd), w!("runas"), PCWSTR(w.as_ptr()), None, None, SW_SHOWNORMAL);
    }
}

pub fn open_in_new_window(dir: &str) {
    if let Ok(exe) = env::current_exe() {
        let _ = Command::new(exe).arg(dir).spawn();
    }
}

pub fn edit_in_notepad(path: &str) {
    let _ = Command::new("notepad.exe").arg(path).spawn();
}

pub fn open_with_vs(dir: &str) -> bool {
    let Some(vs) = find_vs() else { return false };
    Command::new(vs).arg(dir).spawn().is_ok()
}

pub fn open_git_gui(dir: &str) -> bool {
    let Some(exe) = find_git_gui() else { return false };
    Command::new(exe).current_dir(dir).spawn().is_ok()
}

pub fn open_git_bash(dir: &str) -> bool {
    let Some(exe) = find_git_bash() else { return false };
    Command::new(exe).arg(format!("--cd={dir}")).spawn().is_ok()
}

pub fn run_winrar_action(target: &str, auto_name: bool) -> bool {
    let Some(exe) = find_winrar() else { return false };
    let p = Path::new(target);
    let Some(parent) = p.parent() else { return false };
    let Some(name) = p.file_name().map(|n| n.to_string_lossy().into_owned()) else { return false };
    let stem = p.file_stem().or_else(|| p.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| name.clone());
    if auto_name {
        Command::new(exe)
            .args(["a", "-r", "-ep1", &format!("{stem}.rar"), &name])
            .current_dir(parent)
            .spawn()
            .is_ok()
    } else {
        Command::new(exe)
            .args(["a", &name])
            .current_dir(parent)
            .spawn()
            .is_ok()
    }
}

pub fn run_7zip_action(target: &str, mode: &str) -> bool {
    let p = Path::new(target);
    let Some(parent) = p.parent() else { return false };
    let Some(name) = p.file_name().map(|n| n.to_string_lossy().into_owned()) else { return false };
    let stem = p.file_stem().or_else(|| p.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| name.clone());
    match mode {
        "open" => {
            let Some(fm) = find_7zip_fm() else { return false };
            Command::new(fm).arg(target).spawn().is_ok()
        }
        "dialog" => {
            let Some(g) = find_7zip_gui() else { return false };
            Command::new(g).args(["a", "-ad", &name]).current_dir(parent).spawn().is_ok()
        }
        "7z" => {
            let Some(g) = find_7zip_gui() else { return false };
            Command::new(g).args(["a", &format!("{stem}.7z"), &name]).current_dir(parent).spawn().is_ok()
        }
        "zip" => {
            let Some(g) = find_7zip_gui() else { return false };
            Command::new(g).args(["a", "-tzip", &format!("{stem}.zip"), &name]).current_dir(parent).spawn().is_ok()
        }
        _ => false,
    }
}

pub fn launch_troubleshoot_compat() {
    let _ = Command::new("msdt.exe").args(["/id", "PCWDiagnostic"]).spawn();
}

pub fn open_disk_cleanup(drive_letter: &str) {
    let _ = Command::new("cleanmgr.exe").args(["/d", drive_letter]).spawn();
}

pub fn launch_disk_cleanup(drive_letter: &str) {
    open_disk_cleanup(drive_letter);
}

pub fn launch_disk_optimize() {
    let _ = Command::new("dfrgui.exe").spawn();
}

pub fn launch_disk_check(hwnd: HWND, drive_letter: &str) {
    let args = format!("/k chkdsk {drive_letter}");
    let mut w_args: Vec<u16> = args.encode_utf16().collect();
    w_args.push(0);
    unsafe {
        let _ = ShellExecuteW(
            Some(hwnd),
            w!("runas"),
            w!("cmd.exe"),
            PCWSTR(w_args.as_ptr()),
            None,
            SW_SHOWNORMAL,
        );
    }
}

pub fn open_windows_properties(hwnd: HWND, path: &str) {
    let mut w: Vec<u16> = path.encode_utf16().collect();
    w.push(0);
    unsafe {
        let _ = ShellExecuteW(
            Some(hwnd),
            w!("properties"),
            PCWSTR(w.as_ptr()),
            None,
            None,
            SW_SHOWNORMAL,
        );
    }
}

pub fn open_bluetooth_transfer() {
    let _ = Command::new("fsquirt.exe").spawn();
}

fn ps_escape(s: &str) -> String {
    s.replace('\'', "''")
}

pub fn create_shortcut_in_place(hwnd: HWND, target: &str) {
    let target = target.to_string();
    let hwnd_raw = hwnd.0 as isize;
    thread::spawn(move || {
        let p = Path::new(&target);
        let Some(parent) = p.parent() else { return };
        let stem = p.file_stem()
            .or_else(|| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Item".to_string());
        let mut lnk_path = parent.join(format!("{stem} - Shortcut.lnk"));
        for n in 2..=200 {
            if !lnk_path.exists() { break; }
            lnk_path = parent.join(format!("{stem} - Shortcut ({n}).lnk"));
        }
        let work_dir = if p.is_dir() { p } else { parent };
        let script = format!(
            "$ws = New-Object -ComObject WScript.Shell; \
             $sc = $ws.CreateShortcut('{}'); \
             $sc.TargetPath = '{}'; \
             $sc.WorkingDirectory = '{}'; \
             $sc.Save()",
            ps_escape(&lnk_path.to_string_lossy()),
            ps_escape(&target),
            ps_escape(&work_dir.to_string_lossy()),
        );
        let _ = Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-Command", &script])
            .creation_flags(CREATE_NO_WINDOW)
            .status();
        unsafe {
            let _ = PostMessageW(Some(HWND(hwnd_raw as _)), WM_REFRESH_VIEW, WPARAM(0), LPARAM(0));
        }
    });
}

pub fn create_desktop_shortcut(target: &str) {
    let target = target.to_string();
    thread::spawn(move || {
        let Ok(profile) = env::var("USERPROFILE") else { return };
        let desk = Path::new(&profile).join("Desktop");
        let p = Path::new(&target);
        let stem = p.file_stem()
            .or_else(|| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Item".to_string());
        let mut lnk_path = desk.join(format!("{stem} - Shortcut.lnk"));
        for n in 2..=200 {
            if !lnk_path.exists() { break; }
            lnk_path = desk.join(format!("{stem} - Shortcut ({n}).lnk"));
        }
        let work_dir = if p.is_dir() { p } else { p.parent().unwrap_or(Path::new(&desk)) };
        let script = format!(
            "$ws = New-Object -ComObject WScript.Shell; \
             $sc = $ws.CreateShortcut('{}'); \
             $sc.TargetPath = '{}'; \
             $sc.WorkingDirectory = '{}'; \
             $sc.Save()",
            ps_escape(&lnk_path.to_string_lossy()),
            ps_escape(&target),
            ps_escape(&work_dir.to_string_lossy()),
        );
        let _ = Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-Command", &script])
            .creation_flags(CREATE_NO_WINDOW)
            .status();
    });
}

pub fn send_to_zip(hwnd: HWND, target: &str) {
    let target = target.to_string();
    let hwnd_raw = hwnd.0 as isize;
    thread::spawn(move || {
        let p = Path::new(&target);
        let Some(parent) = p.parent() else { return };
        let stem = p.file_stem()
            .or_else(|| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Archive".to_string());
        let mut zip_path = parent.join(format!("{stem}.zip"));
        for n in 2..=200 {
            if !zip_path.exists() { break; }
            zip_path = parent.join(format!("{stem} ({n}).zip"));
        }
        let script = format!(
            "Compress-Archive -LiteralPath '{}' -DestinationPath '{}' -Force",
            ps_escape(&target),
            ps_escape(&zip_path.to_string_lossy()),
        );
        let _ = Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-Command", &script])
            .creation_flags(CREATE_NO_WINDOW)
            .status();
        unsafe {
            let _ = PostMessageW(Some(HWND(hwnd_raw as _)), WM_REFRESH_VIEW, WPARAM(0), LPARAM(0));
        }
    });
}

pub fn send_to_documents(target: &str) -> bool {
    let Ok(profile) = env::var("USERPROFILE") else { return false };
    let docs = Path::new(&profile).join("Documents").to_string_lossy().into_owned();
    !paste_files_tracked(&docs, &[target.to_string()], false).is_empty()
}

pub fn send_to_recycle_bin(hwnd: HWND, path: &str) {
    let mut w: Vec<u16> = path.encode_utf16().collect();
    w.push(0);
    w.push(0);
    unsafe {
        let mut op = SHFILEOPSTRUCTW {
            hwnd,
            wFunc: FO_DELETE,
            pFrom: PCWSTR(w.as_ptr()),
            fFlags: FOF_ALLOWUNDO.0 as u16,
            ..Default::default()
        };
        let _ = SHFileOperationW(&mut op);
    }
}

#[allow(dead_code)]
pub fn send_to_recycle_bin_batch(hwnd: HWND, paths: &[String]) {
    if paths.is_empty() {
        return;
    }
    let mut w: Vec<u16> = Vec::new();
    for p in paths {
        w.extend(p.encode_utf16());
        w.push(0);
    }
    w.push(0);
    unsafe {
        let mut op = SHFILEOPSTRUCTW {
            hwnd,
            wFunc: FO_DELETE,
            pFrom: PCWSTR(w.as_ptr()),
            fFlags: FOF_ALLOWUNDO.0 as u16,
            ..Default::default()
        };
        let _ = SHFileOperationW(&mut op);
    }
}

pub fn open_in_terminal(dir: &str) {
    let target = if dir == THIS_PC_PATH {
        env::var("USERPROFILE").unwrap_or_else(|_| r"C:\".to_string())
    } else {
        dir.to_string()
    };
    if Command::new("wt.exe").arg("-d").arg(&target).spawn().is_err() {
        let _ = Command::new("powershell.exe").current_dir(&target).spawn();
    }
}

pub fn copy_to_clipboard(hwnd: HWND, text: &str) {
    let mut wide: Vec<u16> = text.encode_utf16().collect();
    wide.push(0);
    let len = wide.len() * size_of::<u16>();
    unsafe {
        if OpenClipboard(Some(hwnd)).is_err() {
            return;
        }
        let _ = EmptyClipboard();
        if let Ok(hm) = GlobalAlloc(GMEM_MOVEABLE, len) {
            let p = GlobalLock(hm) as *mut u16;
            if !p.is_null() {
                copy_nonoverlapping(wide.as_ptr(), p, wide.len());
                let _ = GlobalUnlock(hm);
                if SetClipboardData(CF_UNICODETEXT_FMT, Some(HANDLE(hm.0))).is_err() {
                    let _ = GlobalFree(Some(hm));
                }
            } else {
                let _ = GlobalFree(Some(hm));
            }
        }
        let _ = CloseClipboard();
    }
}

pub fn copy_as_path(hwnd: HWND, paths: &[String]) {
    let quoted: Vec<String> = paths.iter().map(|p| format!("\"{p}\"")).collect();
    copy_to_clipboard(hwnd, &quoted.join("\r\n"));
}

pub fn create_new_folder(dir: &str) -> Option<String> {
    if dir == THIS_PC_PATH || !Path::new(dir).exists() {
        return None;
    }
    let b = PathBuf::from(dir);
    for n in 1..=500 {
        let name = if n == 1 {
            "New Folder".to_string()
        } else {
            format!("New Folder ({n})")
        };
        let t = b.join(&name);
        if !t.exists() && fs::create_dir(&t).is_ok() {
            return Some(name);
        }
    }
    None
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> std::io::Result<()> {
    fs::create_dir_all(dst)?;
    for e in fs::read_dir(src)? {
        let e = e?;
        if e.file_type()?.is_dir() {
            copy_dir_recursive(&e.path(), &dst.join(e.file_name()))?;
        } else {
            fs::copy(e.path(), dst.join(e.file_name()))?;
        }
    }
    Ok(())
}

pub fn move_item(src: &Path, dst: &Path) -> bool {
    if !src.exists() || src == dst {
        return false;
    }
    if fs::rename(src, dst).is_ok() {
        return true;
    }
    if src.is_dir() {
        if copy_dir_recursive(src, dst).is_ok() {
            let _ = fs::remove_dir_all(src);
            return true;
        }
    } else if fs::copy(src, dst).is_ok() {
        let _ = fs::remove_file(src);
        return true;
    }
    false
}

fn is_same_or_subdir(parent: &Path, child: &Path) -> bool {
    let p = parent.to_string_lossy().to_lowercase();
    let c = child.to_string_lossy().to_lowercase();
    let p_trim = p.trim_end_matches('\\');
    c == p_trim || c.starts_with(&format!("{p_trim}\\"))
}

pub fn paste_files_tracked(dest_dir: &str, srcs: &[String], is_cut: bool) -> Vec<(String, String)> {
    let mut moved_or_copied = Vec::new();
    if dest_dir == THIS_PC_PATH || !Path::new(dest_dir).exists() {
        return moved_or_copied;
    }
    let dest = Path::new(dest_dir);
    for s in srcs {
        let src = Path::new(s);
        if !src.exists() {
            continue;
        }
        if src.is_dir() && is_same_or_subdir(src, dest) {
            continue;
        }
        let Some(fname) = src.file_name().map(|n| n.to_string_lossy().into_owned()) else {
            continue;
        };
        let mut target = dest.join(&fname);
        if is_cut && src.to_string_lossy().eq_ignore_ascii_case(&target.to_string_lossy()) {
            continue;
        }
        if target.exists() && !is_cut {
            let (st, ex) = match fname.rsplit_once('.') {
                Some((a, b)) if src.is_file() => (a.to_string(), format!(".{b}")),
                _ => (fname.clone(), String::new()),
            };
            for n in 1..=200 {
                let p = dest.join(if n == 1 {
                    format!("{st} - Copy{ex}")
                } else {
                    format!("{st} - Copy ({n}){ex}")
                });
                if !p.exists() {
                    target = p;
                    break;
                }
            }
        }
        let ok = if is_cut {
            move_item(src, &target)
        } else if src.is_dir() {
            copy_dir_recursive(src, &target).is_ok()
        } else {
            fs::copy(src, &target).is_ok()
        };
        if ok {
            moved_or_copied.push((s.clone(), target.to_string_lossy().into_owned()));
        }
    }
    moved_or_copied
}

pub fn set_file_attrs(path: &str, attrs: u32) -> bool {
    let mut wide: Vec<u16> = path.encode_utf16().collect();
    wide.push(0);
    unsafe { SetFileAttributesW(PCWSTR(wide.as_ptr()), FILE_FLAGS_AND_ATTRIBUTES(attrs)).is_ok() }
}

pub fn rename_stem(name: &str, is_dir: bool) -> String {
    if is_dir { return name.to_string(); }
    match name.rfind('.') {
        Some(i) if i > 0 => name[..i].to_string(),
        _ => name.to_string(),
    }
}

pub fn rename_ext(name: &str, is_dir: bool) -> String {
    if is_dir { return String::new(); }
    match name.rfind('.') {
        Some(i) if i > 0 => name[i..].to_string(),
        _ => String::new(),
    }
}

pub fn apply_rename(path: &str, new_name: &str) -> Option<String> {
    let p = Path::new(path);
    let parent = p.parent()?;
    let new_name = new_name.trim();
    if new_name.is_empty() { return None; }
    let dst = parent.join(new_name);
    if dst.exists() && dst.as_path() != p { return None; }
    if fs::rename(p, &dst).is_err() { return None; }
    Some(dst.to_string_lossy().into_owned())
}

pub fn open_system_about(hwnd: HWND) {
    unsafe {
        let _ = ShellExecuteW(
            Some(hwnd),
            w!("open"),
            w!("ms-settings:about"),
            None,
            None,
            SW_SHOWNORMAL,
        );
    }
}

pub fn launch_add_network_location() {
    let _ = Command::new("rundll32.exe")
        .args(["shwebsvc.dll,AddNetPlaceRunDll"])
        .spawn();
}

pub fn launch_format_drive(hwnd: HWND, drive_letter: &str) {
    let Some(ch) = drive_letter.chars().next() else { return };
    let uc = ch.to_ascii_uppercase();
    if !uc.is_ascii_alphabetic() || uc == 'C' {
        return;
    }
    let drive_idx = (uc as u8 - b'A') as u32;
    let hwnd_raw = hwnd.0 as isize;
    thread::spawn(move || unsafe {
        let _ = SHFormatDrive(hwnd_raw, drive_idx, 0xFFFF, 0);
    });
}