#![windows_subsystem = "windows"]

mod config;
mod confirm;
mod ctx_menu;
mod fs_ops;
mod gfx;
mod meglass;
mod options;
mod props;
mod shell_menu;
mod shell_new;
mod text_edit;
mod thumbs;

use config::*;
use confirm::*;
use ctx_menu::*;
use fs_ops::*;
use gfx::*;
use meglass::{MeGlassEngine, MeGlassParams};
use options::*;
use props::*;
use shell_new::*;
use text_edit::{caret_index_from_x, char_len, char_to_byte, is_valid_filename_char, TextInput};
use thumbs::{ThumbKey, WM_THUMB_READY};

use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    env,
    path::Path,
    process::Command,
    sync::atomic::Ordering,
    time::{Duration, Instant},
};

use windows::{
    core::{w, PCWSTR, Result},
    Win32::{
        Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
        Graphics::{
            Direct2D::{Common::{D2D1_COLOR_F, D2D_RECT_F}, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, ID2D1RenderTarget},
            Dwm::{DwmExtendFrameIntoClientArea, DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND},
            Gdi::{BeginPaint, EndPaint, GetMonitorInfoW, GetStockObject, InvalidateRect, MonitorFromWindow, ScreenToClient, BLACK_BRUSH, HBRUSH, MONITORINFO, MONITOR_DEFAULTTONEAREST, PAINTSTRUCT},
        },
        Storage::FileSystem::{FindClose, FindExInfoBasic, FindExSearchNameMatch, FindFirstFileExW, FindNextFileW, FILE_ATTRIBUTE_ARCHIVE, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_READONLY, FILE_ATTRIBUTE_SYSTEM, FIND_FIRST_EX_LARGE_FETCH, WIN32_FIND_DATAW},
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Controls::MARGINS,
            Input::KeyboardAndMouse::{GetKeyState, ReleaseCapture, SetCapture, VIRTUAL_KEY, VK_BACK, VK_CONTROL, VK_DELETE, VK_DOWN, VK_END, VK_ESCAPE, VK_F12, VK_F5, VK_HOME, VK_INSERT, VK_LEFT, VK_MENU, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_SPACE, VK_TAB, VK_UP},
            WindowsAndMessaging::*,
        },
    },
};

const SETTINGS_PATH: &str = "Settings";
const NETWORK_PATH: &str = "Network";
const MAX_HISTORY: usize = 32;
const PREVIEW_PANE_W: f32 = 252.0;
const WM_DEVICECHANGE: u32 = 0x0219;
const DBT_DEVICEARRIVAL: usize = 0x8000;
const DBT_DEVICEREMOVECOMPLETE: usize = 0x8004;
const IC_PIN: &str = "\u{E718}";
const IC_NETWORK: &str = "\u{E774}";
const SB_ROW_H: f32 = 28.0;
const SB_SEP_H: f32 = 12.0;
const GROUP_HDR_H: f32 = 28.0;

#[derive(Clone)]
enum SidebarItem {
    Sep,
    Row {
        label: String,
        path: String,
        icon: &'static str,
        accent: D2D1_COLOR_F,
        depth: u8,
        pinned: bool,
        expandable: bool,
        expanded: bool,
        yellow_folder: bool,
    },
}

fn key_mods() -> (bool, bool, bool) {
    unsafe { (GetKeyState(VK_CONTROL.0 as i32) < 0, GetKeyState(VK_SHIFT.0 as i32) < 0, GetKeyState(VK_MENU.0 as i32) < 0) }
}
fn is_protected_name(name: &str) -> bool {
    matches!(name.to_ascii_lowercase().as_str(), "$recycle.bin" | "system volume information" | "desktop.ini" | "dumpstack.log.tmp" | "pagefile.sys" | "hiberfil.sys" | "swapfile.sys")
}
fn is_downloads_path(path: &str) -> bool {
    let lower = path.trim_end_matches('\\').to_ascii_lowercase();
    lower.ends_with("\\downloads")
}
fn read_entries_opts(path: &str, opts: ExplorerOptions) -> Vec<FileEntry> {
    let mut out = Vec::new();
    let pat = if path.ends_with('\\') { format!("{path}*") } else { format!("{path}\\*") };
    let wide = to_wide_z(&pat);
    let mut data = WIN32_FIND_DATAW::default();
    unsafe {
        let Ok(h) = FindFirstFileExW(PCWSTR(wide.as_ptr()), FindExInfoBasic, &mut data as *mut _ as *mut _, FindExSearchNameMatch, None, FIND_FIRST_EX_LARGE_FETCH) else { return out; };
        loop {
            let name = utf16_buf_to_string(&data.cFileName);
            if name != "." && name != ".." {
                let a = data.dwFileAttributes;
                let (hid, sys) = ((a & FILE_ATTRIBUTE_HIDDEN.0) != 0, (a & FILE_ATTRIBUTE_SYSTEM.0) != 0 || is_protected_name(&name));
                if !((opts.hide_protected_os && sys) || (!opts.show_hidden && hid)) {
                    let is_dir = (a & FILE_ATTRIBUTE_DIRECTORY.0) != 0;
                    let sz = ((data.nFileSizeHigh as u64) << 32) | (data.nFileSizeLow as u64);
                    let full_path = if path.ends_with('\\') { format!("{path}{name}") } else { format!("{path}\\{name}") };
                    let (secs, modified_text) = filetime_parts(data.ftLastWriteTime);
                    let ext = extract_ext(&name, is_dir);
                    out.push(FileEntry { name, full_path, is_dir, ext, size_bytes: if is_dir { 0 } else { sz }, size_text: if is_dir { String::new() } else { format_size(sz) }, modified_secs: secs, modified_text });
                }
            }
            if FindNextFileW(h, &mut data).is_err() { break; }
        }
        let _ = FindClose(h);
    }
    out
}
fn read_subdirs_only(path: &str, opts: ExplorerOptions) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let pat = if path.ends_with('\\') { format!("{path}*") } else { format!("{path}\\*") };
    let wide = to_wide_z(&pat);
    let mut data = WIN32_FIND_DATAW::default();
    unsafe {
        let Ok(h) = FindFirstFileExW(PCWSTR(wide.as_ptr()), FindExInfoBasic, &mut data as *mut _ as *mut _, FindExSearchNameMatch, None, FIND_FIRST_EX_LARGE_FETCH) else { return out; };
        loop {
            let name = utf16_buf_to_string(&data.cFileName);
            if name != "." && name != ".." {
                let a = data.dwFileAttributes;
                let is_dir = (a & FILE_ATTRIBUTE_DIRECTORY.0) != 0;
                let (hid, sys) = ((a & FILE_ATTRIBUTE_HIDDEN.0) != 0, (a & FILE_ATTRIBUTE_SYSTEM.0) != 0 || is_protected_name(&name));
                if is_dir && !((opts.hide_protected_os && sys) || (!opts.show_hidden && hid)) {
                    let full = if path.ends_with('\\') { format!("{path}{name}") } else { format!("{path}\\{name}") };
                    out.push((name, full));
                    if out.len() >= 48 { break; }
                }
            }
            if FindNextFileW(h, &mut data).is_err() { break; }
        }
        let _ = FindClose(h);
    }
    out.sort_by(|a, b| a.0.to_lowercase().cmp(&b.0.to_lowercase()));
    out
}
fn display_name_for(e: &FileEntry, hide_ext: bool) -> String { if !hide_ext || e.is_dir { e.name.clone() } else { rename_stem(&e.name, false) } }
fn drive_display_label(label: &str, show_letters: bool) -> String {
    if show_letters { label.to_string() } else { label.rsplit_once(" (").map(|(h, _)| h.to_string()).unwrap_or_else(|| label.to_string()) }
}
fn is_cut_path(cut: &[String], path: &str) -> bool { !cut.is_empty() && cut.iter().any(|c| c.eq_ignore_ascii_case(path)) }
#[allow(clippy::too_many_arguments)]
fn draw_item_visual(hwnd: HWND, p: &Painter, raw: &HashMap<ThumbKey, Option<thumbs::RawThumb>>, gpu: &mut GpuThumbCache, e: &FileEntry, x: f32, y: f32, sz: f32, a: f32, badge: bool, opts: ExplorerOptions) {
    if opts.always_icons_never_thumbs { draw_icon_only_shared(hwnd, p, raw, gpu, e, x, y, sz, a); }
    else { draw_entry_visual(hwnd, p, raw, gpu, e, x, y, sz, a, badge && opts.thumb_file_icon); }
}
fn item_checkbox_rect(vm: ViewMode, r: D2D_RECT_F) -> D2D_RECT_F {
    match vm {
        ViewMode::ExtraLargeIcons | ViewMode::LargeIcons | ViewMode::MediumIcons => {
            D2D_RECT_F { left: r.left + 6.0, top: r.top + 6.0, right: r.left + 21.0, bottom: r.top + 21.0 }
        }
        _ => {
            let cy = (r.top + r.bottom) * 0.5;
            D2D_RECT_F { left: r.left + 4.0, top: cy - 7.5, right: r.left + 19.0, bottom: cy + 7.5 }
        }
    }
}

#[derive(Clone, Copy)] enum WinAction { Minimize, MaxToggle, Close }
#[derive(Clone, Copy, PartialEq)] enum FocusField { None, Sidebar, Address, Search }
#[derive(Clone, Copy, PartialEq)] enum PaneMode { None, Preview, Details }
#[derive(Clone, Copy, PartialEq)] enum PcSelection { Folder(usize), Drive(usize) }
#[derive(Clone)] struct RenameState { fidx: usize, path: String, ext: String, input: String, caret: usize, replace_all: bool, blink: Instant }
struct CtxOpenReq { x: f32, y: f32, paths: Vec<String>, is_dir: bool, empty: bool }
#[derive(Clone, Copy, PartialEq)]
enum HitZone {
    None, ListEmpty, WinMin, WinMax, WinClose, Tab(usize), TabClose(usize), TabAdd,
    BtnBack, BtnForward, BtnUp, BtnRefresh, Breadcrumb(usize), AddressBarEmpty, AddrClear, AddrRecent(usize),
    SearchBox, SearchClear, CmdNew, CmdBtn(usize), BtnShot, ThemePreset(usize), PanelSlider(usize), OpenFolderOptions,
    QuickViewDetails, QuickViewLarge, CtxItem(usize), SubItem(usize),
    Confirm(ConfirmHit), Props(PropsHit), Options(OptionsHit),
    ColHeader(usize), ListScrollbar,
    SidebarRow(usize), SidebarChevron(usize), SidebarSettings, ThisPcFolder(usize), ThisPcDrive(usize), FileRow(usize),
}
struct Crumb { label: String, path: String, rect: D2D_RECT_F }
struct ClosingTab { slot: usize, title: String, is_pc: bool, is_settings: bool, start_w: f32, start: Instant }
struct ViewLayout { list_x: f32, list_top: f32, avail_w: f32, avail_h: f32, cols: usize, rows: usize, cell_w: f32, cell_h: f32, gap_x: f32, gap_y: f32, pad_x: f32, pad_y: f32, col_major: bool }
impl ViewLayout {
    fn compute(mode: ViewMode, mc: D2D_RECT_F, count: usize, compact: bool) -> Self {
        let (list_x, list_top) = (mc.left + 4.0, mc.top + CMD_BAR_H + if mode.has_header() { HEADER_H + 4.0 } else { 8.0 });
        let (avail_w, avail_h) = ((mc.right - mc.left - 14.0).max(160.0), (mc.bottom - 12.0 - list_top).max(60.0));
        let (cw, ch, mgx, gy, px, py, cm) = match mode {
            ViewMode::ExtraLargeIcons => (176.0, 184.0, 6.0, if compact { 4.0 } else { 10.0 }, 10.0, if compact { 4.0 } else { 10.0 }, false),
            ViewMode::LargeIcons => (112.0, 152.0, 2.0, if compact { 2.0 } else { 6.0 }, 8.0, if compact { 4.0 } else { 8.0 }, false),
            ViewMode::MediumIcons => (94.0, 102.0, 4.0, if compact { 2.0 } else { 6.0 }, 8.0, if compact { 4.0 } else { 8.0 }, false),
            ViewMode::SmallIcons => (200.0, if compact { 23.0 } else { 28.0 }, 8.0, if compact { 1.0 } else { 2.0 }, 10.0, if compact { 3.0 } else { 6.0 }, false),
            ViewMode::List => (224.0, if compact { 22.0 } else { 26.0 }, 10.0, if compact { 1.0 } else { 2.0 }, 10.0, if compact { 3.0 } else { 6.0 }, true),
            ViewMode::Details => (avail_w, if compact { 25.0 } else { 32.0 }, 0.0, 0.0, 6.0, 2.0, false),
            ViewMode::Tiles => (254.0, 64.0, 8.0, if compact { 4.0 } else { 8.0 }, 10.0, if compact { 4.0 } else { 8.0 }, false),
            ViewMode::Content => (avail_w, 56.0, 0.0, if compact { 0.0 } else { 2.0 }, 8.0, if compact { 2.0 } else { 4.0 }, false),
        };
        if cm {
            let rows = (((avail_h - py * 2.0 + gy) / (ch + gy)).floor() as usize).max(1);
            Self { list_x, list_top, avail_w, avail_h, cols: ((count + rows - 1) / rows).max(1), rows, cell_w: cw, cell_h: ch, gap_x: mgx, gap_y: gy, pad_x: px, pad_y: py, col_major: true }
        } else {
            let content_w = (avail_w - px * 2.0).max(cw);
            let (cols, gap_x) = if matches!(mode, ViewMode::Details | ViewMode::Content) { (1, 0.0) } else {
                let c = (((content_w + mgx) / (cw + mgx)).floor() as usize).max(1);
                (c, if c > 1 { ((content_w - c as f32 * cw) / (c - 1) as f32).clamp(mgx, 28.0) } else { mgx })
            };
            Self { list_x, list_top, avail_w, avail_h, cols, rows: ((count + cols - 1) / cols).max(1), cell_w: cw, cell_h: ch, gap_x, gap_y: gy, pad_x: px, pad_y: py, col_major: false }
        }
    }
    fn item_rect(&self, idx: usize, scroll: f32) -> D2D_RECT_F {
        if self.col_major {
            let (x, y) = (self.list_x + self.pad_x + (idx / self.rows) as f32 * (self.cell_w + self.gap_x) - scroll, self.list_top + self.pad_y + (idx % self.rows) as f32 * (self.cell_h + self.gap_y));
            D2D_RECT_F { left: x, top: y, right: x + self.cell_w, bottom: y + self.cell_h }
        } else {
            let (x, y) = (self.list_x + self.pad_x + (idx % self.cols) as f32 * (self.cell_w + self.gap_x), self.list_top + self.pad_y + (idx / self.cols) as f32 * (self.cell_h + self.gap_y) - scroll);
            D2D_RECT_F { left: x, top: y, right: x + self.cell_w, bottom: y + self.cell_h }
        }
    }
    fn max_scroll(&self, count: usize) -> f32 {
        if count == 0 { return 0.0; }
        let ext = if self.col_major { let c = (count + self.rows - 1) / self.rows; self.pad_x * 2.0 + c as f32 * self.cell_w + c.saturating_sub(1) as f32 * self.gap_x }
            else { let r = (count + self.cols - 1) / self.cols; self.pad_y * 2.0 + r as f32 * self.cell_h + r.saturating_sub(1) as f32 * self.gap_y };
        (ext - if self.col_major { self.avail_w } else { self.avail_h }).max(0.0)
    }
    fn hit_index(&self, x: f32, y: f32, scroll: f32, count: usize) -> Option<usize> {
        let (lx, ly) = if self.col_major { (x - self.list_x - self.pad_x + scroll, y - self.list_top - self.pad_y) } else { (x - self.list_x - self.pad_x, y - self.list_top - self.pad_y + scroll) };
        if lx < 0.0 || ly < 0.0 { return None; }
        let (col, row) = ((lx / (self.cell_w + self.gap_x)).floor() as usize, (ly / (self.cell_h + self.gap_y)).floor() as usize);
        if lx - col as f32 * (self.cell_w + self.gap_x) > self.cell_w || ly - row as f32 * (self.cell_h + self.gap_y) > self.cell_h { return None; }
        let idx = if self.col_major { if row >= self.rows { return None; } col * self.rows + row } else { if col >= self.cols { return None; } row * self.cols + col };
        (idx < count).then_some(idx)
    }
}

struct GroupedView {
    rects: Vec<D2D_RECT_F>,
    headers: Vec<(f32, &'static str)>,
    max_scroll: f32,
}

fn compute_grouped_view(lay: &ViewLayout, entries: &[FileEntry], filtered: &[usize], scroll: f32) -> GroupedView {
    let mut rects = Vec::with_capacity(filtered.len());
    let mut headers = Vec::new();
    let mut y = lay.list_top + lay.pad_y;
    let mut cur_grp = "";
    let mut col = 0usize;
    let cols = lay.cols.max(1);

    for &ei in filtered {
        let grp = date_group_label(entries[ei].modified_secs);
        if grp != cur_grp {
            if col > 0 {
                y += lay.cell_h + lay.gap_y;
                col = 0;
            }
            headers.push((y - scroll, grp));
            y += GROUP_HDR_H;
            cur_grp = grp;
        }
        let x = lay.list_x + lay.pad_x + col as f32 * (lay.cell_w + lay.gap_x);
        rects.push(D2D_RECT_F { left: x, top: y - scroll, right: x + lay.cell_w, bottom: y + lay.cell_h - scroll });
        col += 1;
        if col >= cols {
            col = 0;
            y += lay.cell_h + lay.gap_y;
        }
    }
    if col > 0 {
        y += lay.cell_h;
    }
    let max_scroll = ((y - lay.list_top + lay.pad_y) - lay.avail_h).max(0.0);
    GroupedView { rects, headers, max_scroll }
}

fn wrap_rename_lines(fonts: &UiFonts, full: &str, max_w: f32) -> Vec<(String, usize)> {
    let (mut lines, mut cur, mut ls, mut ci) = (Vec::new(), String::new(), 0usize, 0usize);
    for ch in full.chars() {
        if !cur.is_empty() && fonts.measure_width(&fonts.body, &format!("{cur}{ch}")) > max_w { lines.push((std::mem::take(&mut cur), ls)); ls = ci; }
        cur.push(ch); ci += 1;
    }
    if !cur.is_empty() || lines.is_empty() { lines.push((cur, ls)); }
    lines
}
fn rename_line_x(fonts: &UiFonts, vm: ViewMode, r: D2D_RECT_F, txt: &str) -> f32 {
    if matches!(vm, ViewMode::ExtraLargeIcons | ViewMode::LargeIcons | ViewMode::MediumIcons) { ((r.left + r.right - fonts.measure_width(&fonts.body, txt)) * 0.5).max(r.left + 6.0) } else { r.left + 7.0 }
}
fn compute_rename_box(fonts: &UiFonts, vm: ViewMode, ir: D2D_RECT_F, cr: D2D_RECT_F, rn: &RenameState) -> (D2D_RECT_F, Vec<(String, usize)>, f32) {
    let (row_h, lw) = (17.0_f32, (ir.right - ir.left - 12.0).max(60.0));
    let lines = wrap_rename_lines(fonts, &format!("{}{}", rn.input, rn.ext), lw);
    let bh = lines.len() as f32 * row_h + 6.0;
    let mut by = match vm { ViewMode::Details | ViewMode::SmallIcons | ViewMode::List => (ir.top + ir.bottom - bh) * 0.5, ViewMode::ExtraLargeIcons => ir.top + 126.0, ViewMode::MediumIcons => ir.top + 56.0, _ => ir.top + 96.0 };
    if by + bh > cr.bottom - 4.0 { by = (ir.top - bh - 4.0).max(cr.top + 4.0); }
    let bw = (lines.iter().map(|(l, _)| fonts.measure_width(&fonts.body, l)).fold(0.0_f32, f32::max) + 16.0).min(ir.right - ir.left + 16.0).max(lw * 0.65);
    let bx = ((ir.left + ir.right - bw) * 0.5).clamp(cr.left + 4.0, (cr.right - bw - 4.0).max(cr.left + 4.0));
    (D2D_RECT_F { left: bx, top: by, right: bx + bw, bottom: by + bh }, lines, row_h)
}

struct TabState {
    current_path: String, history: Vec<String>, history_idx: usize, entries: Vec<FileEntry>, filtered: Vec<usize>,
    search_input: TextInput, recursive_active: bool, searching: bool, group_by_date: bool,
    selected: Option<usize>, focus_idx: Option<usize>, anchor_idx: Option<usize>, selected_multi: HashSet<usize>,
    pc_selected: Option<PcSelection>, scroll: f32, open_time: Instant,
}
impl TabState {
    fn new(path: &str, sb: SortBy, sa: bool, opts: ExplorerOptions) -> Self {
        let group_by_date = is_downloads_path(path);
        let mut entries = if path == THIS_PC_PATH || path == SETTINGS_PATH { Vec::new() } else { read_entries_opts(path, opts) };
        if group_by_date { entries.sort_by(|a, b| b.modified_secs.cmp(&a.modified_secs)); } else { sort_entries(&mut entries, sb, sa); }
        let filtered: Vec<usize> = (0..entries.len()).collect();
        let first = (!filtered.is_empty()).then_some(0);
        Self { current_path: path.to_string(), history: vec![path.to_string()], history_idx: 0, entries, filtered, search_input: TextInput::new(String::new()), recursive_active: false, searching: false, group_by_date, selected: first, focus_idx: first, anchor_idx: first, selected_multi: HashSet::new(), pc_selected: None, scroll: 0.0, open_time: Instant::now() }
    }
    fn is_this_pc(&self) -> bool { self.current_path == THIS_PC_PATH }
    fn is_settings(&self) -> bool { self.current_path == SETTINGS_PATH }
    fn title(&self) -> String {
        if self.is_this_pc() { return "This PC".into(); }
        if self.is_settings() { return "Settings".into(); }
        Path::new(&self.current_path).file_name().map(|n| n.to_string_lossy().into_owned()).filter(|s| !s.is_empty()).unwrap_or_else(|| self.current_path.clone())
    }
    fn active_idx(&self) -> Option<usize> { self.focus_idx.or(self.selected) }
    fn is_selected(&self, i: usize) -> bool { if self.selected_multi.is_empty() { self.selected == Some(i) } else { self.selected_multi.contains(&i) } }
    fn selected_count(&self) -> usize { if self.selected_multi.is_empty() { usize::from(self.selected.is_some()) } else { self.selected_multi.len() } }
    fn selected_paths(&self) -> Vec<String> { (0..self.filtered.len()).filter(|&i| self.is_selected(i)).filter_map(|i| self.entries.get(self.filtered[i]).map(|e| e.full_path.clone())).collect() }
    fn set_single(&mut self, i: usize) { self.selected_multi.clear(); self.selected = Some(i); self.focus_idx = Some(i); self.anchor_idx = Some(i); }
    fn select_range_to(&mut self, t: usize) {
        if self.filtered.is_empty() { return; }
        let t = t.min(self.filtered.len() - 1);
        let a = self.anchor_idx.or(self.selected).unwrap_or(t).min(self.filtered.len() - 1);
        let (lo, hi) = if a <= t { (a, t) } else { (t, a) };
        self.selected_multi = (lo..=hi).collect(); self.selected = Some(t); self.focus_idx = Some(t); self.anchor_idx = Some(a);
    }
    fn toggle_selection(&mut self, i: usize) {
        if i >= self.filtered.len() { return; }
        if self.selected_multi.is_empty() { if let Some(p) = self.selected { self.selected_multi.insert(p); } }
        if !self.selected_multi.remove(&i) { self.selected_multi.insert(i); }
        self.focus_idx = Some(i); self.anchor_idx = Some(i);
        self.selected = if self.selected_multi.contains(&i) { Some(i) } else { self.selected_multi.iter().copied().min() };
    }
    fn select_all(&mut self) { self.selected_multi = (0..self.filtered.len()).collect(); self.selected = (!self.filtered.is_empty()).then_some(0); if self.focus_idx.is_none() { self.focus_idx = self.selected; } }
    fn select_none(&mut self) { self.selected = None; self.selected_multi.clear(); }
    fn invert_selection(&mut self) { let n: HashSet<usize> = (0..self.filtered.len()).filter(|&i| !self.is_selected(i)).collect(); self.selected = n.iter().copied().min(); self.focus_idx = self.selected; self.selected_multi = n; }
    fn rebuild_local_filter(&mut self) {
        self.recursive_active = false; self.searching = false; self.selected_multi.clear();
        let q = self.search_input.text.to_lowercase();
        self.filtered = if q.is_empty() { (0..self.entries.len()).collect() } else { self.entries.iter().enumerate().filter(|(_, e)| e.name.to_lowercase().contains(&q)).map(|(i, _)| i).collect() };
        let f = (!self.filtered.is_empty()).then_some(0);
        self.selected = f; self.focus_idx = f; self.anchor_idx = f; self.scroll = 0.0;
    }
    fn sort_current_entries(&mut self, sb: SortBy, sa: bool) {
        if self.group_by_date {
            self.entries.sort_by(|a, b| b.modified_secs.cmp(&a.modified_secs).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
        } else {
            sort_entries(&mut self.entries, sb, sa);
        }
    }
    fn navigate(&mut self, path: &str, push: bool, sb: SortBy, sa: bool, opts: ExplorerOptions) -> bool {
        let tr = path.trim();
        let virt = tr == THIS_PC_PATH || tr == SETTINGS_PATH;
        if !virt && (tr.is_empty() || !Path::new(tr).exists()) { return false; }
        SEARCH_GEN.fetch_add(1, Ordering::Relaxed);
        let clean = tr.to_string();
        self.group_by_date = is_downloads_path(&clean);
        let mut entries = if virt { Vec::new() } else { read_entries_opts(&clean, opts) };
        if self.group_by_date { entries.sort_by(|a, b| b.modified_secs.cmp(&a.modified_secs)); } else { sort_entries(&mut entries, sb, sa); }
        self.entries = entries; self.entries.shrink_to_fit(); self.current_path = clean.clone();
        self.search_input.clear(); self.pc_selected = None; self.selected_multi.clear(); self.rebuild_local_filter();
        if push {
            self.history.truncate(self.history_idx + 1);
            if self.history.last() != Some(&clean) {
                self.history.push(clean);
                if self.history.len() > MAX_HISTORY { let d = self.history.len() - MAX_HISTORY; self.history.drain(0..d); }
                self.history_idx = self.history.len() - 1;
            }
        }
        true
    }
    fn go_back(&mut self, sb: SortBy, sa: bool, opts: ExplorerOptions) -> bool { if self.history_idx > 0 { self.history_idx -= 1; let p = self.history[self.history_idx].clone(); return self.navigate(&p, false, sb, sa, opts); } false }
    fn go_forward(&mut self, sb: SortBy, sa: bool, opts: ExplorerOptions) -> bool { if self.history_idx + 1 < self.history.len() { self.history_idx += 1; let p = self.history[self.history_idx].clone(); return self.navigate(&p, false, sb, sa, opts); } false }
    fn go_up(&mut self, sb: SortBy, sa: bool, opts: ExplorerOptions) -> bool {
        if self.is_this_pc() || self.is_settings() { return false; }
        if let Some(pr) = Path::new(&self.current_path).parent() { let p = pr.to_string_lossy().into_owned(); if !p.is_empty() && p != self.current_path { return self.navigate(&p, true, sb, sa, opts); } }
        self.navigate(THIS_PC_PATH, true, sb, sa, opts)
    }
    fn refresh(&mut self, sb: SortBy, sa: bool, opts: ExplorerOptions) {
        if !self.is_this_pc() && !self.is_settings() {
let e = read_entries_opts(&self.current_path.clone(), opts);
            self.entries = e; self.sort_current_entries(sb, sa);
            self.entries.shrink_to_fit(); self.selected_multi.clear(); self.rebuild_local_filter();
        }
    }
    fn apply_sort(&mut self, sb: SortBy, sa: bool) {
        self.sort_current_entries(sb, sa);
        let q = self.search_input.text.to_lowercase();
        self.filtered = if self.recursive_active || q.is_empty() { (0..self.entries.len()).collect() } else { self.entries.iter().enumerate().filter(|(_, e)| e.name.to_lowercase().contains(&q)).map(|(i, _)| i).collect() };
    }
    fn selected_entry(&self) -> Option<&FileEntry> { self.entries.get(*self.filtered.get(self.active_idx()?)?) }
}

struct SettingsLayout { x0: f32, cw: f32, theme_title_y: f32, presets: Vec<D2D_RECT_F>, meglass_div_y: f32, meglass_title_y: f32, shot_btn: D2D_RECT_F, sliders_card: D2D_RECT_F, sliders: Vec<D2D_RECT_F>, folder_opts_card: D2D_RECT_F }

struct AppState {
    backend: RenderBackend, glass: MeGlassParams, options: ExplorerOptions,
    options_dialog: Option<OptionsDialog>, dragging_options: Option<(f32, f32)>,
    confirm_dialog: Option<ConfirmDialog>, dragging_confirm: Option<(f32, f32)>,
    undo_stack: UndoStack, pane_mode: PaneMode, sidebar_focus: usize,
    sidebar_items: Vec<SidebarItem>, sidebar_expanded: HashSet<String>,
    sidebar_children: HashMap<String, Vec<(String, String)>>, sidebar_scroll: f32,
    pinned_extra: Vec<String>, watcher: DirWatcher,
    dragging_list_scroll: bool,
    drag_candidate: Option<(f32, f32, Vec<String>)>,
    dragging_files: Option<(Vec<String>, f32, f32)>,
    is_fullscreen: bool, is_maximized: bool, normal_rect: [i32; 4], saved_style: i32, saved_rect: RECT,
    thumb_raw_cache: HashMap<ThumbKey, Option<thumbs::RawThumb>>, thumb_gpu_cache: GpuThumbCache,
    new_items: Vec<NewShellItem>, tabs: Vec<TabState>, active_tab: usize, closing_tab: Option<ClosingTab>,
    nav_start: Instant, nav_dir: f32, tab_switch_start: Instant, tab_from_x: f32, tab_from_w: f32,
    view_mode: ViewMode, sort_by: SortBy, sort_asc: bool, file_clip: Option<(Vec<String>, bool)>,
    recent_paths: Vec<String>, quick_folders: Vec<QuickFolder>, drives: Vec<DriveInfo>,
    focus: FocusField, addr_input: TextInput, theme: ThemeMode, shot_mode: bool, dragging_slider: Option<usize>,
    ctx_menu: Option<ContextMenu>, closing_ctx: Option<ClosingMenu>, rename: Option<RenameState>,
    last_click: Option<(usize, Instant)>, props_dialog: Option<PropsDialog>, dragging_props: Option<(f32, f32)>,
    status_toast: Option<(String, Instant)>, hover: HitZone, width: f32, height: f32, fonts: UiFonts,
}

thread_local! { static APP: RefCell<Option<AppState>> = const { RefCell::new(None) }; }

fn in_rect(r: D2D_RECT_F, x: f32, y: f32) -> bool { x >= r.left && x <= r.right && y >= r.top && y <= r.bottom }
fn spawn_new_window() { if let Ok(exe) = env::current_exe() { let _ = Command::new(exe).spawn(); } }
fn relaunch_self() { spawn_new_window(); unsafe { PostQuitMessage(0); } }
fn update_window_title(hwnd: HWND) {
    let t = APP.with(|c| c.borrow().as_ref().map(|s| if s.options.full_path_title && !s.tab().is_this_pc() && !s.tab().is_settings() { s.tab().current_path.clone() } else { "Explorust".into() }));
    if let Some(t) = t { let wt = to_wide_z(&t); unsafe { let _ = SetWindowTextW(hwnd, PCWSTR(wt.as_ptr())); } }
}
fn apply_window_chrome(hwnd: HWND, theme: ThemeMode, shot: bool) {
    unsafe {
        let dark: i32 = 1;
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &dark as *const _ as _, 4);
        let rnd = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, &rnd as *const _ as _, size_of_val(&rnd) as u32);
        let bc: u32 = 0x00_2B_2B_32;
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_BORDER_COLOR, &bc as *const _ as _, 4);
        if theme.is_meglass() { let _ = SetWindowDisplayAffinity(hwnd, if shot { WDA_NONE } else { WDA_EXCLUDEFROMCAPTURE }); }
        else {
            let _ = SetWindowDisplayAffinity(hwnd, WDA_NONE);
            let m = MARGINS { cxLeftWidth: -1, cxRightWidth: -1, cyTopHeight: -1, cyBottomHeight: -1 };
            let _ = DwmExtendFrameIntoClientArea(hwnd, &m);
            let bd = theme.classic_backdrop();
            let _ = DwmSetWindowAttribute(hwnd, DWMWA_SYSTEMBACKDROP_TYPE, &bd as *const _ as _, size_of_val(&bd) as u32);
            let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), theme.classic_window_alpha(), LWA_ALPHA);
        }
    }
}
fn toggle_fullscreen(hwnd: HWND) {
    let snap = APP.with(|c| c.borrow().as_ref().map(|s| (s.is_fullscreen, s.saved_style, s.is_maximized, s.normal_rect)));
    let Some((was_fs, saved_style, is_max, mut norm)) = snap else { return };
    unsafe {
        if !was_fs {
            let cur_style = GetWindowLongW(hwnd, GWL_STYLE);
            let mut rc = RECT::default();
            let _ = GetWindowRect(hwnd, &mut rc);
            if !is_max && rc.right - rc.left >= 400 && rc.bottom - rc.top >= 300 { norm = [rc.left, rc.top, rc.right - rc.left, rc.bottom - rc.top]; }
            let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
            if GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut mi).as_bool() {
                APP.with(|c| if let Some(s) = c.borrow_mut().as_mut() { s.saved_style = cur_style; s.saved_rect = rc; s.normal_rect = norm; s.is_fullscreen = true; });
                SetWindowLongW(hwnd, GWL_STYLE, (cur_style & !(WS_OVERLAPPEDWINDOW.0 as i32)) | (WS_POPUP.0 as i32));
                let mr = mi.rcMonitor;
                let _ = SetWindowPos(hwnd, Some(HWND_TOP), mr.left, mr.top, mr.right - mr.left, mr.bottom - mr.top, SWP_FRAMECHANGED | SWP_NOOWNERZORDER);
            }
        } else {
            APP.with(|c| if let Some(s) = c.borrow_mut().as_mut() { s.is_fullscreen = false; });
            SetWindowLongW(hwnd, GWL_STYLE, if saved_style == 0 { WS_OVERLAPPEDWINDOW.0 as i32 } else { saved_style });
            let [x, y, w, h] = norm;
            let _ = SetWindowPos(hwnd, None, x, y, w.max(400), h.max(300), SWP_FRAMECHANGED | SWP_NOZORDER);
        }
    }
}
fn open_ctx_menu_safe(hwnd: HWND, req: CtxOpenReq) {
    let meta = APP.with(|c| {
        c.borrow_mut().as_mut().map(|s| {
            s.ctx_menu = None;
            s.closing_ctx = None;
            (s.width, s.height, s.file_clip.is_some(), s.view_mode, s.sort_by, s.sort_asc, s.new_items.clone())
        })
    });
    let Some((ww, wh, has_clip, vm, sb, sa, new_items)) = meta else { return };
    let cm = build_context_menu(req.x, req.y, ww, wh, req.paths, req.is_dir, req.empty, has_clip, vm, sb, sa, &new_items);
    let need_new_icons = req.empty;
    APP.with(|c| if let Some(s) = c.borrow_mut().as_mut() { s.ctx_menu = Some(cm); if need_new_icons { s.request_new_icons(hwnd); } });
}
fn step_view_mode(cur: ViewMode, delta: f32) -> ViewMode {
    const O: [ViewMode; 6] = [ViewMode::Details, ViewMode::List, ViewMode::SmallIcons, ViewMode::MediumIcons, ViewMode::LargeIcons, ViewMode::ExtraLargeIcons];
    let p = O.iter().position(|&v| v == cur).unwrap_or(0) as isize;
    O[if delta > 0.0 { (p + 1).min(5) } else { (p - 1).max(0) } as usize]
}

