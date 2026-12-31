use std::{
    collections::HashMap,
    f32::consts::{FRAC_PI_2, TAU},
    fs,
    path::Path,
    sync::{
        atomic::{AtomicU64, Ordering},
        Mutex,
    },
    thread,
    time::Instant,
};

use windows::{
    core::{PCWSTR, PWSTR},
    Win32::{
        Foundation::{FILETIME, HWND, LPARAM, WPARAM},
        Graphics::{
            Direct2D::{Common::*, *},
            Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
        },
        Storage::FileSystem::*,
        UI::WindowsAndMessaging::PostMessageW,
    },
};

use crate::{
    config::{
        ease_out_back_amt, ease_out_cubic, extract_ext, filetime_to_secs, format_bytes_commas,
        format_size_precise, rgba, round_to_cluster, unix_secs_to_windows_date, with_alpha,
        IC_CHECK, IC_CLOSE, PROPS_ANIM_SECS, PROPS_H, PROPS_TABS_H, PROPS_TITLE_H, PROPS_W,
        WM_PROPS_READY,
    },
    fs_ops::{
        drive_root_of, query_cluster_size, query_drive_space, query_volume_info, set_file_attrs,
        win32_enum_dir, FileEntry,
    },
    gfx::{draw_entry_visual, GpuThumbCache, Painter, UiFonts},
    text_edit::TextInput,
    thumbs::{self, ThumbKey},
};

#[link(name = "shlwapi")]
unsafe extern "system" {
    fn AssocQueryStringW(
        flags: u32,
        str_type: u32,
        psz_assoc: PCWSTR,
        psz_extra: PCWSTR,
        psz_out: PWSTR,
        pcch_out: *mut u32,
    ) -> i32;
}

const ASSOCSTR_FRIENDLYAPPNAME: u32 = 4;
const MAX_CALC_DEPTH: usize = 64;

