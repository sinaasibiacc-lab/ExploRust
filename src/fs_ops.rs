use std::{
    collections::VecDeque,
    env, fs,
    path::{Path, PathBuf},
    process::Command,
    ptr::copy_nonoverlapping,
    sync::{
        atomic::{AtomicU64, AtomicUsize, Ordering},
        Arc, Condvar, Mutex,
    },
    thread,
    time::Instant,
};

use windows::{
    core::{w, PCWSTR},
    Win32::{
        Foundation::{FILETIME, HANDLE, HWND, LPARAM, WPARAM},
        Graphics::Direct2D::Common::D2D1_COLOR_F,
        Storage::FileSystem::*,
        System::{
            DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData},
            Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE},
        },
        UI::{
            Shell::{SHFileOperationW, ShellExecuteW, FOF_ALLOWUNDO, FO_DELETE, SHFILEOPSTRUCTW},
            WindowsAndMessaging::{PostMessageW, SW_SHOWNORMAL},
        },
    },
};

use crate::config::{
    extract_ext, filetime_parts, format_size, rgba, utf16_buf_to_string, SortBy,
    CF_UNICODETEXT_FMT, IC_DESKTOP, IC_DOC, IC_DOWNLOAD, IC_DRIVE, IC_HOME, IC_MUSIC, IC_PICTURE,
    IC_VIDEO, THIS_PC_PATH, WM_SEARCH_DONE, WM_SEARCH_UPDATE,
};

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

pub fn read_entries_fast(path: &str) -> Vec<FileEntry> {
    let mut out = Vec::new();
    win32_enum_dir(path, |name, is_dir, size, ft| {
        let full_path = if path.ends_with('\\') {
            format!("{path}{name}")
        } else {
            format!("{path}\\{name}")
        };
        let (secs, modified_text) = filetime_parts(ft);
        out.push(FileEntry {
            name: name.to_string(),
            full_path,
            is_dir,
            ext: extract_ext(name, is_dir),
            size_bytes: if is_dir { 0 } else { size },
            size_text: if is_dir { String::new() } else { format_size(size) },
            modified_secs: secs,
            modified_text,
        });
    });
    out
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
        for d in ['C', 'D', 'E', 'F', 'G'] {
            let p = format!(r"{d}:\");
            if Path::new(&p).exists() {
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
    let mut v = Vec::new();
    for l in ['C', 'D', 'E', 'F', 'G'] {
        let p = format!(r"{l}:\");
        if Path::new(&p).exists() {
            let (t, f) = query_drive_space(&p);
            v.push(DriveInfo {
                label: if l == 'C' {
                    format!("Local Disk ({l}:)")
                } else {
                    format!("New Volume ({l}:)")
                },
                path: p,
                total: t,
                free: f,
            });
        }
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
        list.push(SidebarEntry {
            label: if d.path.starts_with("C:") {
                "Local Disk (C:)"
            } else if d.path.starts_with("D:") {
                "New Volume (D:)"
            } else if d.path.starts_with("E:") {
                "Volume (E:)"
            } else {
                "Drive"
            },
            path: d.path.clone(),
            icon: IC_DRIVE,
            accent: rgba(0.55, 0.78, 1.0, 0.95),
        });
    }
    list
}

pub fn open_with_windows(hwnd: HWND, path: &str) {
    let mut w: Vec<u16> = path.encode_utf16().collect();
    w.push(0);
    unsafe {
        let _ = ShellExecuteW(Some(hwnd), w!("open"), PCWSTR(w.as_ptr()), None, None, SW_SHOWNORMAL);
    }
}

pub fn open_with_picker(path: &str) {
    let _ = Command::new("rundll32.exe")
        .args(["shell32.dll,OpenAs_RunDLL", path])
        .spawn();
}

pub fn launch_disk_cleanup(drive_letter: &str) {
    let _ = Command::new("cleanmgr.exe").args(["/d", drive_letter]).spawn();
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
                let _ = SetClipboardData(CF_UNICODETEXT_FMT, Some(HANDLE(hm.0)));
            }
        }
        let _ = CloseClipboard();
    }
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
            let _ = fs::copy(e.path(), dst.join(e.file_name()));
        }
    }
    Ok(())
}

pub fn paste_files(dest_dir: &str, srcs: &[String], is_cut: bool) {
    if dest_dir == THIS_PC_PATH || !Path::new(dest_dir).exists() {
        return;
    }
    let dest = Path::new(dest_dir);
    for s in srcs {
        let src = Path::new(s);
        let Some(fname) = src.file_name().map(|n| n.to_string_lossy().into_owned()) else {
            continue;
        };
        let mut target = dest.join(&fname);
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
        if is_cut {
            if fs::rename(src, &target).is_err() {
                if src.is_dir() {
                    if copy_dir_recursive(src, &target).is_ok() {
                        let _ = fs::remove_dir_all(src);
                    }
                } else if fs::copy(src, &target).is_ok() {
                    let _ = fs::remove_file(src);
                }
            }
        } else if src.is_dir() {
            let _ = copy_dir_recursive(src, &target);
        } else {
            let _ = fs::copy(src, &target);
        }
    }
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

#[link(name = "shell32")]
unsafe extern "system" {
    fn SHFormatDrive(hwnd: isize, drive: u32, fmt_id: u32, options: u32) -> u32;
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

pub fn launch_folder_options() {
    let _ = Command::new("rundll32.exe")
        .args(["shell32.dll,Options_RunDLL", "0"])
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