fn push_tree_children(out: &mut Vec<SidebarItem>, parent: &str, depth: u8, expanded: &HashSet<String>, cache: &mut HashMap<String, Vec<(String, String)>>, opts: ExplorerOptions) {
    if depth > 4 { return; }
    let list = cache.entry(parent.to_string()).or_insert_with(|| read_subdirs_only(parent, opts)).clone();
    for (name, full) in list {
        let is_exp = expanded.contains(&full);
        out.push(SidebarItem::Row { label: name, path: full.clone(), icon: "", accent: rgba(0.99, 0.78, 0.24, 1.0), depth, pinned: false, expandable: true, expanded: is_exp, yellow_folder: true });
        if is_exp { push_tree_children(out, &full, depth + 1, expanded, cache, opts); }
    }
}

fn same_drive(src: &str, dst: &str) -> bool {
    let s = src.as_bytes().first().map(|b| b.to_ascii_uppercase());
    let d = dst.as_bytes().first().map(|b| b.to_ascii_uppercase());
    s.is_some() && s == d
}

impl AppState {
    fn sync_watcher(&mut self, hwnd: HWND) {
        let p = self.tab().current_path.clone();
        self.watcher.watch(hwnd, &p);
    }
    fn rebuild_sidebar(&mut self) {
        let mut out = Vec::new();
        out.push(SidebarItem::Row { label: "Home".into(), path: THIS_PC_PATH.into(), icon: IC_HOME, accent: rgba(0.98, 0.56, 0.28, 1.0), depth: 0, pinned: false, expandable: false, expanded: false, yellow_folder: false });
        let pic_path = self.quick_folders.iter().find(|q| q.label == "Pictures").map(|q| q.path.clone()).unwrap_or_else(|| THIS_PC_PATH.into());
        out.push(SidebarItem::Row { label: "Gallery".into(), path: pic_path, icon: IC_PICTURE, accent: rgba(0.30, 0.70, 1.0, 1.0), depth: 0, pinned: false, expandable: false, expanded: false, yellow_folder: false });
        out.push(SidebarItem::Sep);
        for q in &self.quick_folders {
            out.push(SidebarItem::Row { label: q.label.into(), path: q.path.clone(), icon: q.icon, accent: q.accent, depth: 0, pinned: true, expandable: false, expanded: false, yellow_folder: false });
        }
        for pp in &self.pinned_extra {
            let lbl = Path::new(pp).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| pp.clone());
            out.push(SidebarItem::Row { label: lbl, path: pp.clone(), icon: "", accent: rgba(0.99, 0.78, 0.24, 1.0), depth: 0, pinned: false, expandable: false, expanded: false, yellow_folder: true });
        }
        out.push(SidebarItem::Sep);
        let pc_exp = self.sidebar_expanded.contains(THIS_PC_PATH);
        out.push(SidebarItem::Row { label: "This PC".into(), path: THIS_PC_PATH.into(), icon: IC_DESKTOP, accent: rgba(0.36, 0.76, 1.0, 1.0), depth: 0, pinned: false, expandable: true, expanded: pc_exp, yellow_folder: false });
        if pc_exp {
            for d in &self.drives {
                let d_exp = self.sidebar_expanded.contains(&d.path);
                let lbl = drive_display_label(&d.label, self.options.show_drive_letters);
                out.push(SidebarItem::Row { label: lbl, path: d.path.clone(), icon: IC_DRIVE, accent: rgba(0.62, 0.78, 0.96, 0.96), depth: 1, pinned: false, expandable: true, expanded: d_exp, yellow_folder: false });
                if d_exp { push_tree_children(&mut out, &d.path, 2, &self.sidebar_expanded, &mut self.sidebar_children, self.options); }
            }
        }
        out.push(SidebarItem::Row { label: "Network".into(), path: NETWORK_PATH.into(), icon: IC_NETWORK, accent: rgba(0.36, 0.76, 1.0, 0.95), depth: 0, pinned: false, expandable: true, expanded: false, yellow_folder: false });
        self.sidebar_items = out;
        self.clamp_sidebar_scroll();
    }
    fn expand_sidebar_to(&mut self, path: &str) {
        if !self.options.nav_expand_open || path == THIS_PC_PATH || path == SETTINGS_PATH || path == NETWORK_PATH { return; }
        self.sidebar_expanded.insert(THIS_PC_PATH.to_string());
        let mut cur = Path::new(path).parent();
        while let Some(p) = cur {
            let s = p.to_string_lossy().into_owned();
            if s.is_empty() { break; }
            self.sidebar_expanded.insert(s);
            cur = p.parent();
        }
        self.rebuild_sidebar();
    }
    fn sidebar_content_h(&self) -> f32 {
        self.sidebar_items.iter().map(|it| if matches!(it, SidebarItem::Sep) { SB_SEP_H } else { SB_ROW_H }).sum::<f32>() + 12.0
    }
    fn sidebar_view_rect(&self) -> D2D_RECT_F {
        D2D_RECT_F { left: 4.0, top: TOP_H + 6.0, right: SIDEBAR_W - 4.0, bottom: self.height - 44.0 }
    }
    fn clamp_sidebar_scroll(&mut self) {
        let vh = (self.sidebar_view_rect().bottom - self.sidebar_view_rect().top).max(40.0);
        let max_s = (self.sidebar_content_h() - vh).max(0.0);
        self.sidebar_scroll = self.sidebar_scroll.clamp(0.0, max_s);
    }
    fn toggle_sidebar_expand(&mut self, row_idx: usize) {
        let Some(SidebarItem::Row { path, expandable: true, .. }) = self.sidebar_items.get(row_idx).cloned() else { return };
        if path == NETWORK_PATH { launch_add_network_location(); return; }
        if !self.sidebar_expanded.remove(&path) { self.sidebar_expanded.insert(path); }
        self.rebuild_sidebar();
    }
    fn sidebar_row_indices(&self) -> Vec<usize> {
        self.sidebar_items.iter().enumerate().filter_map(|(i, it)| matches!(it, SidebarItem::Row { .. }).then_some(i)).collect()
    }
    fn tab(&self) -> &TabState { &self.tabs[self.active_tab] }
    fn tab_mut(&mut self) -> &mut TabState { &mut self.tabs[self.active_tab] }
    fn status_h(&self) -> f32 { if self.options.show_status_bar { STATUS_H } else { 0.0 } }
    fn show_side_pane(&self) -> bool { self.pane_mode != PaneMode::None && !self.tab().is_settings() && (self.width - SIDEBAR_W) > 580.0 }
    fn window_mode(&self) -> WindowMode { if self.is_fullscreen { WindowMode::Fullscreen } else if self.is_maximized { WindowMode::Maximized } else { WindowMode::Normal } }
    fn save_last_path(&self) -> String {
        let cur = &self.tab().current_path;
        if cur != SETTINGS_PATH { return cur.clone(); }
        self.tab().history.iter().rev().find(|p| p.as_str() != SETTINGS_PATH).cloned().unwrap_or_else(|| THIS_PC_PATH.into())
    }
    fn persist_config(&self) { save_config(self.theme, self.view_mode, &self.save_last_path(), &self.glass, self.window_mode(), self.normal_rect); }
    fn release_folder_thumbs(&mut self) {
        thumbs::cancel_stale(); self.thumb_raw_cache.clear();
        if self.thumb_raw_cache.capacity() > 64 { self.thumb_raw_cache.shrink_to(32); }
        self.thumb_gpu_cache.clear_folder(); self.fonts.clear_fit_cache();
    }
    fn main_card_rect(&self) -> D2D_RECT_F { D2D_RECT_F { left: SIDEBAR_W + 6.0, top: TOP_H + 4.0, right: self.width - 10.0, bottom: self.height - self.status_h() - 6.0 } }
    fn list_card_rect(&self) -> D2D_RECT_F { let mut mc = self.main_card_rect(); if self.show_side_pane() { mc.right -= PREVIEW_PANE_W + 1.0; } mc }
    fn side_pane_rect(&self) -> Option<D2D_RECT_F> { if !self.show_side_pane() { return None; } let mc = self.main_card_rect(); Some(D2D_RECT_F { left: mc.right - PREVIEW_PANE_W, top: mc.top + CMD_BAR_H + 1.0, right: mc.right - 1.0, bottom: mc.bottom - 1.0 }) }
    fn view_layout(&self) -> ViewLayout { ViewLayout::compute(self.view_mode, self.list_card_rect(), self.tab().filtered.len(), self.options.compact_view) }
    fn list_clip_rect(&self) -> D2D_RECT_F { let (mc, lay) = (self.list_card_rect(), self.view_layout()); D2D_RECT_F { left: mc.left + 2.0, top: lay.list_top, right: mc.right - 2.0, bottom: mc.bottom - 4.0 } }
    fn is_grouped_active(&self) -> bool {
        let t = self.tab();
        t.group_by_date && !self.view_layout().col_major && !t.is_this_pc() && !t.is_settings() && !t.filtered.is_empty()
    }
    fn active_max_scroll(&self) -> f32 {
        let lay = self.view_layout();
        if self.is_grouped_active() {
            compute_grouped_view(&lay, &self.tab().entries, &self.tab().filtered, 0.0).max_scroll
        } else {
            lay.max_scroll(self.tab().filtered.len())
        }
    }
    fn active_item_rect(&self, fi: usize) -> D2D_RECT_F {
        let lay = self.view_layout();
        if self.is_grouped_active() {
            let gv = compute_grouped_view(&lay, &self.tab().entries, &self.tab().filtered, self.tab().scroll);
            gv.rects.get(fi).copied().unwrap_or_else(|| lay.item_rect(fi, self.tab().scroll))
        } else {
            lay.item_rect(fi, self.tab().scroll)
        }
    }
    fn list_scrollbar_rects(&self) -> Option<(D2D_RECT_F, D2D_RECT_F, f32)> {
        let t = self.tab();
        if t.is_settings() || (t.is_this_pc() && !t.recursive_active && !t.searching) { return None; }
        let max_s = self.active_max_scroll();
        if max_s <= 1.0 { return None; }
        let (lc, lay) = (self.list_card_rect(), self.view_layout());
        if lay.col_major {
            let track = D2D_RECT_F { left: lc.left + 10.0, top: lc.bottom - 10.0, right: lc.right - 10.0, bottom: lc.bottom - 3.0 };
            let tw = (track.right - track.left).max(20.0);
            let thumb_w = ((lay.avail_w / (lay.avail_w + max_s)) * tw).clamp(26.0, tw);
            let tx = track.left + (t.scroll / max_s).clamp(0.0, 1.0) * (tw - thumb_w);
            Some((track, D2D_RECT_F { left: tx, top: track.top, right: tx + thumb_w, bottom: track.bottom }, max_s))
        } else {
            let track = D2D_RECT_F { left: lc.right - 10.0, top: lay.list_top + 2.0, right: lc.right - 3.0, bottom: lc.bottom - 8.0 };
            let th = (track.bottom - track.top).max(20.0);
            let thumb_h = ((lay.avail_h / (lay.avail_h + max_s)) * th).clamp(26.0, th);
            let ty = track.top + (t.scroll / max_s).clamp(0.0, 1.0) * (th - thumb_h);
            Some((track, D2D_RECT_F { left: track.left, top: ty, right: track.right, bottom: ty + thumb_h }, max_s))
        }
    }
    fn scroll_from_scrollbar_pos(&mut self, x: f32, y: f32) {
        let Some((track, thumb, max_s)) = self.list_scrollbar_rects() else { return };
        let lay = self.view_layout();
        if lay.col_major {
            let tw = (track.right - track.left - (thumb.right - thumb.left)).max(1.0);
            let frac = ((x - track.left - (thumb.right - thumb.left) * 0.5) / tw).clamp(0.0, 1.0);
            self.tab_mut().scroll = frac * max_s;
        } else {
            let th = (track.bottom - track.top - (thumb.bottom - thumb.top)).max(1.0);
            let frac = ((y - track.top - (thumb.bottom - thumb.top) * 0.5) / th).clamp(0.0, 1.0);
            self.tab_mut().scroll = frac * max_s;
        }
    }
    fn clamp_active_scroll(&mut self) { let m = self.active_max_scroll(); self.tab_mut().scroll = self.tab().scroll.clamp(0.0, m); }
    fn set_view_mode(&mut self, vm: ViewMode) { if self.view_mode != vm { self.view_mode = vm; self.release_folder_thumbs(); } self.tab_mut().scroll = 0.0; self.trigger_nav_anim(1.0); self.persist_config(); }
    fn record_recent(&mut self, p: &str) { if p != THIS_PC_PATH && p != SETTINGS_PATH && !p.is_empty() { self.recent_paths.retain(|x| !x.eq_ignore_ascii_case(p)); self.recent_paths.insert(0, p.into()); self.recent_paths.truncate(6); } }
    fn trigger_nav_anim(&mut self, dir: f32) { self.nav_start = Instant::now(); self.nav_dir = dir; }
    fn show_toast(&mut self, msg: &str) { self.status_toast = Some((msg.into(), Instant::now())); }
    fn apply_options_dialog(&mut self) {
        if let Some(od) = &mut self.options_dialog { od.orig = od.pending; self.options = od.pending; save_options(&self.options); }
        self.drives = load_drives_opts(self.options.hide_empty_drives); self.sidebar_children.clear(); self.rebuild_sidebar();
        self.release_folder_thumbs();
        let (sb, sa, opts) = (self.sort_by, self.sort_asc, self.options);
        for t in &mut self.tabs { t.refresh(sb, sa, opts); }
        self.clamp_active_scroll(); self.show_toast("Options applied");
    }
    fn set_focus(&mut self, f: FocusField) {
        self.focus = f;
        if f != FocusField::Address { self.addr_input.blur(); }
        for (i, t) in self.tabs.iter_mut().enumerate() {
            if f == FocusField::Search && i == self.active_tab { t.search_input.focused = true; t.search_input.blink = Instant::now(); } else { t.search_input.blur(); }
        }
    }
    fn focus_address_bar(&mut self) {
        let init = if self.tab().is_this_pc() || self.tab().is_settings() { String::new() } else { self.tab().current_path.clone() };
        self.addr_input.set_text(init); self.set_focus(FocusField::Address); self.addr_input.focus_select_all();
    }
    fn cycle_pane_focus(&mut self, rev: bool) {
        let o = [FocusField::Sidebar, FocusField::Address, FocusField::Search, FocusField::None];
        let p = o.iter().position(|&f| f == self.focus).unwrap_or(3) as isize;
        match o[(p + if rev { -1 } else { 1 }).rem_euclid(4) as usize] {
            FocusField::Address => self.focus_address_bar(),
            FocusField::Search => { self.set_focus(FocusField::Search); self.tab_mut().search_input.focus_select_all(); }
            FocusField::Sidebar => { self.set_focus(FocusField::Sidebar); let max = self.sidebar_row_indices().len(); if self.sidebar_focus > max { self.sidebar_focus = 0; } }
            FocusField::None => self.set_focus(FocusField::None),
        }
    }
    fn has_active_caret(&self) -> bool { self.addr_input.focused || self.tab().search_input.focused || self.rename.is_some() || self.props_dialog.as_ref().map(|p| !p.is_drive && p.name_input.focused).unwrap_or(false) }
    fn close_ctx_menu(&mut self) { if let Some(cm) = self.ctx_menu.take() { self.closing_ctx = Some(cm.into_closing()); } }
    fn close_confirm_dialog(&mut self) { self.confirm_dialog = None; self.dragging_confirm = None; }
    fn close_props_dialog(&mut self) { PropsDialog::cancel_pending_calc(); self.props_dialog = None; self.dragging_props = None; }
    fn close_options_dialog(&mut self) { self.options_dialog = None; self.dragging_options = None; }
    fn is_animating(&self) -> bool {
        self.nav_start.elapsed().as_secs_f32() < NAV_ANIM_SECS || self.tab_switch_start.elapsed().as_secs_f32() < TAB_ANIM_SECS
            || self.tabs.iter().any(|t| t.open_time.elapsed().as_secs_f32() < TAB_ANIM_SECS)
            || self.closing_tab.as_ref().map(|ct| ct.start.elapsed().as_secs_f32() < TAB_ANIM_SECS * 0.85).unwrap_or(false)
            || self.ctx_menu.as_ref().map(|cm| cm.is_animating()).unwrap_or(false)
            || self.closing_ctx.as_ref().map(|cc| cc.is_animating()).unwrap_or(false)
            || self.confirm_dialog.as_ref().map(|cd| cd.is_animating()).unwrap_or(false)
            || self.props_dialog.as_ref().map(|pd| pd.is_animating()).unwrap_or(false)
            || self.options_dialog.as_ref().map(|od| od.is_animating()).unwrap_or(false)
    }
    fn active_drive_letter(&self) -> Option<String> {
        let t = self.tab(); if t.is_settings() { return None; }
        if t.is_this_pc() && !t.recursive_active { return match t.pc_selected { Some(PcSelection::Drive(i)) => self.drives.get(i).and_then(|d| d.path.chars().next()).map(|c| format!("{c}:")), _ => None }; }
        drive_root_of(&t.current_path).chars().next().map(|c| format!("{c}:"))
    }
    fn cmd_btn_rect(&self, i: usize) -> D2D_RECT_F { let mc = self.main_card_rect(); let x = mc.left + 102.0 + i as f32 * 34.0; D2D_RECT_F { left: x, top: mc.top + 5.0, right: x + 28.0, bottom: mc.top + CMD_BAR_H - 5.0 } }
    fn cmd_btn_enabled(&self, i: usize) -> bool {
        let t = self.tab(); if t.is_settings() { return false; }
        let (pc, sel) = (t.is_this_pc() && !t.recursive_active, !(t.is_this_pc() && !t.recursive_active) && t.selected_count() > 0);
        match i { 0 | 1 | 5 => sel, 2 => !pc && self.file_clip.is_some(), 3 => !pc && t.selected_count() == 1, 4 => sel || t.pc_selected.is_some(), 6 | 7 | 8 => true, _ => false }
    }
    fn open_cmd_dropdown(&mut self, i: usize, items: Vec<CtxEntry>) {
        let (r, h) = (self.cmd_btn_rect(i), ctx_menu_height(&items));
        self.closing_ctx = None;
        self.ctx_menu = Some(ContextMenu::from_items(r.left.min((self.width - CTX_W - 8.0).max(8.0)), (r.bottom + 3.0).min((self.height - h - 8.0).max(8.0)), self.tab().current_path.clone(), true, items));
    }
    fn ensure_visible(&mut self, fi: usize) {
        let (lay, r) = (self.view_layout(), self.active_item_rect(fi));
        let (top, bot) = (lay.list_top + 4.0, self.list_card_rect().bottom - 8.0);
        let d = if r.top < top { r.top - top } else if r.bottom > bot { r.bottom - bot } else { 0.0 };
        if d != 0.0 { let max_s = self.active_max_scroll(); let t = self.tab_mut(); t.scroll = (t.scroll + d).clamp(0.0, max_s); }
    }
    fn rename_hit_name(&self, fi: usize, x: f32, y: f32) -> bool {
        let r = self.active_item_rect(fi);
        if !in_rect(r, x, y) { return false; }
        match self.view_mode { ViewMode::Details | ViewMode::SmallIcons | ViewMode::List => x <= r.left + (r.right - r.left) * 0.55, ViewMode::Tiles | ViewMode::Content => x >= r.left + 52.0, ViewMode::ExtraLargeIcons => y >= r.top + 128.0, ViewMode::LargeIcons => y >= r.top + 94.0, ViewMode::MediumIcons => y >= r.top + 56.0 }
    }
    fn begin_rename(&mut self, fi: usize) {
        self.last_click = None;
        let (name, path, is_dir) = { let t = self.tab(); let Some(&ei) = t.filtered.get(fi) else { return }; let Some(e) = t.entries.get(ei) else { return }; (e.name.clone(), e.full_path.clone(), e.is_dir) };
        let (stem, ext) = (rename_stem(&name, is_dir), rename_ext(&name, is_dir));
        let caret = char_len(&stem);
        self.set_focus(FocusField::None);
        self.rename = Some(RenameState { fidx: fi, path, ext, input: stem, caret, replace_all: true, blink: Instant::now() });
        self.ensure_visible(fi);
    }
    fn commit_rename(&mut self) -> Option<usize> {
        let rn = self.rename.take()?;
        let new_name = format!("{}{}", rn.input.trim(), rn.ext);
        let old_name = Path::new(&rn.path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        if !new_name.is_empty() && new_name != old_name {
            if let Some(np) = apply_rename(&rn.path, &new_name) {
                self.undo_stack.push(UndoOp::Rename { old_path: rn.path.clone(), new_path: np });
                let (sb, sa, opts) = (self.sort_by, self.sort_asc, self.options);
                self.tab_mut().refresh(sb, sa, opts);
                if let Some(pos) = self.tab().filtered.iter().position(|&ei| self.tab().entries[ei].name == new_name) { self.tab_mut().set_single(pos); return Some(pos); }
            }
        }
        Some(rn.fidx)
    }
    fn commit_rename_and_step(&mut self, step: isize) {
        let (cur, cnt) = (self.commit_rename().unwrap_or(0), self.tab().filtered.len());
        if cnt > 0 { let n = (cur as isize + step).rem_euclid(cnt as isize) as usize; self.tab_mut().set_single(n); self.begin_rename(n); }
    }
    fn open_permanent_delete(&mut self) {
        if self.tab().is_this_pc() || self.tab().is_settings() { return; }
        let paths: Vec<String> = self.tab().selected_paths().into_iter().filter(|p| p.len() > 3).collect();
        if !paths.is_empty() { self.close_ctx_menu(); self.set_focus(FocusField::None); self.dragging_confirm = None; self.confirm_dialog = Some(ConfirmDialog::delete_permanently(paths)); }
    }
    fn execute_permanent_delete(&mut self) {
        let Some(dlg) = self.confirm_dialog.take() else { return };
        self.dragging_confirm = None;
        let cnt = delete_permanently_batch(&dlg.paths);
        let (sb, sa, opts) = (self.sort_by, self.sort_asc, self.options);
        self.tab_mut().refresh(sb, sa, opts); self.clamp_active_scroll();
        if cnt > 0 { self.show_toast(&format!("Deleted {cnt} item{} permanently", if cnt == 1 { "" } else { "s" })); }
    }
    fn ctx_req_at_selected(&self) -> Option<CtxOpenReq> {
        if self.tab().is_settings() { return None; }
        if !self.tab().is_this_pc() || self.tab().recursive_active {
            if let Some(fi) = self.tab().active_idx() {
                if let Some(&ei) = self.tab().filtered.get(fi) {
                    let is_dir = self.tab().entries[ei].is_dir;
                    let ps = self.tab().selected_paths();
                    let list = if ps.is_empty() { vec![self.tab().entries[ei].full_path.clone()] } else { ps };
                    let r = self.active_item_rect(fi);
                    return Some(CtxOpenReq { x: r.left + 28.0, y: r.bottom.min(self.height - 80.0), paths: list, is_dir, empty: false });
                }
            }
        }
        Some(CtxOpenReq { x: SIDEBAR_W + 40.0, y: TOP_H + CMD_BAR_H + 36.0, paths: vec![self.tab().current_path.clone()], is_dir: true, empty: true })
    }
    fn create_folder_and_rename(&mut self) {
        let dir = self.tab().current_path.clone();
        if dir == THIS_PC_PATH || dir == SETTINGS_PATH { return; }
        if let Some(nm) = create_new_folder(&dir) {
            self.undo_stack.push(UndoOp::NewFolder { path: Path::new(&dir).join(&nm).to_string_lossy().into_owned() });
            let (sb, sa, opts) = (self.sort_by, self.sort_asc, self.options);
            self.tab_mut().refresh(sb, sa, opts);
            if let Some(pos) = self.tab().filtered.iter().position(|&ei| self.tab().entries[ei].name == nm) { self.tab_mut().set_single(pos); self.begin_rename(pos); }
        }
    }
    fn request_new_icons(&self, hwnd: HWND) {
        for ni in &self.new_items {
            let key = format!("__newicon__{}", ni.ext);
            let tk = ThumbKey { path: key.clone(), size: 32, icon_only: true };
            if !self.thumb_gpu_cache.contains_key(&tk) && !self.thumb_raw_cache.contains_key(&tk) {
                let src = if ni.icon_path.is_empty() || ni.shell_handler { format!("__explorust_new__{}", ni.ext) } else { ni.icon_path.clone() };
                thumbs::request_as(hwnd, &key, &src, 32, true, false);
            }
        }
    }
    fn settings_layout(&self) -> SettingsLayout {
        let mc = self.main_card_rect();
        let (x0, cw, theme_title_y) = (mc.left + 28.0, (mc.right - mc.left - 56.0).clamp(300.0, 680.0), mc.top + CMD_BAR_H + 20.0);
        let cols = if cw >= 520.0 { 3 } else { 2 };
        let (gap, bh, gt) = (12.0, 52.0, theme_title_y + 28.0);
        let bw = (cw - gap * (cols as f32 - 1.0)) / cols as f32;
        let presets = (0..ALL_THEMES.len()).map(|i| { let (px, py) = (x0 + (i % cols) as f32 * (bw + gap), gt + (i / cols) as f32 * (bh + gap)); D2D_RECT_F { left: px, top: py, right: px + bw, bottom: py + bh } }).collect();
        let rows = (ALL_THEMES.len() + cols - 1) / cols;
        let gb = gt + rows as f32 * bh + rows.saturating_sub(1) as f32 * gap;
        let (meglass_div_y, meglass_title_y) = (gb + 18.0, gb + 30.0);
        let shot_btn = D2D_RECT_F { left: x0 + cw - 134.0, top: meglass_title_y - 1.0, right: x0 + cw, bottom: meglass_title_y + 25.0 };
        let st = meglass_title_y + 34.0;
        let sliders_card = D2D_RECT_F { left: x0, top: st, right: x0 + cw, bottom: st + 190.0 };
        let sliders = (0..4).map(|i| { let ly = sliders_card.top + 12.0 + i as f32 * 44.0; D2D_RECT_F { left: x0 + 18.0, top: ly + 23.0, right: x0 + cw - 18.0, bottom: ly + 30.0 } }).collect();
        let ny = if self.theme.is_meglass() { sliders_card.bottom + 18.0 } else { gb + 22.0 };
        SettingsLayout { x0, cw, theme_title_y, presets, meglass_div_y, meglass_title_y, shot_btn, sliders_card, sliders, folder_opts_card: D2D_RECT_F { left: x0, top: ny, right: x0 + cw, bottom: ny + 52.0 } }
    }
    fn cmd_new_rect(&self) -> D2D_RECT_F { let mc = self.main_card_rect(); D2D_RECT_F { left: mc.left + 8.0, top: mc.top + 5.0, right: mc.left + 86.0, bottom: mc.top + CMD_BAR_H - 5.0 } }
    fn settings_btn_rect(&self) -> D2D_RECT_F { D2D_RECT_F { left: 10.0, top: self.height - 38.0, right: SIDEBAR_W - 10.0, bottom: self.height - 6.0 } }
    fn quick_details_rect(&self) -> D2D_RECT_F { D2D_RECT_F { left: self.width - 66.0, top: self.height - STATUS_H + 4.0, right: self.width - 40.0, bottom: self.height - 4.0 } }
    fn quick_large_rect(&self) -> D2D_RECT_F { D2D_RECT_F { left: self.width - 36.0, top: self.height - STATUS_H + 4.0, right: self.width - 10.0, bottom: self.height - 4.0 } }
    fn win_btn_rect(&self, fr: usize) -> D2D_RECT_F { let l = self.width - WIN_BTN_W * fr as f32; D2D_RECT_F { left: l, top: 0.0, right: l + WIN_BTN_W, bottom: TAB_BAR_H - 4.0 } }
    fn base_tab_width(&self) -> f32 { ((self.width - WIN_CTRLS_W - 96.0).max(160.0) / self.tabs.len().max(1) as f32 - 8.0).clamp(92.0, 214.0) }
    fn tab_layout(&self) -> (Vec<D2D_RECT_F>, Option<(D2D_RECT_F, String, bool, bool, f32)>, D2D_RECT_F) {
        let (tw, mut rects, mut x, mut ghost) = (self.base_tab_width(), Vec::with_capacity(self.tabs.len()), 10.0, None);
        let ca = self.closing_tab.as_ref().and_then(|ct| { let p = ct.start.elapsed().as_secs_f32() / (TAB_ANIM_SECS * 0.85); (p < 1.0).then_some((ct, p)) });
        for (i, tab) in self.tabs.iter().enumerate() {
            if let Some((ct, p)) = ca { if ct.slot == i { let e = 1.0 - ease_out_cubic(p); let gw = (ct.start_w * e).max(0.0); ghost = Some((D2D_RECT_F { left: x, top: 6.0, right: x + gw, bottom: TAB_BAR_H }, ct.title.clone(), ct.is_pc, ct.is_settings, e)); if gw > 1.0 { x += gw + 8.0 * e; } } }
            let ot = (tab.open_time.elapsed().as_secs_f32() / TAB_ANIM_SECS).clamp(0.0, 1.0);
            let cw = tw * if ot < 1.0 { ease_out_back(ot).max(0.15) } else { 1.0 };
            rects.push(D2D_RECT_F { left: x, top: 6.0, right: x + cw, bottom: TAB_BAR_H }); x += cw + 8.0;
        }
        if let Some((ct, p)) = ca { if ct.slot >= self.tabs.len() { let e = 1.0 - ease_out_cubic(p); let gw = (ct.start_w * e).max(0.0); ghost = Some((D2D_RECT_F { left: x, top: 6.0, right: x + gw, bottom: TAB_BAR_H }, ct.title.clone(), ct.is_pc, ct.is_settings, e)); if gw > 1.0 { x += gw + 8.0 * e; } } }
        (rects, ghost, D2D_RECT_F { left: x + 2.0, top: 7.0, right: x + 32.0, bottom: TAB_BAR_H - 5.0 })
    }
    fn tab_strip_end_x(&self) -> f32 { self.tab_layout().2.right + 6.0 }
    fn addr_rect(&self) -> D2D_RECT_F { let sw = if self.width > 740.0 { 256.0 } else { 0.0 }; D2D_RECT_F { left: 156.0, top: TAB_BAR_H + 6.0, right: (self.width - 12.0 - sw).max(260.0), bottom: TAB_BAR_H + NAV_BAR_H - 6.0 } }
    fn build_breadcrumbs(&self) -> Vec<Crumb> {
        let ar = self.addr_rect();
        let (mut x, top, bot, max_r, mut out, cur) = (ar.left + 38.0, ar.top + 4.0, ar.bottom - 4.0, ar.right - 36.0, Vec::new(), &self.tab().current_path);
        if cur == SETTINGS_PATH {
            let w = self.fonts.measure_width(&self.fonts.body, "Settings") + 16.0;
            out.push(Crumb { label: "Settings".into(), path: SETTINGS_PATH.into(), rect: D2D_RECT_F { left: x, top, right: (x + w).min(max_r), bottom: bot } });
            x += w + 18.0;
            if x < max_r - 20.0 { let aw = self.fonts.measure_width(&self.fonts.body, "Appearance") + 16.0; out.push(Crumb { label: "Appearance".into(), path: SETTINGS_PATH.into(), rect: D2D_RECT_F { left: x, top, right: (x + aw).min(max_r), bottom: bot } }); }
            return out;
        }
        let pw = self.fonts.measure_width(&self.fonts.body, "This PC") + 16.0;
        out.push(Crumb { label: "This PC".into(), path: THIS_PC_PATH.into(), rect: D2D_RECT_F { left: x, top, right: (x + pw).min(max_r), bottom: bot } });
        x += pw + 18.0;
        if cur != THIS_PC_PATH {
            let mut acc = String::new();
            for (i, part) in cur.split('\\').enumerate() {
                if part.is_empty() { continue; }
                let (lbl, full) = if i == 0 && part.ends_with(':') {
                    acc = format!("{part}\\");
                    let real_lbl = self.drives.iter()
                        .find(|d| d.path.eq_ignore_ascii_case(&acc))
                        .map(|d| drive_display_label(&d.label, self.options.show_drive_letters))
                        .unwrap_or_else(|| if part.eq_ignore_ascii_case("C:") { format!("Local Disk ({part})") } else { format!("New Volume ({part})") });
                    (real_lbl, acc.clone())
                } else {
                    if !acc.ends_with('\\') { acc.push('\\'); }
                    acc.push_str(part);
                    (part.to_string(), acc.clone())
                };
                if x >= max_r - 20.0 { break; }
                let w = self.fonts.measure_width(&self.fonts.body, &lbl) + 16.0;
                out.push(Crumb { label: lbl, path: full, rect: D2D_RECT_F { left: x, top, right: (x + w).min(max_r), bottom: bot } }); x += w + 18.0;
            }
        }
        out
    }
    fn addr_dropdown_rect(&self) -> Option<D2D_RECT_F> {
        if self.focus != FocusField::Address || !self.options.show_recent_paths || self.recent_paths.is_empty() { return None; }
        let ar = self.addr_rect(); Some(D2D_RECT_F { left: ar.left, top: ar.bottom + 3.0, right: ar.right, bottom: ar.bottom + 11.0 + self.recent_paths.len() as f32 * 32.0 })
    }
    fn search_rect(&self) -> Option<D2D_RECT_F> { if self.width <= 740.0 { return None; } let ar = self.addr_rect(); Some(D2D_RECT_F { left: ar.right + 10.0, top: TAB_BAR_H + 6.0, right: self.width - 12.0, bottom: TAB_BAR_H + NAV_BAR_H - 6.0 }) }
    fn shot_btn_rect(&self) -> Option<D2D_RECT_F> { if !self.theme.is_meglass() || self.tab().is_settings() { return None; } let mc = self.main_card_rect(); Some(D2D_RECT_F { left: mc.right - SHOT_BTN_W - 10.0, top: mc.top + 6.0, right: mc.right - 10.0, bottom: mc.top + CMD_BAR_H - 6.0 }) }
    fn update_slider(&mut self, i: usize, x: f32) {
        if let Some(&sr) = self.settings_layout().sliders.get(i) {
            let t = ((x - sr.left) / (sr.right - sr.left)).clamp(0.0, 1.0);
            match i { 0 => self.glass.frost = t, 1 => self.glass.refraction = t, 2 => self.glass.saturation = t * 2.2, 3 => self.glass.tint = t, _ => {} }
        }
    }
    fn this_pc_grid_cols(&self) -> (usize, usize) {
        let mc = self.list_card_rect();
        let av = (mc.right - mc.left - 36.0).max(220.0);
        let fc = ((av + 12.0) / 228.0).floor().max(1.0) as usize;
        let dc = ((av + 12.0) / 260.0).floor().max(1.0) as usize;
        (fc, dc)
    }
    fn this_pc_folder_rect(&self, i: usize) -> D2D_RECT_F {
        let mc = self.list_card_rect(); let (cols, _) = self.this_pc_grid_cols();
        let (x, y) = (mc.left + 18.0 + (i % cols) as f32 * 228.0, mc.top + CMD_BAR_H + 44.0 + (i / cols) as f32 * 66.0);
        D2D_RECT_F { left: x, top: y, right: x + 216.0, bottom: y + 54.0 }
    }
    fn this_pc_drive_rect(&self, i: usize) -> D2D_RECT_F {
        let mc = self.list_card_rect(); let (fc, dc) = self.this_pc_grid_cols();
        let fr = (self.quick_folders.len() + fc - 1) / fc;
        let (x, y) = (mc.left + 18.0 + (i % dc) as f32 * 260.0, mc.top + CMD_BAR_H + 44.0 + fr as f32 * 66.0 + 42.0 + (i / dc) as f32 * 82.0);
        D2D_RECT_F { left: x, top: y, right: x + 248.0, bottom: y + 70.0 }
    }
    fn open_new_dropdown(&mut self) {
        let (nr, items) = (self.cmd_new_rect(), build_new_entries(&self.new_items, !self.tab().is_this_pc()));
        self.closing_ctx = None;
        self.ctx_menu = Some(ContextMenu::from_items(nr.left, (nr.bottom + 3.0).min((self.height - ctx_menu_height(&items) - 8.0).max(8.0)), self.tab().current_path.clone(), true, items));
    }
    fn hit_test(&self, x: f32, y: f32) -> HitZone {
        if let Some(cd) = &self.confirm_dialog { return HitZone::Confirm(cd.hit_test(self.width, self.height, x, y)); }
        if let Some(od) = &self.options_dialog { return HitZone::Options(od.hit_test(self.width, self.height, x, y)); }
        if let Some(pd) = &self.props_dialog { return HitZone::Props(pd.hit_test(self.width, self.height, x, y)); }
        if let Some(cm) = &self.ctx_menu {
            if let Some((sr, si)) = submenu_rect(cm, &self.fonts, self.width, self.height) { if in_rect(sr, x, y) { return hit_list(si, sr.top, y).map(HitZone::SubItem).unwrap_or(HitZone::None); } }
            let mr = D2D_RECT_F { left: cm.x, top: cm.y, right: cm.x + CTX_W, bottom: cm.y + ctx_menu_height(&cm.items) };
            if in_rect(mr, x, y) { if let Some(i) = hit_list(&cm.items, mr.top, y) { return HitZone::CtxItem(i); } }
            return HitZone::None;
        }
        if y < TAB_BAR_H { if in_rect(self.win_btn_rect(1), x, y) { return HitZone::WinClose; } if in_rect(self.win_btn_rect(2), x, y) { return HitZone::WinMax; } if in_rect(self.win_btn_rect(3), x, y) { return HitZone::WinMin; } }
        if let Some(dr) = self.addr_dropdown_rect() { if in_rect(dr, x, y) { let i = ((y - dr.top - 4.0) / 32.0).floor() as isize; if i >= 0 && (i as usize) < self.recent_paths.len() { return HitZone::AddrRecent(i as usize); } } }
        self.hit_test_base(x, y)
    }
    fn hit_test_base(&self, x: f32, y: f32) -> HitZone {
        if self.options.show_status_bar { if in_rect(self.quick_details_rect(), x, y) { return HitZone::QuickViewDetails; } if in_rect(self.quick_large_rect(), x, y) { return HitZone::QuickViewLarge; } }
        if y < TAB_BAR_H {
            if in_rect(self.win_btn_rect(1), x, y) { return HitZone::WinClose; } if in_rect(self.win_btn_rect(2), x, y) { return HitZone::WinMax; } if in_rect(self.win_btn_rect(3), x, y) { return HitZone::WinMin; }
            let (trs, _, add_r) = self.tab_layout();
            for (i, tr) in trs.iter().enumerate() { if in_rect(*tr, x, y) { return if self.tabs.len() > 1 && x >= tr.right - 26.0 && x <= tr.right - 4.0 { HitZone::TabClose(i) } else { HitZone::Tab(i) }; } }
            return if in_rect(add_r, x, y) { HitZone::TabAdd } else { HitZone::None };
        }
        if y >= TAB_BAR_H + 6.0 && y <= TAB_BAR_H + NAV_BAR_H - 6.0 {
            if (12.0..44.0).contains(&x) { return HitZone::BtnBack; } if (46.0..78.0).contains(&x) { return HitZone::BtnForward; }
            if (80.0..112.0).contains(&x) { return HitZone::BtnUp; } if (114.0..146.0).contains(&x) { return HitZone::BtnRefresh; }
        }
        let ar = self.addr_rect();
        if in_rect(ar, x, y) {
            if self.focus == FocusField::Address { return if x >= ar.right - 28.0 { HitZone::AddrClear } else { HitZone::AddressBarEmpty }; }
            for (i, c) in self.build_breadcrumbs().iter().enumerate() { if in_rect(c.rect, x, y) { return HitZone::Breadcrumb(i); } }
            return HitZone::AddressBarEmpty;
        }
        if let Some(sr) = self.search_rect() { if in_rect(sr, x, y) { return if !self.tab().search_input.text.is_empty() && x >= sr.right - 28.0 { HitZone::SearchClear } else { HitZone::SearchBox }; } }
        if in_rect(self.settings_btn_rect(), x, y) { return HitZone::SidebarSettings; }
        let sbv = self.sidebar_view_rect();
        if in_rect(sbv, x, y) {
            let mut cy = sbv.top + 4.0 - self.sidebar_scroll;
            for (i, it) in self.sidebar_items.iter().enumerate() {
                match it {
                    SidebarItem::Sep => cy += SB_SEP_H,
                    SidebarItem::Row { depth, expandable, .. } => {
                        if y >= cy && y < cy + SB_ROW_H {
                            let indent = 10.0 + (*depth as f32) * 16.0;
                            if *expandable && x >= indent - 2.0 && x <= indent + 18.0 { return HitZone::SidebarChevron(i); }
                            return HitZone::SidebarRow(i);
                        }
                        cy += SB_ROW_H;
                    }
                }
            }
        }
        if self.tab().is_settings() {
            let sl = self.settings_layout();
            for (i, pr) in sl.presets.iter().enumerate() { if in_rect(*pr, x, y) { return HitZone::ThemePreset(i); } }
            if self.theme.is_meglass() {
                if in_rect(sl.shot_btn, x, y) { return HitZone::BtnShot; }
                for (i, sr) in sl.sliders.iter().enumerate() { if x >= sr.left - 10.0 && x <= sr.right + 10.0 && y >= sr.top - 14.0 && y <= sr.bottom + 14.0 { return HitZone::PanelSlider(i); } }
            }
            return if in_rect(sl.folder_opts_card, x, y) { HitZone::OpenFolderOptions } else { HitZone::None };
        }
        if in_rect(self.cmd_new_rect(), x, y) { return HitZone::CmdNew; }
        let lim = self.shot_btn_rect().map(|r| r.left - 12.0).unwrap_or(self.main_card_rect().right - 12.0);
        for i in 0..9 { let r = self.cmd_btn_rect(i); if r.right < lim && in_rect(r, x, y) { return HitZone::CmdBtn(i); } }
        if let Some(sb) = self.shot_btn_rect() { if in_rect(sb, x, y) { return HitZone::BtnShot; } }
        let lc = self.list_card_rect();
        if self.tab().is_this_pc() && !self.tab().recursive_active && !self.tab().searching {
            for i in 0..self.quick_folders.len() { if in_rect(self.this_pc_folder_rect(i), x, y) { return HitZone::ThisPcFolder(i); } }
            for i in 0..self.drives.len() { if in_rect(self.this_pc_drive_rect(i), x, y) { return HitZone::ThisPcDrive(i); } }
            return HitZone::None;
        }
        if self.view_mode.has_header() {
            let cb_mid = lc.top + CMD_BAR_H;
            if x >= lc.left + 4.0 && x <= lc.right - 4.0 && y >= cb_mid + 1.0 && y <= cb_mid + HEADER_H {
                let dx = (lc.right - 315.0).max(lc.left + 240.0);
                let tx = (lc.right - 175.0).max(dx + 90.0);
                let sx = (lc.right - 90.0).max(tx + 56.0);
                if x < dx { return HitZone::ColHeader(0); }
                if lc.right - lc.left > 520.0 && x < tx { return HitZone::ColHeader(1); }
                if x < sx { return HitZone::ColHeader(2); }
                if self.options.show_sizes { return HitZone::ColHeader(3); }
            }
        }
        if let Some((track, _, _)) = self.list_scrollbar_rects() {
            let hit_pad = D2D_RECT_F { left: track.left - 3.0, top: track.top - 3.0, right: track.right + 3.0, bottom: track.bottom + 3.0 };
            if in_rect(hit_pad, x, y) { return HitZone::ListScrollbar; }
        }
        let lay = self.view_layout();
        if x >= lc.left + 4.0 && x <= lc.right - 4.0 && y >= lay.list_top && y < lc.bottom - 4.0 {
            if self.is_grouped_active() {
                let gv = compute_grouped_view(&lay, &self.tab().entries, &self.tab().filtered, self.tab().scroll);
                return gv.rects.iter().position(|r| in_rect(*r, x, y)).map(HitZone::FileRow).unwrap_or(HitZone::ListEmpty);
            }
            return lay.hit_index(x, y, self.tab().scroll, self.tab().filtered.len()).map(HitZone::FileRow).unwrap_or(HitZone::ListEmpty);
        }
        HitZone::None
    }
    fn navigate_active(&mut self, hwnd: HWND, p: &str, push: bool, dir: f32) -> bool {
        self.last_click = None; let (sb, sa, opts) = (self.sort_by, self.sort_asc, self.options);
        if self.tab_mut().navigate(p, push, sb, sa, opts) {
            self.release_folder_thumbs(); self.record_recent(p); self.expand_sidebar_to(p); self.sync_watcher(hwnd); self.trigger_nav_anim(dir); return true;
        }
        false
    }
    fn switch_tab(&mut self, hwnd: HWND, i: usize) {
        if i >= self.tabs.len() || i == self.active_tab { return; }
        if let Some(r) = self.tab_layout().0.get(self.active_tab) { self.tab_from_x = r.left; self.tab_from_w = r.right - r.left; }
        let d = if i > self.active_tab { 1.0 } else { -1.0 };
        self.active_tab = i; self.release_folder_thumbs(); self.tab_switch_start = Instant::now(); self.trigger_nav_anim(d); self.set_focus(FocusField::None); self.sync_watcher(hwnd);
    }
    fn add_tab_at(&mut self, hwnd: HWND, p: &str) {
        if let Some(r) = self.tab_layout().0.get(self.active_tab) { self.tab_from_x = r.left; self.tab_from_w = r.right - r.left; }
        self.tabs.push(TabState::new(p, self.sort_by, self.sort_asc, self.options));
        self.active_tab = self.tabs.len() - 1; self.release_folder_thumbs(); self.tab_switch_start = Instant::now(); self.trigger_nav_anim(1.0); self.set_focus(FocusField::None); self.sync_watcher(hwnd);
    }
    fn close_tab(&mut self, hwnd: HWND, i: usize) {
        if self.tabs.len() <= 1 || i >= self.tabs.len() { return; }
        let trs = self.tab_layout().0;
        let ow = trs.get(i).map(|r| r.right - r.left).unwrap_or(160.0);
        if let Some(r) = trs.get(self.active_tab) { self.tab_from_x = r.left; self.tab_from_w = r.right - r.left; }
        let rem = self.tabs.remove(i);
        self.closing_tab = Some(ClosingTab { slot: i, title: rem.title(), is_pc: rem.is_this_pc(), is_settings: rem.is_settings(), start_w: ow, start: Instant::now() });
        if self.active_tab >= self.tabs.len() { self.active_tab = self.tabs.len() - 1; } else if i < self.active_tab { self.active_tab -= 1; }
        self.release_folder_thumbs(); self.tab_switch_start = Instant::now(); self.trigger_nav_anim(-1.0); self.set_focus(FocusField::None); self.sync_watcher(hwnd);
    }
    fn resolve_drop_dir(&self, x: f32, y: f32) -> Option<String> {
        match self.hit_test_base(x, y) {
            HitZone::FileRow(fi) => {
                let ei = *self.tab().filtered.get(fi)?;
                let e = &self.tab().entries[ei];
                if e.is_dir { return Some(e.full_path.clone()); }
            }
            HitZone::SidebarRow(si) => {
                if let Some(SidebarItem::Row { path, .. }) = self.sidebar_items.get(si) {
                    if path != THIS_PC_PATH && path != SETTINGS_PATH && path != NETWORK_PATH {
                        return Some(path.clone());
                    }
                }
            }
            HitZone::Breadcrumb(bi) => {
                if let Some(cr) = self.build_breadcrumbs().get(bi) {
                    if cr.path != THIS_PC_PATH && cr.path != SETTINGS_PATH {
                        return Some(cr.path.clone());
                    }
                }
            }
            HitZone::Tab(ti) => {
                if let Some(t) = self.tabs.get(ti) {
                    if !t.is_this_pc() && !t.is_settings() {
                        return Some(t.current_path.clone());
                    }
                }
            }
            HitZone::ThisPcFolder(i) => if let Some(f) = self.quick_folders.get(i) { return Some(f.path.clone()); },
            HitZone::ThisPcDrive(i) => if let Some(d) = self.drives.get(i) { return Some(d.path.clone()); },
            _ => {}
        }
        let cur = &self.tab().current_path;
        if cur != THIS_PC_PATH && cur != SETTINGS_PATH && in_rect(self.list_card_rect(), x, y) {
            Some(cur.clone())
        } else {
            None
        }
    }
}