fn query_open_with_name(ext: &str) -> String {
    if ext.is_empty() {
        return "Default app".to_string();
    }
    let dot_ext = if ext.starts_with('.') {
        ext.to_ascii_lowercase()
    } else {
        format!(".{}", ext.to_ascii_lowercase())
    };
    let mut wide: Vec<u16> = dot_ext.encode_utf16().collect();
    wide.push(0);
    let mut buf = [0u16; 260];
    let mut len = buf.len() as u32;
    let hr = unsafe {
        AssocQueryStringW(
            0,
            ASSOCSTR_FRIENDLYAPPNAME,
            PCWSTR(wide.as_ptr()),
            PCWSTR::null(),
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
    };
    if hr >= 0 && len > 1 {
        let end = buf.iter().position(|&c| c == 0).unwrap_or((len as usize).min(buf.len()));
        let s = String::from_utf16_lossy(&buf[..end]).trim().to_string();
        if !s.is_empty() {
            return s;
        }
    }
    "Default app".to_string()
}

#[derive(Clone, Copy, PartialEq)]
pub enum PropsTab {
    General,
    Tools,
    Details,
}

#[derive(Clone, Copy, PartialEq)]
pub enum PropsHit {
    None,
    TitleBar,
    Close,
    Tab(usize),
    NameBox,
    ChangeOpenWith,
    ToggleRO,
    ToggleHidden,
    ToggleArchive,
    DiskCleanup,
    CheckDrive,
    OptimizeDrive,
    Ok,
    Cancel,
    Apply,
}

pub struct PropsLayout {
    pub win: D2D_RECT_F,
    pub title: D2D_RECT_F,
    pub close: D2D_RECT_F,
    pub tabs: Vec<(PropsTab, &'static str, D2D_RECT_F)>,
    pub body: D2D_RECT_F,
    pub name_box: D2D_RECT_F,
    pub change_open_with: D2D_RECT_F,
    pub ro: D2D_RECT_F,
    pub hid: D2D_RECT_F,
    pub arc: D2D_RECT_F,
    pub cleanup_btn: D2D_RECT_F,
    pub check_btn: D2D_RECT_F,
    pub optimize_btn: D2D_RECT_F,
    pub ok: D2D_RECT_F,
    pub cancel: D2D_RECT_F,
    pub apply: D2D_RECT_F,
}

impl PropsLayout {
    pub fn compute(win: D2D_RECT_F, is_dir: bool, is_drive: bool) -> Self {
        let title = D2D_RECT_F {
            left: win.left,
            top: win.top,
            right: win.right - 40.0,
            bottom: win.top + PROPS_TITLE_H,
        };
        let close = D2D_RECT_F {
            left: win.right - 38.0,
            top: win.top + 5.0,
            right: win.right - 8.0,
            bottom: win.top + PROPS_TITLE_H - 4.0,
        };
        let body = D2D_RECT_F {
            left: win.left + 12.0,
            top: win.top + PROPS_TITLE_H + PROPS_TABS_H,
            right: win.right - 12.0,
            bottom: win.bottom - 52.0,
        };
        let tab_top = body.top - PROPS_TABS_H + 4.0;
        let defs: &[(PropsTab, &str, f32)] = if is_drive {
            &[
                (PropsTab::General, "General", 74.0),
                (PropsTab::Tools, "Tools", 66.0),
                (PropsTab::Details, "Details", 72.0),
            ]
        } else {
            &[
                (PropsTab::General, "General", 74.0),
                (PropsTab::Details, "Details", 72.0),
            ]
        };
        let mut tx = body.left + 2.0;
        let mut tabs = Vec::with_capacity(defs.len());
        for &(id, lbl, tw) in defs {
            tabs.push((
                id,
                lbl,
                D2D_RECT_F {
                    left: tx,
                    top: tab_top,
                    right: tx + tw,
                    bottom: body.top + 1.0,
                },
            ));
            tx += tw + 4.0;
        }
        let (bx, by, bw) = (body.left, body.top, body.right - body.left);
        let name_box = D2D_RECT_F {
            left: bx + 64.0,
            top: by + 20.0,
            right: bx + bw - 14.0,
            bottom: by + 48.0,
        };
        let change_open_with = D2D_RECT_F {
            left: bx + bw - 92.0,
            top: by + 98.0,
            right: bx + bw - 14.0,
            bottom: by + 124.0,
        };
        let attr_y = if is_dir { by + 318.0 } else { by + 334.0 };
        let ro = D2D_RECT_F {
            left: bx + 108.0,
            top: attr_y,
            right: bx + 202.0,
            bottom: attr_y + 24.0,
        };
        let hid = D2D_RECT_F {
            left: bx + 208.0,
            top: attr_y,
            right: bx + 286.0,
            bottom: attr_y + 24.0,
        };
        let arc = D2D_RECT_F {
            left: bx + 290.0,
            top: attr_y,
            right: bx + 372.0,
            bottom: attr_y + 24.0,
        };
        let cleanup_btn = D2D_RECT_F {
            left: bx + bw - 120.0,
            top: by + 362.0,
            right: bx + bw - 14.0,
            bottom: by + 390.0,
        };
        let check_btn = D2D_RECT_F {
            left: bx + bw - 108.0,
            top: by + 100.0,
            right: bx + bw - 26.0,
            bottom: by + 128.0,
        };
        let optimize_btn = D2D_RECT_F {
            left: bx + bw - 108.0,
            top: by + 240.0,
            right: bx + bw - 26.0,
            bottom: by + 268.0,
        };
        let (btn_y, btn_h, btn_w) = (win.bottom - 40.0, 28.0, 80.0);
        let apply = D2D_RECT_F {
            left: win.right - 12.0 - btn_w,
            top: btn_y,
            right: win.right - 12.0,
            bottom: btn_y + btn_h,
        };
        let cancel = D2D_RECT_F {
            left: apply.left - 8.0 - btn_w,
            top: btn_y,
            right: apply.left - 8.0,
            bottom: btn_y + btn_h,
        };
        let ok = D2D_RECT_F {
            left: cancel.left - 8.0 - btn_w,
            top: btn_y,
            right: cancel.left - 8.0,
            bottom: btn_y + btn_h,
        };
        Self {
            win,
            title,
            close,
            tabs,
            body,
            name_box,
            change_open_with,
            ro,
            hid,
            arc,
            cleanup_btn,
            check_btn,
            optimize_btn,
            ok,
            cancel,
            apply,
        }
    }
}

pub struct PropsCalcResult {
    pub generation: u64,
    pub size: u64,
    pub size_on_disk: u64,
    pub files: u64,
    pub folders: u64,
}

pub static PROPS_GEN: AtomicU64 = AtomicU64::new(1);
pub static PROPS_OUT: Mutex<Option<PropsCalcResult>> = Mutex::new(None);

pub struct PropsDialog {
    pub path: String,
    pub orig_name: String,
    pub name: String,
    pub name_input: TextInput,
    pub location: String,
    pub kind: String,
    pub open_with_app: String,
    pub ext: String,
    pub is_dir: bool,
    pub is_drive: bool,
    pub drive_letter: String,
    pub drive_type: String,
    pub file_system: String,
    pub volume_serial: String,
    pub max_comp_len: u32,
    pub cluster_size: u64,
    pub bytes_per_sector: u32,
    pub sectors_per_cluster: u32,
    pub drive_total: u64,
    pub drive_free: u64,
    pub size_bytes: u64,
    pub size_on_disk: u64,
    pub files_count: u64,
    pub folders_count: u64,
    pub calculating: bool,
    pub created: String,
    pub modified: String,
    pub accessed: String,
    pub orig_attrs: u32,
    pub pending_attrs: u32,
    pub tab: PropsTab,
    pub details_scroll: f32,
    pub pos: Option<(f32, f32)>,
    pub donut_raw: Option<Vec<u8>>,
    pub donut_gpu: Option<ID2D1Bitmap>,
    pub open_time: Instant,
}

fn in_rect(r: D2D_RECT_F, x: f32, y: f32) -> bool {
    x >= r.left && x <= r.right && y >= r.top && y <= r.bottom
}

impl PropsDialog {
    pub fn cancel_pending_calc() {
        PROPS_GEN.fetch_add(1, Ordering::Relaxed);
    }

    pub fn is_animating(&self) -> bool {
        self.open_time.elapsed().as_secs_f32() < PROPS_ANIM_SECS
    }

    pub fn is_dirty(&self) -> bool {
        let attr_changed = !self.is_drive && self.pending_attrs != self.orig_attrs;
        let trimmed = self.name_input.text.trim();
        let name_changed = !self.is_drive && !trimmed.is_empty() && trimmed != self.orig_name;
        attr_changed || name_changed
    }

    #[allow(dead_code)]
    pub fn scroll_details(&mut self, delta: f32) -> bool {
        if self.tab != PropsTab::Details {
            return false;
        }
        let next = (self.details_scroll - (delta / 120.0) * 46.0).clamp(0.0, 200.0);
        if (next - self.details_scroll).abs() > 0.1 {
            self.details_scroll = next;
            return true;
        }
        false
    }

    pub fn window_rect(&self, win_w: f32, win_h: f32) -> D2D_RECT_F {
        let (l, t) = if let Some((px, py)) = self.pos {
            (
                px.clamp(8.0, (win_w - PROPS_W - 8.0).max(8.0)),
                py.clamp(8.0, (win_h - PROPS_H - 8.0).max(8.0)),
            )
        } else {
            (
                ((win_w - PROPS_W) * 0.5).max(8.0),
                ((win_h - PROPS_H) * 0.5).max(16.0),
            )
        };
        D2D_RECT_F {
            left: l,
            top: t,
            right: l + PROPS_W,
            bottom: t + PROPS_H,
        }
    }

    pub fn layout(&self, win_w: f32, win_h: f32) -> PropsLayout {
        PropsLayout::compute(self.window_rect(win_w, win_h), self.is_dir, self.is_drive)
    }

    pub fn hit_test(&self, win_w: f32, win_h: f32, x: f32, y: f32) -> PropsHit {
        let pl = self.layout(win_w, win_h);
        if in_rect(pl.close, x, y) {
            return PropsHit::Close;
        }
        for (idx, (_, _, tr)) in pl.tabs.iter().enumerate() {
            if in_rect(*tr, x, y) {
                return PropsHit::Tab(idx);
            }
        }
        if in_rect(pl.ok, x, y) {
            return PropsHit::Ok;
        }
        if in_rect(pl.cancel, x, y) {
            return PropsHit::Cancel;
        }
        if in_rect(pl.apply, x, y) {
            return PropsHit::Apply;
        }
        match self.tab {
            PropsTab::General => {
                if !self.is_drive && in_rect(pl.name_box, x, y) {
                    return PropsHit::NameBox;
                }
                if !self.is_dir && !self.is_drive && in_rect(pl.change_open_with, x, y) {
                    return PropsHit::ChangeOpenWith;
                }
                if !self.is_drive {
                    if in_rect(pl.ro, x, y) {
                        return PropsHit::ToggleRO;
                    }
                    if in_rect(pl.hid, x, y) {
                        return PropsHit::ToggleHidden;
                    }
                    if in_rect(pl.arc, x, y) {
                        return PropsHit::ToggleArchive;
                    }
                } else if in_rect(pl.cleanup_btn, x, y) {
                    return PropsHit::DiskCleanup;
                }
            }
            PropsTab::Tools if self.is_drive => {
                if in_rect(pl.check_btn, x, y) {
                    return PropsHit::CheckDrive;
                }
                if in_rect(pl.optimize_btn, x, y) {
                    return PropsHit::OptimizeDrive;
                }
            }
            _ => {}
        }
        if in_rect(pl.title, x, y) {
            return PropsHit::TitleBar;
        }
        PropsHit::None
    }

    pub fn apply_ready_result(&mut self) -> bool {
        let res = PROPS_OUT.lock().ok().and_then(|mut g| g.take());
        if let Some(r) = res {
            if PROPS_GEN.load(Ordering::Relaxed) == r.generation {
                self.size_bytes = r.size;
                self.size_on_disk = r.size_on_disk;
                self.files_count = r.files;
                self.folders_count = r.folders;
                self.calculating = false;
                return true;
            }
        }
        false
    }

    pub fn apply_changes(&mut self) -> Option<String> {
        if self.is_drive {
            return None;
        }
        if self.pending_attrs != self.orig_attrs && set_file_attrs(&self.path, self.pending_attrs) {
            self.orig_attrs = self.pending_attrs;
        }
        let mut renamed_to = None;
        let new_name = self.name_input.text.trim().to_string();
        if !new_name.is_empty() && new_name != self.orig_name {
            if let Some(parent) = Path::new(&self.path).parent() {
                let dst = parent.join(&new_name);
                if !dst.exists() && fs::rename(&self.path, &dst).is_ok() {
                    self.path = dst.to_string_lossy().into_owned();
                    self.orig_name = new_name.clone();
                    self.name = new_name.clone();
                    self.name_input.set_text(new_name.clone());
                    self.ext = extract_ext(&new_name, self.is_dir);
                    self.open_with_app = if self.is_dir {
                        String::new()
                    } else {
                        query_open_with_name(&self.ext)
                    };
                    self.kind = if self.is_dir {
                        "File folder".to_string()
                    } else if self.ext.is_empty() {
                        "File".to_string()
                    } else {
                        format!("{} File (.{})", self.ext, self.ext.to_lowercase())
                    };
                    renamed_to = Some(new_name);
                }
            }
        }
        self.name_input.blur();
        renamed_to
    }
}

fn build_donut_bgra(size: u32, used_ratio: f32, warn: bool) -> Vec<u8> {
    let mut out = vec![0u8; (size * size * 4) as usize];
    let (cx, cy) = (size as f32 * 0.5, size as f32 * 0.5);
    let (r_out, r_in) = (size as f32 * 0.45, size as f32 * 0.285);
    let ratio = used_ratio.clamp(0.0, 1.0);
    let sweep = ratio * TAU;
    let has_gap = ratio > 0.015 && ratio < 0.985;
    let gap_angle = if has_gap { 0.028 } else { 0.0 };

    let used_rgb = if warn { (0.95f32, 0.30, 0.32) } else { (0.14f32, 0.57, 0.96) };
    let used_hi = if warn { (1.00f32, 0.46, 0.44) } else { (0.34f32, 0.72, 1.00) };
    let free_rgb = (0.31f32, 0.34, 0.41);

    const SS: usize = 4;
    let inv_ss = 1.0 / SS as f32;
    let inv_n = 1.0 / (SS * SS) as f32;

    for y in 0..size {
        for x in 0..size {
            let (mut ar, mut ag, mut ab, mut aa) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
            for sy in 0..SS {
                let py = y as f32 + (sy as f32 + 0.5) * inv_ss - cy;
                for sx in 0..SS {
                    let px = x as f32 + (sx as f32 + 0.5) * inv_ss - cx;
                    let dist = (px * px + py * py).sqrt();
                    if dist >= r_in && dist <= r_out {
                        let mut ang = py.atan2(px) + FRAC_PI_2;
                        if ang < 0.0 {
                            ang += TAU;
                        }
                        let in_used = ang < sweep;
                        let near_gap = has_gap
                            && ((ang - sweep).abs() < gap_angle
                                || ang < gap_angle * 0.5
                                || ang > TAU - gap_angle * 0.5);
                        if near_gap {
                            continue;
                        }
                        let (r, g, b, a) = if in_used {
                            let t = ((dist - r_in) / (r_out - r_in)).clamp(0.0, 1.0);
                            let shade = 0.85 + 0.15 * t;
                            (
                                (used_rgb.0 + (used_hi.0 - used_rgb.0) * (1.0 - t) * 0.4) * shade,
                                (used_rgb.1 + (used_hi.1 - used_rgb.1) * (1.0 - t) * 0.4) * shade,
                                (used_rgb.2 + (used_hi.2 - used_rgb.2) * (1.0 - t) * 0.4) * shade,
                                1.0,
                            )
                        } else {
                            let t = ((dist - r_in) / (r_out - r_in)).clamp(0.0, 1.0);
                            let shade = 0.86 + 0.14 * t;
                            (free_rgb.0 * shade, free_rgb.1 * shade, free_rgb.2 * shade, 0.88)
                        };
                        ar += r * a;
                        ag += g * a;
                        ab += b * a;
                        aa += a;
                    }
                }
            }
            let idx = ((y * size + x) * 4) as usize;
            out[idx] = ((ab * inv_n).clamp(0.0, 1.0) * 255.0) as u8;
            out[idx + 1] = ((ag * inv_n).clamp(0.0, 1.0) * 255.0) as u8;
            out[idx + 2] = ((ar * inv_n).clamp(0.0, 1.0) * 255.0) as u8;
            out[idx + 3] = ((aa * inv_n).clamp(0.0, 1.0) * 255.0) as u8;
        }
    }
    out
}

fn spawn_props_folder_calc(hwnd: HWND, root: String, cluster_size: u64) {
    let generation = PROPS_GEN.fetch_add(1, Ordering::Relaxed) + 1;
    let hwnd_raw = hwnd.0 as isize;
    thread::spawn(move || {
        let (mut size, mut size_on_disk, mut files, mut folders) = (0u64, 0u64, 0u64, 0u64);
        let mut stack = vec![(root, 0usize)];
        while let Some((dir, depth)) = stack.pop() {
            if PROPS_GEN.load(Ordering::Relaxed) != generation {
                return;
            }
            win32_enum_dir(&dir, |name, is_dir, sz, _| {
                if is_dir {
                    folders += 1;
                    if depth < MAX_CALC_DEPTH {
                        let full = if dir.ends_with('\\') {
                            format!("{dir}{name}")
                        } else {
                            format!("{dir}\\{name}")
                        };
                        stack.push((full, depth + 1));
                    }
                } else {
                    files += 1;
                    size += sz;
                    size_on_disk += round_to_cluster(sz, cluster_size);
                }
            });
        }
        if PROPS_GEN.load(Ordering::Relaxed) == generation {
            if let Ok(mut g) = PROPS_OUT.lock() {
                *g = Some(PropsCalcResult {
                    generation,
                    size,
                    size_on_disk,
                    files,
                    folders,
                });
            }
            unsafe {
                let _ = PostMessageW(
                    Some(HWND(hwnd_raw as _)),
                    WM_PROPS_READY,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }
    });
}

pub fn build_props_dialog(hwnd: HWND, path: &str) -> PropsDialog {
    let is_drive = path.len() <= 3 && path.ends_with('\\');
    let root = drive_root_of(path);
    let (cluster_size, sectors_per_cluster, bytes_per_sector) = query_cluster_size(&root);
    let (drive_type, vol_label, file_system, volume_serial, max_comp_len) = query_volume_info(&root);

    let mut attr_data = WIN32_FILE_ATTRIBUTE_DATA::default();
    let mut wide: Vec<u16> = path.encode_utf16().collect();
    wide.push(0);
    let has_attr = unsafe {
        GetFileAttributesExW(
            PCWSTR(wide.as_ptr()),
            GetFileExInfoStandard,
            &mut attr_data as *mut _ as *mut _,
        )
        .is_ok()
    };

    let attrs = if has_attr { attr_data.dwFileAttributes } else { 0 };
    let is_dir = is_drive || (attrs & FILE_ATTRIBUTE_DIRECTORY.0) != 0;
    let (drive_total, drive_free) = if is_drive { query_drive_space(path) } else { (0, 0) };
    let size_bytes = if is_dir {
        0
    } else {
        ((attr_data.nFileSizeHigh as u64) << 32) | (attr_data.nFileSizeLow as u64)
    };
    let size_on_disk = if is_dir {
        0
    } else {
        round_to_cluster(size_bytes, cluster_size)
    };

    let drive_letter = root.chars().next().map(|c| format!("{c}:")).unwrap_or_else(|| "C:".to_string());
    let p = Path::new(path);
    let display_name = if is_drive {
        if !vol_label.is_empty() {
            format!("{vol_label} ({drive_letter})")
        } else if path.starts_with("C:") {
            format!("Local Disk ({drive_letter})")
        } else {
            format!("New Volume ({drive_letter})")
        }
    } else {
        p.file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.to_string())
    };
    let name_str = if is_drive {
        if !vol_label.is_empty() {
            vol_label
        } else if path.starts_with("C:") {
            "Local Disk".to_string()
        } else {
            "New Volume".to_string()
        }
    } else {
        display_name.clone()
    };

    let location = if is_drive {
        "This PC".to_string()
    } else {
        p.parent()
            .map(|pr| pr.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    let ext = extract_ext(&display_name, is_dir);
    let open_with_app = if is_dir || is_drive {
        String::new()
    } else {
        query_open_with_name(&ext)
    };
    let kind = if is_drive {
        drive_type.clone()
    } else if is_dir {
        "File folder".to_string()
    } else if ext.is_empty() {
        "File".to_string()
    } else {
        format!("{ext} File (.{})", ext.to_lowercase())
    };
    let fmt_ft = |ft: FILETIME| {
        let s = filetime_to_secs(ft);
        if s == 0 {
            "—".to_string()
        } else {
            unix_secs_to_windows_date(s)
        }
    };

    let donut_raw = if is_drive {
        let used = drive_total.saturating_sub(drive_free);
        let ratio = if drive_total > 0 {
            (used as f32 / drive_total as f32).clamp(0.0, 1.0)
        } else {
            0.0
        };
        Some(build_donut_bgra(160, ratio, ratio > 0.90))
    } else {
        None
    };

    if is_dir && !is_drive {
        spawn_props_folder_calc(hwnd, path.to_string(), cluster_size);
    }

    PropsDialog {
        path: path.to_string(),
        orig_name: name_str.clone(),
        name: display_name,
        name_input: TextInput::new(name_str),
        location,
        kind,
        open_with_app,
        ext,
        is_dir,
        is_drive,
        drive_letter,
        drive_type,
        file_system,
        volume_serial,
        max_comp_len,
        cluster_size,
        bytes_per_sector,
        sectors_per_cluster,
        drive_total,
        drive_free,
        size_bytes,
        size_on_disk,
        files_count: 0,
        folders_count: 0,
        calculating: is_dir && !is_drive,
        created: if has_attr { fmt_ft(attr_data.ftCreationTime) } else { "—".to_string() },
        modified: if has_attr { fmt_ft(attr_data.ftLastWriteTime) } else { "—".to_string() },
        accessed: if has_attr { fmt_ft(attr_data.ftLastAccessTime) } else { "—".to_string() },
        orig_attrs: attrs,
        pending_attrs: attrs,
        tab: PropsTab::General,
        details_scroll: 0.0,
        pos: None,
        donut_raw,
        donut_gpu: None,
        open_time: Instant::now(),
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_props_checkbox(
    p: &Painter,
    fonts: &UiFonts,
    rect: D2D_RECT_F,
    label: &str,
    checked: bool,
    hovered: bool,
    accent: D2D1_COLOR_F,
    border_hi: D2D1_COLOR_F,
    hover_bg: D2D1_COLOR_F,
    text_hi: D2D1_COLOR_F,
    a: f32,
) {
    let cb = D2D_RECT_F {
        left: rect.left,
        top: rect.top + 4.0,
        right: rect.left + 16.0,
        bottom: rect.top + 20.0,
    };
    p.draw_rr(
        cb,
        4.0,
        with_alpha(if checked { accent } else if hovered { hover_bg } else { rgba(1.0, 1.0, 1.0, 0.05) }, a),
        with_alpha(if checked { accent } else { border_hi }, a),
    );
    if checked {
        p.text(IC_CHECK, &fonts.icon_win, cb, with_alpha(rgba(0.05, 0.06, 0.09, 1.0), a));
    }
    p.text(label, &fonts.small, D2D_RECT_F { left: rect.left + 22.0, top: rect.top, right: rect.right, bottom: rect.bottom }, text_hi);
}

#[allow(clippy::too_many_arguments)]
fn draw_props_button(
    p: &Painter,
    fonts: &UiFonts,
    rect: D2D_RECT_F,
    label: &str,
    hovered: bool,
    enabled: bool,
    primary: bool,
    accent: D2D1_COLOR_F,
    border: D2D1_COLOR_F,
    a: f32,
) {
    let fill = if !enabled {
        rgba(1.0, 1.0, 1.0, 0.03)
    } else if primary {
        if hovered {
            rgba(accent.r, accent.g, accent.b, 0.36)
        } else {
            rgba(accent.r, accent.g, accent.b, 0.24)
        }
    } else if hovered {
        rgba(1.0, 1.0, 1.0, 0.14)
    } else {
        rgba(1.0, 1.0, 1.0, 0.07)
    };
    let brd = if !enabled {
        rgba(1.0, 1.0, 1.0, 0.08)
    } else if primary {
        accent
    } else {
        border
    };
    let fg = if enabled {
        rgba(0.98, 0.98, 0.99, 1.0)
    } else {
        rgba(1.0, 1.0, 1.0, 0.32)
    };
    p.draw_rr(rect, 5.0, with_alpha(fill, a), with_alpha(brd, a));
    p.text(label, &fonts.center_small, rect, with_alpha(fg, a));
}

#[allow(clippy::too_many_arguments)]
pub fn draw_props_dialog(
    hwnd: HWND,
    p: &Painter,
    fonts: &UiFonts,
    pd: &mut PropsDialog,
    raw_cache: &HashMap<ThumbKey, Option<thumbs::RawThumb>>,
    gpu_cache: &mut GpuThumbCache,
    hover: PropsHit,
    win_w: f32,
    win_h: f32,
    accent: D2D1_COLOR_F,
    border: D2D1_COLOR_F,
    border_hi: D2D1_COLOR_F,
    divider: D2D1_COLOR_F,
    hover_bg: D2D1_COLOR_F,
    text_hi: D2D1_COLOR_F,
    text_mid: D2D1_COLOR_F,
    text_dim: D2D1_COLOR_F,
) {
    let pl = pd.layout(win_w, win_h);
    let raw = (pd.open_time.elapsed().as_secs_f32() / PROPS_ANIM_SECS).clamp(0.0, 1.0);
    let b = ease_out_back_amt(raw, 1.25);
    let a = ease_out_cubic(raw);
    p.fill_rect(0.0, 0.0, win_w, win_h, rgba(0.0, 0.0, 0.0, 0.34 * a));

    let scale = 0.94 + 0.06 * b;
    let (cx, cy) = ((pl.win.left + pl.win.right) * 0.5, (pl.win.top + pl.win.bottom) * 0.5);
    let (hw, hh) = ((pl.win.right - pl.win.left) * 0.5 * scale, (pl.win.bottom - pl.win.top) * 0.5 * scale);
    let frame_r = D2D_RECT_F { left: cx - hw, top: cy - hh, right: cx + hw, bottom: cy + hh };

    p.draw_rr(frame_r, 10.0, with_alpha(rgba(0.095, 0.10, 0.125, 0.98), a), with_alpha(rgba(1.0, 1.0, 1.0, 0.22), a));
    p.fill_rect(frame_r.left + 12.0, frame_r.top + 0.8, frame_r.right - 12.0, frame_r.top + 1.6, with_alpha(rgba(1.0, 1.0, 1.0, 0.24), a));

    unsafe { p.ctx.PushAxisAlignedClip(&frame_r, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE); }

    let fake_entry = FileEntry {
        name: pd.name.clone(),
        full_path: pd.path.clone(),
        is_dir: pd.is_dir,
        ext: pd.ext.clone(),
        size_bytes: pd.size_bytes,
        size_text: String::new(),
        modified_secs: 0,
        modified_text: String::new(),
    };
    draw_entry_visual(hwnd, p, raw_cache, gpu_cache, &fake_entry, pl.win.left + 12.0, pl.win.top + 10.0, 16.0, a, false);
    p.text(&format!("{} Properties", pd.name), &fonts.small, D2D_RECT_F { left: pl.win.left + 35.0, top: pl.win.top, right: pl.close.left - 8.0, bottom: pl.win.top + PROPS_TITLE_H }, with_alpha(text_hi, a));
    if hover == PropsHit::Close {
        p.fill_rr(pl.close, 5.0, with_alpha(rgba(0.84, 0.18, 0.16, 0.92), a));
    }
    p.text(IC_CLOSE, &fonts.icon_win, pl.close, with_alpha(text_mid, a));

    let body_bg = rgba(0.125, 0.13, 0.16, 0.96);
    let body_brd = rgba(1.0, 1.0, 1.0, 0.13);
    for (idx, &(tid, lbl, tr)) in pl.tabs.iter().enumerate() {
        let active = pd.tab == tid;
        let hov = hover == PropsHit::Tab(idx);
        if active {
            let active_r = D2D_RECT_F { left: tr.left, top: tr.top - 2.0, right: tr.right, bottom: tr.bottom + 2.0 };
            p.draw_rr(active_r, 5.0, with_alpha(body_bg, a), with_alpha(body_brd, a));
            p.fill_rect(active_r.left + 6.0, active_r.top + 1.0, active_r.right - 6.0, active_r.top + 3.0, with_alpha(accent, a));
        } else {
            let inactive_r = D2D_RECT_F { left: tr.left, top: tr.top + 1.0, right: tr.right, bottom: tr.bottom - 2.0 };
            p.draw_rr(inactive_r, 5.0, with_alpha(if hov { rgba(1.0, 1.0, 1.0, 0.09) } else { rgba(1.0, 1.0, 1.0, 0.04) }, a), with_alpha(rgba(1.0, 1.0, 1.0, 0.08), a));
        }
        p.text(lbl, &fonts.center_small, D2D_RECT_F { left: tr.left, top: tr.top, right: tr.right, bottom: tr.bottom - 2.0 }, with_alpha(if active { text_hi } else { text_mid }, a));
    }

    p.draw_rr(pl.body, 6.0, with_alpha(body_bg, a), with_alpha(body_brd, a));
    if let Some((_, _, atr)) = pl.tabs.iter().find(|(tid, _, _)| *tid == pd.tab) {
        p.fill_rect(atr.left + 1.0, pl.body.top - 1.0, atr.right - 1.0, pl.body.top + 2.5, with_alpha(body_bg, a));
    }

    let (bx, by, bw) = (pl.body.left, pl.body.top, pl.body.right - pl.body.left);
    let row_divider = |yy: f32| {
        p.fill_rect(bx + 14.0, yy, bx + bw - 14.0, yy + 1.0, with_alpha(divider, a));
    };
    let draw_kv = |label: &str, val: &str, yy: f32| {
        p.text(label, &fonts.small, D2D_RECT_F { left: bx + 14.0, top: yy, right: bx + 106.0, bottom: yy + 22.0 }, with_alpha(text_dim, a));
        p.text(val, &fonts.small, D2D_RECT_F { left: bx + 108.0, top: yy, right: bx + bw - 14.0, bottom: yy + 22.0 }, with_alpha(text_hi, a));
    };

    match pd.tab {
        PropsTab::General => {
            draw_entry_visual(hwnd, p, raw_cache, gpu_cache, &fake_entry, bx + 14.0, by + 15.0, 38.0, a, false);
            let name_focused = !pd.is_drive && pd.name_input.focused;
            p.draw_rr(
                pl.name_box,
                4.0,
                with_alpha(
                    if pd.is_drive {
                        rgba(1.0, 1.0, 1.0, 0.03)
                    } else if name_focused {
                        rgba(0.06, 0.07, 0.095, 0.98)
                    } else {
                        rgba(1.0, 1.0, 1.0, 0.06)
                    },
                    a,
                ),
                with_alpha(if name_focused { accent } else { border }, a),
            );
            let name_txt_r = D2D_RECT_F {
                left: pl.name_box.left + 8.0,
                top: pl.name_box.top,
                right: pl.name_box.right - 8.0,
                bottom: pl.name_box.bottom,
            };
            pd.name_input.draw(
                p,
                fonts,
                &fonts.small,
                name_txt_r,
                if pd.is_drive { text_mid } else { text_hi },
                a,
            );
            row_divider(by + 64.0);

            if pd.is_drive {
                let used = pd.drive_total.saturating_sub(pd.drive_free);
                let ratio = if pd.drive_total > 0 { (used as f32 / pd.drive_total as f32).clamp(0.0, 1.0) } else { 0.0 };
                let used_col = if ratio > 0.90 { rgba(0.95, 0.30, 0.32, 1.0) } else { rgba(0.14, 0.57, 0.96, 1.0) };
                let free_col = rgba(0.35, 0.39, 0.46, 1.0);

                draw_kv("Type:", &pd.drive_type, by + 72.0);
                draw_kv("File system:", &pd.file_system, by + 96.0);
                row_divider(by + 124.0);

                let draw_space_row = |swatch: Option<D2D1_COLOR_F>, lbl: &str, bytes: u64, yy: f32| {
                    if let Some(sc) = swatch {
                        p.draw_rr(D2D_RECT_F { left: bx + 14.0, top: yy + 5.0, right: bx + 26.0, bottom: yy + 17.0 }, 2.0, with_alpha(sc, a), with_alpha(rgba(1.0, 1.0, 1.0, 0.20), a));
                    }
                    let lx = if swatch.is_some() { bx + 33.0 } else { bx + 14.0 };
                    p.text(lbl, &fonts.small, D2D_RECT_F { left: lx, top: yy, right: bx + 114.0, bottom: yy + 22.0 }, with_alpha(text_dim, a));
                    p.text(&format!("{} bytes", format_bytes_commas(bytes)), &fonts.small, D2D_RECT_F { left: bx + 116.0, top: yy, right: bx + bw - 82.0, bottom: yy + 22.0 }, with_alpha(text_hi, a));
                    p.text(&format_size_precise(bytes), &fonts.small, D2D_RECT_F { left: bx + bw - 80.0, top: yy, right: bx + bw - 14.0, bottom: yy + 22.0 }, with_alpha(text_mid, a));
                };
                draw_space_row(Some(used_col), "Used space:", used, by + 132.0);
                draw_space_row(Some(free_col), "Free space:", pd.drive_free, by + 156.0);
                p.fill_rect(bx + 14.0, by + 182.0, bx + bw - 14.0, by + 183.0, with_alpha(divider, a));
                draw_space_row(None, "Capacity:", pd.drive_total, by + 188.0);

                if pd.donut_gpu.is_none() {
                    if let Some(raw_px) = &pd.donut_raw {
                        let props = D2D1_BITMAP_PROPERTIES {
                            pixelFormat: D2D1_PIXEL_FORMAT {
                                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                            },
                            dpiX: 96.0,
                            dpiY: 96.0,
                        };
                        pd.donut_gpu = unsafe {
                            p.ctx
                                .CreateBitmap(
                                    D2D_SIZE_U { width: 160, height: 160 },
                                    Some(raw_px.as_ptr() as *const _),
                                    160 * 4,
                                    &props,
                                )
                                .ok()
                        };
                    }
                    if pd.donut_gpu.is_some() {
                        pd.donut_raw = None;
                    }
                }
                let chart_sz = 132.0;
                let chart_r = D2D_RECT_F {
                    left: bx + (bw - chart_sz) * 0.5,
                    top: by + 220.0,
                    right: bx + (bw + chart_sz) * 0.5,
                    bottom: by + 220.0 + chart_sz,
                };
                if let Some(bmp) = &pd.donut_gpu {
                    p.draw_bitmap_contain(bmp, chart_r, a);
                }
                p.text(&format!("{:.0}%", ratio * 100.0), &fonts.center_semi, D2D_RECT_F { left: chart_r.left, top: chart_r.top + 45.0, right: chart_r.right, bottom: chart_r.top + 68.0 }, with_alpha(text_hi, a));
                p.text("used", &fonts.center_small, D2D_RECT_F { left: chart_r.left, top: chart_r.top + 67.0, right: chart_r.right, bottom: chart_r.top + 86.0 }, with_alpha(text_dim, a));

                p.text(&format!("Drive {}", pd.drive_letter), &fonts.small, D2D_RECT_F { left: bx + 14.0, top: pl.cleanup_btn.top, right: pl.cleanup_btn.left - 12.0, bottom: pl.cleanup_btn.bottom }, with_alpha(text_mid, a));
                draw_props_button(p, fonts, pl.cleanup_btn, "Disk Cleanup", hover == PropsHit::DiskCleanup, true, false, accent, border_hi, a);
            } else if pd.is_dir {
                draw_kv("Type:", &pd.kind, by + 74.0);
                draw_kv("Location:", &pd.location, by + 100.0);
                let sz_txt = if pd.calculating { "Calculating…".to_string() } else { format!("{} ({} bytes)", format_size_precise(pd.size_bytes), format_bytes_commas(pd.size_bytes)) };
                let sod_txt = if pd.calculating { "Calculating…".to_string() } else { format!("{} ({} bytes)", format_size_precise(pd.size_on_disk), format_bytes_commas(pd.size_on_disk)) };
                let cnt_txt = if pd.calculating { "Calculating…".to_string() } else { format!("{} Files, {} Folders", format_bytes_commas(pd.files_count), format_bytes_commas(pd.folders_count)) };
                draw_kv("Size:", &sz_txt, by + 126.0);
                draw_kv("Size on disk:", &sod_txt, by + 152.0);
                draw_kv("Contains:", &cnt_txt, by + 178.0);
                row_divider(by + 210.0);
                draw_kv("Created:", &pd.created, by + 220.0);
                draw_kv("Modified:", &pd.modified, by + 246.0);
                draw_kv("Accessed:", &pd.accessed, by + 272.0);
                row_divider(by + 306.0);

                p.text("Attributes:", &fonts.small, D2D_RECT_F { left: bx + 14.0, top: pl.ro.top, right: bx + 106.0, bottom: pl.ro.bottom }, with_alpha(text_dim, a));
                draw_props_checkbox(p, fonts, pl.ro, "Read-only", (pd.pending_attrs & FILE_ATTRIBUTE_READONLY.0) != 0, hover == PropsHit::ToggleRO, accent, border_hi, hover_bg, with_alpha(text_hi, a), a);
                draw_props_checkbox(p, fonts, pl.hid, "Hidden", (pd.pending_attrs & FILE_ATTRIBUTE_HIDDEN.0) != 0, hover == PropsHit::ToggleHidden, accent, border_hi, hover_bg, with_alpha(text_hi, a), a);
                draw_props_checkbox(p, fonts, pl.arc, "Archive", (pd.pending_attrs & FILE_ATTRIBUTE_ARCHIVE.0) != 0, hover == PropsHit::ToggleArchive, accent, border_hi, hover_bg, with_alpha(text_hi, a), a);
                p.text("(Read-only applies to files in folder)", &fonts.small, D2D_RECT_F { left: bx + 108.0, top: by + 348.0, right: bx + bw - 14.0, bottom: by + 370.0 }, with_alpha(text_dim, a));
            } else {
                draw_kv("Type of file:", &pd.kind, by + 74.0);
                p.text("Opens with:", &fonts.small, D2D_RECT_F { left: bx + 14.0, top: by + 100.0, right: bx + 106.0, bottom: by + 124.0 }, with_alpha(text_dim, a));
                p.text(&pd.open_with_app, &fonts.small, D2D_RECT_F { left: bx + 108.0, top: by + 100.0, right: pl.change_open_with.left - 8.0, bottom: by + 124.0 }, with_alpha(text_hi, a));
                draw_props_button(p, fonts, pl.change_open_with, "Change…", hover == PropsHit::ChangeOpenWith, true, false, accent, border_hi, a);
                row_divider(by + 134.0);

                draw_kv("Location:", &pd.location, by + 144.0);
                draw_kv("Size:", &format!("{} ({} bytes)", format_size_precise(pd.size_bytes), format_bytes_commas(pd.size_bytes)), by + 170.0);
                draw_kv("Size on disk:", &format!("{} ({} bytes)", format_size_precise(pd.size_on_disk), format_bytes_commas(pd.size_on_disk)), by + 196.0);
                row_divider(by + 228.0);

                draw_kv("Created:", &pd.created, by + 238.0);
                draw_kv("Modified:", &pd.modified, by + 264.0);
                draw_kv("Accessed:", &pd.accessed, by + 290.0);
                row_divider(by + 322.0);

                p.text("Attributes:", &fonts.small, D2D_RECT_F { left: bx + 14.0, top: pl.ro.top, right: bx + 106.0, bottom: pl.ro.bottom }, with_alpha(text_dim, a));
                draw_props_checkbox(p, fonts, pl.ro, "Read-only", (pd.pending_attrs & FILE_ATTRIBUTE_READONLY.0) != 0, hover == PropsHit::ToggleRO, accent, border_hi, hover_bg, with_alpha(text_hi, a), a);
                draw_props_checkbox(p, fonts, pl.hid, "Hidden", (pd.pending_attrs & FILE_ATTRIBUTE_HIDDEN.0) != 0, hover == PropsHit::ToggleHidden, accent, border_hi, hover_bg, with_alpha(text_hi, a), a);
                draw_props_checkbox(p, fonts, pl.arc, "Archive", (pd.pending_attrs & FILE_ATTRIBUTE_ARCHIVE.0) != 0, hover == PropsHit::ToggleArchive, accent, border_hi, hover_bg, with_alpha(text_hi, a), a);
            }
        }
        PropsTab::Tools => {
            let card1 = D2D_RECT_F { left: bx + 14.0, top: by + 18.0, right: bx + bw - 14.0, bottom: by + 142.0 };
            p.draw_rr(card1, 6.0, with_alpha(rgba(1.0, 1.0, 1.0, 0.03), a), with_alpha(border, a));
            p.text("Error checking", &fonts.semi, D2D_RECT_F { left: card1.left + 14.0, top: card1.top + 10.0, right: card1.right - 14.0, bottom: card1.top + 32.0 }, with_alpha(text_hi, a));
            p.text(&format!("This option will check drive ({}) for file system errors using chkdsk.", pd.drive_letter), &fonts.small, D2D_RECT_F { left: card1.left + 14.0, top: card1.top + 36.0, right: card1.right - 14.0, bottom: card1.top + 76.0 }, with_alpha(text_mid, a));
            draw_props_button(p, fonts, pl.check_btn, "Check", hover == PropsHit::CheckDrive, true, false, accent, border_hi, a);

            let card2 = D2D_RECT_F { left: bx + 14.0, top: by + 158.0, right: bx + bw - 14.0, bottom: by + 282.0 };
            p.draw_rr(card2, 6.0, with_alpha(rgba(1.0, 1.0, 1.0, 0.03), a), with_alpha(border, a));
            p.text("Optimize and defragment drive", &fonts.semi, D2D_RECT_F { left: card2.left + 14.0, top: card2.top + 10.0, right: card2.right - 14.0, bottom: card2.top + 32.0 }, with_alpha(text_hi, a));
            p.text("Optimizing your computer's drives can help it run more efficiently.", &fonts.small, D2D_RECT_F { left: card2.left + 14.0, top: card2.top + 36.0, right: card2.right - 14.0, bottom: card2.top + 76.0 }, with_alpha(text_mid, a));
            draw_props_button(p, fonts, pl.optimize_btn, "Optimize", hover == PropsHit::OptimizeDrive, true, false, accent, border_hi, a);
        }
        PropsTab::Details => {
            let table_r = D2D_RECT_F { left: bx + 12.0, top: by + 12.0, right: bx + bw - 12.0, bottom: pl.body.bottom - 12.0 };
            p.draw_rr(table_r, 5.0, with_alpha(rgba(0.06, 0.065, 0.085, 0.72), a), with_alpha(border, a));
            let split_x = table_r.left + 140.0;
            p.fill_rect(table_r.left + 1.0, table_r.top + 1.0, table_r.right - 1.0, table_r.top + 26.0, with_alpha(rgba(1.0, 1.0, 1.0, 0.06), a));
            p.fill_rect(split_x, table_r.top + 1.0, split_x + 1.0, table_r.top + 26.0, with_alpha(divider, a));
            p.text("Property", &fonts.small, D2D_RECT_F { left: table_r.left + 10.0, top: table_r.top + 1.0, right: split_x - 6.0, bottom: table_r.top + 26.0 }, with_alpha(text_mid, a));
            p.text("Value", &fonts.small, D2D_RECT_F { left: split_x + 10.0, top: table_r.top + 1.0, right: table_r.right - 8.0, bottom: table_r.top + 26.0 }, with_alpha(text_mid, a));

            let mut rows: Vec<(&str, String, bool)> = Vec::new();
            if pd.is_drive {
                let used = pd.drive_total.saturating_sub(pd.drive_free);
                rows.push(("Volume", String::new(), true));
                rows.push(("Label", pd.name_input.text.clone(), false));
                rows.push(("Drive path", pd.path.clone(), false));
                rows.push(("Type", pd.drive_type.clone(), false));
                rows.push(("File system", pd.file_system.clone(), false));
                rows.push(("Serial number", pd.volume_serial.clone(), false));
                rows.push(("Max filename len", format!("{} chars", pd.max_comp_len), false));
                rows.push(("Space", String::new(), true));
                rows.push(("Cluster size", format!("{} bytes", format_bytes_commas(pd.cluster_size)), false));
                rows.push(("Bytes / sector", format!("{} bytes", pd.bytes_per_sector), false));
                rows.push(("Sectors / cluster", pd.sectors_per_cluster.to_string(), false));
                rows.push(("Used bytes", format_bytes_commas(used), false));
                rows.push(("Free bytes", format_bytes_commas(pd.drive_free), false));
                rows.push(("Total bytes", format_bytes_commas(pd.drive_total), false));
            } else {
                let mut flags = Vec::new();
                if (pd.pending_attrs & FILE_ATTRIBUTE_READONLY.0) != 0 { flags.push("R"); }
                if (pd.pending_attrs & FILE_ATTRIBUTE_HIDDEN.0) != 0 { flags.push("H"); }
                if (pd.pending_attrs & FILE_ATTRIBUTE_ARCHIVE.0) != 0 { flags.push("A"); }
                if (pd.pending_attrs & FILE_ATTRIBUTE_SYSTEM.0) != 0 { flags.push("S"); }
                let flag_str = if flags.is_empty() { "Normal".to_string() } else { flags.join("") };

                rows.push(("File", String::new(), true));
                rows.push(("Name", pd.orig_name.clone(), false));
                rows.push(("Item type", pd.kind.clone(), false));
                rows.push(("Folder path", pd.location.clone(), false));
                rows.push(("Full path", pd.path.clone(), false));
                rows.push(("Size", if pd.calculating { "Calculating…".to_string() } else { format_size_precise(pd.size_bytes) }, false));
                rows.push(("Size on disk", if pd.calculating { "Calculating…".to_string() } else { format_size_precise(pd.size_on_disk) }, false));
                rows.push(("Date created", pd.created.clone(), false));
                rows.push(("Date modified", pd.modified.clone(), false));
                rows.push(("Date accessed", pd.accessed.clone(), false));
                rows.push(("Storage", String::new(), true));
                rows.push(("Attributes", flag_str, false));
                rows.push(("File system", pd.file_system.clone(), false));
                rows.push(("Cluster size", format!("{} bytes", format_bytes_commas(pd.cluster_size)), false));
            }

            unsafe { p.ctx.PushAxisAlignedClip(&D2D_RECT_F { left: table_r.left + 1.0, top: table_r.top + 27.0, right: table_r.right - 1.0, bottom: table_r.bottom - 1.0 }, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE); }
            let mut ry = table_r.top + 27.0 - pd.details_scroll;
            let mut zebra = false;
            for (k, v, is_hdr) in rows {
                if ry + 23.0 < table_r.top + 27.0 {
                    ry += 23.0;
                    if !is_hdr { zebra = !zebra; }
                    continue;
                }
                if ry > table_r.bottom {
                    break;
                }
                if is_hdr {
                    p.fill_rect(table_r.left + 1.0, ry, table_r.right - 1.0, ry + 23.0, with_alpha(rgba(1.0, 1.0, 1.0, 0.04), a));
                    p.text(k, &fonts.semi, D2D_RECT_F { left: table_r.left + 10.0, top: ry, right: table_r.right - 8.0, bottom: ry + 23.0 }, with_alpha(accent, a));
                    ry += 23.0;
                    zebra = false;
                } else {
                    if zebra {
                        p.fill_rect(table_r.left + 1.0, ry, table_r.right - 1.0, ry + 23.0, with_alpha(rgba(1.0, 1.0, 1.0, 0.025), a));
                    }
                    p.text(k, &fonts.small, D2D_RECT_F { left: table_r.left + 10.0, top: ry, right: split_x - 6.0, bottom: ry + 23.0 }, with_alpha(text_dim, a));
                    p.text(&v, &fonts.small, D2D_RECT_F { left: split_x + 10.0, top: ry, right: table_r.right - 8.0, bottom: ry + 23.0 }, with_alpha(text_hi, a));
                    ry += 23.0;
                    zebra = !zebra;
                }
            }
            unsafe { p.ctx.PopAxisAlignedClip(); }
        }
    }

    let dirty = pd.is_dirty();
    draw_props_button(p, fonts, pl.ok, "OK", hover == PropsHit::Ok, true, true, accent, border_hi, a);
    draw_props_button(p, fonts, pl.cancel, "Cancel", hover == PropsHit::Cancel, true, false, accent, border_hi, a);
    draw_props_button(p, fonts, pl.apply, "Apply", hover == PropsHit::Apply, dirty, false, accent, border_hi, a);

    unsafe { p.ctx.PopAxisAlignedClip(); }
}