fn ensure_anim_timer(hwnd: HWND) { if APP.with(|c| c.borrow().as_ref().map(|s| !s.theme.is_meglass() && s.is_animating()).unwrap_or(false)) { unsafe { let _ = SetTimer(Some(hwnd), TIMER_ANIM, 12, None); } } }
fn sync_caret_timer(hwnd: HWND) { let a = APP.with(|c| c.borrow().as_ref().map(|s| s.has_active_caret()).unwrap_or(false)); unsafe { if a { let _ = SetTimer(Some(hwnd), TIMER_CARET, 530, None); } else { let _ = KillTimer(Some(hwnd), TIMER_CARET); } } }
fn schedule_live_search(hwnd: HWND) { unsafe { let _ = KillTimer(Some(hwnd), TIMER_SEARCH); let _ = SetTimer(Some(hwnd), TIMER_SEARCH, 220, None); } }
fn repaint(hwnd: HWND) { unsafe { let _ = InvalidateRect(Some(hwnd), None, false); } }

fn init_app(hwnd: HWND, cfg: SavedConfig, initial_dir: Option<String>) -> Result<AppState> {
    let mut rc = RECT::default(); unsafe { let _ = GetClientRect(hwnd, &mut rc); }
    let (w, h) = ((rc.right - rc.left).max(1) as u32, (rc.bottom - rc.top).max(1) as u32);
    let backend = if cfg.active.is_meglass() { RenderBackend::MeGlass(MeGlassEngine::new(hwnd, w, h)?) } else { RenderBackend::Classic(ClassicBackend::new(hwnd)?) };
    let opts = load_options();
    let start = initial_dir.as_deref().unwrap_or(if opts.open_to_this_pc { THIS_PC_PATH } else { &cfg.last_path });
    let (quick_folders, drives) = (build_quick_folders(), load_drives_opts(opts.hide_empty_drives));
    let mut recent_paths = Vec::new();
    if cfg.last_path != THIS_PC_PATH && cfg.last_path != SETTINGS_PATH { recent_paths.push(cfg.last_path.clone()); }
    for q in &quick_folders { if recent_paths.len() < 5 && !recent_paths.contains(&q.path) { recent_paths.push(q.path.clone()); } }
    let mut sidebar_expanded = HashSet::new();
    sidebar_expanded.insert(THIS_PC_PATH.to_string());
    let now = Instant::now();
    let mut state = AppState {
        backend, glass: cfg.meglass, options: opts, options_dialog: None, dragging_options: None,
        confirm_dialog: None, dragging_confirm: None, undo_stack: UndoStack::new(), pane_mode: PaneMode::None, sidebar_focus: 0,
        sidebar_items: Vec::new(), sidebar_expanded, sidebar_children: HashMap::new(), sidebar_scroll: 0.0, pinned_extra: Vec::new(),
        watcher: DirWatcher::new(), dragging_list_scroll: false, drag_candidate: None, dragging_files: None,
        is_fullscreen: false, is_maximized: cfg.win_mode == WindowMode::Maximized, normal_rect: cfg.win_rect.unwrap_or([120, 80, 1240, 750]),
        saved_style: 0, saved_rect: RECT::default(), thumb_raw_cache: HashMap::new(), thumb_gpu_cache: GpuThumbCache::new(),
        new_items: load_shell_new_items(), tabs: vec![TabState::new(start, SortBy::Name, true, opts)], active_tab: 0, closing_tab: None,
        nav_start: now, nav_dir: 1.0, tab_switch_start: now, tab_from_x: 10.0, tab_from_w: 180.0,
        view_mode: cfg.view_mode, sort_by: SortBy::Name, sort_asc: true, file_clip: None, recent_paths, quick_folders, drives,
        focus: FocusField::None, addr_input: TextInput::new(String::new()), theme: cfg.active, shot_mode: false, dragging_slider: None,
        ctx_menu: None, closing_ctx: None, rename: None, last_click: None, props_dialog: None, dragging_props: None,
        status_toast: None, hover: HitZone::None, width: w as f32, height: h as f32, fonts: UiFonts::new()?,
    };
    state.rebuild_sidebar();
    state.expand_sidebar_to(start);
    state.sync_watcher(hwnd);
    Ok(state)
}

fn render_frame(hwnd: HWND) {
    let is_max = unsafe { IsZoomed(hwnd).as_bool() };
    let (ctrl_down, _, _) = key_mods();
    APP.with(|cell| {
        let mut guard = cell.borrow_mut();
        let Some(state) = guard.as_mut() else { return };
        if let Some(ct) = &state.closing_tab { if ct.start.elapsed().as_secs_f32() >= TAB_ANIM_SECS * 0.85 { state.closing_tab = None; } }
        if let Some(cc) = &state.closing_ctx { if cc.start.elapsed().as_secs_f32() >= CTX_CLOSE_SECS { state.closing_ctx = None; } }
        if let Some((_, ts)) = &state.status_toast { if ts.elapsed().as_secs_f32() >= 2.2 { state.status_toast = None; } }
        if let RenderBackend::Classic(c) = &state.backend { if c.rt.is_none() { state.thumb_gpu_cache.clear_all(); if let Some(pd) = &mut state.props_dialog { pd.donut_gpu = None; } } }
        let (opts, pane_mode, sb_foc_idx, sb_scroll) = (state.options, state.pane_mode, state.sidebar_focus, state.sidebar_scroll);
        let sb_row_ids = state.sidebar_row_indices();
        let sbv = state.sidebar_view_rect();
        let (w, h, theme, ca, glass, shot, vm, sort_by, sort_asc) = (state.width, state.height, state.theme, state.theme.card_alpha(), state.glass, state.shot_mode, state.view_mode, state.sort_by, state.sort_asc);
        let menu_a = match theme { ThemeMode::SolidDark => 0.96, ThemeMode::LiquidGlass => 0.91, ThemeMode::MeGlass => 0.92, ThemeMode::FrostedDark => 0.93, ThemeMode::ObsidianGlass => 0.95 };
        let (mc, lc, pane_r, cmd_new_r, lay, set_r, qd_r, ql_r, ar, sr, sb) = (state.main_card_rect(), state.list_card_rect(), state.side_pane_rect(), state.cmd_new_rect(), state.view_layout(), state.settings_btn_rect(), state.quick_details_rect(), state.quick_large_rect(), state.addr_rect(), state.search_rect(), state.shot_btn_rect());
        let (sl, wmin, wmax, wcls) = (state.settings_layout(), state.win_btn_rect(3), state.win_btn_rect(2), state.win_btn_rect(1));
        let cmd_en: [bool; 9] = std::array::from_fn(|i| state.cmd_btn_enabled(i));
        let (crumbs, addr_dd) = (state.build_breadcrumbs(), state.addr_dropdown_rect());
        let (trs, ghost, add_r) = state.tab_layout();
        let tab_meta: Vec<_> = (0..state.tabs.len()).map(|i| (trs[i], state.tabs[i].title(), state.tabs[i].is_this_pc(), state.tabs[i].is_settings(), i == state.active_tab, ease_out_cubic((state.tabs[i].open_time.elapsed().as_secs_f32() / TAB_ANIM_SECS).clamp(0.0, 1.0)))).collect();
        let pill_r = { let tg = trs[state.active_tab]; let b = ease_out_back((state.tab_switch_start.elapsed().as_secs_f32() / TAB_ANIM_SECS).clamp(0.0, 1.0)); let px = state.tab_from_x + (tg.left - state.tab_from_x) * b; D2D_RECT_F { left: px, top: tg.top, right: px + (state.tab_from_w + ((tg.right - tg.left) - state.tab_from_w) * b).max(20.0), bottom: tg.bottom } };
        let (nav_el, nav_dir) = (state.nav_start.elapsed().as_secs_f32(), state.nav_dir);
        let f_rects: Vec<_> = (0..state.quick_folders.len()).map(|i| state.this_pc_folder_rect(i)).collect();
        let d_rects: Vec<_> = (0..state.drives.len()).map(|i| state.this_pc_drive_rect(i)).collect();
        let cut: Vec<String> = state.file_clip.as_ref().filter(|(_, c)| *c).map(|(v, _)| v.clone()).unwrap_or_default();
        let (hover, focus, toast, rn_st) = (state.hover, state.focus, state.status_toast.clone(), state.rename.clone());
        let (sb_rects, drag_list_sb, drag_files) = (state.list_scrollbar_rects(), state.dragging_list_scroll, state.dragging_files.as_ref().map(|(v, x, y)| (v.len(), *x, *y)));
        let is_grouped = state.is_grouped_active();
        let (h_ctx, h_sub) = (match hover { HitZone::CtxItem(i) => Some(i), _ => None }, match hover { HitZone::SubItem(i) => Some(i), _ => None });
        let (h_cfm, h_prp, h_opt) = (match hover { HitZone::Confirm(x) => x, _ => ConfirmHit::None }, match hover { HitZone::Props(x) => x, _ => PropsHit::None }, match hover { HitZone::Options(x) => x, _ => OptionsHit::None });
        let active_tab = &mut state.tabs[state.active_tab];
        let (addr_in, props_d, opt_d, raw, gpu) = (&mut state.addr_input, &mut state.props_dialog, &state.options_dialog, &mut state.thumb_raw_cache, &mut state.thumb_gpu_cache);
        let (recent, sb_items, qfs, drives, ctx_m, cl_ctx, cfm_d, fonts) = (&state.recent_paths, &state.sidebar_items, &state.quick_folders, &state.drives, &state.ctx_menu, &state.closing_ctx, &state.confirm_dialog, &state.fonts);

        let mut draw_all = |ctx: &ID2D1RenderTarget| {
            gpu.begin_frame(); gpu.flush_pending(ctx, raw);
            if !theme.is_meglass() { unsafe { ctx.Clear(Some(&rgba(0.035, 0.038, 0.048, theme.classic_base_alpha()))); } }
            let Some(p) = Painter::new(ctx) else { return };
            let (card_bg, pill_bg) = (rgba(0.04, 0.044, 0.06, ca), rgba(0.04, 0.045, 0.06, (ca * 0.65).max(0.20)));
            let (brd, brd_hi, div, hov_bg, sel_bg) = (rgba(1.0, 1.0, 1.0, 0.13), rgba(1.0, 1.0, 1.0, 0.28), rgba(1.0, 1.0, 1.0, 0.09), rgba(1.0, 1.0, 1.0, 0.10), rgba(1.0, 1.0, 1.0, 0.15));
            let acc = if theme.is_meglass() { rgba(1.0, 0.48, 0.18, 1.0) } else { rgba(0.32, 0.72, 1.0, 1.0) };
            let (t_hi, t_mid, t_dim) = (rgba(0.98, 0.98, 0.99, 1.0), rgba(0.86, 0.88, 0.92, 0.92), rgba(0.72, 0.75, 0.82, 0.72));

            p.draw_rr(pill_r, 9.0, card_bg, brd_hi);
            p.fill_rect(pill_r.left + 12.0, pill_r.top + 0.8, pill_r.right - 12.0, pill_r.top + 1.6, rgba(1.0, 1.0, 1.0, 0.24));
            if let Some((gr, gt, gp, gs, ga)) = &ghost {
                if gr.right - gr.left > 8.0 {
                    p.draw_rr(*gr, 9.0, with_alpha(hov_bg, *ga), with_alpha(brd, *ga));
                    if gr.right - gr.left > 34.0 { p.text(if *gs { IC_SETTINGS } else if *gp { IC_DESKTOP } else { IC_DOC }, &fonts.icon_sm, D2D_RECT_F { left: gr.left + 8.0, top: gr.top, right: gr.left + 32.0, bottom: gr.bottom }, with_alpha(t_dim, *ga)); }
                    if gr.right - gr.left > 56.0 { p.text(gt, &fonts.semi, D2D_RECT_F { left: gr.left + 34.0, top: gr.top, right: gr.right - 10.0, bottom: gr.bottom }, with_alpha(t_mid, *ga)); }
                }
            }
            for (i, (tr, title, is_pc, is_set, act, a)) in tab_meta.iter().enumerate() {
                let tw = tr.right - tr.left;
                if !*act && (hover == HitZone::Tab(i) || hover == HitZone::TabClose(i)) { p.fill_rr(*tr, 9.0, with_alpha(hov_bg, *a)); }
                if tw > 34.0 { p.text(if *is_set { IC_SETTINGS } else if *is_pc { IC_DESKTOP } else { IC_DOC }, &fonts.icon_sm, D2D_RECT_F { left: tr.left + 8.0, top: tr.top, right: tr.left + 32.0, bottom: tr.bottom }, with_alpha(if *act { acc } else { t_dim }, *a)); }
                if tw > 62.0 { p.text(title, &fonts.semi, D2D_RECT_F { left: tr.left + 34.0, top: tr.top, right: (tr.right - 26.0).max(tr.left + 34.0), bottom: tr.bottom }, with_alpha(if *act { t_hi } else { t_mid }, *a)); }
                if tab_meta.len() > 1 && tw > 58.0 { let cr = D2D_RECT_F { left: tr.right - 24.0, top: tr.top + 5.0, right: tr.right - 5.0, bottom: tr.bottom - 5.0 }; if hover == HitZone::TabClose(i) { p.fill_rr(cr, 5.0, rgba(1.0, 1.0, 1.0, 0.16)); } p.text(IC_CLOSE, &fonts.icon_sm, cr, with_alpha(t_dim, *a)); }
            }
            p.draw_rr(add_r, 15.0, if hover == HitZone::TabAdd { hov_bg } else { pill_bg }, brd); p.text(IC_ADD, &fonts.icon_sm, add_r, t_hi);
            if hover == HitZone::WinMin { p.fill_rect(wmin.left, wmin.top, wmin.right, wmin.bottom, rgba(1.0, 1.0, 1.0, 0.10)); }
            if hover == HitZone::WinMax { p.fill_rect(wmax.left, wmax.top, wmax.right, wmax.bottom, rgba(1.0, 1.0, 1.0, 0.10)); }
            if hover == HitZone::WinClose { p.fill_rect(wcls.left, wcls.top, wcls.right, wcls.bottom, rgba(0.77, 0.17, 0.11, 1.0)); }
            p.text(IC_WIN_MIN, &fonts.icon_win, wmin, t_hi); p.text(if is_max { IC_WIN_RESTORE } else { IC_WIN_MAX }, &fonts.icon_win, wmax, t_hi); p.text(IC_WIN_CLOSE, &fonts.icon_win, wcls, t_hi);

            for (z, x, g, en) in [(HitZone::BtnBack, 12.0, IC_BACK, active_tab.history_idx > 0), (HitZone::BtnForward, 46.0, IC_FORWARD, active_tab.history_idx + 1 < active_tab.history.len()), (HitZone::BtnUp, 80.0, IC_UP, !active_tab.is_this_pc() && !active_tab.is_settings()), (HitZone::BtnRefresh, 114.0, IC_REFRESH, !active_tab.is_settings())] {
                let r = D2D_RECT_F { left: x, top: TAB_BAR_H + 6.0, right: x + 32.0, bottom: TAB_BAR_H + NAV_BAR_H - 6.0 };
                if en && hover == z { p.fill_rr(r, 7.0, hov_bg); } p.text(g, &fonts.icon_sm, r, if en { t_hi } else { rgba(1.0, 1.0, 1.0, 0.28) });
            }
            let af = focus == FocusField::Address;
            p.draw_rr(ar, 10.0, if af { rgba(0.05, 0.06, 0.09, 0.94) } else { pill_bg }, if af { acc } else { brd });
            if af {
                addr_in.draw(&p, fonts, &fonts.body, D2D_RECT_F { left: ar.left + 14.0, top: ar.top, right: ar.right - 32.0, bottom: ar.bottom }, t_hi, 1.0);
                let cr = D2D_RECT_F { left: ar.right - 28.0, top: ar.top + 5.0, right: ar.right - 6.0, bottom: ar.bottom - 5.0 };
                if hover == HitZone::AddrClear { p.fill_rr(cr, 5.0, hov_bg); } p.text(IC_CLOSE, &fonts.icon_sm, cr, t_mid);
            } else {
                p.text(if active_tab.is_settings() { IC_SETTINGS } else { IC_DESKTOP }, &fonts.icon_sm, D2D_RECT_F { left: ar.left + 8.0, top: ar.top, right: ar.left + 32.0, bottom: ar.bottom }, t_mid);
                for (i, c) in crumbs.iter().enumerate() {
                    p.text(IC_CHEVRON_RIGHT, &fonts.icon_sm, D2D_RECT_F { left: c.rect.left - 16.0, top: ar.top, right: c.rect.left - 2.0, bottom: ar.bottom }, t_dim);
                    let h_ = hover == HitZone::Breadcrumb(i); if h_ { p.fill_rr(c.rect, 6.0, rgba(1.0, 1.0, 1.0, 0.14)); }
                    p.text(&c.label, &fonts.body, D2D_RECT_F { left: c.rect.left + 8.0, top: c.rect.top, right: c.rect.right - 6.0, bottom: c.rect.bottom }, if h_ || i + 1 == crumbs.len() { t_hi } else { t_mid });
                }
            }
            if let Some(sr) = sr {
                let sf = focus == FocusField::Search;
                p.draw_rr(sr, 10.0, if sf { rgba(0.05, 0.06, 0.09, 0.94) } else { pill_bg }, if sf { acc } else { brd });
                p.text(IC_SEARCH, &fonts.icon_sm, D2D_RECT_F { left: sr.left + 6.0, top: sr.top, right: sr.left + 30.0, bottom: sr.bottom }, t_dim);
                let str_ = D2D_RECT_F { left: sr.left + 32.0, top: sr.top, right: sr.right - 28.0, bottom: sr.bottom };
                if !active_tab.search_input.text.is_empty() || sf { active_tab.search_input.draw(&p, fonts, &fonts.small, str_, t_hi, 1.0); } else { p.text(&format!("Search {}", active_tab.title()), &fonts.small, str_, t_dim); }
                if !active_tab.search_input.text.is_empty() { let cr = D2D_RECT_F { left: sr.right - 26.0, top: sr.top + 5.0, right: sr.right - 5.0, bottom: sr.bottom - 5.0 }; if hover == HitZone::SearchClear { p.fill_rr(cr, 5.0, hov_bg); } p.text(IC_CLOSE, &fonts.icon_sm, cr, t_mid); }
            }

            unsafe { ctx.PushAxisAlignedClip(&sbv, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE); }
            let sbf = focus == FocusField::Sidebar;
            let kbd_item_idx = sb_row_ids.get(sb_foc_idx).copied();
            let mut cy = sbv.top + 4.0 - sb_scroll;
            for (i, it) in sb_items.iter().enumerate() {
                match it {
                    SidebarItem::Sep => { p.fill_rect(14.0, cy + SB_SEP_H * 0.5, SIDEBAR_W - 14.0, cy + SB_SEP_H * 0.5 + 1.0, div); cy += SB_SEP_H; }
                    SidebarItem::Row { label, path, icon, accent: ic_col, depth, pinned, expandable, expanded, yellow_folder } => {
                        if cy + SB_ROW_H >= sbv.top - 4.0 && cy <= sbv.bottom + 4.0 {
                            let row_r = D2D_RECT_F { left: 8.0, top: cy + 1.0, right: SIDEBAR_W - 8.0, bottom: cy + SB_ROW_H - 1.0 };
                            let act = active_tab.current_path.eq_ignore_ascii_case(path) && label != "Gallery";
                            let kbd = sbf && kbd_item_idx == Some(i);
                            let hov = hover == HitZone::SidebarRow(i) || hover == HitZone::SidebarChevron(i);
                            if kbd { p.draw_rr(row_r, 6.0, if act { sel_bg } else { hov_bg }, acc); }
                            else if act { p.fill_rr(row_r, 6.0, rgba(1.0, 1.0, 1.0, 0.10)); }
                            else if hov { p.fill_rr(row_r, 6.0, hov_bg); }

                            let indent = 10.0 + (*depth as f32) * 16.0;
                            if *expandable {
                                let ch_r = D2D_RECT_F { left: indent - 2.0, top: cy, right: indent + 14.0, bottom: cy + SB_ROW_H };
                                let ch_hov = hover == HitZone::SidebarChevron(i);
                                p.text(if *expanded { IC_CHEVRON_DOWN } else { IC_CHEVRON_RIGHT }, &fonts.icon_win, ch_r, if ch_hov { t_hi } else { t_dim });
                            }
                            let ic_x = indent + if *expandable { 18.0 } else { 8.0 };
                            if *yellow_folder { p.folder_icon(ic_x, cy + 6.0, 16.0, 1.0); }
                            else { p.text(icon, &fonts.icon_sm, D2D_RECT_F { left: ic_x - 2.0, top: cy, right: ic_x + 18.0, bottom: cy + SB_ROW_H }, *ic_col); }
                            let txt_r = row_r.right - if *pinned { 24.0 } else { 8.0 };
                            p.text(label, &fonts.body, D2D_RECT_F { left: ic_x + 24.0, top: cy, right: txt_r, bottom: cy + SB_ROW_H }, if act { t_hi } else { t_mid });
                            if *pinned {
                                p.text(IC_PIN, &fonts.icon_win, D2D_RECT_F { left: row_r.right - 22.0, top: cy, right: row_r.right - 4.0, bottom: cy + SB_ROW_H }, rgba(0.75, 0.78, 0.84, 0.55));
                            }
                        }
                        cy += SB_ROW_H;
                    }
                }
            }
            unsafe { ctx.PopAxisAlignedClip(); }
            let sa_ = active_tab.is_settings();
            if sa_ || (sbf && sb_foc_idx == sb_row_ids.len()) { p.draw_rr(set_r, 8.0, if sa_ { rgba(acc.r, acc.g, acc.b, 0.22) } else { hov_bg }, acc); } else if hover == HitZone::SidebarSettings { p.fill_rr(set_r, 8.0, hov_bg); }
            p.text(IC_SETTINGS, &fonts.icon_md, D2D_RECT_F { left: set_r.left + 8.0, top: set_r.top, right: set_r.left + 32.0, bottom: set_r.bottom }, if sa_ { acc } else { t_mid });
            p.text("Settings", &fonts.body, D2D_RECT_F { left: set_r.left + 38.0, top: set_r.top, right: set_r.right - 8.0, bottom: set_r.bottom }, if sa_ { t_hi } else { t_mid });

            p.draw_rr(mc, 14.0, card_bg, brd); p.fill_rect(mc.left + 14.0, mc.top + 0.8, mc.right - 14.0, mc.top + 1.6, rgba(1.0, 1.0, 1.0, 0.16));
            let cb_mid = mc.top + CMD_BAR_H;
            if active_tab.is_settings() {
                p.text(IC_SETTINGS, &fonts.icon_sm, D2D_RECT_F { left: mc.left + 16.0, top: mc.top, right: mc.left + 38.0, bottom: cb_mid }, acc);
                p.text("Settings", &fonts.title, D2D_RECT_F { left: mc.left + 40.0, top: mc.top, right: mc.left + 114.0, bottom: cb_mid }, t_mid);
                p.text(IC_CHEVRON_RIGHT, &fonts.icon_sm, D2D_RECT_F { left: mc.left + 106.0, top: mc.top, right: mc.left + 124.0, bottom: cb_mid }, t_dim);
                p.text("Appearance", &fonts.title, D2D_RECT_F { left: mc.left + 126.0, top: mc.top, right: mc.right - 20.0, bottom: cb_mid }, t_hi);
            } else {
                if hover == HitZone::CmdNew { p.fill_rr(cmd_new_r, 7.0, hov_bg); }
                p.text(IC_ADD, &fonts.icon_sm, D2D_RECT_F { left: mc.left + 12.0, top: mc.top, right: mc.left + 32.0, bottom: cb_mid }, t_hi);
                p.text("New", &fonts.body, D2D_RECT_F { left: mc.left + 34.0, top: mc.top, right: mc.left + 72.0, bottom: cb_mid }, t_hi);
                p.text(IC_CHEVRON_DOWN, &fonts.icon_sm, D2D_RECT_F { left: mc.left + 66.0, top: mc.top, right: mc.left + 84.0, bottom: cb_mid }, t_dim);
                p.fill_rect(mc.left + 90.0, mc.top + 11.0, mc.left + 91.0, cb_mid - 11.0, div);
                let lim = sb.map(|r| r.left - 12.0).unwrap_or(mc.right - 12.0);
                for (i, ic) in [IC_CUT, IC_COPY, IC_PASTE, IC_RENAME, IC_SHARE, IC_DELETE, IC_SORT, IC_LIST, IC_MORE].iter().enumerate() {
                    let x = mc.left + 102.0 + i as f32 * 34.0;
                    if x + 28.0 < lim { if cmd_en[i] && hover == HitZone::CmdBtn(i) { p.fill_rr(D2D_RECT_F { left: x, top: mc.top + 5.0, right: x + 28.0, bottom: cb_mid - 5.0 }, 6.0, hov_bg); } p.text(ic, &fonts.icon_md, D2D_RECT_F { left: x, top: mc.top, right: x + 28.0, bottom: cb_mid }, if cmd_en[i] { t_hi } else { rgba(1.0, 1.0, 1.0, 0.28) }); }
                }
                if let Some(sbr) = sb { p.draw_rr(sbr, 8.0, if shot { rgba(1.0, 0.48, 0.18, 0.32) } else if hover == HitZone::BtnShot { hov_bg } else { pill_bg }, if shot { acc } else { brd }); p.text(IC_CAMERA, &fonts.icon_sm, sbr, if shot { acc } else { t_hi }); }
            }
            p.fill_rect(mc.left + 1.0, cb_mid, mc.right - 1.0, cb_mid + 1.0, div);

            unsafe { ctx.PushAxisAlignedClip(&D2D_RECT_F { left: mc.left + 2.0, top: cb_mid + 1.0, right: mc.right - 2.0, bottom: mc.bottom - 2.0 }, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE); }
            if active_tab.is_settings() {
                let ha = ease_out_cubic((nav_el / NAV_ANIM_SECS).clamp(0.0, 1.0));
                p.text("Theme", &fonts.title, D2D_RECT_F { left: sl.x0, top: sl.theme_title_y, right: sl.x0 + 200.0, bottom: sl.theme_title_y + 24.0 }, with_alpha(t_hi, ha));
                for (i, t) in ALL_THEMES.iter().enumerate() {
                    let br = sl.presets[i]; let ta_ = ((nav_el - i as f32 * 0.015) / NAV_ANIM_SECS).clamp(0.0, 1.0);
                    let (b, a) = (ease_out_back(ta_), ease_out_cubic(ta_)); let sc = 0.94 + 0.06 * b;
                    let (cx, cy, hw, hh, dy) = ((br.left + br.right) * 0.5, (br.top + br.bottom) * 0.5, (br.right - br.left) * 0.5 * sc, (br.bottom - br.top) * 0.5 * sc, (1.0 - b) * 10.0 * nav_dir);
                    let r = D2D_RECT_F { left: cx - hw, top: cy - hh + dy, right: cx + hw, bottom: cy + hh + dy };
                    let (act, hov, col) = (*t == theme, hover == HitZone::ThemePreset(i), if t.is_meglass() { rgba(1.0, 0.48, 0.18, 1.0) } else { rgba(0.32, 0.72, 1.0, 1.0) });
                    p.draw_rr(r, 10.0, with_alpha(if act { rgba(col.r, col.g, col.b, 0.22) } else if hov { sel_bg } else { rgba(1.0, 1.0, 1.0, 0.05) }, a), with_alpha(if act { col } else if hov { brd_hi } else { brd }, a));
                    p.fill_rr(D2D_RECT_F { left: r.left + 12.0, top: r.top + 19.0, right: r.left + 26.0, bottom: r.top + 33.0 }, 7.0, with_alpha(col, a * if act { 1.0 } else { 0.65 }));
                    p.text(t.name(), &fonts.semi, D2D_RECT_F { left: r.left + 36.0, top: r.top + 8.0, right: r.right - 30.0, bottom: r.top + 28.0 }, with_alpha(t_hi, a));
                    p.text(if t.is_meglass() { "D3D11" } else { "DWM" }, &fonts.small, D2D_RECT_F { left: r.left + 36.0, top: r.top + 27.0, right: r.right - 30.0, bottom: r.bottom - 6.0 }, with_alpha(t_dim, a));
                    if act { p.text(IC_CHECK, &fonts.icon_sm, D2D_RECT_F { left: r.right - 28.0, top: r.top, right: r.right - 8.0, bottom: r.bottom }, with_alpha(col, a)); }
                }
                if theme.is_meglass() {
                    let gt = ((nav_el - 0.04) / NAV_ANIM_SECS).clamp(0.0, 1.0); let (gb, ga) = (ease_out_back(gt), ease_out_cubic(gt)); let dy = (1.0 - gb) * 10.0 * nav_dir;
                    p.fill_rect(sl.x0, sl.meglass_div_y + dy, sl.x0 + sl.cw, sl.meglass_div_y + 1.0 + dy, with_alpha(div, ga));
                    p.text("MeGlass", &fonts.title, D2D_RECT_F { left: sl.x0, top: sl.meglass_title_y + dy, right: sl.shot_btn.left - 12.0, bottom: sl.meglass_title_y + 26.0 + dy }, with_alpha(t_hi, ga));
                    let sbr = D2D_RECT_F { left: sl.shot_btn.left, top: sl.shot_btn.top + dy, right: sl.shot_btn.right, bottom: sl.shot_btn.bottom + dy };
                    p.draw_rr(sbr, 7.0, with_alpha(if shot { rgba(1.0, 0.48, 0.18, 0.28) } else if hover == HitZone::BtnShot { hov_bg } else { rgba(1.0, 1.0, 1.0, 0.05) }, ga), with_alpha(if shot { acc } else { brd }, ga));
                    p.text(IC_CAMERA, &fonts.icon_sm, D2D_RECT_F { left: sbr.left + 8.0, top: sbr.top, right: sbr.left + 30.0, bottom: sbr.bottom }, with_alpha(if shot { acc } else { t_mid }, ga));
                    p.text(if shot { "Paused • F12" } else { "Capture • F12" }, &fonts.small, D2D_RECT_F { left: sbr.left + 32.0, top: sbr.top, right: sbr.right - 8.0, bottom: sbr.bottom }, with_alpha(if shot { acc } else { t_hi }, ga));
                    let scr = D2D_RECT_F { left: sl.sliders_card.left, top: sl.sliders_card.top + dy, right: sl.sliders_card.right, bottom: sl.sliders_card.bottom + dy };
                    p.draw_rr(scr, 12.0, with_alpha(rgba(1.0, 1.0, 1.0, 0.04), ga), with_alpha(brd, ga));
                    for (i, (lbl, val, vt)) in [("Frost", glass.frost, format!("{:.0}", glass.frost * 100.0)), ("Refraction", glass.refraction, format!("{:.0}", glass.refraction * 100.0)), ("Saturation", glass.saturation / 2.2, format!("{:.0}%", glass.saturation * 100.0)), ("Tint", glass.tint, format!("{:.0}", glass.tint * 100.0))].iter().enumerate() {
                        let ly = scr.top + 12.0 + i as f32 * 44.0;
                        p.text(lbl, &fonts.body, D2D_RECT_F { left: sl.x0 + 18.0, top: ly, right: sl.x0 + sl.cw - 78.0, bottom: ly + 20.0 }, with_alpha(t_mid, ga));
                        p.text(vt, &fonts.small, D2D_RECT_F { left: sl.x0 + sl.cw - 76.0, top: ly, right: sl.x0 + sl.cw - 18.0, bottom: ly + 20.0 }, with_alpha(acc, ga));
                        let sr_ = D2D_RECT_F { left: sl.sliders[i].left, top: sl.sliders[i].top + dy, right: sl.sliders[i].right, bottom: sl.sliders[i].bottom + dy };
                        p.fill_rr(sr_, 3.5, with_alpha(rgba(1.0, 1.0, 1.0, 0.16), ga));
                        let fw = (sr_.right - sr_.left) * val.clamp(0.0, 1.0);
                        p.fill_rr(D2D_RECT_F { left: sr_.left, top: sr_.top, right: sr_.left + fw, bottom: sr_.bottom }, 3.5, with_alpha(acc, ga));
                        p.fill_rr(D2D_RECT_F { left: sr_.left + fw - 6.5, top: sr_.top - 3.5, right: sr_.left + fw + 6.5, bottom: sr_.bottom + 3.5 }, 6.5, with_alpha(rgba(1.0, 1.0, 1.0, 0.98), ga));
                    }
                }
                let fot = ((nav_el - 0.06) / NAV_ANIM_SECS).clamp(0.0, 1.0); let (fob, foa) = (ease_out_back(fot), ease_out_cubic(fot)); let fody = (1.0 - fob) * 10.0 * nav_dir;
                let for_ = D2D_RECT_F { left: sl.folder_opts_card.left, top: sl.folder_opts_card.top + fody, right: sl.folder_opts_card.right, bottom: sl.folder_opts_card.bottom + fody };
                let foh = hover == HitZone::OpenFolderOptions;
                p.draw_rr(for_, 10.0, with_alpha(if foh { sel_bg } else { rgba(1.0, 1.0, 1.0, 0.05) }, foa), with_alpha(if foh { brd_hi } else { brd }, foa));
                p.text(IC_SETTINGS, &fonts.icon_md, D2D_RECT_F { left: for_.left + 14.0, top: for_.top, right: for_.left + 40.0, bottom: for_.bottom }, with_alpha(t_mid, foa));
                p.text("Folder Options", &fonts.semi, D2D_RECT_F { left: for_.left + 46.0, top: for_.top, right: for_.right - 36.0, bottom: for_.bottom }, with_alpha(t_hi, foa));
                p.text(IC_CHEVRON_RIGHT, &fonts.icon_sm, D2D_RECT_F { left: for_.right - 32.0, top: for_.top, right: for_.right - 12.0, bottom: for_.bottom }, with_alpha(t_dim, foa));
            } else if active_tab.is_this_pc() && !active_tab.recursive_active && !active_tab.searching {
                let ha = ease_out_cubic((nav_el / NAV_ANIM_SECS).clamp(0.0, 1.0));
                p.text(IC_CHEVRON_DOWN, &fonts.icon_sm, D2D_RECT_F { left: lc.left + 14.0, top: cb_mid + 12.0, right: lc.left + 32.0, bottom: cb_mid + 36.0 }, with_alpha(t_dim, ha));
                p.text("Folders", &fonts.title, D2D_RECT_F { left: lc.left + 36.0, top: cb_mid + 12.0, right: lc.left + 200.0, bottom: cb_mid + 36.0 }, with_alpha(t_hi, ha));
                for (i, qf) in qfs.iter().enumerate() {
                    let br = f_rects[i]; let t = ((nav_el - i as f32 * 0.015) / NAV_ANIM_SECS).clamp(0.0, 1.0); let (b, a) = (ease_out_back(t), ease_out_cubic(t)); let s = 0.92 + 0.08 * b;
                    let (cx, cy, hw, hh, dy) = ((br.left + br.right) * 0.5, (br.top + br.bottom) * 0.5, (br.right - br.left) * 0.5 * s, (br.bottom - br.top) * 0.5 * s, (1.0 - b) * 10.0 * nav_dir);
                    let r = D2D_RECT_F { left: cx - hw, top: cy - hh + dy, right: cx + hw, bottom: cy + hh + dy };
                    let (sel, hov) = (active_tab.pc_selected == Some(PcSelection::Folder(i)), hover == HitZone::ThisPcFolder(i));
                    p.draw_rr(r, 10.0, with_alpha(if sel { rgba(acc.r, acc.g, acc.b, 0.20) } else if hov { sel_bg } else { rgba(1.0, 1.0, 1.0, 0.05) }, a), with_alpha(if sel { acc } else if hov { brd_hi } else { brd }, a));
                    p.draw_rr(D2D_RECT_F { left: r.left + 12.0, top: r.top + 10.0, right: r.left + 46.0, bottom: r.bottom - 10.0 }, 8.0, with_alpha(rgba(qf.accent.r, qf.accent.g, qf.accent.b, 0.18), a), with_alpha(rgba(qf.accent.r, qf.accent.g, qf.accent.b, 0.42), a));
                    p.text(qf.icon, &fonts.icon_md, D2D_RECT_F { left: r.left + 12.0, top: r.top + 10.0, right: r.left + 46.0, bottom: r.bottom - 10.0 }, with_alpha(qf.accent, a));
                    p.text(qf.label, &fonts.semi, D2D_RECT_F { left: r.left + 58.0, top: r.top, right: r.right - 10.0, bottom: r.bottom }, with_alpha(t_hi, a));
                }
                if !drives.is_empty() {
                    let fdr = d_rects[0];
                    p.text(IC_CHEVRON_DOWN, &fonts.icon_sm, D2D_RECT_F { left: lc.left + 14.0, top: fdr.top - 30.0, right: lc.left + 32.0, bottom: fdr.top - 8.0 }, with_alpha(t_dim, ha));
                    p.text("Devices and drives", &fonts.title, D2D_RECT_F { left: lc.left + 36.0, top: fdr.top - 30.0, right: lc.left + 260.0, bottom: fdr.top - 8.0 }, with_alpha(t_hi, ha));
                    for (i, d) in drives.iter().enumerate() {
                        let br = d_rects[i]; let t = ((nav_el - 0.03 - i as f32 * 0.02) / NAV_ANIM_SECS).clamp(0.0, 1.0); let (b, a) = (ease_out_back(t), ease_out_cubic(t)); let s = 0.92 + 0.08 * b;
                        let (cx, cy, hw, hh, dy) = ((br.left + br.right) * 0.5, (br.top + br.bottom) * 0.5, (br.right - br.left) * 0.5 * s, (br.bottom - br.top) * 0.5 * s, (1.0 - b) * 12.0 * nav_dir);
                        let r = D2D_RECT_F { left: cx - hw, top: cy - hh + dy, right: cx + hw, bottom: cy + hh + dy };
                        let (sel, hov) = (active_tab.pc_selected == Some(PcSelection::Drive(i)), hover == HitZone::ThisPcDrive(i));
                        p.draw_rr(r, 10.0, with_alpha(if sel { rgba(acc.r, acc.g, acc.b, 0.20) } else if hov { sel_bg } else { rgba(1.0, 1.0, 1.0, 0.05) }, a), with_alpha(if sel { acc } else if hov { brd_hi } else { brd }, a));
                        p.text(IC_DRIVE, &fonts.icon_lg, D2D_RECT_F { left: r.left + 10.0, top: r.top + 10.0, right: r.left + 48.0, bottom: r.bottom - 10.0 }, with_alpha(t_mid, a));
                        p.text(&drive_display_label(&d.label, opts.show_drive_letters), &fonts.semi, D2D_RECT_F { left: r.left + 54.0, top: r.top + 8.0, right: r.right - 10.0, bottom: r.top + 29.0 }, with_alpha(t_hi, a));
                        let (bl, brx, by) = (r.left + 54.0, r.right - 14.0, r.top + 35.0);
                        p.fill_rr(D2D_RECT_F { left: bl, top: by, right: brx, bottom: by + 7.0 }, 3.5, with_alpha(rgba(1.0, 1.0, 1.0, 0.14), a));
                        let ratio = if d.total > 0 { ((d.total - d.free) as f32 / d.total as f32).clamp(0.0, 1.0) } else { 0.0 };
                        p.fill_rr(D2D_RECT_F { left: bl, top: by, right: bl + ((brx - bl) * ratio * b.clamp(0.0, 1.04)).min(brx - bl), bottom: by + 7.0 }, 3.5, with_alpha(if ratio > 0.9 { rgba(0.95, 0.30, 0.32, 0.98) } else { rgba(0.18, 0.56, 0.96, 1.0) }, a));
                        p.text(&format!("{} free of {}", format_size(d.free), format_size(d.total)), &fonts.small, D2D_RECT_F { left: bl, top: by + 9.0, right: brx, bottom: r.bottom - 4.0 }, with_alpha(t_dim, a));
                    }
                }
            } else {
                let dx = (lc.right - 315.0).max(lc.left + 240.0);
                let tx = (lc.right - 175.0).max(dx + 90.0);
                let sx = (lc.right - 90.0).max(tx + 56.0);
                let cb_off = if opts.item_checkboxes && matches!(vm, ViewMode::SmallIcons | ViewMode::List | ViewMode::Details | ViewMode::Tiles | ViewMode::Content) { 20.0 } else { 0.0 };
                if vm.has_header() {
                    let arr = if sort_asc { " ▲" } else { " ▼" };
                    let h0 = hover == HitZone::ColHeader(0);
                    let h1 = hover == HitZone::ColHeader(1);
                    let h2 = hover == HitZone::ColHeader(2);
                    let h3 = hover == HitZone::ColHeader(3);
                    if h0 { p.fill_rr(D2D_RECT_F { left: lc.left + 8.0, top: cb_mid + 3.0, right: dx - 4.0, bottom: cb_mid + HEADER_H - 2.0 }, 4.0, hov_bg); }
                    p.text(&if !active_tab.group_by_date && sort_by == SortBy::Name { format!("Name{arr}") } else { "Name".into() }, &fonts.small, D2D_RECT_F { left: lc.left + 44.0 + cb_off, top: cb_mid + 2.0, right: dx - 8.0, bottom: cb_mid + HEADER_H }, if h0 || (!active_tab.group_by_date && sort_by == SortBy::Name) { t_hi } else { t_dim });
                    if lc.right - lc.left > 520.0 {
                        if h1 { p.fill_rr(D2D_RECT_F { left: dx - 4.0, top: cb_mid + 3.0, right: tx - 4.0, bottom: cb_mid + HEADER_H - 2.0 }, 4.0, hov_bg); }
                        p.text(&if active_tab.group_by_date || sort_by == SortBy::Date { format!("Date modified{}", if active_tab.group_by_date { " ▼" } else { arr }) } else { "Date modified".into() }, &fonts.small, D2D_RECT_F { left: dx, top: cb_mid + 2.0, right: tx - 8.0, bottom: cb_mid + HEADER_H }, if h1 || active_tab.group_by_date || sort_by == SortBy::Date { t_hi } else { t_dim });
                    }
                    if h2 { p.fill_rr(D2D_RECT_F { left: tx - 4.0, top: cb_mid + 3.0, right: sx - 4.0, bottom: cb_mid + HEADER_H - 2.0 }, 4.0, hov_bg); }
                    p.text(&if !active_tab.group_by_date && sort_by == SortBy::Type { format!("Type{arr}") } else { "Type".into() }, &fonts.small, D2D_RECT_F { left: tx, top: cb_mid + 2.0, right: sx - 8.0, bottom: cb_mid + HEADER_H }, if h2 || (!active_tab.group_by_date && sort_by == SortBy::Type) { t_hi } else { t_dim });
                    if opts.show_sizes {
                        if h3 { p.fill_rr(D2D_RECT_F { left: sx - 4.0, top: cb_mid + 3.0, right: lc.right - 10.0, bottom: cb_mid + HEADER_H - 2.0 }, 4.0, hov_bg); }
                        p.text(&if !active_tab.group_by_date && sort_by == SortBy::Size { format!("Size{arr}") } else { "Size".into() }, &fonts.small, D2D_RECT_F { left: sx, top: cb_mid + 2.0, right: lc.right - 16.0, bottom: cb_mid + HEADER_H }, if h3 || (!active_tab.group_by_date && sort_by == SortBy::Size) { t_hi } else { t_dim });
                    }
                }
                let clip = D2D_RECT_F { left: lc.left + 2.0, top: lay.list_top, right: lc.right - 2.0, bottom: lc.bottom - 4.0 };
                unsafe { ctx.PushAxisAlignedClip(&clip, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE); }
                let (ba, aa) = (ease_out_back((nav_el / NAV_ANIM_SECS).clamp(0.0, 1.0)), ease_out_cubic((nav_el / NAV_ANIM_SECS).clamp(0.0, 1.0)));
                let sl_ = (1.0 - ba) * 12.0 * nav_dir;

                let grouped = if is_grouped { Some(compute_grouped_view(&lay, &active_tab.entries, &active_tab.filtered, active_tab.scroll)) } else { None };
                if let Some(gv) = &grouped {
                    for &(hy, hlbl) in &gv.headers {
                        if hy + GROUP_HDR_H >= clip.top && hy <= clip.bottom {
                            p.text(hlbl, &fonts.semi, D2D_RECT_F { left: lc.left + 16.0, top: hy, right: lc.left + 220.0, bottom: hy + GROUP_HDR_H }, with_alpha(acc, aa));
                            let line_x = lc.left + 24.0 + fonts.measure_width(&fonts.semi, hlbl);
                            if line_x < lc.right - 20.0 {
                                p.fill_rect(line_x, hy + GROUP_HDR_H * 0.5, lc.right - 18.0, hy + GROUP_HDR_H * 0.5 + 1.0, with_alpha(div, aa));
                            }
                        }
                    }
                }

                for fi in 0..active_tab.filtered.len() {
                    let br = grouped.as_ref().map(|g| g.rects[fi]).unwrap_or_else(|| lay.item_rect(fi, active_tab.scroll));
                    if lay.col_major { if br.right < clip.left - 10.0 { continue; } if br.left > clip.right + 10.0 { break; } } else { if br.bottom < clip.top - 10.0 { continue; } if br.top > clip.bottom + 10.0 { break; } }
                    let r = if lay.col_major { D2D_RECT_F { left: br.left + sl_, top: br.top, right: br.right + sl_, bottom: br.bottom } } else { D2D_RECT_F { left: br.left, top: br.top + sl_, right: br.right, bottom: br.bottom + sl_ } };
                    let e = &active_tab.entries[active_tab.filtered[fi]];
                    let (hov, sel, foc) = (hover == HitZone::FileRow(fi), active_tab.is_selected(fi), focus == FocusField::None && active_tab.focus_idx == Some(fi));
                    let ia = if is_cut_path(&cut, &e.full_path) { aa * 0.42 } else { aa };
                    if sel { p.draw_rr(r, 7.0, with_alpha(sel_bg, aa), with_alpha(if active_tab.focus_idx == Some(fi) { acc } else { brd_hi }, aa)); } else if foc { p.draw_rr(r, 7.0, rgba(0.0, 0.0, 0.0, 0.0), with_alpha(acc, aa * 0.72)); } else if hov { p.fill_rr(r, 7.0, with_alpha(hov_bg, aa)); }
                    let kind = if e.is_dir { "File folder".into() } else if e.ext.is_empty() { "File".into() } else { format!("{} File", e.ext) };
                    let disp = display_name_for(e, opts.hide_extensions);
                    let ren = rn_st.as_ref().map(|x| x.fidx) == Some(fi);
                    match vm {
                        ViewMode::ExtraLargeIcons => { draw_item_visual(hwnd, &p, raw, gpu, e, (r.left + r.right - 104.0) * 0.5, r.top + 14.0, 104.0, ia, true, opts); if !ren { let tr = D2D_RECT_F { left: r.left + 8.0, top: r.top + 128.0, right: r.right - 8.0, bottom: r.bottom - 6.0 }; p.text(&fonts.fit_name(&fonts.wrap_center, &disp, tr.right - tr.left, tr.bottom - tr.top), &fonts.wrap_center, tr, with_alpha(t_hi, ia)); } }
                        ViewMode::LargeIcons => { draw_item_visual(hwnd, &p, raw, gpu, e, (r.left + r.right - 100.0) * 0.5, r.top, 100.0, ia, true, opts); if !ren { let tr = D2D_RECT_F { left: r.left + 2.0, top: r.top + 96.0, right: r.right - 2.0, bottom: r.bottom - 3.0 }; let nm = fonts.fit_name(&fonts.wrap_center, &disp, tr.right - tr.left, tr.bottom - tr.top); p.text(&nm, &fonts.wrap_center, tr, with_alpha(t_hi, ia)); if opts.single_click_open && (opts.underline_always || hov) { let uw = fonts.measure_width(&fonts.wrap_center, &nm).min(tr.right - tr.left - 8.0); let ux = (tr.left + tr.right - uw) * 0.5; p.fill_rect(ux, tr.top + 15.0, ux + uw, tr.top + 16.0, with_alpha(t_hi, ia * 0.75)); } } }
                        ViewMode::MediumIcons => { draw_item_visual(hwnd, &p, raw, gpu, e, (r.left + r.right - 44.0) * 0.5, r.top + 8.0, 44.0, ia, true, opts); if !ren { let tr = D2D_RECT_F { left: r.left + 4.0, top: r.top + 58.0, right: r.right - 4.0, bottom: r.bottom - 3.0 }; p.text(&fonts.fit_name(&fonts.wrap_center, &disp, tr.right - tr.left, tr.bottom - tr.top), &fonts.wrap_center, tr, with_alpha(t_hi, ia)); } }
                        ViewMode::SmallIcons | ViewMode::List => { draw_item_visual(hwnd, &p, raw, gpu, e, r.left + 6.0 + cb_off, (r.top + r.bottom - 20.0) * 0.5, 20.0, ia, false, opts); if !ren { p.text(&disp, &fonts.body, D2D_RECT_F { left: r.left + 32.0 + cb_off, top: r.top, right: r.right - 6.0, bottom: r.bottom }, with_alpha(t_hi, ia)); } }
                        ViewMode::Details => { draw_item_visual(hwnd, &p, raw, gpu, e, r.left + 10.0 + cb_off, (r.top + r.bottom - 20.0) * 0.5, 20.0, ia, false, opts); if !ren { p.text(&disp, &fonts.body, D2D_RECT_F { left: r.left + 38.0 + cb_off, top: r.top, right: dx - 10.0, bottom: r.bottom }, with_alpha(t_hi, ia)); } if lc.right - lc.left > 520.0 { p.text(&e.modified_text, &fonts.small, D2D_RECT_F { left: dx, top: r.top, right: tx - 8.0, bottom: r.bottom }, with_alpha(t_dim, ia)); } p.text(&kind, &fonts.small, D2D_RECT_F { left: tx, top: r.top, right: sx - 8.0, bottom: r.bottom }, with_alpha(t_dim, ia)); if opts.show_sizes { p.text(&e.size_text, &fonts.small, D2D_RECT_F { left: sx, top: r.top, right: lc.right - 16.0, bottom: r.bottom }, with_alpha(t_dim, ia)); } }
                        ViewMode::Tiles => { draw_item_visual(hwnd, &p, raw, gpu, e, r.left + 10.0 + cb_off, (r.top + r.bottom - 44.0) * 0.5, 44.0, ia, true, opts); if !ren { p.text(&disp, &fonts.semi, D2D_RECT_F { left: r.left + 62.0 + cb_off, top: r.top + 8.0, right: r.right - 8.0, bottom: r.top + 27.0 }, with_alpha(t_hi, ia)); } p.text(&kind, &fonts.small, D2D_RECT_F { left: r.left + 62.0 + cb_off, top: r.top + 26.0, right: r.right - 8.0, bottom: r.top + 43.0 }, with_alpha(t_dim, ia)); if opts.show_sizes && !e.size_text.is_empty() { p.text(&e.size_text, &fonts.small, D2D_RECT_F { left: r.left + 62.0 + cb_off, top: r.top + 41.0, right: r.right - 8.0, bottom: r.bottom - 4.0 }, with_alpha(t_dim, ia)); } }
                        ViewMode::Content => { draw_item_visual(hwnd, &p, raw, gpu, e, r.left + 12.0 + cb_off, (r.top + r.bottom - 38.0) * 0.5, 38.0, ia, false, opts); if !ren { p.text(&disp, &fonts.semi, D2D_RECT_F { left: r.left + 60.0 + cb_off, top: r.top + 8.0, right: r.right - 220.0, bottom: r.top + 29.0 }, with_alpha(t_hi, ia)); } p.text(&format!("Type: {kind}"), &fonts.small, D2D_RECT_F { left: r.left + 60.0 + cb_off, top: r.top + 28.0, right: r.right - 220.0, bottom: r.bottom - 8.0 }, with_alpha(t_dim, ia)); p.text(&format!("Date modified: {}", e.modified_text), &fonts.small, D2D_RECT_F { left: r.right - 210.0, top: r.top + 8.0, right: r.right - 14.0, bottom: r.top + 29.0 }, with_alpha(t_dim, ia)); if opts.show_sizes && !e.size_text.is_empty() { p.text(&format!("Size: {}", e.size_text), &fonts.small, D2D_RECT_F { left: r.right - 210.0, top: r.top + 28.0, right: r.right - 14.0, bottom: r.bottom - 8.0 }, with_alpha(t_dim, ia)); } p.fill_rect(r.left + 12.0, r.bottom - 1.0, r.right - 12.0, r.bottom, with_alpha(div, aa)); }
                    }
                    if opts.item_checkboxes && (sel || hov) && !ren {
                        let cb = item_checkbox_rect(vm, r);
                        p.draw_rr(cb, 3.5, with_alpha(if sel { acc } else { rgba(0.06, 0.07, 0.09, 0.88) }, aa), with_alpha(if sel { acc } else { brd_hi }, aa));
                        if sel { p.text(IC_CHECK, &fonts.icon_win, cb, with_alpha(rgba(0.05, 0.06, 0.09, 1.0), aa)); }
                    }
                }
                if let Some(rn) = &rn_st {
                    let ir = grouped.as_ref().and_then(|g| g.rects.get(rn.fidx).copied()).unwrap_or_else(|| lay.item_rect(rn.fidx, active_tab.scroll));
                    let (box_r, lines, rh) = compute_rename_box(fonts, vm, ir, clip, rn);
                    p.draw_rr(box_r, 4.0, rgba(0.09, 0.10, 0.13, 0.98), with_alpha(acc, 0.88));
                    let slen = char_len(&rn.input);
                    if rn.replace_all && slen > 0 { for (li, (lt, sc)) in lines.iter().enumerate() { if *sc >= slen { break; } let lw = fonts.measure_width(&fonts.body, &lt[..char_to_byte(lt, char_len(lt).min(slen - *sc))]); let (lx, ly) = (rename_line_x(fonts, vm, box_r, lt), box_r.top + 3.0 + li as f32 * rh); p.fill_rr(D2D_RECT_F { left: lx - 1.0, top: ly, right: lx + lw + 1.0, bottom: ly + rh - 2.0 }, 2.0, rgba(0.0, 0.47, 0.84, 0.86)); } }
                    for (li, (lt, _)) in lines.iter().enumerate() { let (lx, ly) = (rename_line_x(fonts, vm, box_r, lt), box_r.top + 3.0 + li as f32 * rh); p.text(lt, &fonts.body, D2D_RECT_F { left: lx, top: ly, right: box_r.right - 2.0, bottom: ly + rh }, rgba(0.99, 0.99, 1.0, 1.0)); }
                    if !rn.replace_all && (rn.blink.elapsed().as_millis() % 1060) < 530 {
                        let ci = rn.caret.min(slen); let mut cl = 0usize;
                        for (li, (lt, sc)) in lines.iter().enumerate() { let ec = *sc + char_len(lt); if ci >= *sc && ci <= ec { cl = li; if ci < ec || li + 1 == lines.len() { break; } } }
                        let (ref lt, sc) = lines[cl]; let cx = (rename_line_x(fonts, vm, box_r, lt) + fonts.measure_width(&fonts.body, &lt[..char_to_byte(lt, ci.saturating_sub(sc).min(char_len(lt)))])).min(box_r.right - 5.0);
                        p.fill_rect(cx, box_r.top + 4.0 + cl as f32 * rh, cx + 1.5, box_r.top + 1.0 + (cl + 1) as f32 * rh, rgba(1.0, 1.0, 1.0, 0.98));
                    }
                }
                if active_tab.filtered.is_empty() { p.text(if active_tab.searching { "Searching…" } else if active_tab.search_input.text.is_empty() { "This folder is empty." } else { "No results found." }, &fonts.body, D2D_RECT_F { left: lc.left + 20.0, top: lay.list_top + 12.0, right: lc.right - 20.0, bottom: lay.list_top + 44.0 }, t_dim); }
                unsafe { ctx.PopAxisAlignedClip(); }

                if let Some((track, thumb, _)) = sb_rects {
                    let sb_hot = drag_list_sb || hover == HitZone::ListScrollbar;
                    p.fill_rr(track, 3.5, rgba(1.0, 1.0, 1.0, if sb_hot { 0.08 } else { 0.03 }));
                    p.fill_rr(thumb, 3.5, rgba(1.0, 1.0, 1.0, if drag_list_sb { 0.45 } else if sb_hot { 0.34 } else { 0.22 }));
                }
            }
            if let Some(pr) = pane_r {
                p.fill_rect(pr.left, pr.top, pr.left + 1.0, pr.bottom, div); p.fill_rect(pr.left + 1.0, pr.top, pr.right, pr.bottom, rgba(1.0, 1.0, 1.0, 0.02));
                p.text(if pane_mode == PaneMode::Preview { "Preview" } else { "Details" }, &fonts.semi, D2D_RECT_F { left: pr.left + 16.0, top: pr.top + 12.0, right: pr.right - 14.0, bottom: pr.top + 34.0 }, t_dim);
                let sc = active_tab.selected_count();
                if sc == 0 { p.text("No selection", &fonts.small, D2D_RECT_F { left: pr.left + 16.0, top: pr.top + 52.0, right: pr.right - 16.0, bottom: pr.top + 76.0 }, t_dim); }
                else if sc > 1 { p.text(&format!("{sc} items selected"), &fonts.title, D2D_RECT_F { left: pr.left + 16.0, top: pr.top + 52.0, right: pr.right - 16.0, bottom: pr.top + 78.0 }, t_hi); }
                else if let Some(e) = active_tab.selected_entry() {
                    let (px, pw, isz) = (pr.left + 16.0, pr.right - pr.left - 32.0, if pane_mode == PaneMode::Preview { 148.0 } else { 88.0 });
                    draw_item_visual(hwnd, &p, raw, gpu, e, px + (pw - isz) * 0.5, pr.top + 48.0, isz, 1.0, false, opts);
                    let ny = pr.top + 60.0 + isz;
                    p.text(&fonts.fit_name(&fonts.wrap_center, &e.name, pw, 44.0), &fonts.wrap_center, D2D_RECT_F { left: px, top: ny, right: px + pw, bottom: ny + 44.0 }, t_hi);
                    let mut ry = ny + 52.0; p.fill_rect(px, ry - 8.0, px + pw, ry - 7.0, div);
                    let kind = if e.is_dir { "File folder".into() } else if e.ext.is_empty() { "File".into() } else { format!("{} File", e.ext) };
                    for (l, v) in [("Type", kind), ("Size", if e.is_dir { String::new() } else { format!("{} ({} bytes)", format_size_precise(e.size_bytes), format_bytes_commas(e.size_bytes)) }), ("Modified", if pane_mode == PaneMode::Details { e.modified_text.clone() } else { String::new() }), ("Path", if pane_mode == PaneMode::Details { e.full_path.clone() } else { String::new() })] {
                        if v.is_empty() || ry > pr.bottom - 24.0 { continue; }
                        p.text(l, &fonts.small, D2D_RECT_F { left: px, top: ry, right: px + pw, bottom: ry + 18.0 }, t_dim);
                        p.text(&v, &fonts.small, D2D_RECT_F { left: px, top: ry + 16.0, right: px + pw, bottom: ry + 34.0 }, t_hi); ry += 40.0;
                    }
                }
            }
            unsafe { ctx.PopAxisAlignedClip(); }

            if opts.show_status_bar {
                let (stxt, scol) = if let Some((m, ts)) = &toast { if ts.elapsed().as_secs_f32() < 2.2 { (m.clone(), acc) } else { (format!("{} items", active_tab.entries.len()), t_dim) } }
                    else if theme.is_meglass() && shot { ("Capture paused  •  F12".into(), acc) }
                    else if active_tab.is_settings() { ("Settings  •  Appearance".into(), t_dim) }
                    else if active_tab.searching { (format!("Searching…  {} found", active_tab.filtered.len()), t_dim) }
                    else if active_tab.is_this_pc() && !active_tab.recursive_active { (format!("{} folders, {} drives", qfs.len(), drives.len()), t_dim) }
                    else if active_tab.recursive_active { (format!("{} items", active_tab.filtered.len()), t_dim) }
                    else if !active_tab.search_input.text.is_empty() { (format!("{} of {} items", active_tab.filtered.len(), active_tab.entries.len()), t_dim) }
                    else if active_tab.selected_count() > 0 { (format!("{} items   |   {} selected", active_tab.entries.len(), active_tab.selected_count()), t_dim) }
                    else { (format!("{} items", active_tab.entries.len()), t_dim) };
                p.text(&stxt, &fonts.small, D2D_RECT_F { left: SIDEBAR_W + 14.0, top: h - STATUS_H, right: w - 82.0, bottom: h }, scol);
                if !active_tab.is_settings() {
                    let (da, la) = (vm == ViewMode::Details, vm == ViewMode::LargeIcons);
                    if da || hover == HitZone::QuickViewDetails { p.draw_rr(qd_r, 5.0, if da { rgba(1.0, 1.0, 1.0, 0.14) } else { hov_bg }, if da { brd_hi } else { rgba(0.0, 0.0, 0.0, 0.0) }); }
                    if la || hover == HitZone::QuickViewLarge { p.draw_rr(ql_r, 5.0, if la { rgba(1.0, 1.0, 1.0, 0.14) } else { hov_bg }, if la { brd_hi } else { rgba(0.0, 0.0, 0.0, 0.0) }); }
                    p.text(IC_LIST, &fonts.icon_sm, qd_r, if da { t_hi } else { t_dim }); p.text(IC_DESKTOP, &fonts.icon_sm, ql_r, if la { t_hi } else { t_dim });
                }
            }
            if let Some(dr) = addr_dd {
                p.draw_rr(dr, 10.0, rgba(0.08, 0.085, 0.11, 0.96), brd_hi);
                for (i, rp) in recent.iter().enumerate() { let ir = D2D_RECT_F { left: dr.left + 6.0, top: dr.top + 5.0 + i as f32 * 32.0, right: dr.right - 6.0, bottom: dr.top + 35.0 + i as f32 * 32.0 }; if hover == HitZone::AddrRecent(i) { p.fill_rr(ir, 6.0, rgba(1.0, 1.0, 1.0, 0.12)); } p.text(rp, &fonts.body, D2D_RECT_F { left: ir.left + 10.0, top: ir.top, right: ir.right - 10.0, bottom: ir.bottom }, t_hi); }
            }
            if let Some((cnt, dx, dy)) = drag_files {
                let lbl = if ctrl_down { format!("Copy {cnt} item{}", if cnt == 1 { "" } else { "s" }) } else { format!("Move {cnt} item{}", if cnt == 1 { "" } else { "s" }) };
                let bw = fonts.measure_width(&fonts.small, &lbl) + 24.0;
                let pill = D2D_RECT_F { left: dx + 14.0, top: dy + 14.0, right: dx + 14.0 + bw, bottom: dy + 40.0 };
                p.draw_rr(pill, 8.0, rgba(0.08, 0.09, 0.12, 0.94), acc);
                p.text(&lbl, &fonts.center_small, pill, t_hi);
            }
            draw_context_menus(hwnd, &p, fonts, ctx_m.as_ref(), cl_ctx.as_ref(), h_ctx, h_sub, w, h, acc, brd_hi, menu_a, raw, gpu);
            if let Some(pd) = props_d.as_mut() { draw_props_dialog(hwnd, &p, fonts, pd, raw, gpu, h_prp, w, h, acc, brd, brd_hi, div, hov_bg, t_hi, t_mid, t_dim); }
            if let Some(od) = opt_d.as_ref() { draw_options_dialog(&p, fonts, od, h_opt, w, h, acc, brd, brd_hi, div, hov_bg, t_hi, t_mid, t_dim); }
            if let Some(cd) = cfm_d.as_ref() { draw_confirm_dialog(&p, fonts, cd, h_cfm, w, h, brd, brd_hi, div, t_hi, t_mid, t_dim); }
        };
        match &mut state.backend {
            RenderBackend::Classic(c) => if c.render(hwnd, draw_all) { state.thumb_gpu_cache.clear_all(); if let Some(pd) = &mut state.props_dialog { pd.donut_gpu = None; } },
            RenderBackend::MeGlass(mg) => mg.render(hwnd, glass, |ctx, _, _| draw_all(ctx)),
        }
    });
}

fn toggle_shot_mode(hwnd: HWND) {
    let u = APP.with(|c| c.borrow_mut().as_mut().and_then(|s| { if !s.theme.is_meglass() { return None; } s.shot_mode = !s.shot_mode; if let RenderBackend::MeGlass(mg) = &mut s.backend { mg.set_capture_enabled(!s.shot_mode); } Some((s.theme, s.shot_mode)) }));
    if let Some((t, sm)) = u { apply_window_chrome(hwnd, t, sm); repaint(hwnd); }
}

fn sync_search_results(is_done: bool) {
    let snap = SEARCH_BUF.lock().ok().and_then(|mut g| {
        let cg = SEARCH_GEN.load(Ordering::Relaxed);
        let (gid, ti, d, bd) = { let b = g.as_mut()?; if b.generation != cg { *g = None; return None; } (b.generation, b.tab_idx, std::mem::take(&mut b.entries), b.done) };
        if is_done || bd { *g = None; } Some((gid, ti, d, bd))
    });
    if let Some((g, ti, d, bd)) = snap {
        if SEARCH_GEN.load(Ordering::Relaxed) == g {
            APP.with(|c| if let Some(s) = c.borrow_mut().as_mut() {
                let fd: Vec<_> = d.into_iter().filter(|e| s.options.search_system_dirs || !is_protected_name(&e.name)).collect();
                if let Some(t) = s.tabs.get_mut(ti) { let ps = t.selected; let ol = t.entries.len(); t.entries.extend(fd); t.filtered.extend(ol..t.entries.len()); t.recursive_active = true; t.searching = !(is_done || bd); if ps.is_none() && !t.filtered.is_empty() { t.set_single(0); } }
            });
        }
    }
}

fn run_ctx_action(hwnd: HWND, action: CtxAction, tp: String, td: bool) {
    let (mut open_f, mut new_win, mut clip_t, mut clip_p, mut del_t, mut term_t, mut sc_dir) = (None, None, None, Vec::new(), Vec::new(), None, None);
    let (mut about, mut netl, mut optz, mut cln, mut fmt_d) = (false, false, false, None, None);

    APP.with(|c| {
        let mut guard = c.borrow_mut();
        let Some(s) = guard.as_mut() else { return };
        match action {
            CtxAction::Open => if td { s.navigate_active(hwnd, &tp, true, 1.0); } else { open_f = Some(tp); },
            CtxAction::OpenNewTab => s.add_tab_at(hwnd, &tp),
            CtxAction::OpenNewWindow => new_win = Some(tp),
            CtxAction::OpenTerminal => term_t = Some(tp),
            CtxAction::Cut | CtxAction::Copy => {
                let is_cut = action == CtxAction::Cut;
                let ps = s.tab().selected_paths();
                s.file_clip = Some((if ps.len() > 1 && tp != THIS_PC_PATH { ps } else { vec![tp] }, is_cut));
                s.show_toast(if is_cut { "Cut to clipboard" } else { "Copied to clipboard" });
            }
            CtxAction::CopyPath => { clip_t = Some(tp); s.show_toast("Path copied"); }
            CtxAction::CopyAsPath => { let ps = s.tab().selected_paths(); clip_p = if ps.len() > 1 && tp != THIS_PC_PATH { ps } else { vec![tp] }; s.show_toast("Copied as path"); }
            CtxAction::Delete => { let ps = s.tab().selected_paths(); if ps.len() > 1 && !s.tab().is_this_pc() { del_t = ps; } else if tp.len() > 3 { del_t = vec![tp]; } }
            CtxAction::Rename => if let Some(fi) = s.tab().active_idx() { s.begin_rename(fi); },
            CtxAction::Properties => { if tp == THIS_PC_PATH { about = true; } else if tp != SETTINGS_PATH { s.set_focus(FocusField::None); s.dragging_props = None; s.props_dialog = Some(build_props_dialog(hwnd, &tp)); } }
            CtxAction::AddNetworkLocation => netl = true,
            CtxAction::Cleanup => cln = Some(s.active_drive_letter().unwrap_or_else(|| "C:".into())),
            CtxAction::Optimize => optz = true,
            CtxAction::Format => fmt_d = s.active_drive_letter(),
            CtxAction::PinQuickAccess => {
                let pp = if td && tp != THIS_PC_PATH && tp != SETTINGS_PATH { tp } else { s.tab().current_path.clone() };
                if pp != THIS_PC_PATH && pp != SETTINGS_PATH && !s.quick_folders.iter().any(|q| q.path.eq_ignore_ascii_case(&pp)) && !s.pinned_extra.iter().any(|x| x.eq_ignore_ascii_case(&pp)) {
                    s.pinned_extra.push(pp); s.rebuild_sidebar(); s.show_toast("Pinned to Quick access");
                }
            }
            CtxAction::ToggleGroupByDate => {
                let g = !s.tab().group_by_date;
                s.tab_mut().group_by_date = g;
                let (sb, sa) = (s.sort_by, s.sort_asc);
                s.tab_mut().apply_sort(sb, sa);
                s.clamp_active_scroll();
                s.show_toast(if g { "Grouped by date" } else { "Grouping off" });
            }
            CtxAction::SelectAll => s.tab_mut().select_all(),
            CtxAction::SelectNone => s.tab_mut().select_none(),
            CtxAction::InvertSelection => s.tab_mut().invert_selection(),
            CtxAction::FolderOptions => { s.set_focus(FocusField::None); s.dragging_options = None; s.options_dialog = Some(OptionsDialog::new(s.options)); }
            CtxAction::Paste => if let Some((srcs, cut)) = s.file_clip.clone() {
                let pairs = paste_files_tracked(&s.tab().current_path.clone(), &srcs, cut);
                if !pairs.is_empty() { s.undo_stack.push(if cut { UndoOp::Move { pairs } } else { UndoOp::Copy { pairs } }); }
                if cut { s.file_clip = None; }
                let (sb, sa, o) = (s.sort_by, s.sort_asc, s.options); s.tab_mut().refresh(sb, sa, o); s.clamp_active_scroll();
            },
            CtxAction::NewFolder => s.create_folder_and_rename(),
            CtxAction::NewShortcut => sc_dir = Some(s.tab().current_path.clone()),
            CtxAction::NewShellItem(i) => if let Some(ni) = s.new_items.get(i).cloned() {
                if let Some(nm) = create_from_shell_new(&s.tab().current_path.clone(), &ni) {
                    let (sb, sa, o) = (s.sort_by, s.sort_asc, s.options); s.tab_mut().refresh(sb, sa, o);
                    if let Some(pos) = s.tab().filtered.iter().position(|&ei| s.tab().entries[ei].name == nm) { s.tab_mut().set_single(pos); s.begin_rename(pos); }
                }
            },
            CtxAction::Refresh => {
                s.drives = load_drives_opts(s.options.hide_empty_drives); s.sidebar_children.clear(); s.rebuild_sidebar(); s.release_folder_thumbs();
                let (sb, sa, o) = (s.sort_by, s.sort_asc, s.options); s.tab_mut().refresh(sb, sa, o); s.clamp_active_scroll(); s.trigger_nav_anim(1.0);
            }
            CtxAction::SetView(vm) => s.set_view_mode(vm),
            CtxAction::SetSort(sb) => { s.sort_by = sb; s.tab_mut().group_by_date = false; let sa = s.sort_asc; s.tab_mut().apply_sort(sb, sa); }
            CtxAction::ToggleSortAsc => { s.sort_asc = !s.sort_asc; s.tab_mut().group_by_date = false; let (sb, sa) = (s.sort_by, s.sort_asc); s.tab_mut().apply_sort(sb, sa); }
            CtxAction::ShellCmd(_) => {}
        }
    });

    if about { open_system_about(hwnd); } if netl { launch_add_network_location(); } if optz { launch_disk_optimize(); }
    if let Some(d) = cln { launch_disk_cleanup(&d); } if let Some(d) = fmt_d { launch_format_drive(hwnd, &d); }
    if let Some(p) = open_f { open_with_windows(hwnd, &p); } if let Some(d) = new_win { open_in_new_window(&d); }
    if let Some(p) = term_t { open_in_terminal(&p); } if let Some(t) = clip_t { copy_to_clipboard(hwnd, &t); }
    if !clip_p.is_empty() { copy_as_path(hwnd, &clip_p); } if let Some(d) = sc_dir { create_new_shortcut(&d); }
    if !del_t.is_empty() { send_to_recycle_bin_batch(hwnd, &del_t); APP.with(|c| if let Some(s) = c.borrow_mut().as_mut() { let (sb, sa, o) = (s.sort_by, s.sort_asc, s.options); s.tab_mut().refresh(sb, sa, o); s.clamp_active_scroll(); }); }
    update_window_title(hwnd); sync_caret_timer(hwnd); ensure_anim_timer(hwnd); repaint(hwnd);
}

fn trigger_auto_search(hwnd: HWND) {
    let job = APP.with(|c| c.borrow_mut().as_mut().and_then(|s| {
        if !s.options.search_recursive || s.tab().is_settings() { return None; }
        let q = s.tab().search_input.text.trim().to_string();
        if q.len() < 2 { return None; }
        let (idx, root) = (s.active_tab, s.tab().current_path.clone());
        s.release_folder_thumbs(); let t = s.tab_mut();
        t.entries.clear(); t.filtered.clear(); t.selected = None; t.focus_idx = None; t.anchor_idx = None; t.selected_multi.clear(); t.searching = true; t.recursive_active = true; t.scroll = 0.0;
        Some((idx, root, q))
    }));
    if let Some((i, r, q)) = job { spawn_parallel_search(hwnd, i, r, q); repaint(hwnd); }
}
fn commit_props_rename(s: &mut AppState) {
    let old = s.props_dialog.as_ref().map(|p| p.path.clone());
    if let Some(nm) = s.props_dialog.as_mut().and_then(|p| p.apply_changes()) {
        if let (Some(op), Some(np)) = (old, s.props_dialog.as_ref().map(|p| p.path.clone())) { s.undo_stack.push(UndoOp::Rename { old_path: op, new_path: np }); }
        let (sb, sa, o) = (s.sort_by, s.sort_asc, s.options); s.tab_mut().refresh(sb, sa, o);
        if let Some(pos) = s.tab().filtered.iter().position(|&ei| s.tab().entries[ei].name == nm) { s.tab_mut().set_single(pos); }
    }
}
fn handle_arrow_nav(s: &mut AppState, step: isize, ctrl: bool, shift: bool) {
    let cnt = s.tab().filtered.len(); if cnt == 0 { return; }
    let next = (s.tab().active_idx().unwrap_or(0) as isize + step).clamp(0, cnt as isize - 1) as usize;
    if shift { s.tab_mut().select_range_to(next); } else if ctrl { s.tab_mut().focus_idx = Some(next); } else { s.tab_mut().set_single(next); }
    s.ensure_visible(next);
}
fn handle_this_pc_arrow(s: &mut AppState, vk: VIRTUAL_KEY) {
    let (fn_cnt, dr_cnt) = (s.quick_folders.len(), s.drives.len());
    if fn_cnt == 0 && dr_cnt == 0 { return; }
    let (fc, dc) = s.this_pc_grid_cols();
    let cur = s.tab().pc_selected;
    let next = match vk {
        VK_HOME => if fn_cnt > 0 { Some(PcSelection::Folder(0)) } else { Some(PcSelection::Drive(0)) },
        VK_END => if dr_cnt > 0 { Some(PcSelection::Drive(dr_cnt - 1)) } else { Some(PcSelection::Folder(fn_cnt - 1)) },
        VK_RIGHT => match cur {
            None => if fn_cnt > 0 { Some(PcSelection::Folder(0)) } else { Some(PcSelection::Drive(0)) },
            Some(PcSelection::Folder(i)) => if i + 1 < fn_cnt { Some(PcSelection::Folder(i + 1)) } else if dr_cnt > 0 { Some(PcSelection::Drive(0)) } else { Some(PcSelection::Folder(i)) },
            Some(PcSelection::Drive(i)) => Some(PcSelection::Drive((i + 1).min(dr_cnt - 1))),
        },
        VK_LEFT => match cur {
            None => if fn_cnt > 0 { Some(PcSelection::Folder(0)) } else { Some(PcSelection::Drive(0)) },
            Some(PcSelection::Folder(i)) => Some(PcSelection::Folder(i.saturating_sub(1))),
            Some(PcSelection::Drive(i)) => if i > 0 { Some(PcSelection::Drive(i - 1)) } else if fn_cnt > 0 { Some(PcSelection::Folder(fn_cnt - 1)) } else { Some(PcSelection::Drive(0)) },
        },
        VK_DOWN => match cur {
            None => if fn_cnt > 0 { Some(PcSelection::Folder(0)) } else { Some(PcSelection::Drive(0)) },
            Some(PcSelection::Folder(i)) => if i + fc < fn_cnt { Some(PcSelection::Folder(i + fc)) } else if dr_cnt > 0 { Some(PcSelection::Drive((i % fc).min(dr_cnt - 1))) } else { Some(PcSelection::Folder(i)) },
            Some(PcSelection::Drive(i)) => Some(PcSelection::Drive((i + dc).min(dr_cnt - 1))),
        },
        VK_UP => match cur {
            None => if fn_cnt > 0 { Some(PcSelection::Folder(0)) } else { Some(PcSelection::Drive(0)) },
            Some(PcSelection::Folder(i)) => Some(PcSelection::Folder(i.saturating_sub(fc))),
            Some(PcSelection::Drive(i)) => if i >= dc { Some(PcSelection::Drive(i - dc)) } else if fn_cnt > 0 { let lr = ((fn_cnt - 1) / fc) * fc; Some(PcSelection::Folder((lr + (i % dc)).min(fn_cnt - 1))) } else { Some(PcSelection::Drive(i)) },
        },
        _ => cur,
    };
    s.tab_mut().pc_selected = next;
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_CREATE => {
            enable_file_drop(hwnd);
            let cfg = load_config(); let is_mg = cfg.active.is_meglass();
            let dir = env::args().nth(1).filter(|a| Path::new(a).is_dir());
            if let Ok(state) = init_app(hwnd, cfg, dir) {
                let (t, sm) = (state.theme, state.shot_mode);
                APP.with(|c| *c.borrow_mut() = Some(state));
                apply_window_chrome(hwnd, t, sm); update_window_title(hwnd);
            }
            unsafe { let _ = SetWindowPos(hwnd, None, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_FRAMECHANGED); }
            if is_mg { unsafe { let _ = SetTimer(Some(hwnd), TIMER_FRAME, 16, None); } } else { ensure_anim_timer(hwnd); }
            LRESULT(0)
        }
        WM_NCCALCSIZE => {
            if wparam.0 != 0 {
                unsafe { if IsZoomed(hwnd).as_bool() { let pr = &mut *(lparam.0 as *mut NCCALCSIZE_PARAMS); let pd = GetSystemMetrics(SM_CXFRAME) + GetSystemMetrics(SM_CXPADDEDBORDER); pr.rgrc[0].left += pd; pr.rgrc[0].top += pd; pr.rgrc[0].right -= pd; pr.rgrc[0].bottom -= pd; } }
                return LRESULT(0);
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_NCPAINT => LRESULT(0),
        WM_NCACTIVATE => if unsafe { !IsIconic(hwnd).as_bool() } { LRESULT(1) } else { unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) } },
        WM_NCHITTEST => {
            let mut pt = POINT { x: (lparam.0 & 0xFFFF) as i16 as i32, y: ((lparam.0 >> 16) & 0xFFFF) as i16 as i32 };
            let mut rc = RECT::default();
            unsafe { let _ = ScreenToClient(hwnd, &mut pt); let _ = GetClientRect(hwnd, &mut rc); }
            let (w, h) = (rc.right - rc.left, rc.bottom - rc.top);
            let (fs, end) = APP.with(|c| c.try_borrow().ok().and_then(|g| g.as_ref().map(|s| (s.is_fullscreen, s.tab_strip_end_x()))).unwrap_or((false, 280.0)));
            if !fs && unsafe { !IsZoomed(hwnd).as_bool() } {
                let (l, r, t, b) = (pt.x < 6, pt.x >= w - 6, pt.y < 6, pt.y >= h - 6);
                if t && l { return LRESULT(HTTOPLEFT as isize); } if t && r { return LRESULT(HTTOPRIGHT as isize); }
                if b && l { return LRESULT(HTBOTTOMLEFT as isize); } if b && r { return LRESULT(HTBOTTOMRIGHT as isize); }
                if l { return LRESULT(HTLEFT as isize); } if r { return LRESULT(HTRIGHT as isize); } if t { return LRESULT(HTTOP as isize); } if b { return LRESULT(HTBOTTOM as isize); }
            }
            if pt.y >= 0 && (pt.y as f32) < TAB_BAR_H && (pt.x as f32) > end && (pt.x as f32) < (w as f32 - WIN_CTRLS_W) { return LRESULT(HTCAPTION as isize); }
            LRESULT(HTCLIENT as isize)
        }
        WM_DROPFILES_MSG => {
            let paths = extract_hdrop_paths(wparam.0 as isize);
            if !paths.is_empty() {
                let mut pt = POINT::default();
                unsafe { let _ = GetCursorPos(&mut pt); let _ = ScreenToClient(hwnd, &mut pt); }
                let (ctrl, shift, _) = key_mods();
                APP.with(|c| if let Some(s) = c.borrow_mut().as_mut() {
                    if let Some(dest) = s.resolve_drop_dir(pt.x as f32, pt.y as f32) {
                        let is_cut = if ctrl { false } else if shift { true } else { same_drive(&paths[0], &dest) };
                        let pairs = paste_files_tracked(&dest, &paths, is_cut);
                        if !pairs.is_empty() {
                            s.undo_stack.push(if is_cut { UndoOp::Move { pairs } } else { UndoOp::Copy { pairs } });
                            let (sb, sa, o) = (s.sort_by, s.sort_asc, s.options);
                            s.tab_mut().refresh(sb, sa, o);
                            s.clamp_active_scroll();
                            s.show_toast(if is_cut { "Moved dropped items" } else { "Copied dropped items" });
                        }
                    }
                });
                repaint(hwnd);
            }
            LRESULT(0)
        }
        WM_DEVICECHANGE => {
            if wparam.0 == DBT_DEVICEARRIVAL || wparam.0 == DBT_DEVICEREMOVECOMPLETE {
                APP.with(|c| if let Ok(mut g) = c.try_borrow_mut() { if let Some(s) = g.as_mut() { s.drives = load_drives_opts(s.options.hide_empty_drives); s.sidebar_children.clear(); s.rebuild_sidebar(); } });
                repaint(hwnd);
            }
            LRESULT(0)
        }
        WM_MOVE => {
            APP.with(|c| if let Ok(mut g) = c.try_borrow_mut() { if let Some(s) = g.as_mut() {
                if !s.is_fullscreen && !s.is_maximized && unsafe { !IsIconic(hwnd).as_bool() } {
                    let mut rc = RECT::default();
                    if unsafe { GetWindowRect(hwnd, &mut rc).is_ok() } && rc.right - rc.left >= 400 && rc.bottom - rc.top >= 300 { s.normal_rect = [rc.left, rc.top, rc.right - rc.left, rc.bottom - rc.top]; }
                }
            }});
            LRESULT(0)
        }
        WM_SIZE => {
            if wparam.0 == SIZE_MINIMIZED as usize { APP.with(|c| if let Ok(mut g) = c.try_borrow_mut() { if let Some(s) = g.as_mut() { if let RenderBackend::MeGlass(mg) = &mut s.backend { mg.trim(); } } }); return LRESULT(0); }
            let (w, h) = ((lparam.0 & 0xFFFF) as u32, ((lparam.0 >> 16) & 0xFFFF) as u32);
            APP.with(|c| if let Ok(mut g) = c.try_borrow_mut() { if let Some(s) = g.as_mut() {
                if wparam.0 == SIZE_MAXIMIZED as usize { s.is_maximized = true; }
                else if wparam.0 == SIZE_RESTORED as usize {
                    s.is_maximized = false;
                    if !s.is_fullscreen { let mut rc = RECT::default(); if unsafe { GetWindowRect(hwnd, &mut rc).is_ok() } && rc.right - rc.left >= 400 && rc.bottom - rc.top >= 300 { s.normal_rect = [rc.left, rc.top, rc.right - rc.left, rc.bottom - rc.top]; } }
                }
                if w > 0 && h > 0 { s.width = w as f32; s.height = h as f32; s.clamp_active_scroll(); s.clamp_sidebar_scroll(); match &mut s.backend { RenderBackend::Classic(cl) => cl.resize(w, h), RenderBackend::MeGlass(mg) => mg.resize(w, h) } }
            }});
            if w > 0 && h > 0 { repaint(hwnd); }
            LRESULT(0)
        }
        WM_PROPS_READY => { if APP.with(|c| c.borrow_mut().as_mut().and_then(|s| s.props_dialog.as_mut()).map(|p| p.apply_ready_result()).unwrap_or(false)) { repaint(hwnd); } LRESULT(0) }
        WM_THUMB_READY => { let b = thumbs::drain_ready(); if !b.is_empty() { APP.with(|c| if let Some(s) = c.borrow_mut().as_mut() { for (k, v) in b { if !s.thumb_gpu_cache.contains_key(&k) { s.thumb_raw_cache.insert(k, v); } } }); repaint(hwnd); } LRESULT(0) }
        WM_REFRESH_VIEW => {
            APP.with(|c| if let Ok(mut g) = c.try_borrow_mut() { if let Some(s) = g.as_mut() {
                if !s.tab().searching && !s.tab().recursive_active && s.rename.is_none() {
                    let prev_scroll = s.tab().scroll;
                    let (sb, sa, o) = (s.sort_by, s.sort_asc, s.options);
                    s.tab_mut().refresh(sb, sa, o);
                    s.tab_mut().scroll = prev_scroll;
                    s.clamp_active_scroll();
                }
            }});
            repaint(hwnd); LRESULT(0)
        }
        WM_TIMER => {
            match wparam.0 {
                TIMER_FRAME => if unsafe { !IsIconic(hwnd).as_bool() } && APP.with(|c| c.try_borrow().ok().and_then(|g| g.as_ref().map(|s| s.theme.is_meglass() && !s.shot_mode)).unwrap_or(false)) { repaint(hwnd); },
                TIMER_ANIM => { let st = APP.with(|c| c.try_borrow().ok().and_then(|g| g.as_ref().map(|s| s.is_animating())).unwrap_or(false)); repaint(hwnd); if !st { unsafe { let _ = KillTimer(Some(hwnd), TIMER_ANIM); } } }
                TIMER_SEARCH => { unsafe { let _ = KillTimer(Some(hwnd), TIMER_SEARCH); } trigger_auto_search(hwnd); }
                TIMER_CARET => if APP.with(|c| c.try_borrow().ok().and_then(|g| g.as_ref().map(|s| s.has_active_caret())).unwrap_or(false)) { repaint(hwnd); } else { unsafe { let _ = KillTimer(Some(hwnd), TIMER_CARET); } },
                _ => {}
            }
            LRESULT(0)
        }
        WM_SEARCH_UPDATE => { sync_search_results(false); repaint(hwnd); LRESULT(0) }
        WM_SEARCH_DONE => { sync_search_results(true); repaint(hwnd); LRESULT(0) }
        WM_ERASEBKGND => LRESULT(1),
        WM_MOUSEMOVE => {
            let (x, y) = ((lparam.0 & 0xFFFF) as i16 as f32, ((lparam.0 >> 16) & 0xFFFF) as i16 as f32);
            let (mut need, mut lazy_sub, mut ole_drag) = (false, None, None);
            APP.with(|c| if let Some(s) = c.borrow_mut().as_mut() {
                if let Some((ox, oy)) = s.dragging_confirm { if let Some(d) = &mut s.confirm_dialog { d.pos = Some((x - ox, y - oy)); need = true; } }
                else if let Some((ox, oy)) = s.dragging_options { if let Some(d) = &mut s.options_dialog { d.pos = Some((x - ox, y - oy)); need = true; } }
                else if let Some((ox, oy)) = s.dragging_props { if let Some(d) = &mut s.props_dialog { d.pos = Some((x - ox, y - oy)); need = true; } }
                else if s.dragging_list_scroll { s.scroll_from_scrollbar_pos(x, y); need = true; }
                else if let Some(i) = s.dragging_slider { s.update_slider(i, x); need = true; }
                else if let Some((sx, sy, ref paths)) = s.drag_candidate {
                    if (x - sx).hypot(y - sy) > 6.0 {
                        s.dragging_files = Some((paths.clone(), x, y));
                        s.drag_candidate = None;
                        need = true;
                    }
                } else if let Some((ref paths, _, _)) = s.dragging_files {
                    if x < 0.0 || y < 0.0 || x > s.width || y > s.height {
                        ole_drag = Some(paths.clone());
                        s.dragging_files = None;
                        need = true;
                    } else {
                        s.dragging_files = Some((paths.clone(), x, y));
                        s.hover = s.hit_test(x, y);
                        need = true;
                    }
                } else {
                    let hit = s.hit_test(x, y);
                    if let Some(cm) = &mut s.ctx_menu {
                        if let HitZone::CtxItem(i) = hit {
                            if matches!(cm.items.get(i), Some(CtxEntry::Submenu { .. })) {
                                if cm.open_sub != Some(i) { lazy_sub = s.ctx_menu.take().map(|m| (m, i)); }
                            } else if cm.open_sub.is_some() { cm.open_sub = None; need = true; }
                        }
                    }
                    if s.options.single_click_open && !s.tab().is_settings() && s.confirm_dialog.is_none() && s.ctx_menu.is_none() && s.props_dialog.is_none() && s.options_dialog.is_none() && s.rename.is_none() && lazy_sub.is_none() {
                        if let HitZone::FileRow(fi) = hit { if s.tab().selected != Some(fi) { s.tab_mut().set_single(fi); need = true; } }
                    }
                    if hit != s.hover { s.hover = hit; need = true; }
                }
            });
            if let Some(paths) = ole_drag {
                unsafe { let _ = ReleaseCapture(); }
                let _ = start_ole_drag(hwnd, &paths);
                APP.with(|c| if let Some(s) = c.borrow_mut().as_mut() { let (sb, sa, o) = (s.sort_by, s.sort_asc, s.options); s.tab_mut().refresh(sb, sa, o); s.clamp_active_scroll(); });
                repaint(hwnd);
                return LRESULT(0);
            }
            if let Some((mut cm, i)) = lazy_sub {
                cm.ensure_submenu_loaded(i); cm.open_sub = Some(i); cm.sub_open_time = Instant::now();
                APP.with(|c| if let Some(s) = c.borrow_mut().as_mut() { if s.ctx_menu.is_none() { s.ctx_menu = Some(cm); } });
                need = true;
            }
            if need { ensure_anim_timer(hwnd); repaint(hwnd); } LRESULT(0)
        }
        WM_LBUTTONUP => {
            let (x, y) = ((lparam.0 & 0xFFFF) as i16 as f32, ((lparam.0 >> 16) & 0xFFFF) as i16 as f32);
            let (ctrl, _, _) = key_mods();
            let rel = APP.with(|c| c.borrow_mut().as_mut().map(|s| {
                s.drag_candidate = None;
                let mut r = s.dragging_confirm.take().is_some() | s.dragging_options.take().is_some() | s.dragging_props.take().is_some() | s.dragging_list_scroll;
                s.dragging_list_scroll = false;
                if let Some((paths, _, _)) = s.dragging_files.take() {
                    r = true;
                    if let Some(dest) = s.resolve_drop_dir(x, y) {
                        let is_cut = !ctrl;
                        if !paths.iter().any(|p| p.eq_ignore_ascii_case(&dest)) {
                            let pairs = paste_files_tracked(&dest, &paths, is_cut);
                            if !pairs.is_empty() {
                                s.undo_stack.push(if is_cut { UndoOp::Move { pairs } } else { UndoOp::Copy { pairs } });
                                let (sb, sa, o) = (s.sort_by, s.sort_asc, s.options);
                                s.tab_mut().refresh(sb, sa, o);
                                s.clamp_active_scroll();
                                s.show_toast(if is_cut { "Moved items" } else { "Copied items" });
                            }
                        }
                    }
                }
                if s.dragging_slider.take().is_some() { s.persist_config(); return true; }
                r
            }).unwrap_or(false));
            if rel { unsafe { let _ = ReleaseCapture(); } repaint(hwnd); }
            LRESULT(0)
        }
        WM_XBUTTONDOWN => {
            let btn = (wparam.0 >> 16) as u16;
            APP.with(|c| if let Some(s) = c.borrow_mut().as_mut() {
                if s.confirm_dialog.is_some() || s.props_dialog.is_some() || s.options_dialog.is_some() { return; }
                s.close_ctx_menu(); let (sb, sa, o) = (s.sort_by, s.sort_asc, s.options);
                let d = if btn == XBUTTON1_VAL { s.tab_mut().go_back(sb, sa, o).then_some(-1.0) } else if btn == XBUTTON2_VAL { s.tab_mut().go_forward(sb, sa, o).then_some(1.0) } else { None };
                if let Some(dir) = d { s.release_folder_thumbs(); s.sync_watcher(hwnd); s.trigger_nav_anim(dir); }
            });
            update_window_title(hwnd); ensure_anim_timer(hwnd); repaint(hwnd); LRESULT(1)
        }
        WM_XBUTTONUP => LRESULT(1),
        WM_RBUTTONDOWN => {
            let (x, y) = ((lparam.0 & 0xFFFF) as i16 as f32, ((lparam.0 >> 16) & 0xFFFF) as i16 as f32);
            let req = APP.with(|c| c.borrow_mut().as_mut().and_then(|s| {
                if s.confirm_dialog.is_some() || s.props_dialog.is_some() || s.options_dialog.is_some() || s.tab().is_settings() { return None; }
                s.set_focus(FocusField::None);
                match s.hit_test_base(x, y) {
                    HitZone::FileRow(i) => {
                        if s.rename.is_some() { let _ = s.commit_rename(); }
                        if !s.tab().is_selected(i) { s.tab_mut().set_single(i); }
                        let &ei = s.tab().filtered.get(i)?;
                        let is_dir = s.tab().entries[ei].is_dir;
                        let ps = s.tab().selected_paths();
                        let list = if ps.is_empty() { vec![s.tab().entries[ei].full_path.clone()] } else { ps };
                        Some(CtxOpenReq { x, y, paths: list, is_dir, empty: false })
                    }
                    HitZone::ThisPcFolder(i) => { s.tab_mut().pc_selected = Some(PcSelection::Folder(i)); s.quick_folders.get(i).map(|f| CtxOpenReq { x, y, paths: vec![f.path.clone()], is_dir: true, empty: false }) }
                    HitZone::ThisPcDrive(i) => { s.tab_mut().pc_selected = Some(PcSelection::Drive(i)); s.drives.get(i).map(|d| CtxOpenReq { x, y, paths: vec![d.path.clone()], is_dir: true, empty: false }) }
                    _ => if in_rect(s.list_card_rect(), x, y) { Some(CtxOpenReq { x, y, paths: vec![s.tab().current_path.clone()], is_dir: true, empty: true }) } else { s.close_ctx_menu(); None },
                }
            }));
            if let Some(r) = req { open_ctx_menu_safe(hwnd, r); }
            sync_caret_timer(hwnd); ensure_anim_timer(hwnd); repaint(hwnd); LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let (x, y) = ((lparam.0 & 0xFFFF) as i16 as f32, ((lparam.0 >> 16) & 0xFFFF) as i16 as f32);
            let (ctrl, shift, _) = key_mods();
            let (mut nc, mut rel, mut tsh, mut cap, mut wa, mut pctx, mut pshell, mut lazy_sub, mut scf) = (None, false, false, false, None, None, None, None, None);
            let (mut owp, mut cln, mut chk, mut optz, mut do_net, mut del_paths) = (None, None, None, false, false, Vec::new());
            APP.with(|c| {
                let mut guard = c.borrow_mut();
                let Some(s) = guard.as_mut() else { return };
                if let Some(rs) = s.rename.clone() {
                    let (br, ls, rh) = compute_rename_box(&s.fonts, s.view_mode, s.active_item_rect(rs.fidx), s.list_clip_rect(), &rs);
                    if in_rect(br, x, y) {
                        let li = (((y - br.top - 3.0) / rh).floor() as isize).clamp(0, ls.len().saturating_sub(1) as isize) as usize;
                        let (ref lt, sc) = ls[li]; let lc = caret_index_from_x(&s.fonts, &s.fonts.body, lt, x - rename_line_x(&s.fonts, s.view_mode, br, lt));
                        if let Some(rn) = &mut s.rename { rn.caret = (sc + lc).min(char_len(&rn.input)); rn.replace_all = false; rn.blink = Instant::now(); }
                        return;
                    } else { let _ = s.commit_rename(); }
                }
                if s.confirm_dialog.is_some() {
                    let (h, l) = { let d = s.confirm_dialog.as_ref().unwrap(); (d.hit_test(s.width, s.height, x, y), d.layout(s.width, s.height)) };
                    match h { ConfirmHit::Close | ConfirmHit::No => s.close_confirm_dialog(), ConfirmHit::Yes => s.execute_permanent_delete(), ConfirmHit::TitleBar => { s.dragging_confirm = Some((x - l.win.left, y - l.win.top)); cap = true; } ConfirmHit::None => if !in_rect(l.win, x, y) { s.close_confirm_dialog(); } }
                    return;
                }
                if s.options_dialog.is_some() {
                    let (h, l) = { let d = s.options_dialog.as_ref().unwrap(); (d.hit_test(s.width, s.height, x, y), d.layout(s.width, s.height)) };
                    match s.options_dialog.as_mut().unwrap().handle_hit(h) {
                        OptionsAction::Close => s.close_options_dialog(), OptionsAction::OkApply => { s.apply_options_dialog(); s.close_options_dialog(); } OptionsAction::Apply => s.apply_options_dialog(),
                        OptionsAction::ClearHistory => { s.recent_paths.clear(); s.show_toast("History cleared"); }
                        OptionsAction::ApplyToFolders => { s.persist_config(); for t in &mut s.tabs { t.scroll = 0.0; } s.show_toast("Applied view to folders"); }
                        OptionsAction::ResetFolders => { s.view_mode = ViewMode::Details; s.sort_by = SortBy::Name; s.sort_asc = true; s.release_folder_thumbs(); let (sb, sa) = (s.sort_by, s.sort_asc); for t in &mut s.tabs { t.apply_sort(sb, sa); t.scroll = 0.0; } s.persist_config(); s.show_toast("Folder views reset"); }
                        OptionsAction::StartDrag => { s.dragging_options = Some((x - l.win.left, y - l.win.top)); cap = true; }
                        OptionsAction::None => if matches!(h, OptionsHit::None) && !in_rect(l.win, x, y) && !s.options_dialog.as_ref().map(|o| o.is_dirty()).unwrap_or(false) { s.close_options_dialog(); },
                    }
                    return;
                }
                if s.props_dialog.is_some() {
                    let (h, l) = { let d = s.props_dialog.as_ref().unwrap(); (d.hit_test(s.width, s.height, x, y), d.layout(s.width, s.height)) };
                    match h {
                        PropsHit::Close | PropsHit::Cancel => s.close_props_dialog(), PropsHit::Ok => { commit_props_rename(s); s.close_props_dialog(); } PropsHit::Apply => commit_props_rename(s),
                        PropsHit::Tab(i) => if let Some(&(tid, _, _)) = l.tabs.get(i) { if let Some(d) = &mut s.props_dialog { d.tab = tid; d.name_input.blur(); } },
                        PropsHit::NameBox => if let Some(d) = &mut s.props_dialog { if !d.is_drive { d.name_input.focus_at_x(&s.fonts, &s.fonts.small, x - (l.name_box.left + 8.0)); } },
                        PropsHit::ChangeOpenWith => if let Some(d) = &s.props_dialog { owp = Some(d.path.clone()); },
                        PropsHit::ToggleRO => if let Some(d) = &mut s.props_dialog { d.pending_attrs ^= FILE_ATTRIBUTE_READONLY.0; },
                        PropsHit::ToggleHidden => if let Some(d) = &mut s.props_dialog { d.pending_attrs ^= FILE_ATTRIBUTE_HIDDEN.0; },
                        PropsHit::ToggleArchive => if let Some(d) = &mut s.props_dialog { d.pending_attrs ^= FILE_ATTRIBUTE_ARCHIVE.0; },
                        PropsHit::DiskCleanup => if let Some(d) = &s.props_dialog { cln = Some(d.drive_letter.clone()); },
                        PropsHit::CheckDrive => if let Some(d) = &s.props_dialog { chk = Some(d.drive_letter.clone()); },
                        PropsHit::OptimizeDrive => optz = true,
                        PropsHit::TitleBar => { if let Some(d) = &mut s.props_dialog { d.name_input.blur(); } s.dragging_props = Some((x - l.win.left, y - l.win.top)); cap = true; }
                        PropsHit::None => { if let Some(d) = &mut s.props_dialog { d.name_input.blur(); } if !in_rect(l.win, x, y) && !s.props_dialog.as_ref().map(|p| p.is_dirty()).unwrap_or(false) { s.close_props_dialog(); } }
                    }
                    return;
                }
                match s.hit_test(x, y) {
                    HitZone::WinMin => wa = Some(WinAction::Minimize), HitZone::WinMax => wa = Some(WinAction::MaxToggle), HitZone::WinClose => wa = Some(WinAction::Close),
                    HitZone::CtxItem(i) => if let Some(cm) = &s.ctx_menu {
                        match cm.items.get(i).cloned() {
                            Some(CtxEntry::Item { action: CtxAction::ShellCmd(cid), enabled: true, .. }) => { if let Some(taken) = s.ctx_menu.take() { pshell = Some((taken, cid)); } }
                            Some(CtxEntry::Item { action, enabled: true, .. }) => { let (tp, td) = (cm.target_path.clone(), cm.target_is_dir); s.close_ctx_menu(); pctx = Some((action, tp, td)); }
                            Some(CtxEntry::Submenu { .. }) => { lazy_sub = s.ctx_menu.take().map(|m| (m, i)); }
                            _ => {}
                        }
                    },
                    HitZone::SubItem(si) => {
                        let picked = s.ctx_menu.as_ref().and_then(|cm| {
                            let CtxEntry::Submenu { items, .. } = cm.items.get(cm.open_sub?)? else { return None };
                            let CtxEntry::Item { action, enabled: true, .. } = items.get(si)? else { return None };
                            Some((*action, cm.target_path.clone(), cm.target_is_dir))
                        });
                        if let Some((CtxAction::ShellCmd(cid), _, _)) = picked { if let Some(taken) = s.ctx_menu.take() { pshell = Some((taken, cid)); } }
                        else if let Some(p) = picked { s.close_ctx_menu(); pctx = Some(p); }
                    }
                    HitZone::BtnShot => tsh = true,
                    HitZone::QuickViewDetails => if !s.tab().is_settings() { s.set_view_mode(ViewMode::Details); },
                    HitZone::QuickViewLarge => if !s.tab().is_settings() { s.set_view_mode(ViewMode::LargeIcons); },
                    HitZone::SidebarSettings => { s.close_ctx_menu(); s.set_focus(FocusField::None); if !s.tab().is_settings() { s.navigate_active(hwnd, SETTINGS_PATH, true, 1.0); } }
                    HitZone::OpenFolderOptions => { s.close_ctx_menu(); s.set_focus(FocusField::None); s.dragging_options = None; s.options_dialog = Some(OptionsDialog::new(s.options)); }
                    HitZone::ThemePreset(i) => { let ch = ALL_THEMES[i]; if ch != s.theme { let sw = ch.is_meglass() != s.theme.is_meglass(); s.theme = ch; s.persist_config(); if sw { rel = true; } else { nc = Some((ch, s.shot_mode)); } } }
                    HitZone::PanelSlider(i) => { s.dragging_slider = Some(i); s.update_slider(i, x); cap = true; }
                    HitZone::AddrRecent(i) => if let Some(p) = s.recent_paths.get(i).cloned() { s.navigate_active(hwnd, &p, true, 1.0); s.set_focus(FocusField::None); },
                    HitZone::AddrClear => { s.addr_input.clear(); s.set_focus(FocusField::Address); s.addr_input.focused = true; }
                    other => {
                        s.close_ctx_menu();
                        match other {
                            HitZone::Tab(i) => s.switch_tab(hwnd, i), HitZone::TabClose(i) => s.close_tab(hwnd, i), HitZone::TabAdd => s.add_tab_at(hwnd, THIS_PC_PATH),
                            HitZone::CmdNew => { s.open_new_dropdown(); s.request_new_icons(hwnd); }
                            HitZone::CmdBtn(i) if s.cmd_btn_enabled(i) => match i {
                                0 | 1 => { let ps = s.tab().selected_paths(); if !ps.is_empty() { s.file_clip = Some((ps, i == 0)); s.show_toast(if i == 0 { "Cut to clipboard" } else { "Copied to clipboard" }); } }
                                2 => pctx = Some((CtxAction::Paste, s.tab().current_path.clone(), true)),
                                3 => if let Some(fi) = s.tab().active_idx() { s.begin_rename(fi); },
                                4 => { let ps = s.tab().selected_paths(); let t = if !ps.is_empty() { ps.join("\n") } else { match s.tab().pc_selected { Some(PcSelection::Folder(fi)) => s.quick_folders.get(fi).map(|f| f.path.clone()).unwrap_or_default(), Some(PcSelection::Drive(di)) => s.drives.get(di).map(|d| d.path.clone()).unwrap_or_default(), None => String::new() } }; if !t.is_empty() { copy_to_clipboard(hwnd, &t); s.show_toast("Path copied for sharing"); } }
                                5 => { del_paths = s.tab().selected_paths(); }
                                6 => s.open_cmd_dropdown(6, build_sort_entries(s.sort_by, s.sort_asc)),
                                7 => s.open_cmd_dropdown(7, build_view_entries(s.view_mode)),
                                8 => { let dl = s.active_drive_letter(); let cf = dl.as_deref().map(|d| !d.eq_ignore_ascii_case("C:")).unwrap_or(false); let cur = s.tab().current_path.clone(); let cp = cur != THIS_PC_PATH && cur != SETTINGS_PATH && !s.pinned_extra.iter().any(|x| x.eq_ignore_ascii_case(&cur)); s.open_cmd_dropdown(8, build_more_entries(dl.is_some(), cf, cp, !s.tab().filtered.is_empty())); }
                                _ => {}
                            },
                            HitZone::BtnBack => { s.set_focus(FocusField::None); let (sb, sa, o) = (s.sort_by, s.sort_asc, s.options); if s.tab_mut().go_back(sb, sa, o) { s.release_folder_thumbs(); s.sync_watcher(hwnd); s.trigger_nav_anim(-1.0); } }
                            HitZone::BtnForward => { s.set_focus(FocusField::None); let (sb, sa, o) = (s.sort_by, s.sort_asc, s.options); if s.tab_mut().go_forward(sb, sa, o) { s.release_folder_thumbs(); s.sync_watcher(hwnd); s.trigger_nav_anim(1.0); } }
                            HitZone::BtnUp => { s.set_focus(FocusField::None); let (sb, sa, o) = (s.sort_by, s.sort_asc, s.options); if s.tab_mut().go_up(sb, sa, o) { s.release_folder_thumbs(); s.sync_watcher(hwnd); s.trigger_nav_anim(-1.0); } }
                            HitZone::BtnRefresh => if !s.tab().is_settings() { s.drives = load_drives_opts(s.options.hide_empty_drives); s.sidebar_children.clear(); s.rebuild_sidebar(); s.release_folder_thumbs(); let (sb, sa, o) = (s.sort_by, s.sort_asc, s.options); s.tab_mut().refresh(sb, sa, o); s.clamp_active_scroll(); s.trigger_nav_anim(1.0); },
                            HitZone::Breadcrumb(i) => if let Some(cr) = s.build_breadcrumbs().get(i) { let tg = cr.path.clone(); s.set_focus(FocusField::None); s.navigate_active(hwnd, &tg, true, -1.0); },
                            HitZone::AddressBarEmpty => { let ar = s.addr_rect(); if s.focus != FocusField::Address { s.focus_address_bar(); } else { s.addr_input.focus_at_x(&s.fonts, &s.fonts.body, x - ar.left - 14.0); } }
                            HitZone::SearchBox => if let Some(sr) = s.search_rect() { if !s.tab().is_settings() { s.set_focus(FocusField::Search); let ai = s.active_tab; s.tabs[ai].search_input.focus_at_x(&s.fonts, &s.fonts.small, x - sr.left - 32.0); } },
                            HitZone::SearchClear => { SEARCH_GEN.fetch_add(1, Ordering::Relaxed); unsafe { let _ = KillTimer(Some(hwnd), TIMER_SEARCH); } s.release_folder_thumbs(); let (p, sb, sa, o) = (s.tab().current_path.clone(), s.sort_by, s.sort_asc, s.options); let t = s.tab_mut(); t.search_input.clear(); t.entries = if p == THIS_PC_PATH || p == SETTINGS_PATH { Vec::new() } else { let mut e = read_entries_opts(&p, o); sort_entries(&mut e, sb, sa); e }; t.rebuild_local_filter(); s.set_focus(FocusField::Search); }
                            HitZone::SidebarChevron(i) => { s.set_focus(FocusField::None); s.toggle_sidebar_expand(i); }
                            HitZone::SidebarRow(i) => if let Some(SidebarItem::Row { path, .. }) = s.sidebar_items.get(i).cloned() {
                                s.set_focus(FocusField::None);
                                if path == NETWORK_PATH { do_net = true; } else { s.navigate_active(hwnd, &path, true, 1.0); }
                            },
                            HitZone::ColHeader(col) => {
                                let target = match col { 0 => SortBy::Name, 1 => SortBy::Date, 2 => SortBy::Type, _ => SortBy::Size };
                                s.tab_mut().group_by_date = false;
                                if s.sort_by == target { s.sort_asc = !s.sort_asc; } else { s.sort_by = target; s.sort_asc = true; }
                                let (sb, sa) = (s.sort_by, s.sort_asc);
                                s.tab_mut().apply_sort(sb, sa);
                            }
                            HitZone::ListScrollbar => { s.dragging_list_scroll = true; s.scroll_from_scrollbar_pos(x, y); cap = true; }
                            HitZone::ThisPcFolder(i) => { s.set_focus(FocusField::None); s.tab_mut().pc_selected = Some(PcSelection::Folder(i)); if s.options.single_click_open { if let Some(f) = s.quick_folders.get(i) { let p = f.path.clone(); if s.options.same_window { s.navigate_active(hwnd, &p, true, 1.0); } else { s.add_tab_at(hwnd, &p); } } } }
                            HitZone::ThisPcDrive(i) => { s.set_focus(FocusField::None); s.tab_mut().pc_selected = Some(PcSelection::Drive(i)); if s.options.single_click_open { if let Some(d) = s.drives.get(i) { let p = d.path.clone(); if s.options.same_window { s.navigate_active(hwnd, &p, true, 1.0); } else { s.add_tab_at(hwnd, &p); } } } }
                            HitZone::FileRow(i) => {
                                s.set_focus(FocusField::None);
                                let hit_cb = s.options.item_checkboxes && in_rect(item_checkbox_rect(s.view_mode, s.active_item_rect(i)), x, y);
                                if hit_cb { s.tab_mut().toggle_selection(i); }
                                else if shift { s.tab_mut().select_range_to(i); } else if ctrl { s.tab_mut().toggle_selection(i); }
                                else if s.options.single_click_open { s.tab_mut().set_single(i); if let Some(e) = s.tab().selected_entry() { let tg = e.full_path.clone(); if e.is_dir { if s.options.same_window { s.navigate_active(hwnd, &tg, true, 1.0); } else { s.add_tab_at(hwnd, &tg); } } else { scf = Some(tg); } } }
                                else {
                                    let now = Instant::now(); let alr = s.tab().selected == Some(i) && s.tab().selected_count() == 1; let rec = s.last_click.map(|(li, t)| li == i && now.duration_since(t) < Duration::from_millis(900)).unwrap_or(false);
                                    if !s.tab().is_selected(i) { s.tab_mut().set_single(i); }
                                    if alr && rec && s.rename_hit_name(i, x, y) { s.begin_rename(i); }
                                    else {
                                        s.last_click = Some((i, now));
                                        let paths = s.tab().selected_paths();
                                        if !paths.is_empty() { s.drag_candidate = Some((x, y, paths)); cap = true; }
                                    }
                                }
                            }
                            HitZone::ListEmpty | HitZone::None => { s.set_focus(FocusField::None); if !ctrl && !shift { s.tab_mut().select_none(); s.tab_mut().pc_selected = None; } }
                            _ => {}
                        }
                    }
                }
            });
            if !del_paths.is_empty() {
                send_to_recycle_bin_batch(hwnd, &del_paths);
                APP.with(|c| if let Some(s) = c.borrow_mut().as_mut() { let (sb, sa, o) = (s.sort_by, s.sort_asc, s.options); s.tab_mut().refresh(sb, sa, o); s.clamp_active_scroll(); });
            }
            if let Some((mut cm, i)) = lazy_sub {
                cm.ensure_submenu_loaded(i); cm.open_sub = Some(i); cm.sub_open_time = Instant::now();
                APP.with(|c| if let Some(s) = c.borrow_mut().as_mut() { s.ctx_menu = Some(cm); });
                ensure_anim_timer(hwnd); repaint(hwnd); return LRESULT(0);
            }
            if let Some((cm, cid)) = pshell {
                let _ = cm.invoke_shell_cmd(hwnd, cid);
                APP.with(|c| if let Some(s) = c.borrow_mut().as_mut() { s.closing_ctx = Some(cm.into_closing()); });
                ensure_anim_timer(hwnd); repaint(hwnd); return LRESULT(0);
            }
            if do_net { launch_add_network_location(); }
            if let Some(p) = scf { open_with_windows(hwnd, &p); } if let Some(p) = owp { let _ = Command::new("rundll32.exe").args(["shell32.dll,OpenAs_RunDLL", &p]).spawn(); }
            if let Some(d) = cln { launch_disk_cleanup(&d); } if let Some(d) = chk { launch_disk_check(hwnd, &d); } if optz { launch_disk_optimize(); }
            if let Some(a) = wa { unsafe { match a { WinAction::Minimize => { let _ = ShowWindow(hwnd, SW_MINIMIZE); } WinAction::MaxToggle => { let _ = if IsZoomed(hwnd).as_bool() { ShowWindow(hwnd, SW_RESTORE) } else { ShowWindow(hwnd, SW_MAXIMIZE) }; } WinAction::Close => { let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)); } } } return LRESULT(0); }
            if let Some((a, tp, td)) = pctx { run_ctx_action(hwnd, a, tp, td); return LRESULT(0); }
            if rel { relaunch_self(); return LRESULT(0); } if tsh { toggle_shot_mode(hwnd); return LRESULT(0); }
            if cap { unsafe { SetCapture(hwnd); } } if let Some((t, sm)) = nc { apply_window_chrome(hwnd, t, sm); }
            update_window_title(hwnd); sync_caret_timer(hwnd); ensure_anim_timer(hwnd); repaint(hwnd); LRESULT(0)
        }
        WM_LBUTTONDBLCLK => {
            let (x, y) = ((lparam.0 & 0xFFFF) as i16 as f32, ((lparam.0 >> 16) & 0xFFFF) as i16 as f32);
            let mut open_f = None;
            APP.with(|c| if let Some(s) = c.borrow_mut().as_mut() {
                if !s.options.single_click_open && !s.tab().is_settings() && s.confirm_dialog.is_none() && s.ctx_menu.is_none() && s.props_dialog.is_none() && s.options_dialog.is_none() {
                    match s.hit_test_base(x, y) {
                        HitZone::ThisPcFolder(i) => if let Some(f) = s.quick_folders.get(i) { let p = f.path.clone(); if s.options.same_window { s.navigate_active(hwnd, &p, true, 1.0); } else { s.add_tab_at(hwnd, &p); } },
                        HitZone::ThisPcDrive(i) => if let Some(d) = s.drives.get(i) { let p = d.path.clone(); if s.options.same_window { s.navigate_active(hwnd, &p, true, 1.0); } else { s.add_tab_at(hwnd, &p); } },
                        HitZone::FileRow(i) if !s.rename.as_ref().map(|r| r.fidx == i).unwrap_or(false) => { s.tab_mut().set_single(i); if let Some(e) = s.tab().selected_entry() { let tg = e.full_path.clone(); if e.is_dir { if s.options.same_window { s.navigate_active(hwnd, &tg, true, 1.0); } else { s.add_tab_at(hwnd, &tg); } } else { open_f = Some(tg); } } }
                        _ => {}
                    }
                }
            });
            if let Some(p) = open_f { open_with_windows(hwnd, &p); } update_window_title(hwnd); ensure_anim_timer(hwnd); repaint(hwnd); LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) as u16 as i16) as f32; let (ctrl, _, _) = key_mods();
            let mut pt = POINT { x: (lparam.0 & 0xFFFF) as i16 as i32, y: ((lparam.0 >> 16) & 0xFFFF) as i16 as i32 };
            unsafe { let _ = ScreenToClient(hwnd, &mut pt); }
            let (mx, my) = (pt.x as f32, pt.y as f32);
            let mut ch = false;
            APP.with(|c| if let Some(s) = c.borrow_mut().as_mut() {
                let (ww, wh) = (s.width, s.height);
                if let Some(od) = &mut s.options_dialog { ch = od.scroll_adv(delta, ww, wh); }
                else if let Some(pd) = &mut s.props_dialog { ch = pd.scroll_details(delta); }
                else if in_rect(s.sidebar_view_rect(), mx, my) && s.ctx_menu.is_none() && s.confirm_dialog.is_none() {
                    s.sidebar_scroll -= (delta / 120.0) * 56.0; s.clamp_sidebar_scroll(); ch = true;
                } else if !s.tab().is_settings() && s.confirm_dialog.is_none() && s.ctx_menu.is_none() {
                    if ctrl { let n = step_view_mode(s.view_mode, delta); if n != s.view_mode { s.set_view_mode(n); ch = true; } }
                    else { let st = match s.view_mode { ViewMode::List => 112.0, ViewMode::ExtraLargeIcons | ViewMode::LargeIcons => 90.0, _ => 72.0 }; s.tab_mut().scroll -= (delta / 120.0) * st; s.clamp_active_scroll(); ch = true; }
                }
            });
            if ch { repaint(hwnd); } LRESULT(0)
        }
        WM_KILLFOCUS => { APP.with(|c| if let Some(s) = c.borrow_mut().as_mut() { if s.rename.is_some() { let _ = s.commit_rename(); } }); sync_caret_timer(hwnd); repaint(hwnd); LRESULT(0) }
        WM_CHAR => {
            let (ctrl, _, alt) = key_mods();
            if let Some(ch) = char::from_u32(wparam.0 as u32) {
                if !ch.is_control() && !alt {
                    let (mut ss, mut fs) = (false, false);
                    APP.with(|c| if let Some(s) = c.borrow_mut().as_mut() {
                        if s.confirm_dialog.is_some() || s.options_dialog.is_some() { return; }
                        if let Some(rn) = &mut s.rename { if is_valid_filename_char(ch) { if rn.replace_all { rn.input.clear(); rn.caret = 0; rn.replace_all = false; } let b = char_to_byte(&rn.input, rn.caret.min(char_len(&rn.input))); rn.input.insert(b, ch); rn.caret += 1; rn.blink = Instant::now(); } return; }
                        if let Some(pd) = &mut s.props_dialog { if !pd.is_drive && pd.name_input.focused { pd.name_input.insert_char(ch, true); } return; }
                        match s.focus {
                            FocusField::Address => { s.addr_input.insert_char(ch, false); }
                            FocusField::Search => { let (sb, sa, o) = (s.sort_by, s.sort_asc, s.options); let t = s.tab_mut(); if t.search_input.insert_char(ch, false) { if !t.is_this_pc() && !t.is_settings() { if t.recursive_active { let mut e = read_entries_opts(&t.current_path.clone(), o); sort_entries(&mut e, sb, sa); t.entries = e; } t.rebuild_local_filter(); } ss = true; } }
                            FocusField::None if !ctrl && ch != ' ' && s.options.type_to_search && !s.tab().is_settings() && s.ctx_menu.is_none() && s.props_dialog.is_none() => {
                                let (sb, sa, o) = (s.sort_by, s.sort_asc, s.options); s.set_focus(FocusField::Search); fs = true;
                                let t = s.tab_mut(); if t.search_input.insert_char(ch, false) { if !t.is_this_pc() { if t.recursive_active { let mut e = read_entries_opts(&t.current_path.clone(), o); sort_entries(&mut e, sb, sa); t.entries = e; } t.rebuild_local_filter(); } ss = true; }
                            }
                            _ => {}
                        }
                    });
                    if fs { sync_caret_timer(hwnd); } if ss { schedule_live_search(hwnd); } repaint(hwnd);
                }
            }
            LRESULT(0)
        }
        WM_SYSCHAR => LRESULT(0),
        WM_SYSKEYDOWN => {
            let (vk, (_, shift, alt)) = (VIRTUAL_KEY(wparam.0 as u16), key_mods());
            let (mut handled, mut pt, mut ctx_req) = (false, None, None);
            if alt {
                APP.with(|c| if let Some(s) = c.borrow_mut().as_mut() {
                    if s.confirm_dialog.is_some() || s.options_dialog.is_some() || s.props_dialog.is_some() { return; }
                    let (sb, sa, o) = (s.sort_by, s.sort_asc, s.options);
                    match vk {
                        VK_RETURN => { handled = true; if !s.tab().is_settings() { pt = if s.tab().is_this_pc() && !s.tab().recursive_active { match s.tab().pc_selected { Some(PcSelection::Folder(i)) => s.quick_folders.get(i).map(|f| (f.path.clone(), true)), Some(PcSelection::Drive(i)) => s.drives.get(i).map(|d| (d.path.clone(), true)), None => Some((THIS_PC_PATH.into(), true)) } } else if let Some(e) = s.tab().selected_entry() { Some((e.full_path.clone(), e.is_dir)) } else if !s.tab().is_this_pc() { Some((s.tab().current_path.clone(), true)) } else { None }; } }
                        VK_LEFT => { handled = true; s.close_ctx_menu(); if s.tab_mut().go_back(sb, sa, o) { s.release_folder_thumbs(); s.sync_watcher(hwnd); s.trigger_nav_anim(-1.0); } }
                        VK_RIGHT => { handled = true; s.close_ctx_menu(); if s.tab_mut().go_forward(sb, sa, o) { s.release_folder_thumbs(); s.sync_watcher(hwnd); s.trigger_nav_anim(1.0); } }
                        VK_UP => { handled = true; s.close_ctx_menu(); if s.tab_mut().go_up(sb, sa, o) { s.release_folder_thumbs(); s.sync_watcher(hwnd); s.trigger_nav_anim(-1.0); } }
                        _ if vk.0 == 0x44 => { handled = true; s.focus_address_bar(); }
                        _ if vk.0 == 0x50 && shift => { handled = true; s.pane_mode = if s.pane_mode == PaneMode::Details { PaneMode::None } else { PaneMode::Details }; s.clamp_active_scroll(); }
                        _ if vk.0 == 0x50 => { handled = true; s.pane_mode = if s.pane_mode == PaneMode::Preview { PaneMode::None } else { PaneMode::Preview }; s.clamp_active_scroll(); }
                        _ => {}
                    }
                });
            } else if shift && vk.0 == 0x79 { handled = true; ctx_req = APP.with(|c| c.borrow().as_ref().and_then(|s| if s.confirm_dialog.is_none() && s.props_dialog.is_none() && s.options_dialog.is_none() { s.ctx_req_at_selected() } else { None })); }
            if let Some(r) = ctx_req { open_ctx_menu_safe(hwnd, r); }
            if let Some((tp, td)) = pt { run_ctx_action(hwnd, CtxAction::Properties, tp, td); return LRESULT(0); }
            if handled { update_window_title(hwnd); sync_caret_timer(hwnd); ensure_anim_timer(hwnd); repaint(hwnd); return LRESULT(0); }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_KEYDOWN => {
            let (vk, (ctrl, shift, _)) = (VIRTUAL_KEY(wparam.0 as u16), key_mods());
            if vk == VK_F12 { toggle_shot_mode(hwnd); return LRESULT(0); }
            if vk.0 == 0x7A { toggle_fullscreen(hwnd); APP.with(|c| if let Some(s) = c.borrow().as_ref() { s.persist_config(); }); repaint(hwnd); return LRESULT(0); }
            let (mut pctx, mut resch, mut inst, mut cls, mut ctx_req) = (None, false, false, false, None);
            APP.with(|c| {
                let mut guard = c.borrow_mut();
                let Some(s) = guard.as_mut() else { return };
                if s.confirm_dialog.is_some() { match vk { VK_ESCAPE => s.close_confirm_dialog(), VK_RETURN => if s.confirm_dialog.as_ref().map(|d| d.focused_yes).unwrap_or(false) { s.execute_permanent_delete(); } else { s.close_confirm_dialog(); }, VK_LEFT | VK_RIGHT | VK_TAB => if let Some(d) = &mut s.confirm_dialog { d.focused_yes = !d.focused_yes; }, _ => {} } return; }
                if s.options_dialog.is_some() { match vk { VK_ESCAPE => s.close_options_dialog(), VK_RETURN => { s.apply_options_dialog(); s.close_options_dialog(); }, _ => {} } return; }
                if s.rename.is_some() {
                    match vk {
                        VK_ESCAPE => s.rename = None, VK_RETURN => { let _ = s.commit_rename(); } VK_TAB => s.commit_rename_and_step(if shift { -1 } else { 1 }),
                        VK_LEFT => if let Some(r) = &mut s.rename { if r.replace_all { r.replace_all = false; r.caret = 0; } else { r.caret = r.caret.saturating_sub(1); } r.blink = Instant::now(); },
                        VK_RIGHT => if let Some(r) = &mut s.rename { let l = char_len(&r.input); if r.replace_all { r.replace_all = false; r.caret = l; } else { r.caret = (r.caret + 1).min(l); } r.blink = Instant::now(); },
                        VK_HOME => if let Some(r) = &mut s.rename { r.replace_all = false; r.caret = 0; r.blink = Instant::now(); },
                        VK_END => if let Some(r) = &mut s.rename { r.replace_all = false; r.caret = char_len(&r.input); r.blink = Instant::now(); },
                        VK_BACK => if let Some(r) = &mut s.rename { if r.replace_all { r.input.clear(); r.caret = 0; r.replace_all = false; } else if r.caret > 0 { let p = r.caret - 1; let (a, b) = (char_to_byte(&r.input, p), char_to_byte(&r.input, r.caret)); r.input.replace_range(a..b, ""); r.caret = p; } r.blink = Instant::now(); },
                        VK_DELETE => if let Some(r) = &mut s.rename { if r.replace_all { r.input.clear(); r.caret = 0; r.replace_all = false; } else if r.caret < char_len(&r.input) { let (a, b) = (char_to_byte(&r.input, r.caret), char_to_byte(&r.input, r.caret + 1)); r.input.replace_range(a..b, ""); } r.blink = Instant::now(); },
                        _ if ctrl && vk.0 == 0x41 => if let Some(r) = &mut s.rename { r.replace_all = true; r.caret = char_len(&r.input); r.blink = Instant::now(); }, _ => {}
                    }
                    return;
                }
                if s.props_dialog.is_some() {
                    match vk {
                        VK_ESCAPE => s.close_props_dialog(), VK_RETURN => { commit_props_rename(s); s.close_props_dialog(); }
                        VK_LEFT => if let Some(p) = &mut s.props_dialog { if !p.is_drive && p.name_input.focused { p.name_input.move_left(); } },
                        VK_RIGHT => if let Some(p) = &mut s.props_dialog { if !p.is_drive && p.name_input.focused { p.name_input.move_right(); } },
                        VK_HOME => if let Some(p) = &mut s.props_dialog { if !p.is_drive && p.name_input.focused { p.name_input.move_home(); } },
                        VK_END => if let Some(p) = &mut s.props_dialog { if !p.is_drive && p.name_input.focused { p.name_input.move_end(); } },
                        VK_BACK => if let Some(p) = &mut s.props_dialog { if !p.is_drive && p.name_input.focused { p.name_input.backspace(); } },
                        VK_DELETE => if let Some(p) = &mut s.props_dialog { if !p.is_drive && p.name_input.focused { p.name_input.delete(); } },
                        _ if ctrl && vk.0 == 0x41 => if let Some(p) = &mut s.props_dialog { if !p.is_drive && p.name_input.focused { p.name_input.select_all_text(); } }, _ => {}
                    }
                    return;
                }
                if vk == VK_TAB && ctrl { let n = s.tabs.len(); if n > 1 { s.switch_tab(hwnd, if shift { (s.active_tab + n - 1) % n } else { (s.active_tab + 1) % n }); } return; }
                if vk.0 == 0x79 && shift { ctx_req = s.ctx_req_at_selected(); return; }
                if vk.0 == 0x75 { s.cycle_pane_focus(shift); return; }
                if vk.0 == 0x72 { if !s.tab().is_settings() { s.set_focus(FocusField::Search); s.tab_mut().search_input.focus_select_all(); } return; }
                if vk.0 == 0x73 { s.focus_address_bar(); return; }
                if vk == VK_F5 { if !s.tab().is_settings() { pctx = Some((CtxAction::Refresh, s.tab().current_path.clone(), true)); } return; }
                if ctrl && !shift && (0x31..=0x38).contains(&vk.0) { let i = (vk.0 - 0x31) as usize; if i < s.tabs.len() { s.switch_tab(hwnd, i); } return; }
                if ctrl && !shift && vk.0 == 0x39 { s.switch_tab(hwnd, s.tabs.len().saturating_sub(1)); return; }
                if ctrl && shift && (0x31..=0x38).contains(&vk.0) { s.set_view_mode(ViewMode::from_idx((vk.0 - 0x31) as usize)); return; }
                if ctrl {
                    match vk.0 {
                        0x54 => { s.add_tab_at(hwnd, THIS_PC_PATH); return; }
                        0x57 => { if s.tabs.len() > 1 { s.close_tab(hwnd, s.active_tab); } else { cls = true; } return; }
                        0x4E if shift => { if !s.tab().is_this_pc() && !s.tab().is_settings() { s.create_folder_and_rename(); } return; }
                        0x4E => { spawn_new_window(); return; } 0x4C => { s.focus_address_bar(); return; }
                        0x45 | 0x46 => { if !s.tab().is_settings() { s.set_focus(FocusField::Search); s.tab_mut().search_input.focus_select_all(); } return; }
                        0x52 => { if !s.tab().is_settings() { pctx = Some((CtxAction::Refresh, s.tab().current_path.clone(), true)); } return; }
                        0x5A if s.focus != FocusField::Address && s.focus != FocusField::Search => { if let Some(l) = s.undo_stack.undo() { let (sb, sa, o) = (s.sort_by, s.sort_asc, s.options); s.tab_mut().refresh(sb, sa, o); s.clamp_active_scroll(); s.show_toast(l); } return; }
                        0x59 if s.focus != FocusField::Address && s.focus != FocusField::Search => { if let Some(l) = s.undo_stack.redo() { let (sb, sa, o) = (s.sort_by, s.sort_asc, s.options); s.tab_mut().refresh(sb, sa, o); s.clamp_active_scroll(); s.show_toast(l); } return; }
                        _ => {}
                    }
                }
                match s.focus {
                    FocusField::Address => match vk { VK_RETURN => { let tg = s.addr_input.text.clone(); if s.navigate_active(hwnd, &tg, true, 1.0) { s.set_focus(FocusField::None); } } VK_ESCAPE => s.set_focus(FocusField::None), VK_TAB => s.cycle_pane_focus(shift), VK_LEFT => s.addr_input.move_left(), VK_RIGHT => s.addr_input.move_right(), VK_HOME => s.addr_input.move_home(), VK_END => s.addr_input.move_end(), VK_BACK => { s.addr_input.backspace(); } VK_DELETE => { s.addr_input.delete(); } _ if ctrl && vk.0 == 0x41 => s.addr_input.select_all_text(), _ => {} },
                    FocusField::Search => match vk {
                        VK_RETURN => inst = true,
                        VK_ESCAPE => { SEARCH_GEN.fetch_add(1, Ordering::Relaxed); unsafe { let _ = KillTimer(Some(hwnd), TIMER_SEARCH); } s.release_folder_thumbs(); let (p, sb, sa, o) = (s.tab().current_path.clone(), s.sort_by, s.sort_asc, s.options); let t = s.tab_mut(); t.search_input.clear(); t.entries = if p == THIS_PC_PATH || p == SETTINGS_PATH { Vec::new() } else { let mut e = read_entries_opts(&p, o); sort_entries(&mut e, sb, sa); e }; t.rebuild_local_filter(); s.set_focus(FocusField::None); }
                        VK_TAB => s.cycle_pane_focus(shift), VK_LEFT => s.tab_mut().search_input.move_left(), VK_RIGHT => s.tab_mut().search_input.move_right(), VK_HOME => s.tab_mut().search_input.move_home(), VK_END => s.tab_mut().search_input.move_end(),
                        VK_BACK | VK_DELETE => { let (sb, sa, o) = (s.sort_by, s.sort_asc, s.options); let t = s.tab_mut(); if if vk == VK_BACK { t.search_input.backspace() } else { t.search_input.delete() } { SEARCH_GEN.fetch_add(1, Ordering::Relaxed); if !t.is_this_pc() && !t.is_settings() { if t.recursive_active { let mut e = read_entries_opts(&t.current_path.clone(), o); sort_entries(&mut e, sb, sa); t.entries = e; } t.rebuild_local_filter(); } else if t.search_input.text.is_empty() { t.entries.clear(); t.rebuild_local_filter(); } if t.search_input.text.trim().len() >= 2 { resch = true; } } }
                        _ if ctrl && vk.0 == 0x41 => s.tab_mut().search_input.select_all_text(), _ => {}
                    },
                    FocusField::Sidebar => {
                        let ids = s.sidebar_row_indices();
                        match vk {
                            VK_TAB => s.cycle_pane_focus(shift), VK_ESCAPE => s.set_focus(FocusField::None),
                            VK_UP => s.sidebar_focus = s.sidebar_focus.saturating_sub(1),
                            VK_DOWN => s.sidebar_focus = (s.sidebar_focus + 1).min(ids.len()),
                            VK_RIGHT => if let Some(&ri) = ids.get(s.sidebar_focus) { if matches!(s.sidebar_items.get(ri), Some(SidebarItem::Row { expandable: true, expanded: false, .. })) { s.toggle_sidebar_expand(ri); } },
                            VK_LEFT => if let Some(&ri) = ids.get(s.sidebar_focus) { if matches!(s.sidebar_items.get(ri), Some(SidebarItem::Row { expandable: true, expanded: true, .. })) { s.toggle_sidebar_expand(ri); } },
                            VK_RETURN => {
                                let tg = ids.get(s.sidebar_focus).and_then(|&ri| match s.sidebar_items.get(ri) { Some(SidebarItem::Row { path, .. }) => Some(path.clone()), _ => None }).unwrap_or_else(|| SETTINGS_PATH.into());
                                s.set_focus(FocusField::None); if tg != NETWORK_PATH { s.navigate_active(hwnd, &tg, true, 1.0); }
                            }
                            _ => {}
                        }
                    },
                    FocusField::None => {
                        if vk == VK_TAB { s.cycle_pane_focus(shift); return; }
                        if s.tab().is_settings() { match vk { VK_ESCAPE => s.close_ctx_menu(), VK_BACK => { let (sb, sa, o) = (s.sort_by, s.sort_asc, s.options); if s.tab_mut().go_back(sb, sa, o) { s.release_folder_thumbs(); s.sync_watcher(hwnd); s.trigger_nav_anim(-1.0); } } _ => {} } return; }
                        if s.tab().is_this_pc() && !s.tab().recursive_active && !ctrl {
                            match vk {
                                VK_RIGHT | VK_LEFT | VK_DOWN | VK_UP | VK_HOME | VK_END => { handle_this_pc_arrow(s, vk); return; }
                                VK_RETURN => {
                                    match s.tab().pc_selected {
                                        Some(PcSelection::Folder(i)) => if let Some(f) = s.quick_folders.get(i) { let p = f.path.clone(); s.navigate_active(hwnd, &p, true, 1.0); },
                                        Some(PcSelection::Drive(i)) => if let Some(d) = s.drives.get(i) { let p = d.path.clone(); s.navigate_active(hwnd, &p, true, 1.0); },
                                        None => {}
                                    }
                                    return;
                                }
                                VK_BACK => { let (sb, sa, o) = (s.sort_by, s.sort_asc, s.options); if s.tab_mut().go_back(sb, sa, o) { s.release_folder_thumbs(); s.sync_watcher(hwnd); s.trigger_nav_anim(-1.0); } return; }
                                VK_ESCAPE => { s.close_ctx_menu(); s.tab_mut().pc_selected = None; return; }
                                _ => {}
                            }
                        }
                        if ctrl {
                            let lay = s.view_layout();
                            match vk {
                                VK_RIGHT => handle_arrow_nav(s, if lay.col_major { lay.rows as isize } else { 1 }, true, false),
                                VK_LEFT => handle_arrow_nav(s, if lay.col_major { -(lay.rows as isize) } else { -1 }, true, false),
                                VK_DOWN => handle_arrow_nav(s, if lay.col_major { 1 } else { lay.cols as isize }, true, false),
                                VK_UP => handle_arrow_nav(s, if lay.col_major { -1 } else { -(lay.cols as isize) }, true, false),
                                VK_SPACE => if let Some(fi) = s.tab().active_idx() { s.tab_mut().toggle_selection(fi); },
                                VK_INSERT => if let Some(e) = s.tab().selected_entry() { pctx = Some((CtxAction::Copy, e.full_path.clone(), e.is_dir)); },
                                _ => match vk.0 {
                                    0x41 => if !s.tab().is_this_pc() { s.tab_mut().select_all(); },
                                    0x43 => if let Some(e) = s.tab().selected_entry() { pctx = Some((CtxAction::Copy, e.full_path.clone(), e.is_dir)); },
                                    0x44 => if let Some(e) = s.tab().selected_entry() { pctx = Some((CtxAction::Delete, e.full_path.clone(), e.is_dir)); },
                                    0x58 => if let Some(e) = s.tab().selected_entry() { pctx = Some((CtxAction::Cut, e.full_path.clone(), e.is_dir)); },
                                    0x56 => pctx = Some((CtxAction::Paste, s.tab().current_path.clone(), true)), _ => {}
                                },
                            }
                        } else {
                            let (lay, cnt) = (s.view_layout(), s.tab().filtered.len());
                            match vk {
                                VK_ESCAPE => { s.close_ctx_menu(); if matches!(s.file_clip, Some((_, true))) { s.file_clip = None; } }
                                VK_INSERT if shift => pctx = Some((CtxAction::Paste, s.tab().current_path.clone(), true)),
                                VK_DELETE if shift => s.open_permanent_delete(),
                                VK_DELETE => if let Some(e) = s.tab().selected_entry() { pctx = Some((CtxAction::Delete, e.full_path.clone(), e.is_dir)); },
                                VK_RIGHT if cnt > 0 => handle_arrow_nav(s, if lay.col_major { lay.rows as isize } else { 1 }, false, shift),
                                VK_LEFT if cnt > 0 => handle_arrow_nav(s, if lay.col_major { -(lay.rows as isize) } else { -1 }, false, shift),
                                VK_DOWN if cnt > 0 => handle_arrow_nav(s, if lay.col_major { 1 } else { lay.cols as isize }, false, shift),
                                VK_UP if cnt > 0 => handle_arrow_nav(s, if lay.col_major { -1 } else { -(lay.cols as isize) }, false, shift),
                                VK_HOME if cnt > 0 => { if shift { s.tab_mut().select_range_to(0); } else { s.tab_mut().set_single(0); } s.ensure_visible(0); }
                                VK_END if cnt > 0 => { let last = cnt - 1; if shift { s.tab_mut().select_range_to(last); } else { s.tab_mut().set_single(last); } s.ensure_visible(last); }
                                VK_RETURN => if let Some(e) = s.tab().selected_entry() { pctx = Some((CtxAction::Open, e.full_path.clone(), e.is_dir)); },
                                VK_BACK => { let (sb, sa, o) = (s.sort_by, s.sort_asc, s.options); if s.tab_mut().go_back(sb, sa, o) { s.release_folder_thumbs(); s.sync_watcher(hwnd); s.trigger_nav_anim(-1.0); } }
                                _ if vk.0 == 0x71 => if let Some(fi) = s.tab().active_idx() { s.begin_rename(fi); }, _ => {}
                            }
                        }
                    }
                }
            });
            if let Some(r) = ctx_req { open_ctx_menu_safe(hwnd, r); }
            if cls { unsafe { let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)); } return LRESULT(0); }
            if let Some((a, tp, td)) = pctx { run_ctx_action(hwnd, a, tp, td); return LRESULT(0); }
            if inst { unsafe { let _ = KillTimer(Some(hwnd), TIMER_SEARCH); } trigger_auto_search(hwnd); } else if resch { schedule_live_search(hwnd); }
            update_window_title(hwnd); sync_caret_timer(hwnd); ensure_anim_timer(hwnd); repaint(hwnd); LRESULT(0)
        }
        WM_PAINT => { let mut ps = PAINTSTRUCT::default(); unsafe { let _ = BeginPaint(hwnd, &mut ps); } render_frame(hwnd); unsafe { let _ = EndPaint(hwnd, &ps); } LRESULT(0) }
        WM_DESTROY => unsafe {
            thumbs::cancel_stale();
            for t in [TIMER_FRAME, TIMER_ANIM, TIMER_SEARCH, TIMER_CARET] { let _ = KillTimer(Some(hwnd), t); }
            APP.with(|c| { if let Some(s) = c.borrow().as_ref() { s.persist_config(); } *c.borrow_mut() = None; });
            PostQuitMessage(0); LRESULT(0)
        },
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn main() -> Result<()> {
    let cfg = load_config();
    let ex = if cfg.active.is_meglass() { WINDOW_EX_STYLE::default() } else { WS_EX_LAYERED };
    unsafe {
        let hi = GetModuleHandleW(None)?;
        let cn = w!("ExplorustWindow");
        let wc = WNDCLASSW {
            style: CS_DBLCLKS, lpfnWndProc: Some(wnd_proc), hInstance: hi.into(), lpszClassName: cn,
            hIcon: LoadIconW(Some(hi.into()), PCWSTR(1 as *const u16)).unwrap_or_default(),
            hCursor: LoadCursorW(None, IDC_ARROW)?, hbrBackground: HBRUSH(GetStockObject(BLACK_BRUSH).0), ..Default::default()
        };
        RegisterClassW(&wc);
        let (vx, vy, vw, vh) = (GetSystemMetrics(SM_XVIRTUALSCREEN), GetSystemMetrics(SM_YVIRTUALSCREEN), GetSystemMetrics(SM_CXVIRTUALSCREEN).max(800), GetSystemMetrics(SM_CYVIRTUALSCREEN).max(600));
        let (wx, wy, ww, wh) = match cfg.win_rect {
            Some([x, y, w, h]) if x + w > vx + 60 && x < vx + vw - 60 && y + h > vy + 40 && y < vy + vh - 40 => (x, y, w, h),
            _ => (CW_USEDEFAULT, CW_USEDEFAULT, 1240, 750),
        };
        let hwnd = CreateWindowExW(ex, cn, w!("Explorust"), WS_OVERLAPPEDWINDOW, wx, wy, ww, wh, None, None, Some(hi.into()), None)?;
        match cfg.win_mode {
            WindowMode::Maximized => { let _ = ShowWindow(hwnd, SW_MAXIMIZE); }
            WindowMode::Fullscreen => { let _ = ShowWindow(hwnd, SW_SHOW); toggle_fullscreen(hwnd); }
            WindowMode::Normal => { let _ = ShowWindow(hwnd, SW_SHOW); }
        }
        repaint(hwnd);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).into() { let _ = TranslateMessage(&msg); DispatchMessageW(&msg); }
    }
    Ok(())
}