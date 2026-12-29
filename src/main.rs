#![windows_subsystem = "windows"]

mod config;
mod ctx_menu;
mod fs_ops;
mod gfx;
mod meglass;
mod options;
mod props;
mod shell_new;
mod text_edit;
mod thumbs;

use config::*;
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
            Direct2D::{Common::D2D_RECT_F, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, ID2D1Bitmap, ID2D1RenderTarget},
            Dwm::{
                DwmExtendFrameIntoClientArea, DwmSetWindowAttribute, DWMWA_BORDER_COLOR,
                DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE,
                DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
            },
            Gdi::{BeginPaint, EndPaint, GetStockObject, InvalidateRect, ScreenToClient, BLACK_BRUSH, HBRUSH, PAINTSTRUCT},
        },
        Storage::FileSystem::{
            FindClose, FindExInfoBasic, FindExSearchNameMatch, FindFirstFileExW, FindNextFileW,
            FILE_ATTRIBUTE_ARCHIVE, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_HIDDEN,
            FILE_ATTRIBUTE_READONLY, FILE_ATTRIBUTE_SYSTEM, FIND_FIRST_EX_LARGE_FETCH,
            WIN32_FIND_DATAW,
        },
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Controls::MARGINS,
            Input::KeyboardAndMouse::{
                GetKeyState, ReleaseCapture, SetCapture, VIRTUAL_KEY, VK_BACK, VK_CONTROL,
                VK_DELETE, VK_DOWN, VK_END, VK_ESCAPE, VK_F12, VK_F5, VK_HOME, VK_LEFT,
                VK_RETURN, VK_RIGHT, VK_SHIFT, VK_UP,
            },
            WindowsAndMessaging::*,
        },
    },
};

fn is_protected_name(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "$recycle.bin"
            | "system volume information"
            | "desktop.ini"
            | "dumpstack.log.tmp"
            | "pagefile.sys"
            | "hiberfil.sys"
            | "swapfile.sys"
    )
}

fn read_entries_opts(path: &str, opts: ExplorerOptions) -> Vec<FileEntry> {
    let mut out = Vec::new();
    let pattern = if path.ends_with('\\') { format!("{path}*") } else { format!("{path}\\*") };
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
            return out;
        };
        loop {
            let len = data.cFileName.iter().position(|&c| c == 0).unwrap_or(data.cFileName.len());
            let name = String::from_utf16_lossy(&data.cFileName[..len]);
            if name != "." && name != ".." {
                let attrs = data.dwFileAttributes;
                let is_hidden = (attrs & FILE_ATTRIBUTE_HIDDEN.0) != 0;
                let is_sys = (attrs & FILE_ATTRIBUTE_SYSTEM.0) != 0 || is_protected_name(&name);
                let skip = (opts.hide_protected_os && is_sys) || (!opts.show_hidden && is_hidden);
                if !skip {
                    let is_dir = (attrs & FILE_ATTRIBUTE_DIRECTORY.0) != 0;
                    let size = ((data.nFileSizeHigh as u64) << 32) | (data.nFileSizeLow as u64);
                    let full_path = if path.ends_with('\\') { format!("{path}{name}") } else { format!("{path}\\{name}") };
                    let (secs, modified_text) = filetime_parts(data.ftLastWriteTime);
                    out.push(FileEntry {
                        name,
                        full_path,
                        is_dir,
                        ext: extract_ext(&String::from_utf16_lossy(&data.cFileName[..len]), is_dir),
                        size_bytes: if is_dir { 0 } else { size },
                        size_text: if is_dir { String::new() } else { format_size(size) },
                        modified_secs: secs,
                        modified_text,
                    });
                }
            }
            if FindNextFileW(handle, &mut data).is_err() {
                break;
            }
        }
        let _ = FindClose(handle);
    }
    out
}

fn display_name_for(entry: &FileEntry, hide_ext: bool) -> String {
    if !hide_ext || entry.is_dir {
        entry.name.clone()
    } else {
        rename_stem(&entry.name, false)
    }
}

fn drive_display_label(label: &str, show_letters: bool) -> String {
    if show_letters {
        label.to_string()
    } else {
        label.rsplit_once(" (").map(|(head, _)| head.to_string()).unwrap_or_else(|| label.to_string())
    }
}

#[derive(Clone, Copy)]
enum WinAction {
    Minimize,
    MaxToggle,
    Close,
}

#[derive(Clone, Copy, PartialEq)]
enum FocusField {
    None,
    Address,
    Search,
}

#[derive(Clone, Copy, PartialEq)]
enum PcSelection {
    Folder(usize),
    Drive(usize),
}

#[derive(Clone)]
struct RenameState {
    fidx: usize,
    path: String,
    is_dir: bool,
    ext: String,
    input: String,
    caret: usize,
    replace_all: bool,
    blink: Instant,
}

#[derive(Clone, Copy, PartialEq)]
enum HitZone {
    None,
    ListEmpty,
    WinMin,
    WinMax,
    WinClose,
    Tab(usize),
    TabClose(usize),
    TabAdd,
    BtnBack,
    BtnForward,
    BtnUp,
    BtnRefresh,
    Breadcrumb(usize),
    AddressBarEmpty,
    AddrClear,
    AddrRecent(usize),
    SearchBox,
    SearchClear,
    CmdNew,
    CmdBtn(usize),
    BtnShot,
    ThemeBtn,
    ThemePreset(usize),
    PanelSlider(usize),
    QuickViewDetails,
    QuickViewLarge,
    CtxItem(usize),
    SubItem(usize),
    Props(PropsHit),
    Options(OptionsHit),
    SidebarItem(usize),
    SidebarSettings,
    ThisPcFolder(usize),
    ThisPcDrive(usize),
    FileRow(usize),
}

struct Crumb {
    label: String,
    path: String,
    rect: D2D_RECT_F,
}

struct ClosingTab {
    slot: usize,
    title: String,
    is_pc: bool,
    start_w: f32,
    start: Instant,
}

struct ViewLayout {
    list_x: f32,
    list_top: f32,
    avail_w: f32,
    avail_h: f32,
    cols: usize,
    rows: usize,
    cell_w: f32,
    cell_h: f32,
    gap_x: f32,
    gap_y: f32,
    pad_x: f32,
    pad_y: f32,
    col_major: bool,
}

impl ViewLayout {
    fn compute(mode: ViewMode, mc: D2D_RECT_F, count: usize) -> Self {
        let list_x = mc.left + 4.0;
        let list_top = mc.top + CMD_BAR_H + if mode.has_header() { HEADER_H + 4.0 } else { 8.0 };
        let avail_w = (mc.right - mc.left - 8.0).max(160.0);
        let avail_h = (mc.bottom - 8.0 - list_top).max(60.0);
        let (cell_w, cell_h, min_gap_x, gap_y, pad_x, pad_y, col_major) = match mode {
            ViewMode::ExtraLargeIcons => (176.0, 184.0, 6.0, 10.0, 10.0, 10.0, false),
            ViewMode::LargeIcons => (112.0, 152.0, 2.0, 6.0, 8.0, 8.0, false),
            ViewMode::MediumIcons => (94.0, 102.0, 4.0, 6.0, 8.0, 8.0, false),
            ViewMode::SmallIcons => (200.0, 28.0, 8.0, 2.0, 10.0, 6.0, false),
            ViewMode::List => (224.0, 26.0, 10.0, 2.0, 10.0, 6.0, true),
            ViewMode::Details => (avail_w, 32.0, 0.0, 0.0, 6.0, 2.0, false),
            ViewMode::Tiles => (254.0, 64.0, 8.0, 8.0, 10.0, 8.0, false),
            ViewMode::Content => (avail_w, 56.0, 0.0, 2.0, 8.0, 4.0, false),
        };
        if col_major {
            let rows = (((avail_h - pad_y * 2.0 + gap_y) / (cell_h + gap_y)).floor() as usize).max(1);
            Self {
                list_x, list_top, avail_w, avail_h,
                cols: ((count + rows - 1) / rows).max(1), rows,
                cell_w, cell_h, gap_x: min_gap_x, gap_y, pad_x, pad_y, col_major: true,
            }
        } else {
            let content_w = (avail_w - pad_x * 2.0).max(cell_w);
            let (cols, gap_x) = match mode {
                ViewMode::Details | ViewMode::Content => (1, 0.0),
                _ => {
                    let c = (((content_w + min_gap_x) / (cell_w + min_gap_x)).floor() as usize).max(1);
                    let g = if c > 1 {
                        ((content_w - c as f32 * cell_w) / (c - 1) as f32).clamp(min_gap_x, 28.0)
                    } else {
                        min_gap_x
                    };
                    (c, g)
                }
            };
            Self {
                list_x, list_top, avail_w, avail_h,
                cols, rows: ((count + cols - 1) / cols).max(1),
                cell_w, cell_h, gap_x, gap_y, pad_x, pad_y, col_major: false,
            }
        }
    }

    fn item_rect(&self, idx: usize, scroll: f32) -> D2D_RECT_F {
        if self.col_major {
            let (c, r) = (idx / self.rows, idx % self.rows);
            let x = self.list_x + self.pad_x + c as f32 * (self.cell_w + self.gap_x) - scroll;
            let y = self.list_top + self.pad_y + r as f32 * (self.cell_h + self.gap_y);
            D2D_RECT_F { left: x, top: y, right: x + self.cell_w, bottom: y + self.cell_h }
        } else {
            let (c, r) = (idx % self.cols, idx / self.cols);
            let x = self.list_x + self.pad_x + c as f32 * (self.cell_w + self.gap_x);
            let y = self.list_top + self.pad_y + r as f32 * (self.cell_h + self.gap_y) - scroll;
            D2D_RECT_F { left: x, top: y, right: x + self.cell_w, bottom: y + self.cell_h }
        }
    }

    fn max_scroll(&self, count: usize) -> f32 {
        if count == 0 { return 0.0; }
        let ext = if self.col_major {
            let cols = (count + self.rows - 1) / self.rows;
            self.pad_x * 2.0 + cols as f32 * self.cell_w + cols.saturating_sub(1) as f32 * self.gap_x
        } else {
            let rows = (count + self.cols - 1) / self.cols;
            self.pad_y * 2.0 + rows as f32 * self.cell_h + rows.saturating_sub(1) as f32 * self.gap_y
        };
        (ext - if self.col_major { self.avail_w } else { self.avail_h }).max(0.0)
    }

    fn hit_index(&self, x: f32, y: f32, scroll: f32, count: usize) -> Option<usize> {
        if self.col_major {
            let (lx, ly) = (x - (self.list_x + self.pad_x) + scroll, y - (self.list_top + self.pad_y));
            if lx < 0.0 || ly < 0.0 { return None; }
            let col = (lx / (self.cell_w + self.gap_x)).floor() as usize;
            let row = (ly / (self.cell_h + self.gap_y)).floor() as usize;
            if row >= self.rows || lx - col as f32 * (self.cell_w + self.gap_x) > self.cell_w || ly - row as f32 * (self.cell_h + self.gap_y) > self.cell_h {
                return None;
            }
            let idx = col * self.rows + row;
            (idx < count).then_some(idx)
        } else {
            let (lx, ly) = (x - (self.list_x + self.pad_x), y - (self.list_top + self.pad_y) + scroll);
            if lx < 0.0 || ly < 0.0 { return None; }
            let col = (lx / (self.cell_w + self.gap_x)).floor() as usize;
            let row = (ly / (self.cell_h + self.gap_y)).floor() as usize;
            if col >= self.cols || lx - col as f32 * (self.cell_w + self.gap_x) > self.cell_w || ly - row as f32 * (self.cell_h + self.gap_y) > self.cell_h {
                return None;
            }
            let idx = row * self.cols + col;
            (idx < count).then_some(idx)
        }
    }
}

fn wrap_rename_lines(fonts: &UiFonts, full: &str, max_w: f32) -> Vec<(String, usize)> {
    let mut lines = Vec::new();
    let mut cur = String::new();
    let mut line_start = 0usize;
    let mut ci = 0usize;
    for ch in full.chars() {
        let cand = format!("{cur}{ch}");
        if !cur.is_empty() && fonts.measure_width(&fonts.body, &cand) > max_w {
            lines.push((std::mem::take(&mut cur), line_start));
            line_start = ci;
        }
        cur.push(ch);
        ci += 1;
    }
    if !cur.is_empty() || lines.is_empty() {
        lines.push((cur, line_start));
    }
    lines
}

fn rename_line_x(fonts: &UiFonts, view_mode: ViewMode, box_r: D2D_RECT_F, line_txt: &str) -> f32 {
    if matches!(view_mode, ViewMode::ExtraLargeIcons | ViewMode::LargeIcons | ViewMode::MediumIcons) {
        let lw = fonts.measure_width(&fonts.body, line_txt);
        ((box_r.left + box_r.right - lw) * 0.5).max(box_r.left + 6.0)
    } else {
        box_r.left + 7.0
    }
}

fn compute_rename_box(
    fonts: &UiFonts,
    view_mode: ViewMode,
    item_r: D2D_RECT_F,
    clip_r: D2D_RECT_F,
    rn: &RenameState,
) -> (D2D_RECT_F, Vec<(String, usize)>, f32) {
    let full = format!("{}{}", rn.input, rn.ext);
    let row_h = 17.0_f32;
    let line_w = (item_r.right - item_r.left - 12.0).max(60.0);
    let lines = wrap_rename_lines(fonts, &full, line_w);
    let box_h = lines.len() as f32 * row_h + 6.0;
    let mut by = match view_mode {
        ViewMode::Details | ViewMode::SmallIcons | ViewMode::List => (item_r.top + item_r.bottom) * 0.5 - box_h * 0.5,
        ViewMode::ExtraLargeIcons => item_r.top + 126.0,
        ViewMode::MediumIcons => item_r.top + 56.0,
        _ => item_r.top + 96.0,
    };
    let max_bottom = clip_r.bottom - 4.0;
    if by + box_h > max_bottom {
        by = (item_r.top - box_h - 4.0).max(clip_r.top + 4.0);
    }
    let widest = lines.iter().map(|(l, _)| fonts.measure_width(&fonts.body, l)).fold(0.0_f32, f32::max);
    let box_w = (widest + 16.0).min(item_r.right - item_r.left + 16.0).max(line_w * 0.65);
    let bx = ((item_r.left + item_r.right) * 0.5 - box_w * 0.5).clamp(clip_r.left + 4.0, (clip_r.right - box_w - 4.0).max(clip_r.left + 4.0));
    (D2D_RECT_F { left: bx, top: by, right: bx + box_w, bottom: by + box_h }, lines, row_h)
}

struct TabState {
    current_path: String,
    history: Vec<String>,
    history_idx: usize,
    entries: Vec<FileEntry>,
    filtered: Vec<usize>,
    search_input: TextInput,
    recursive_active: bool,
    searching: bool,
    selected: Option<usize>,
    selected_multi: HashSet<usize>,
    pc_selected: Option<PcSelection>,
    scroll: f32,
    open_time: Instant,
}

impl TabState {
    fn new(path: &str, sb: SortBy, sa: bool, opts: ExplorerOptions) -> Self {
        let mut entries = if path == THIS_PC_PATH { Vec::new() } else { read_entries_opts(path, opts) };
        sort_entries(&mut entries, sb, sa);
        let filtered: Vec<usize> = (0..entries.len()).collect();
        let selected = (!filtered.is_empty()).then_some(0);
        Self {
            current_path: path.to_string(),
            history: vec![path.to_string()],
            history_idx: 0,
            entries,
            filtered,
            search_input: TextInput::new(String::new()),
            recursive_active: false,
            searching: false,
            selected,
            selected_multi: HashSet::new(),
            pc_selected: None,
            scroll: 0.0,
            open_time: Instant::now(),
        }
    }
    fn is_this_pc(&self) -> bool { self.current_path == THIS_PC_PATH }
    fn title(&self) -> String {
        if self.is_this_pc() { return "This PC".to_string(); }
        Path::new(&self.current_path).file_name().map(|n| n.to_string_lossy().into_owned()).filter(|s| !s.is_empty()).unwrap_or_else(|| self.current_path.clone())
    }
    fn is_selected(&self, fidx: usize) -> bool {
        self.selected == Some(fidx) || self.selected_multi.contains(&fidx)
    }
    fn selected_count(&self) -> usize {
        if self.selected_multi.is_empty() {
            usize::from(self.selected.is_some())
        } else {
            self.selected_multi.len()
                + usize::from(self.selected.map(|i| !self.selected_multi.contains(&i)).unwrap_or(false))
        }
    }
    fn selected_paths(&self) -> Vec<String> {
        let mut out = Vec::new();
        for fidx in 0..self.filtered.len() {
            if self.is_selected(fidx) {
                if let Some(e) = self.entries.get(self.filtered[fidx]) {
                    out.push(e.full_path.clone());
                }
            }
        }
        out
    }
    fn select_all(&mut self) {
        self.selected_multi = (0..self.filtered.len()).collect();
        self.selected = (!self.filtered.is_empty()).then_some(0);
    }
    fn select_none(&mut self) {
        self.selected = None;
        self.selected_multi.clear();
    }
    fn invert_selection(&mut self) {
        let mut next = HashSet::new();
        for i in 0..self.filtered.len() {
            if !self.is_selected(i) { next.insert(i); }
        }
        self.selected = next.iter().copied().min();
        self.selected_multi = next;
    }
    fn rebuild_local_filter(&mut self) {
        self.recursive_active = false;
        self.searching = false;
        self.selected_multi.clear();
        let q = self.search_input.text.to_lowercase();
        self.filtered = if q.is_empty() {
            (0..self.entries.len()).collect()
        } else {
            self.entries.iter().enumerate().filter(|(_, e)| e.name.to_lowercase().contains(&q)).map(|(i, _)| i).collect()
        };
        self.selected = (!self.filtered.is_empty()).then_some(0);
        self.scroll = 0.0;
    }
    fn navigate(&mut self, path: &str, push_history: bool, sb: SortBy, sa: bool, opts: ExplorerOptions) -> bool {
        let trimmed = path.trim();
        if trimmed != THIS_PC_PATH && (trimmed.is_empty() || !Path::new(trimmed).exists()) { return false; }
        SEARCH_GEN.fetch_add(1, Ordering::Relaxed);
        let clean = trimmed.to_string();
        let mut entries = if clean == THIS_PC_PATH { Vec::new() } else { read_entries_opts(&clean, opts) };
        sort_entries(&mut entries, sb, sa);
        self.entries = entries;
        self.current_path = clean.clone();
        self.search_input.clear();
        self.pc_selected = None;
        self.selected_multi.clear();
        self.rebuild_local_filter();
        if push_history {
            self.history.truncate(self.history_idx + 1);
            if self.history.last() != Some(&clean) {
                self.history.push(clean);
                self.history_idx = self.history.len() - 1;
            }
        }
        true
    }
    fn go_back(&mut self, sb: SortBy, sa: bool, opts: ExplorerOptions) -> bool {
        if self.history_idx > 0 {
            self.history_idx -= 1;
            let p = self.history[self.history_idx].clone();
            return self.navigate(&p, false, sb, sa, opts);
        }
        false
    }
    fn go_forward(&mut self, sb: SortBy, sa: bool, opts: ExplorerOptions) -> bool {
        if self.history_idx + 1 < self.history.len() {
            self.history_idx += 1;
            let p = self.history[self.history_idx].clone();
            return self.navigate(&p, false, sb, sa, opts);
        }
        false
    }
    fn go_up(&mut self, sb: SortBy, sa: bool, opts: ExplorerOptions) -> bool {
        if self.is_this_pc() { return false; }
        if let Some(parent) = Path::new(&self.current_path).parent() {
            let p = parent.to_string_lossy().into_owned();
            if !p.is_empty() && p != self.current_path {
                return self.navigate(&p, true, sb, sa, opts);
            }
        }
        self.navigate(THIS_PC_PATH, true, sb, sa, opts)
    }
    fn refresh(&mut self, sb: SortBy, sa: bool, opts: ExplorerOptions) {
        if !self.is_this_pc() {
            let p = self.current_path.clone();
            let mut entries = read_entries_opts(&p, opts);
            sort_entries(&mut entries, sb, sa);
            self.entries = entries;
            self.selected_multi.clear();
            self.rebuild_local_filter();
        }
    }
    fn apply_sort(&mut self, sb: SortBy, sa: bool) {
        sort_entries(&mut self.entries, sb, sa);
        if self.recursive_active {
            self.filtered = (0..self.entries.len()).collect();
        } else {
            let q = self.search_input.text.to_lowercase();
            self.filtered = if q.is_empty() {
                (0..self.entries.len()).collect()
            } else {
                self.entries.iter().enumerate().filter(|(_, e)| e.name.to_lowercase().contains(&q)).map(|(i, _)| i).collect()
            };
        }
    }
    fn selected_entry(&self) -> Option<&FileEntry> {
        let fidx = self.selected?;
        self.entries.get(*self.filtered.get(fidx)?)
    }
}

struct AppState {
    backend: RenderBackend,
    glass: MeGlassParams,
    options: ExplorerOptions,
    options_dialog: Option<OptionsDialog>,
    dragging_options: Option<(f32, f32)>,
    thumb_raw_cache: HashMap<ThumbKey, Option<thumbs::RawThumb>>,
    thumb_gpu_cache: HashMap<ThumbKey, Option<ID2D1Bitmap>>,
    new_items: Vec<NewShellItem>,
    tabs: Vec<TabState>,
    active_tab: usize,
    closing_tab: Option<ClosingTab>,
    nav_start: Instant,
    nav_dir: f32,
    tab_switch_start: Instant,
    tab_from_x: f32,
    tab_from_w: f32,
    view_mode: ViewMode,
    sort_by: SortBy,
    sort_asc: bool,
    file_clip: Option<(Vec<String>, bool)>,
    recent_paths: Vec<String>,
    sidebar: Vec<SidebarEntry>,
    quick_folders: Vec<QuickFolder>,
    drives: Vec<DriveInfo>,
    focus: FocusField,
    addr_input: TextInput,
    theme: ThemeMode,
    shot_mode: bool,
    settings_open: bool,
    dragging_slider: Option<usize>,
    ctx_menu: Option<ContextMenu>,
    closing_ctx: Option<ClosingMenu>,
    rename: Option<RenameState>,
    last_click: Option<(usize, Instant)>,
    props_dialog: Option<PropsDialog>,
    dragging_props: Option<(f32, f32)>,
    status_toast: Option<(String, Instant)>,
    hover: HitZone,
    width: f32,
    height: f32,
    fonts: UiFonts,
}

thread_local! {
    static APP: RefCell<Option<AppState>> = const { RefCell::new(None) };
}

fn in_rect(r: D2D_RECT_F, x: f32, y: f32) -> bool {
    x >= r.left && x <= r.right && y >= r.top && y <= r.bottom
}

fn apply_window_chrome(hwnd: HWND, theme: ThemeMode, shot_mode: bool) {
    unsafe {
        let dark_mode: i32 = 1;
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &dark_mode as *const _ as _, size_of_val(&dark_mode) as u32);
        let corners = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, &corners as *const _ as _, size_of_val(&corners) as u32);
        let border_color: u32 = 0x00_2B_2B_32;
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_BORDER_COLOR, &border_color as *const _ as _, size_of_val(&border_color) as u32);
        if theme.is_meglass() {
            let _ = SetWindowDisplayAffinity(hwnd, if shot_mode { WDA_NONE } else { WDA_EXCLUDEFROMCAPTURE });
        } else {
            let _ = SetWindowDisplayAffinity(hwnd, WDA_NONE);
            let margins = MARGINS { cxLeftWidth: -1, cxRightWidth: -1, cyTopHeight: -1, cyBottomHeight: -1 };
            let _ = DwmExtendFrameIntoClientArea(hwnd, &margins);
            let backdrop = theme.classic_backdrop();
            let _ = DwmSetWindowAttribute(hwnd, DWMWA_SYSTEMBACKDROP_TYPE, &backdrop as *const _ as _, size_of_val(&backdrop) as u32);
            let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), theme.classic_window_alpha(), LWA_ALPHA);
        }
    }
}

fn relaunch_self() {
    if let Ok(exe) = env::current_exe() { let _ = Command::new(exe).spawn(); }
    unsafe { PostQuitMessage(0); }
}

impl AppState {
    fn tab(&self) -> &TabState { &self.tabs[self.active_tab] }
    fn tab_mut(&mut self) -> &mut TabState { &mut self.tabs[self.active_tab] }
    fn status_h(&self) -> f32 { if self.options.show_status_bar { STATUS_H } else { 0.0 } }
    fn view_layout(&self) -> ViewLayout { ViewLayout::compute(self.view_mode, self.main_card_rect(), self.tab().filtered.len()) }
    fn list_clip_rect(&self) -> D2D_RECT_F {
        let mc = self.main_card_rect();
        let lay = self.view_layout();
        D2D_RECT_F { left: mc.left + 2.0, top: lay.list_top, right: mc.right - 2.0, bottom: mc.bottom - 4.0 }
    }
    fn clamp_active_scroll(&mut self) { let max_s = self.view_layout().max_scroll(self.tab().filtered.len()); self.tab_mut().scroll = self.tab().scroll.clamp(0.0, max_s); }
    fn set_view_mode(&mut self, vm: ViewMode) { self.view_mode = vm; self.tab_mut().scroll = 0.0; self.trigger_nav_anim(1.0); save_config(self.theme, self.view_mode, &self.tab().current_path, &self.glass); }
    fn record_recent(&mut self, path: &str) { if path == THIS_PC_PATH || path.is_empty() { return; } self.recent_paths.retain(|p| !p.eq_ignore_ascii_case(path)); self.recent_paths.insert(0, path.to_string()); self.recent_paths.truncate(6); }
    fn trigger_nav_anim(&mut self, dir: f32) { self.nav_start = Instant::now(); self.nav_dir = dir; }
    fn show_toast(&mut self, msg: &str) { self.status_toast = Some((msg.to_string(), Instant::now())); }

    fn apply_options_dialog(&mut self) {
        if let Some(od) = &mut self.options_dialog {
            od.orig = od.pending;
            self.options = od.pending;
            save_options(&self.options);
        }
        let (sb, sa, opts) = (self.sort_by, self.sort_asc, self.options);
        for t in &mut self.tabs {
            t.refresh(sb, sa, opts);
        }
        self.clamp_active_scroll();
        self.show_toast("Options applied");
    }

    fn set_focus(&mut self, f: FocusField) {
        self.focus = f;
        if f != FocusField::Address { self.addr_input.blur(); }
        for (i, t) in self.tabs.iter_mut().enumerate() {
            if f == FocusField::Search && i == self.active_tab {
                t.search_input.focused = true;
                t.search_input.blink = Instant::now();
            } else {
                t.search_input.blur();
            }
        }
    }

    fn has_active_caret(&self) -> bool {
        self.addr_input.focused
            || self.tab().search_input.focused
            || self.rename.is_some()
            || self.props_dialog.as_ref().map(|p| !p.is_drive && p.name_input.focused).unwrap_or(false)
    }

    fn close_ctx_menu(&mut self) {
        if let Some(cm) = self.ctx_menu.take() {
            self.closing_ctx = Some(ClosingMenu { x: cm.x, y: cm.y, items: cm.items, start: Instant::now() });
        }
    }

    fn close_props_dialog(&mut self) {
        PropsDialog::cancel_pending_calc();
        self.props_dialog = None;
        self.dragging_props = None;
    }

    fn close_options_dialog(&mut self) {
        self.options_dialog = None;
        self.dragging_options = None;
    }

    fn is_animating(&self) -> bool {
        if self.nav_start.elapsed().as_secs_f32() < NAV_ANIM_SECS { return true; }
        if self.tab_switch_start.elapsed().as_secs_f32() < TAB_ANIM_SECS { return true; }
        if self.tabs.iter().any(|t| t.open_time.elapsed().as_secs_f32() < TAB_ANIM_SECS) { return true; }
        if self.closing_tab.as_ref().map(|ct| ct.start.elapsed().as_secs_f32() < TAB_ANIM_SECS * 0.85).unwrap_or(false) { return true; }
        if self.ctx_menu.as_ref().map(|cm| cm.is_animating()).unwrap_or(false) { return true; }
        if self.closing_ctx.as_ref().map(|cc| cc.is_animating()).unwrap_or(false) { return true; }
        if self.props_dialog.as_ref().map(|pd| pd.is_animating()).unwrap_or(false) { return true; }
        if self.options_dialog.as_ref().map(|od| od.is_animating()).unwrap_or(false) { return true; }
        false
    }

    fn active_drive_letter(&self) -> Option<String> {
        let tab = self.tab();
        if tab.is_this_pc() && !tab.recursive_active {
            if let Some(PcSelection::Drive(i)) = tab.pc_selected {
                return self.drives.get(i).and_then(|d| d.path.chars().next()).map(|c| format!("{c}:"));
            }
            return None;
        }
        drive_root_of(&tab.current_path).chars().next().map(|c| format!("{c}:"))
    }

    fn cmd_btn_rect(&self, i: usize) -> D2D_RECT_F {
        let mc = self.main_card_rect();
        let x = mc.left + 102.0 + i as f32 * 34.0;
        D2D_RECT_F { left: x, top: mc.top + 5.0, right: x + 28.0, bottom: mc.top + CMD_BAR_H - 5.0 }
    }

    fn cmd_btn_enabled(&self, i: usize) -> bool {
        let tab = self.tab();
        let is_pc = tab.is_this_pc() && !tab.recursive_active;
        let has_sel_file = !is_pc && tab.selected_count() > 0;
        let has_single_file = !is_pc && tab.selected_count() == 1;
        match i {
            0 | 1 | 5 => has_sel_file,
            2 => !is_pc && self.file_clip.is_some(),
            3 => has_single_file,
            4 => has_sel_file || tab.pc_selected.is_some(),
            6 | 7 | 8 => true,
            _ => false,
        }
    }

    fn open_cmd_dropdown(&mut self, i: usize, items: Vec<CtxEntry>) {
        let r = self.cmd_btn_rect(i);
        let h = ctx_menu_height(&items);
        let x = r.left.min((self.width - CTX_W - 8.0).max(8.0));
        let y = (r.bottom + 3.0).min((self.height - h - 8.0).max(8.0));
        self.settings_open = false;
        self.closing_ctx = None;
        let now = Instant::now();
        self.ctx_menu = Some(ContextMenu {
            x, y,
            target_path: self.tab().current_path.clone(),
            target_is_dir: true,
            items,
            open_sub: None,
            open_time: now,
            sub_open_time: now,
        });
    }

    fn ensure_visible(&mut self, fidx: usize) {
        let lay = self.view_layout();
        let count = self.tab().filtered.len();
        let r = lay.item_rect(fidx, self.tab().scroll);
        let top = lay.list_top + 4.0;
        let bottom = self.main_card_rect().bottom - 8.0;
        let delta = if r.top < top { r.top - top } else if r.bottom > bottom { r.bottom - bottom } else { 0.0 };
        if delta != 0.0 {
            let tab = self.tab_mut();
            tab.scroll = (tab.scroll + delta).clamp(0.0, lay.max_scroll(count));
        }
    }

    fn rename_hit_name(&self, fidx: usize, x: f32, y: f32) -> bool {
        let lay = self.view_layout();
        let r = lay.item_rect(fidx, self.tab().scroll);
        if !in_rect(r, x, y) { return false; }
        match self.view_mode {
            ViewMode::Details | ViewMode::SmallIcons | ViewMode::List => x >= r.left && x <= r.left + (r.right - r.left) * 0.55,
            ViewMode::Tiles | ViewMode::Content => x >= r.left + 52.0 && x <= r.right,
            ViewMode::ExtraLargeIcons => y >= r.top + 128.0,
            ViewMode::LargeIcons => y >= r.top + 94.0,
            ViewMode::MediumIcons => y >= r.top + 56.0,
        }
    }

    fn begin_rename(&mut self, fidx: usize) {
        self.last_click = None;
        let (name, path, is_dir) = {
            let tab = self.tab();
            let Some(&ei) = tab.filtered.get(fidx) else { return };
            let Some(entry) = tab.entries.get(ei) else { return };
            (entry.name.clone(), entry.full_path.clone(), entry.is_dir)
        };
        let stem = rename_stem(&name, is_dir);
        let ext = rename_ext(&name, is_dir);
        let caret = char_len(&stem);
        self.set_focus(FocusField::None);
        self.rename = Some(RenameState { fidx, path, is_dir, ext, input: stem, caret, replace_all: true, blink: Instant::now() });
        self.ensure_visible(fidx);
    }

    fn commit_rename(&mut self) {
        let Some(rn) = self.rename.take() else { return };
        let new_name = format!("{}{}", rn.input.trim(), rn.ext);
        let old_name = Path::new(&rn.path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        if !new_name.is_empty() && new_name != old_name {
            let _ = apply_rename(&rn.path, &new_name);
            let (sb, sa, opts) = (self.sort_by, self.sort_asc, self.options);
            self.tab_mut().refresh(sb, sa, opts);
            let tab = self.tab_mut();
            if let Some(pos) = tab.filtered.iter().position(|&ei| tab.entries[ei].name == new_name) {
                tab.selected = Some(pos);
            }
        }
    }

    fn cancel_rename(&mut self) { self.rename = None; }

    fn request_new_icons(&self, hwnd: HWND) {
        let mut reqs: Vec<(String, String)> = Vec::new();
        for ni in &self.new_items {
            let src = if ni.icon_path.is_empty() || ni.shell_handler {
                format!("__explorust_new__{}", ni.ext)
            } else {
                ni.icon_path.clone()
            };
            let key = format!("__newicon__{}", ni.ext);
            if self.thumb_raw_cache.contains_key(&ThumbKey { path: key.clone(), size: 32, icon_only: true }) { continue; }
            reqs.push((key, src));
        }
        for (key, src) in reqs {
            thumbs::request_as(hwnd, &key, &src, 32, true, false);
        }
    }

    fn panel_height(&self) -> f32 { if self.theme.is_meglass() { 366.0 } else { 164.0 } }
    fn main_card_rect(&self) -> D2D_RECT_F { D2D_RECT_F { left: SIDEBAR_W + 6.0, top: TOP_H + 4.0, right: self.width - 10.0, bottom: self.height - self.status_h() - 6.0 } }
    fn cmd_new_rect(&self) -> D2D_RECT_F { let mc = self.main_card_rect(); D2D_RECT_F { left: mc.left + 8.0, top: mc.top + 5.0, right: mc.left + 86.0, bottom: mc.top + CMD_BAR_H - 5.0 } }
    fn sidebar_row_y(i: usize) -> f32 { let extra = if i >= 6 { 14.0 } else { 0.0 }; TOP_H + 30.0 + i as f32 * 32.0 + extra }
    fn settings_btn_rect(&self) -> D2D_RECT_F { let sh = self.status_h(); D2D_RECT_F { left: 10.0, top: self.height - sh - 42.0, right: SIDEBAR_W - 10.0, bottom: self.height - sh - 10.0 } }
    fn quick_details_rect(&self) -> D2D_RECT_F { D2D_RECT_F { left: self.width - 66.0, top: self.height - STATUS_H + 4.0, right: self.width - 40.0, bottom: self.height - 4.0 } }
    fn quick_large_rect(&self) -> D2D_RECT_F { D2D_RECT_F { left: self.width - 36.0, top: self.height - STATUS_H + 4.0, right: self.width - 10.0, bottom: self.height - 4.0 } }
    fn win_btn_rect(&self, from_right: usize) -> D2D_RECT_F { let left = self.width - WIN_BTN_W * from_right as f32; D2D_RECT_F { left, top: 0.0, right: left + WIN_BTN_W, bottom: TAB_BAR_H - 4.0 } }
    fn base_tab_width(&self) -> f32 { let count = self.tabs.len().max(1) as f32; ((self.width - WIN_CTRLS_W - 96.0).max(160.0) / count - 8.0).clamp(92.0, 214.0) }
    fn tab_layout(&self) -> (Vec<D2D_RECT_F>, Option<(D2D_RECT_F, String, bool, f32)>, D2D_RECT_F) {
        let tw = self.base_tab_width();
        let mut rects = Vec::with_capacity(self.tabs.len());
        let (mut x, mut ghost) = (10.0, None);
        let closing_active = self.closing_tab.as_ref().and_then(|ct| {
            let p = ct.start.elapsed().as_secs_f32() / (TAB_ANIM_SECS * 0.85);
            if p < 1.0 { Some((ct, p)) } else { None }
        });
        for (i, tab) in self.tabs.iter().enumerate() {
            if let Some((ct, p)) = closing_active {
                if ct.slot == i {
                    let ease = 1.0 - ease_out_cubic(p);
                    let gw = (ct.start_w * ease).max(0.0);
                    ghost = Some((D2D_RECT_F { left: x, top: 6.0, right: x + gw, bottom: TAB_BAR_H }, ct.title.clone(), ct.is_pc, ease));
                    if gw > 1.0 { x += gw + 8.0 * ease; }
                }
            }
            let open_t = (tab.open_time.elapsed().as_secs_f32() / TAB_ANIM_SECS).clamp(0.0, 1.0);
            let cur_w = tw * if open_t < 1.0 { ease_out_back(open_t).max(0.15) } else { 1.0 };
            rects.push(D2D_RECT_F { left: x, top: 6.0, right: x + cur_w, bottom: TAB_BAR_H });
            x += cur_w + 8.0;
        }
        if let Some((ct, p)) = closing_active {
            if ct.slot >= self.tabs.len() {
                let ease = 1.0 - ease_out_cubic(p);
                let gw = (ct.start_w * ease).max(0.0);
                ghost = Some((D2D_RECT_F { left: x, top: 6.0, right: x + gw, bottom: TAB_BAR_H }, ct.title.clone(), ct.is_pc, ease));
                if gw > 1.0 { x += gw + 8.0 * ease; }
            }
        }
        (rects, ghost, D2D_RECT_F { left: x + 2.0, top: 7.0, right: x + 32.0, bottom: TAB_BAR_H - 5.0 })
    }
    fn tab_strip_end_x(&self) -> f32 { self.tab_layout().2.right + 6.0 }
    fn addr_rect(&self) -> D2D_RECT_F {
        let search_w = if self.width > 740.0 { 246.0 } else { 0.0 };
        D2D_RECT_F { left: 156.0, top: TAB_BAR_H + 6.0, right: (self.width - 12.0 - if search_w > 0.0 { search_w + 10.0 } else { 0.0 }).max(260.0), bottom: TAB_BAR_H + NAV_BAR_H - 6.0 }
    }
    fn build_breadcrumbs(&self) -> Vec<Crumb> {
        let ar = self.addr_rect();
        let (mut x, top, bot, max_r) = (ar.left + 38.0, ar.top + 4.0, ar.bottom - 4.0, ar.right - 36.0);
        let mut crumbs = Vec::new();
        let pc_w = self.fonts.measure_width(&self.fonts.body, "This PC") + 16.0;
        crumbs.push(Crumb { label: "This PC".to_string(), path: THIS_PC_PATH.to_string(), rect: D2D_RECT_F { left: x, top, right: (x + pc_w).min(max_r), bottom: bot } });
        x += pc_w + 18.0;
        let cur = &self.tab().current_path;
        if cur != THIS_PC_PATH {
            let mut accum = String::new();
            for (idx, part) in cur.split('\\').enumerate() {
                if part.is_empty() { continue; }
                let (label, full) = if idx == 0 && part.ends_with(':') {
                    accum = format!("{part}\\");
                    (if part.eq_ignore_ascii_case("C:") { format!("Local Disk ({part})") } else { format!("New Volume ({part})") }, accum.clone())
                } else {
                    if !accum.ends_with('\\') { accum.push('\\'); }
                    accum.push_str(part);
                    (part.to_string(), accum.clone())
                };
                if x >= max_r - 20.0 { break; }
                let w = self.fonts.measure_width(&self.fonts.body, &label) + 16.0;
                crumbs.push(Crumb { label, path: full, rect: D2D_RECT_F { left: x, top, right: (x + w).min(max_r), bottom: bot } });
                x += w + 18.0;
            }
        }
        crumbs
    }
    fn addr_dropdown_rect(&self) -> Option<D2D_RECT_F> {
        if self.focus != FocusField::Address || !self.options.show_recent_paths || self.recent_paths.is_empty() { return None; }
        let ar = self.addr_rect();
        Some(D2D_RECT_F { left: ar.left, top: ar.bottom + 3.0, right: ar.right, bottom: ar.bottom + 3.0 + 8.0 + self.recent_paths.len() as f32 * 32.0 })
    }
    fn search_rect(&self) -> Option<D2D_RECT_F> {
        if self.width <= 740.0 { return None; }
        let ar = self.addr_rect();
        Some(D2D_RECT_F { left: ar.right + 10.0, top: TAB_BAR_H + 6.0, right: self.width - 12.0, bottom: TAB_BAR_H + NAV_BAR_H - 6.0 })
    }
    fn theme_btn_rect(&self) -> D2D_RECT_F { let mc = self.main_card_rect(); D2D_RECT_F { left: mc.right - THEME_BTN_W - 10.0, top: mc.top + 6.0, right: mc.right - 10.0, bottom: mc.top + CMD_BAR_H - 6.0 } }
    fn shot_btn_rect(&self) -> Option<D2D_RECT_F> { if !self.theme.is_meglass() { return None; } let tb = self.theme_btn_rect(); Some(D2D_RECT_F { left: tb.left - SHOT_BTN_W - 8.0, top: tb.top, right: tb.left - 8.0, bottom: tb.bottom }) }
    fn panel_rect(&self) -> D2D_RECT_F { let mc = self.main_card_rect(); let ph = self.panel_height(); let left = (mc.right - PANEL_W - 10.0).max(12.0); let top = (mc.top + CMD_BAR_H + 6.0).min((self.height - ph - 12.0).max(12.0)); D2D_RECT_F { left, top, right: left + PANEL_W, bottom: top + ph } }
    fn preset_rect(&self, i: usize) -> D2D_RECT_F { let pr = self.panel_rect(); let (col, row) = (i % 2, i / 2); let bw = (PANEL_W - 36.0) / 2.0; let (x, y) = (pr.left + 14.0 + col as f32 * (bw + 8.0), pr.top + 46.0 + row as f32 * 36.0); D2D_RECT_F { left: x, top: y, right: x + bw, bottom: y + 29.0 } }
    fn slider_rect(&self, i: usize) -> D2D_RECT_F { let pr = self.panel_rect(); let y = pr.top + 170.0 + i as f32 * 48.0; D2D_RECT_F { left: pr.left + 16.0, top: y + 24.0, right: pr.right - 16.0, bottom: y + 31.0 } }
    fn update_slider(&mut self, i: usize, x: f32) { let sr = self.slider_rect(i); let t = ((x - sr.left) / (sr.right - sr.left)).clamp(0.0, 1.0); match i { 0 => self.glass.frost = t, 1 => self.glass.refraction = t, 2 => self.glass.saturation = t * 2.2, 3 => self.glass.tint = t, _ => {} } }
    fn this_pc_folder_rect(&self, i: usize) -> D2D_RECT_F { let mc = self.main_card_rect(); let cols = (((mc.right - mc.left - 36.0).max(220.0) + 12.0) / 228.0).floor().max(1.0) as usize; let (col, row) = (i % cols, i / cols); let (x, y) = (mc.left + 18.0 + col as f32 * 228.0, mc.top + CMD_BAR_H + 44.0 + row as f32 * 66.0); D2D_RECT_F { left: x, top: y, right: x + 216.0, bottom: y + 54.0 } }
    fn this_pc_drive_rect(&self, i: usize) -> D2D_RECT_F { let mc = self.main_card_rect(); let avail = (mc.right - mc.left - 36.0).max(220.0); let f_cols = ((avail + 12.0) / 228.0).floor().max(1.0) as usize; let f_rows = (self.quick_folders.len() + f_cols - 1) / f_cols; let d_cols = ((avail + 12.0) / 260.0).floor().max(1.0) as usize; let (col, row) = (i % d_cols, i / d_cols); let (x, y) = (mc.left + 18.0 + col as f32 * 260.0, mc.top + CMD_BAR_H + 44.0 + f_rows as f32 * 66.0 + 42.0 + row as f32 * 82.0); D2D_RECT_F { left: x, top: y, right: x + 248.0, bottom: y + 70.0 } }

    fn open_context_menu(&mut self, x: f32, y: f32, target_path: String, target_is_dir: bool, is_empty_space: bool) {
        self.settings_open = false;
        self.closing_ctx = None;
        self.ctx_menu = Some(build_context_menu(x, y, self.width, self.height, target_path, target_is_dir, is_empty_space, self.file_clip.is_some(), self.view_mode, self.sort_by, self.sort_asc, &self.new_items));
    }

    fn open_new_dropdown(&mut self) {
        let is_pc = self.tab().is_this_pc();
        let nr = self.cmd_new_rect();
        let items = build_new_entries(&self.new_items, !is_pc);
        let h = ctx_menu_height(&items);
        self.settings_open = false;
        self.closing_ctx = None;
        let now = Instant::now();
        self.ctx_menu = Some(ContextMenu {
            x: nr.left,
            y: (nr.bottom + 3.0).min((self.height - h - 8.0).max(8.0)),
            target_path: self.tab().current_path.clone(),
            target_is_dir: true,
            items,
            open_sub: None,
            open_time: now,
            sub_open_time: now,
        });
    }

    fn hit_test(&self, x: f32, y: f32) -> HitZone {
        if let Some(od) = &self.options_dialog { return HitZone::Options(od.hit_test(self.width, self.height, x, y)); }
        if let Some(pd) = &self.props_dialog { return HitZone::Props(pd.hit_test(self.width, self.height, x, y)); }
        if let Some(cm) = &self.ctx_menu {
            if let Some((sr, sitems)) = submenu_rect(cm, &self.fonts, self.width, self.height) {
                if in_rect(sr, x, y) { return hit_list(sitems, sr.top, y).map(HitZone::SubItem).unwrap_or(HitZone::None); }
            }
            let mr = D2D_RECT_F { left: cm.x, top: cm.y, right: cm.x + CTX_W, bottom: cm.y + ctx_menu_height(&cm.items) };
            if in_rect(mr, x, y) { if let Some(idx) = hit_list(&cm.items, mr.top, y) { return HitZone::CtxItem(idx); } }
            return HitZone::None;
        }
        if y >= 0.0 && y < TAB_BAR_H {
            if in_rect(self.win_btn_rect(1), x, y) { return HitZone::WinClose; }
            if in_rect(self.win_btn_rect(2), x, y) { return HitZone::WinMax; }
            if in_rect(self.win_btn_rect(3), x, y) { return HitZone::WinMin; }
        }
        if let Some(dr) = self.addr_dropdown_rect() {
            if in_rect(dr, x, y) {
                let idx = ((y - dr.top - 4.0) / 32.0).floor() as isize;
                if idx >= 0 && (idx as usize) < self.recent_paths.len() { return HitZone::AddrRecent(idx as usize); }
            }
        }
        if self.settings_open {
            if in_rect(self.theme_btn_rect(), x, y) { return HitZone::ThemeBtn; }
            if let Some(sb) = self.shot_btn_rect() { if in_rect(sb, x, y) { return HitZone::BtnShot; } }
            if in_rect(self.settings_btn_rect(), x, y) { return HitZone::SidebarSettings; }
            if in_rect(self.panel_rect(), x, y) {
                for i in 0..ALL_THEMES.len() { if in_rect(self.preset_rect(i), x, y) { return HitZone::ThemePreset(i); } }
                if self.theme.is_meglass() {
                    for i in 0..4 {
                        let sr = self.slider_rect(i);
                        if x >= sr.left - 10.0 && x <= sr.right + 10.0 && y >= sr.top - 12.0 && y <= sr.bottom + 12.0 { return HitZone::PanelSlider(i); }
                    }
                }
            }
            return HitZone::None;
        }
        self.hit_test_base(x, y)
    }

    fn hit_test_base(&self, x: f32, y: f32) -> HitZone {
        if self.options.show_status_bar {
            if in_rect(self.quick_details_rect(), x, y) { return HitZone::QuickViewDetails; }
            if in_rect(self.quick_large_rect(), x, y) { return HitZone::QuickViewLarge; }
        }
        if y >= 0.0 && y < TAB_BAR_H {
            if in_rect(self.win_btn_rect(1), x, y) { return HitZone::WinClose; }
            if in_rect(self.win_btn_rect(2), x, y) { return HitZone::WinMax; }
            if in_rect(self.win_btn_rect(3), x, y) { return HitZone::WinMin; }
            let (tab_rects, _, add_r) = self.tab_layout();
            for (i, tr) in tab_rects.iter().enumerate() {
                if in_rect(*tr, x, y) {
                    if self.tabs.len() > 1 && x >= tr.right - 26.0 && x <= tr.right - 4.0 { return HitZone::TabClose(i); }
                    return HitZone::Tab(i);
                }
            }
            if in_rect(add_r, x, y) { return HitZone::TabAdd; }
            return HitZone::None;
        }
        if y >= TAB_BAR_H + 6.0 && y <= TAB_BAR_H + NAV_BAR_H - 6.0 {
            if x >= 12.0 && x < 44.0 { return HitZone::BtnBack; }
            if x >= 46.0 && x < 78.0 { return HitZone::BtnForward; }
            if x >= 80.0 && x < 112.0 { return HitZone::BtnUp; }
            if x >= 114.0 && x < 146.0 { return HitZone::BtnRefresh; }
        }
        let ar = self.addr_rect();
        if in_rect(ar, x, y) {
            if self.focus == FocusField::Address { return if x >= ar.right - 28.0 { HitZone::AddrClear } else { HitZone::AddressBarEmpty }; }
            for (i, c) in self.build_breadcrumbs().iter().enumerate() { if in_rect(c.rect, x, y) { return HitZone::Breadcrumb(i); } }
            return HitZone::AddressBarEmpty;
        }
        if let Some(sr) = self.search_rect() {
            if in_rect(sr, x, y) { return if !self.tab().search_input.text.is_empty() && x >= sr.right - 28.0 { HitZone::SearchClear } else { HitZone::SearchBox }; }
        }
        if in_rect(self.cmd_new_rect(), x, y) { return HitZone::CmdNew; }
        let cmd_limit = self.shot_btn_rect().map(|r| r.left).unwrap_or(self.theme_btn_rect().left) - 12.0;
        for i in 0..9 {
            let r = self.cmd_btn_rect(i);
            if r.right < cmd_limit && in_rect(r, x, y) { return HitZone::CmdBtn(i); }
        }
        if let Some(sb) = self.shot_btn_rect() { if in_rect(sb, x, y) { return HitZone::BtnShot; } }
        if in_rect(self.theme_btn_rect(), x, y) { return HitZone::ThemeBtn; }
        if in_rect(self.settings_btn_rect(), x, y) { return HitZone::SidebarSettings; }
        if x >= 10.0 && x <= SIDEBAR_W - 10.0 && y >= TOP_H && y < self.height - self.status_h() - 46.0 {
            for i in 0..self.sidebar.len() { let ry = Self::sidebar_row_y(i); if y >= ry && y <= ry + 29.0 { return HitZone::SidebarItem(i); } }
        }
        if self.tab().is_this_pc() && !self.tab().recursive_active && !self.tab().searching {
            for i in 0..self.quick_folders.len() { if in_rect(self.this_pc_folder_rect(i), x, y) { return HitZone::ThisPcFolder(i); } }
            for i in 0..self.drives.len() { if in_rect(self.this_pc_drive_rect(i), x, y) { return HitZone::ThisPcDrive(i); } }
            return HitZone::None;
        }
        let mc = self.main_card_rect();
        let lay = self.view_layout();
        if x >= mc.left + 4.0 && x <= mc.right - 4.0 && y >= lay.list_top && y < mc.bottom - 4.0 {
            if let Some(idx) = lay.hit_index(x, y, self.tab().scroll, self.tab().filtered.len()) { return HitZone::FileRow(idx); }
            return HitZone::ListEmpty;
        }
        HitZone::None
    }

    fn navigate_active(&mut self, path: &str, push_history: bool, dir: f32) -> bool {
        self.last_click = None;
        let (sb, sa, opts) = (self.sort_by, self.sort_asc, self.options);
        if self.tab_mut().navigate(path, push_history, sb, sa, opts) {
            self.record_recent(path);
            self.trigger_nav_anim(dir);
            return true;
        }
        false
    }
    fn switch_tab(&mut self, i: usize) {
        if i >= self.tabs.len() || i == self.active_tab { return; }
        let (rects, _, _) = self.tab_layout();
        if let Some(old_r) = rects.get(self.active_tab) { self.tab_from_x = old_r.left; self.tab_from_w = old_r.right - old_r.left; }
        let dir = if i > self.active_tab { 1.0 } else { -1.0 };
        self.active_tab = i;
        self.tab_switch_start = Instant::now();
        self.trigger_nav_anim(dir);
        self.set_focus(FocusField::None);
    }
    fn add_tab_at(&mut self, path: &str) {
        let (rects, _, _) = self.tab_layout();
        if let Some(old_r) = rects.get(self.active_tab) { self.tab_from_x = old_r.left; self.tab_from_w = old_r.right - old_r.left; }
        self.tabs.push(TabState::new(path, self.sort_by, self.sort_asc, self.options));
        self.active_tab = self.tabs.len() - 1;
        self.tab_switch_start = Instant::now();
        self.trigger_nav_anim(1.0);
        self.set_focus(FocusField::None);
    }
    fn close_tab(&mut self, i: usize) {
        if self.tabs.len() <= 1 || i >= self.tabs.len() { return; }
        let (rects, _, _) = self.tab_layout();
        let old_w = rects.get(i).map(|r| r.right - r.left).unwrap_or(160.0);
        if let Some(act_r) = rects.get(self.active_tab) { self.tab_from_x = act_r.left; self.tab_from_w = act_r.right - act_r.left; }
        let removed = self.tabs.remove(i);
        self.closing_tab = Some(ClosingTab { slot: i, title: removed.title(), is_pc: removed.is_this_pc(), start_w: old_w, start: Instant::now() });
        if self.active_tab >= self.tabs.len() { self.active_tab = self.tabs.len() - 1; } else if i < self.active_tab { self.active_tab -= 1; }
        self.tab_switch_start = Instant::now();
        self.trigger_nav_anim(-1.0);
        self.set_focus(FocusField::None);
    }
}

fn ensure_anim_timer(hwnd: HWND) {
    if APP.with(|c| c.borrow().as_ref().map(|s| !s.theme.is_meglass() && s.is_animating()).unwrap_or(false)) {
        unsafe { let _ = SetTimer(Some(hwnd), TIMER_ANIM, 12, None); }
    }
}

fn sync_caret_timer(hwnd: HWND) {
    let active = APP.with(|c| c.borrow().as_ref().map(|s| s.has_active_caret()).unwrap_or(false));
    unsafe {
        if active { let _ = SetTimer(Some(hwnd), TIMER_CARET, 530, None); }
        else { let _ = KillTimer(Some(hwnd), TIMER_CARET); }
    }
}

fn schedule_live_search(hwnd: HWND) {
    unsafe { let _ = KillTimer(Some(hwnd), TIMER_SEARCH); let _ = SetTimer(Some(hwnd), TIMER_SEARCH, 220, None); }
}

fn repaint(hwnd: HWND) {
    unsafe { let _ = InvalidateRect(Some(hwnd), None, false); }
}

fn init_app(hwnd: HWND, cfg: SavedConfig) -> Result<AppState> {
    let mut rc = RECT::default();
    unsafe { let _ = GetClientRect(hwnd, &mut rc); }
    let (w, h) = ((rc.right - rc.left).max(1) as u32, (rc.bottom - rc.top).max(1) as u32);
    let backend = if cfg.active.is_meglass() {
        RenderBackend::MeGlass(MeGlassEngine::new(hwnd, w, h)?)
    } else {
        RenderBackend::Classic(ClassicBackend::new(hwnd)?)
    };
    let opts = load_options();
    let start_path = if opts.open_to_this_pc { THIS_PC_PATH } else { &cfg.last_path };
    let fonts = UiFonts::new()?;
    let (quick_folders, drives) = (build_quick_folders(), load_drives());
    let sidebar = build_sidebar(&quick_folders, &drives);
    let mut recent_paths = Vec::new();
    if cfg.last_path != THIS_PC_PATH { recent_paths.push(cfg.last_path.clone()); }
    for q in &quick_folders { if recent_paths.len() < 5 && !recent_paths.contains(&q.path) { recent_paths.push(q.path.clone()); } }
    let now = Instant::now();
    Ok(AppState {
        backend,
        glass: cfg.meglass,
        options: opts,
        options_dialog: None,
        dragging_options: None,
        thumb_raw_cache: HashMap::new(),
        thumb_gpu_cache: HashMap::new(),
        new_items: load_shell_new_items(),
        tabs: vec![TabState::new(start_path, SortBy::Name, true, opts)],
        active_tab: 0,
        closing_tab: None,
        nav_start: now,
        nav_dir: 1.0,
        tab_switch_start: now,
        tab_from_x: 10.0,
        tab_from_w: 180.0,
        view_mode: cfg.view_mode,
        sort_by: SortBy::Name,
        sort_asc: true,
        file_clip: None,
        recent_paths,
        sidebar,
        quick_folders,
        drives,
        focus: FocusField::None,
        addr_input: TextInput::new(String::new()),
        theme: cfg.active,
        shot_mode: false,
        settings_open: false,
        dragging_slider: None,
        ctx_menu: None,
        closing_ctx: None,
        rename: None,
        last_click: None,
        props_dialog: None,
        dragging_props: None,
        status_toast: None,
        hover: HitZone::None,
        width: w as f32,
        height: h as f32,
        fonts,
    })
}

fn render_frame(hwnd: HWND) {
    let is_max = unsafe { IsZoomed(hwnd).as_bool() };
    APP.with(|cell| {
        if let Some(state) = cell.borrow_mut().as_mut() {
            if let Some(ct) = &state.closing_tab { if ct.start.elapsed().as_secs_f32() >= TAB_ANIM_SECS * 0.85 { state.closing_tab = None; } }
            if let Some(cc) = &state.closing_ctx { if cc.start.elapsed().as_secs_f32() >= CTX_CLOSE_SECS { state.closing_ctx = None; } }
            if let Some((_, ts)) = &state.status_toast { if ts.elapsed().as_secs_f32() >= 2.2 { state.status_toast = None; } }
            if let RenderBackend::Classic(c) = &state.backend {
                if c.rt.is_none() {
                    state.thumb_gpu_cache.clear();
                    if let Some(pd) = &mut state.props_dialog { pd.donut_gpu = None; }
                }
            }

            let opts = state.options;
            let (w, h, theme, ca, glass, shot_mode, view_mode) = (state.width, state.height, state.theme, state.theme.card_alpha(), state.glass, state.shot_mode, state.view_mode);
            let (mc, cmd_new_r, lay, set_r, qd_r, ql_r, ar, sr, sb, tb, pr) = (state.main_card_rect(), state.cmd_new_rect(), state.view_layout(), state.settings_btn_rect(), state.quick_details_rect(), state.quick_large_rect(), state.addr_rect(), state.search_rect(), state.shot_btn_rect(), state.theme_btn_rect(), state.panel_rect());
            let (w_min_r, w_max_r, w_cls_r) = (state.win_btn_rect(3), state.win_btn_rect(2), state.win_btn_rect(1));
            let cmd_enabled: [bool; 9] = std::array::from_fn(|i| state.cmd_btn_enabled(i));
            let (crumbs, addr_dd) = (state.build_breadcrumbs(), state.addr_dropdown_rect());
            let (tab_rects, ghost_tab, add_r) = state.tab_layout();
            let tab_meta: Vec<(D2D_RECT_F, String, bool, bool, f32)> = (0..state.tabs.len()).map(|i| {
                let ot = (state.tabs[i].open_time.elapsed().as_secs_f32() / TAB_ANIM_SECS).clamp(0.0, 1.0);
                (tab_rects[i], state.tabs[i].title(), state.tabs[i].is_this_pc(), i == state.active_tab, ease_out_cubic(ot))
            }).collect();
            let active_pill_rect = {
                let target = tab_rects[state.active_tab];
                let b = ease_out_back((state.tab_switch_start.elapsed().as_secs_f32() / TAB_ANIM_SECS).clamp(0.0, 1.0));
                let px = state.tab_from_x + (target.left - state.tab_from_x) * b;
                let pw = (state.tab_from_w + ((target.right - target.left) - state.tab_from_w) * b).max(20.0);
                D2D_RECT_F { left: px, top: target.top, right: px + pw, bottom: target.bottom }
            };
            let (nav_elapsed, nav_dir) = (state.nav_start.elapsed().as_secs_f32(), state.nav_dir);
            let folder_rects: Vec<D2D_RECT_F> = (0..state.quick_folders.len()).map(|i| state.this_pc_folder_rect(i)).collect();
            let drive_rects: Vec<D2D_RECT_F> = (0..state.drives.len()).map(|i| state.this_pc_drive_rect(i)).collect();
            let preset_rects: Vec<D2D_RECT_F> = (0..ALL_THEMES.len()).map(|i| state.preset_rect(i)).collect();
            let slider_rects: Vec<D2D_RECT_F> = (0..4).map(|i| state.slider_rect(i)).collect();

            let (hover, focus) = (state.hover, state.focus);
            let hover_ctx_item = match hover { HitZone::CtxItem(i) => Some(i), _ => None };
            let hover_sub_item = match hover { HitZone::SubItem(i) => Some(i), _ => None };
            let props_hover = match hover { HitZone::Props(ph) => ph, _ => PropsHit::None };
            let options_hover = match hover { HitZone::Options(oh) => oh, _ => OptionsHit::None };
            let status_toast = state.status_toast.clone();
            let active_idx = state.active_tab;
            let active_tab = &mut state.tabs[active_idx];
            let addr_input = &mut state.addr_input;
            let (recent_paths, settings_open, sidebar, quick_folders, drives, ctx_menu, closing_ctx, fonts) = (&state.recent_paths, state.settings_open, &state.sidebar, &state.quick_folders, &state.drives, &state.ctx_menu, &state.closing_ctx, &state.fonts);
            let rename_st = state.rename.clone();
            let props_dialog = &mut state.props_dialog;
            let options_dialog = &state.options_dialog;
            let raw_cache = &state.thumb_raw_cache;
            let gpu_cache = &mut state.thumb_gpu_cache;

            let mut draw_all = |ctx: &ID2D1RenderTarget| {
                if !theme.is_meglass() { unsafe { ctx.Clear(Some(&rgba(0.035, 0.038, 0.048, theme.classic_base_alpha()))); } }
                let Some(p) = Painter::new(ctx) else { return };

                let (card_bg, pill_bg) = (rgba(0.04, 0.044, 0.06, ca), rgba(0.04, 0.045, 0.06, (ca * 0.65).max(0.20)));
                let (border, border_hi, divider, hover_bg, select_bg) = (rgba(1.0, 1.0, 1.0, 0.13), rgba(1.0, 1.0, 1.0, 0.28), rgba(1.0, 1.0, 1.0, 0.09), rgba(1.0, 1.0, 1.0, 0.10), rgba(1.0, 1.0, 1.0, 0.15));
                let accent = if theme.is_meglass() { rgba(1.0, 0.48, 0.18, 1.0) } else { rgba(0.32, 0.72, 1.0, 1.0) };
                let blue = rgba(0.18, 0.56, 0.96, 1.0);
                let (text_hi, text_mid, text_dim) = (rgba(0.98, 0.98, 0.99, 1.0), rgba(0.86, 0.88, 0.92, 0.92), rgba(0.72, 0.75, 0.82, 0.72));

                // ۱. نوار تب‌ها + کنترل پنجره
                p.draw_rr(active_pill_rect, 9.0, card_bg, border_hi);
                p.fill_rect(active_pill_rect.left + 12.0, active_pill_rect.top + 0.8, active_pill_rect.right - 12.0, active_pill_rect.top + 1.6, rgba(1.0, 1.0, 1.0, 0.24));
                if let Some((gr, gtitle, gpc, ga)) = &ghost_tab {
                    if gr.right - gr.left > 8.0 {
                        p.draw_rr(*gr, 9.0, with_alpha(hover_bg, *ga), with_alpha(border, *ga));
                        if gr.right - gr.left > 34.0 { p.text(if *gpc { IC_DESKTOP } else { IC_DOC }, &fonts.icon_sm, D2D_RECT_F { left: gr.left + 8.0, top: gr.top, right: gr.left + 32.0, bottom: gr.bottom }, with_alpha(text_dim, *ga)); }
                        if gr.right - gr.left > 56.0 { p.text(gtitle, &fonts.semi, D2D_RECT_F { left: gr.left + 34.0, top: gr.top, right: gr.right - 10.0, bottom: gr.bottom }, with_alpha(text_mid, *ga)); }
                    }
                }
                for (i, (tr, title, is_pc, active, alpha)) in tab_meta.iter().enumerate() {
                    let tw = tr.right - tr.left;
                    if !*active && (hover == HitZone::Tab(i) || hover == HitZone::TabClose(i)) { p.fill_rr(*tr, 9.0, with_alpha(hover_bg, *alpha)); }
                    if tw > 34.0 { p.text(if *is_pc { IC_DESKTOP } else { IC_DOC }, &fonts.icon_sm, D2D_RECT_F { left: tr.left + 8.0, top: tr.top, right: tr.left + 32.0, bottom: tr.bottom }, with_alpha(if *active { accent } else { text_dim }, *alpha)); }
                    if tw > 62.0 { p.text(title, &fonts.semi, D2D_RECT_F { left: tr.left + 34.0, top: tr.top, right: (tr.right - 26.0).max(tr.left + 34.0), bottom: tr.bottom }, with_alpha(if *active { text_hi } else { text_mid }, *alpha)); }
                    if tab_meta.len() > 1 && tw > 58.0 {
                        let cr = D2D_RECT_F { left: tr.right - 24.0, top: tr.top + 5.0, right: tr.right - 5.0, bottom: tr.bottom - 5.0 };
                        if hover == HitZone::TabClose(i) { p.fill_rr(cr, 5.0, rgba(1.0, 1.0, 1.0, 0.16)); }
                        p.text(IC_CLOSE, &fonts.icon_sm, cr, with_alpha(text_dim, *alpha));
                    }
                }
                p.draw_rr(add_r, 15.0, if hover == HitZone::TabAdd { hover_bg } else { pill_bg }, border);
                p.text(IC_ADD, &fonts.icon_sm, add_r, text_hi);

                if hover == HitZone::WinMin { p.fill_rect(w_min_r.left, w_min_r.top, w_min_r.right, w_min_r.bottom, rgba(1.0, 1.0, 1.0, 0.10)); }
                if hover == HitZone::WinMax { p.fill_rect(w_max_r.left, w_max_r.top, w_max_r.right, w_max_r.bottom, rgba(1.0, 1.0, 1.0, 0.10)); }
                if hover == HitZone::WinClose { p.fill_rect(w_cls_r.left, w_cls_r.top, w_cls_r.right, w_cls_r.bottom, rgba(0.77, 0.17, 0.11, 1.0)); }
                p.text(IC_WIN_MIN, &fonts.icon_win, w_min_r, text_hi);
                p.text(if is_max { IC_WIN_RESTORE } else { IC_WIN_MAX }, &fonts.icon_win, w_max_r, text_hi);
                p.text(IC_WIN_CLOSE, &fonts.icon_win, w_cls_r, text_hi);

                // ۲. ناوبری، Address Bar و Search Box
                for (zone, x, glyph, enabled) in [
                    (HitZone::BtnBack, 12.0, IC_BACK, active_tab.history_idx > 0),
                    (HitZone::BtnForward, 46.0, IC_FORWARD, active_tab.history_idx + 1 < active_tab.history.len()),
                    (HitZone::BtnUp, 80.0, IC_UP, !active_tab.is_this_pc()),
                    (HitZone::BtnRefresh, 114.0, IC_REFRESH, true),
                ] {
                    let r = D2D_RECT_F { left: x, top: TAB_BAR_H + 6.0, right: x + 32.0, bottom: TAB_BAR_H + NAV_BAR_H - 6.0 };
                    if enabled && hover == zone { p.fill_rr(r, 7.0, hover_bg); }
                    p.text(glyph, &fonts.icon_sm, r, if enabled { text_hi } else { rgba(1.0, 1.0, 1.0, 0.28) });
                }

                let addr_focused = focus == FocusField::Address;
                p.draw_rr(ar, 10.0, if addr_focused { rgba(0.05, 0.06, 0.09, 0.94) } else { pill_bg }, if addr_focused { accent } else { border });
                if addr_focused {
                    addr_input.draw(&p, fonts, &fonts.body, D2D_RECT_F { left: ar.left + 14.0, top: ar.top, right: ar.right - 32.0, bottom: ar.bottom }, text_hi, 1.0);
                    let clr_r = D2D_RECT_F { left: ar.right - 28.0, top: ar.top + 5.0, right: ar.right - 6.0, bottom: ar.bottom - 5.0 };
                    if hover == HitZone::AddrClear { p.fill_rr(clr_r, 5.0, hover_bg); }
                    p.text(IC_CLOSE, &fonts.icon_sm, clr_r, text_mid);
                } else {
                    p.text(IC_DESKTOP, &fonts.icon_sm, D2D_RECT_F { left: ar.left + 8.0, top: ar.top, right: ar.left + 32.0, bottom: ar.bottom }, text_mid);
                    for (i, c) in crumbs.iter().enumerate() {
                        p.text(IC_CHEVRON_RIGHT, &fonts.icon_sm, D2D_RECT_F { left: c.rect.left - 16.0, top: ar.top, right: c.rect.left - 2.0, bottom: ar.bottom }, text_dim);
                        let is_hov = hover == HitZone::Breadcrumb(i);
                        if is_hov { p.fill_rr(c.rect, 6.0, rgba(1.0, 1.0, 1.0, 0.14)); }
                        p.text(&c.label, &fonts.body, D2D_RECT_F { left: c.rect.left + 8.0, top: c.rect.top, right: c.rect.right - 6.0, bottom: c.rect.bottom }, if is_hov || i + 1 == crumbs.len() { text_hi } else { text_mid });
                    }
                }

                if let Some(sr) = sr {
                    let s_focused = focus == FocusField::Search;
                    p.draw_rr(sr, 10.0, if s_focused { rgba(0.05, 0.06, 0.09, 0.94) } else { pill_bg }, if s_focused { accent } else { border });
                    p.text(IC_SEARCH, &fonts.icon_sm, D2D_RECT_F { left: sr.left + 6.0, top: sr.top, right: sr.left + 30.0, bottom: sr.bottom }, text_dim);
                    let st_r = D2D_RECT_F { left: sr.left + 32.0, top: sr.top, right: sr.right - 28.0, bottom: sr.bottom };
                    if !active_tab.search_input.text.is_empty() || s_focused {
                        active_tab.search_input.draw(&p, fonts, &fonts.small, st_r, text_hi, 1.0);
                    } else {
                        p.text(&format!("Search {}", active_tab.title()), &fonts.small, st_r, text_dim);
                    }
                    if !active_tab.search_input.text.is_empty() {
                        let cr = D2D_RECT_F { left: sr.right - 26.0, top: sr.top + 5.0, right: sr.right - 5.0, bottom: sr.bottom - 5.0 };
                        if hover == HitZone::SearchClear { p.fill_rr(cr, 5.0, hover_bg); }
                        p.text(IC_CLOSE, &fonts.icon_sm, cr, text_mid);
                    }
                }

                // ۳. سایدبار
                p.text("Pinned", &fonts.small, D2D_RECT_F { left: 20.0, top: TOP_H + 8.0, right: SIDEBAR_W - 10.0, bottom: TOP_H + 26.0 }, text_dim);
                let sep_y = TOP_H + 30.0 + 6.0 * 32.0 + 6.0;
                p.fill_rect(18.0, sep_y, SIDEBAR_W - 18.0, sep_y + 1.0, divider);
                for (i, item) in sidebar.iter().enumerate() {
                    let ry = AppState::sidebar_row_y(i);
                    let r = D2D_RECT_F { left: 10.0, top: ry, right: SIDEBAR_W - 10.0, bottom: ry + 29.0 };
                    let active = active_tab.current_path.eq_ignore_ascii_case(&item.path);
                    if active { p.draw_rr(r, 9.0, select_bg, border_hi); } else if hover == HitZone::SidebarItem(i) { p.fill_rr(r, 9.0, hover_bg); }
                    p.text(item.icon, &fonts.icon_md, D2D_RECT_F { left: r.left + 8.0, top: ry, right: r.left + 32.0, bottom: ry + 29.0 }, item.accent);
                    p.text(item.label, &fonts.body, D2D_RECT_F { left: r.left + 38.0, top: ry, right: r.right - 8.0, bottom: ry + 29.0 }, if active { text_hi } else { text_mid });
                }
                if settings_open || hover == HitZone::SidebarSettings {
                    p.draw_rr(set_r, 9.0, if settings_open { rgba(accent.r, accent.g, accent.b, 0.22) } else { hover_bg }, if settings_open { accent } else { border });
                }
                p.text(IC_SETTINGS, &fonts.icon_md, D2D_RECT_F { left: set_r.left + 8.0, top: set_r.top, right: set_r.left + 32.0, bottom: set_r.bottom }, if settings_open { accent } else { text_mid });
                p.text("Appearance", &fonts.body, D2D_RECT_F { left: set_r.left + 38.0, top: set_r.top, right: set_r.right - 8.0, bottom: set_r.bottom }, text_hi);

                // ۴. کارت اصلی + نوار فرمان فعال
                p.draw_rr(mc, 14.0, card_bg, border);
                p.fill_rect(mc.left + 14.0, mc.top + 0.8, mc.right - 14.0, mc.top + 1.6, rgba(1.0, 1.0, 1.0, 0.16));
                let cb_mid = mc.top + CMD_BAR_H;
                if hover == HitZone::CmdNew { p.fill_rr(cmd_new_r, 7.0, hover_bg); }
                p.text(IC_ADD, &fonts.icon_sm, D2D_RECT_F { left: mc.left + 12.0, top: mc.top, right: mc.left + 32.0, bottom: cb_mid }, text_hi);
                p.text("New", &fonts.body, D2D_RECT_F { left: mc.left + 34.0, top: mc.top, right: mc.left + 72.0, bottom: cb_mid }, text_hi);
                p.text(IC_CHEVRON_DOWN, &fonts.icon_sm, D2D_RECT_F { left: mc.left + 66.0, top: mc.top, right: mc.left + 84.0, bottom: cb_mid }, text_dim);
                p.fill_rect(mc.left + 90.0, mc.top + 11.0, mc.left + 91.0, cb_mid - 11.0, divider);
                let cmd_limit = sb.map(|r| r.left).unwrap_or(tb.left) - 12.0;
                for (i, ic) in [IC_CUT, IC_COPY, IC_PASTE, IC_RENAME, IC_SHARE, IC_DELETE, IC_SORT, IC_LIST, IC_MORE].iter().enumerate() {
                    let x = mc.left + 102.0 + i as f32 * 34.0;
                    if x + 28.0 < cmd_limit {
                        let br = D2D_RECT_F { left: x, top: mc.top + 5.0, right: x + 28.0, bottom: cb_mid - 5.0 };
                        let enabled = cmd_enabled[i];
                        if enabled && hover == HitZone::CmdBtn(i) { p.fill_rr(br, 6.0, hover_bg); }
                        p.text(ic, &fonts.icon_md, D2D_RECT_F { left: x, top: mc.top, right: x + 28.0, bottom: cb_mid }, if enabled { text_hi } else { rgba(1.0, 1.0, 1.0, 0.28) });
                    }
                }
                if let Some(sb_r) = sb {
                    let active_sb = shot_mode || hover == HitZone::BtnShot;
                    p.draw_rr(sb_r, 8.0, if shot_mode { rgba(1.0, 0.48, 0.18, 0.32) } else if active_sb { hover_bg } else { pill_bg }, if shot_mode { accent } else { border });
                    p.text(IC_CAMERA, &fonts.icon_sm, sb_r, if shot_mode { accent } else { text_hi });
                }
                let active_tb = settings_open || hover == HitZone::ThemeBtn;
                p.draw_rr(tb, 8.0, if active_tb { rgba(accent.r, accent.g, accent.b, 0.24) } else { pill_bg }, if active_tb { accent } else { border });
                p.text(theme.name(), &fonts.small, D2D_RECT_F { left: tb.left + 12.0, top: tb.top, right: tb.right - 26.0, bottom: tb.bottom }, text_hi);
                p.text(IC_CHEVRON_DOWN, &fonts.icon_sm, D2D_RECT_F { left: tb.right - 26.0, top: tb.top, right: tb.right - 6.0, bottom: tb.bottom }, text_mid);
                p.fill_rect(mc.left + 1.0, cb_mid, mc.right - 1.0, cb_mid + 1.0, divider);

                // ۵. محتوای اصلی
                unsafe { ctx.PushAxisAlignedClip(&D2D_RECT_F { left: mc.left + 2.0, top: cb_mid + 1.0, right: mc.right - 2.0, bottom: mc.bottom - 2.0 }, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE); }
                if active_tab.is_this_pc() && !active_tab.recursive_active && !active_tab.searching {
                    let h_a = ease_out_cubic((nav_elapsed / NAV_ANIM_SECS).clamp(0.0, 1.0));
                    p.text(IC_CHEVRON_DOWN, &fonts.icon_sm, D2D_RECT_F { left: mc.left + 14.0, top: cb_mid + 12.0, right: mc.left + 32.0, bottom: cb_mid + 36.0 }, with_alpha(text_dim, h_a));
                    p.text("Folders", &fonts.title, D2D_RECT_F { left: mc.left + 36.0, top: cb_mid + 12.0, right: mc.left + 200.0, bottom: cb_mid + 36.0 }, with_alpha(text_hi, h_a));
                    for (i, qf) in quick_folders.iter().enumerate() {
                        let base_r = folder_rects[i];
                        let t = ((nav_elapsed - i as f32 * 0.015) / NAV_ANIM_SECS).clamp(0.0, 1.0);
                        let (b, a) = (ease_out_back(t), ease_out_cubic(t));
                        let (cx, cy, s) = ((base_r.left + base_r.right) * 0.5, (base_r.top + base_r.bottom) * 0.5, 0.92 + 0.08 * b);
                        let (hw, hh, dy) = ((base_r.right - base_r.left) * 0.5 * s, (base_r.bottom - base_r.top) * 0.5 * s, (1.0 - b) * 10.0 * nav_dir);
                        let r = D2D_RECT_F { left: cx - hw, top: cy - hh + dy, right: cx + hw, bottom: cy + hh + dy };
                        let (sel, hov) = (active_tab.pc_selected == Some(PcSelection::Folder(i)), hover == HitZone::ThisPcFolder(i));
                        p.draw_rr(r, 10.0, with_alpha(if sel { rgba(accent.r, accent.g, accent.b, 0.20) } else if hov { select_bg } else { rgba(1.0, 1.0, 1.0, 0.05) }, a), with_alpha(if sel { accent } else if hov { border_hi } else { border }, a));
                        p.draw_rr(D2D_RECT_F { left: r.left + 12.0, top: r.top + 10.0, right: r.left + 46.0, bottom: r.bottom - 10.0 }, 8.0, with_alpha(rgba(qf.accent.r, qf.accent.g, qf.accent.b, 0.18), a), with_alpha(rgba(qf.accent.r, qf.accent.g, qf.accent.b, 0.42), a));
                        p.text(qf.icon, &fonts.icon_md, D2D_RECT_F { left: r.left + 12.0, top: r.top + 10.0, right: r.left + 46.0, bottom: r.bottom - 10.0 }, with_alpha(qf.accent, a));
                        p.text(qf.label, &fonts.semi, D2D_RECT_F { left: r.left + 58.0, top: r.top, right: r.right - 10.0, bottom: r.bottom }, with_alpha(text_hi, a));
                    }
                    if !drives.is_empty() {
                        let first_dr = drive_rects[0];
                        p.text(IC_CHEVRON_DOWN, &fonts.icon_sm, D2D_RECT_F { left: mc.left + 14.0, top: first_dr.top - 30.0, right: mc.left + 32.0, bottom: first_dr.top - 8.0 }, with_alpha(text_dim, h_a));
                        p.text("Devices and drives", &fonts.title, D2D_RECT_F { left: mc.left + 36.0, top: first_dr.top - 30.0, right: mc.left + 260.0, bottom: first_dr.top - 8.0 }, with_alpha(text_hi, h_a));
                        for (i, d) in drives.iter().enumerate() {
                            let base_r = drive_rects[i];
                            let t = ((nav_elapsed - 0.03 - i as f32 * 0.02) / NAV_ANIM_SECS).clamp(0.0, 1.0);
                            let (b, a) = (ease_out_back(t), ease_out_cubic(t));
                            let (cx, cy, s) = ((base_r.left + base_r.right) * 0.5, (base_r.top + base_r.bottom) * 0.5, 0.92 + 0.08 * b);
                            let (hw, hh, dy) = ((base_r.right - base_r.left) * 0.5 * s, (base_r.bottom - base_r.top) * 0.5 * s, (1.0 - b) * 12.0 * nav_dir);
                            let r = D2D_RECT_F { left: cx - hw, top: cy - hh + dy, right: cx + hw, bottom: cy + hh + dy };
                            let (sel, hov) = (active_tab.pc_selected == Some(PcSelection::Drive(i)), hover == HitZone::ThisPcDrive(i));
                            p.draw_rr(r, 10.0, with_alpha(if sel { rgba(accent.r, accent.g, accent.b, 0.20) } else if hov { select_bg } else { rgba(1.0, 1.0, 1.0, 0.05) }, a), with_alpha(if sel { accent } else if hov { border_hi } else { border }, a));
                            p.text(IC_DRIVE, &fonts.icon_lg, D2D_RECT_F { left: r.left + 10.0, top: r.top + 10.0, right: r.left + 48.0, bottom: r.bottom - 10.0 }, with_alpha(text_mid, a));
                            let dlbl = drive_display_label(&d.label, opts.show_drive_letters);
                            p.text(&dlbl, &fonts.semi, D2D_RECT_F { left: r.left + 54.0, top: r.top + 8.0, right: r.right - 10.0, bottom: r.top + 29.0 }, with_alpha(text_hi, a));
                            let (bar_l, bar_r, bar_y) = (r.left + 54.0, r.right - 14.0, r.top + 35.0);
                            p.fill_rr(D2D_RECT_F { left: bar_l, top: bar_y, right: bar_r, bottom: bar_y + 7.0 }, 3.5, with_alpha(rgba(1.0, 1.0, 1.0, 0.14), a));
                            let ratio = if d.total > 0 { ((d.total - d.free) as f32 / d.total as f32).clamp(0.0, 1.0) } else { 0.0 };
                            p.fill_rr(D2D_RECT_F { left: bar_l, top: bar_y, right: bar_l + ((bar_r - bar_l) * ratio * b.clamp(0.0, 1.04)).min(bar_r - bar_l), bottom: bar_y + 7.0 }, 3.5, with_alpha(if ratio > 0.9 { rgba(0.95, 0.30, 0.32, 0.98) } else { blue }, a));
                            p.text(&format!("{} free of {}", format_size(d.free), format_size(d.total)), &fonts.small, D2D_RECT_F { left: bar_l, top: bar_y + 9.0, right: bar_r, bottom: r.bottom - 4.0 }, with_alpha(text_dim, a));
                        }
                    }
                } else {
                    let date_x = (mc.right - 315.0).max(mc.left + 260.0);
                    let type_x = (mc.right - 175.0).max(date_x + 110.0);
                    let size_x = (mc.right - 90.0).max(type_x + 60.0);
                    if view_mode.has_header() {
                        p.text("Name", &fonts.small, D2D_RECT_F { left: mc.left + 44.0, top: cb_mid + 2.0, right: date_x - 8.0, bottom: cb_mid + HEADER_H }, text_dim);
                        if mc.right - mc.left > 560.0 { p.text("Date modified", &fonts.small, D2D_RECT_F { left: date_x, top: cb_mid + 2.0, right: type_x - 8.0, bottom: cb_mid + HEADER_H }, text_dim); }
                        p.text("Type", &fonts.small, D2D_RECT_F { left: type_x, top: cb_mid + 2.0, right: size_x - 8.0, bottom: cb_mid + HEADER_H }, text_dim);
                        if opts.show_sizes { p.text("Size", &fonts.small, D2D_RECT_F { left: size_x, top: cb_mid + 2.0, right: mc.right - 16.0, bottom: cb_mid + HEADER_H }, text_dim); }
                    }
                    let clip_r = D2D_RECT_F { left: mc.left + 2.0, top: lay.list_top, right: mc.right - 2.0, bottom: mc.bottom - 4.0 };
                    unsafe { ctx.PushAxisAlignedClip(&clip_r, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE); }
                    let (b_all, a_all) = (ease_out_back((nav_elapsed / NAV_ANIM_SECS).clamp(0.0, 1.0)), ease_out_cubic((nav_elapsed / NAV_ANIM_SECS).clamp(0.0, 1.0)));
                    let slide = (1.0 - b_all) * 12.0 * nav_dir;

                    for fidx in 0..active_tab.filtered.len() {
                        let base_r = lay.item_rect(fidx, active_tab.scroll);
                        if lay.col_major { if base_r.right < clip_r.left - 10.0 { continue; } if base_r.left > clip_r.right + 10.0 { break; } }
                        else { if base_r.bottom < clip_r.top - 10.0 { continue; } if base_r.top > clip_r.bottom + 10.0 { break; } }
                        let r = if lay.col_major { D2D_RECT_F { left: base_r.left + slide, top: base_r.top, right: base_r.right + slide, bottom: base_r.bottom } } else { D2D_RECT_F { left: base_r.left, top: base_r.top + slide, right: base_r.right, bottom: base_r.bottom + slide } };
                        let entry = &active_tab.entries[active_tab.filtered[fidx]];
                        let is_hov = hover == HitZone::FileRow(fidx);
                        if active_tab.is_selected(fidx) { p.draw_rr(r, 7.0, with_alpha(select_bg, a_all), with_alpha(border_hi, a_all)); } else if is_hov { p.fill_rr(r, 7.0, with_alpha(hover_bg, a_all)); }
                        let kind = if entry.is_dir { "File folder".to_string() } else if entry.ext.is_empty() { "File".to_string() } else { format!("{} File", entry.ext) };
                        let disp = display_name_for(entry, opts.hide_extensions);
                        let is_renaming_this = rename_st.as_ref().map(|x| x.fidx) == Some(fidx);
                        let want_underline = opts.single_click_open && (opts.underline_always || is_hov);

                        match view_mode {
                            ViewMode::ExtraLargeIcons => {
                                draw_entry_visual(hwnd, &p, raw_cache, gpu_cache, entry, (r.left + r.right - 104.0) * 0.5, r.top + 14.0, 104.0, a_all, true);
                                if !is_renaming_this {
                                    let tr = D2D_RECT_F { left: r.left + 8.0, top: r.top + 128.0, right: r.right - 8.0, bottom: r.bottom - 6.0 };
                                    let nm = fonts.fit_name(&fonts.wrap_center, &disp, tr.right - tr.left, tr.bottom - tr.top);
                                    p.text(&nm, &fonts.wrap_center, tr, with_alpha(text_hi, a_all));
                                }
                            }
                            ViewMode::LargeIcons => {
                                draw_entry_visual(hwnd, &p, raw_cache, gpu_cache, entry, (r.left + r.right - 100.0) * 0.5, r.top, 100.0, a_all, true);
                                if !is_renaming_this {
                                    let tr = D2D_RECT_F { left: r.left + 2.0, top: r.top + 96.0, right: r.right - 2.0, bottom: r.bottom - 3.0 };
                                    let nm = fonts.fit_name(&fonts.wrap_center, &disp, tr.right - tr.left, tr.bottom - tr.top);
                                    p.text(&nm, &fonts.wrap_center, tr, with_alpha(text_hi, a_all));
                                    if want_underline {
                                        let uw = fonts.measure_width(&fonts.wrap_center, &nm).min(tr.right - tr.left - 8.0);
                                        let ux = (tr.left + tr.right - uw) * 0.5;
                                        p.fill_rect(ux, tr.top + 15.0, ux + uw, tr.top + 16.0, with_alpha(text_hi, a_all * 0.75));
                                    }
                                }
                            }
                            ViewMode::MediumIcons => {
                                draw_entry_visual(hwnd, &p, raw_cache, gpu_cache, entry, (r.left + r.right - 44.0) * 0.5, r.top + 8.0, 44.0, a_all, true);
                                if !is_renaming_this {
                                    let tr = D2D_RECT_F { left: r.left + 4.0, top: r.top + 58.0, right: r.right - 4.0, bottom: r.bottom - 3.0 };
                                    let nm = fonts.fit_name(&fonts.wrap_center, &disp, tr.right - tr.left, tr.bottom - tr.top);
                                    p.text(&nm, &fonts.wrap_center, tr, with_alpha(text_hi, a_all));
                                }
                            }
                            ViewMode::SmallIcons | ViewMode::List => {
                                draw_entry_visual(hwnd, &p, raw_cache, gpu_cache, entry, r.left + 6.0, (r.top + r.bottom - 20.0) * 0.5, 20.0, a_all, false);
                                if !is_renaming_this { p.text(&disp, &fonts.body, D2D_RECT_F { left: r.left + 32.0, top: r.top, right: r.right - 6.0, bottom: r.bottom }, with_alpha(text_hi, a_all)); }
                            }
                            ViewMode::Details => {
                                draw_entry_visual(hwnd, &p, raw_cache, gpu_cache, entry, r.left + 10.0, (r.top + r.bottom - 20.0) * 0.5, 20.0, a_all, false);
                                if !is_renaming_this { p.text(&disp, &fonts.body, D2D_RECT_F { left: r.left + 38.0, top: r.top, right: date_x - 10.0, bottom: r.bottom }, with_alpha(text_hi, a_all)); }
                                if mc.right - mc.left > 560.0 { p.text(&entry.modified_text, &fonts.small, D2D_RECT_F { left: date_x, top: r.top, right: type_x - 8.0, bottom: r.bottom }, with_alpha(text_dim, a_all)); }
                                p.text(&kind, &fonts.small, D2D_RECT_F { left: type_x, top: r.top, right: size_x - 8.0, bottom: r.bottom }, with_alpha(text_dim, a_all));
                                if opts.show_sizes { p.text(&entry.size_text, &fonts.small, D2D_RECT_F { left: size_x, top: r.top, right: mc.right - 16.0, bottom: r.bottom }, with_alpha(text_dim, a_all)); }
                            }
                            ViewMode::Tiles => {
                                draw_entry_visual(hwnd, &p, raw_cache, gpu_cache, entry, r.left + 10.0, (r.top + r.bottom - 44.0) * 0.5, 44.0, a_all, true);
                                if !is_renaming_this { p.text(&disp, &fonts.semi, D2D_RECT_F { left: r.left + 62.0, top: r.top + 8.0, right: r.right - 8.0, bottom: r.top + 27.0 }, with_alpha(text_hi, a_all)); }
                                p.text(&kind, &fonts.small, D2D_RECT_F { left: r.left + 62.0, top: r.top + 26.0, right: r.right - 8.0, bottom: r.top + 43.0 }, with_alpha(text_dim, a_all));
                                if opts.show_sizes && !entry.size_text.is_empty() { p.text(&entry.size_text, &fonts.small, D2D_RECT_F { left: r.left + 62.0, top: r.top + 41.0, right: r.right - 8.0, bottom: r.bottom - 4.0 }, with_alpha(text_dim, a_all)); }
                            }
                            ViewMode::Content => {
                                draw_entry_visual(hwnd, &p, raw_cache, gpu_cache, entry, r.left + 12.0, (r.top + r.bottom - 38.0) * 0.5, 38.0, a_all, false);
                                if !is_renaming_this { p.text(&disp, &fonts.semi, D2D_RECT_F { left: r.left + 60.0, top: r.top + 8.0, right: r.right - 220.0, bottom: r.top + 29.0 }, with_alpha(text_hi, a_all)); }
                                p.text(&format!("Type: {kind}"), &fonts.small, D2D_RECT_F { left: r.left + 60.0, top: r.top + 28.0, right: r.right - 220.0, bottom: r.bottom - 8.0 }, with_alpha(text_dim, a_all));
                                p.text(&format!("Date modified: {}", entry.modified_text), &fonts.small, D2D_RECT_F { left: r.right - 210.0, top: r.top + 8.0, right: r.right - 14.0, bottom: r.top + 29.0 }, with_alpha(text_dim, a_all));
                                if opts.show_sizes && !entry.size_text.is_empty() { p.text(&format!("Size: {}", entry.size_text), &fonts.small, D2D_RECT_F { left: r.right - 210.0, top: r.top + 28.0, right: r.right - 14.0, bottom: r.bottom - 8.0 }, with_alpha(text_dim, a_all)); }
                                p.fill_rect(r.left + 12.0, r.bottom - 1.0, r.right - 12.0, r.bottom, with_alpha(divider, a_all));
                            }
                        }
                    }

                    // کادر Rename درجا وسط‌چین با Caret چشمک‌زن قابل کلیک و حرکت با ←/→
                    if let Some(rn) = &rename_st {
                        let item_r = lay.item_rect(rn.fidx, active_tab.scroll);
                        let (box_r, lines, row_h) = compute_rename_box(fonts, view_mode, item_r, clip_r, rn);
                        p.draw_rr(box_r, 4.0, rgba(0.09, 0.10, 0.13, 0.98), with_alpha(accent, 0.88));
                        let stem_len = char_len(&rn.input);

                        if rn.replace_all && stem_len > 0 {
                            for (li, (line_txt, start_ci)) in lines.iter().enumerate() {
                                if *start_ci >= stem_len { break; }
                                let sel_chars = char_len(line_txt).min(stem_len - *start_ci);
                                let lw = fonts.measure_width(&fonts.body, &line_txt[..char_to_byte(line_txt, sel_chars)]);
                                let lx = rename_line_x(fonts, view_mode, box_r, line_txt);
                                let ly = box_r.top + 3.0 + li as f32 * row_h;
                                p.fill_rr(D2D_RECT_F { left: lx - 1.0, top: ly, right: lx + lw + 1.0, bottom: ly + row_h - 2.0 }, 2.0, rgba(0.0, 0.47, 0.84, 0.86));
                            }
                        }

                        for (li, (line_txt, _)) in lines.iter().enumerate() {
                            let lx = rename_line_x(fonts, view_mode, box_r, line_txt);
                            let ly = box_r.top + 3.0 + li as f32 * row_h;
                            p.text(line_txt, &fonts.body, D2D_RECT_F { left: lx, top: ly, right: box_r.right - 2.0, bottom: ly + row_h }, rgba(0.99, 0.99, 1.0, 1.0));
                        }

                        if !rn.replace_all && (rn.blink.elapsed().as_millis() % 1060) < 530 {
                            let c_idx = rn.caret.min(stem_len);
                            let mut caret_line = 0usize;
                            for (li, (line_txt, start_ci)) in lines.iter().enumerate() {
                                let end_ci = *start_ci + char_len(line_txt);
                                if c_idx >= *start_ci && c_idx <= end_ci {
                                    caret_line = li;
                                    if c_idx < end_ci || li + 1 == lines.len() { break; }
                                }
                            }
                            let (ref line_txt, start_ci) = lines[caret_line];
                            let local_ci = c_idx.saturating_sub(start_ci).min(char_len(line_txt));
                            let lx = rename_line_x(fonts, view_mode, box_r, line_txt);
                            let lw = fonts.measure_width(&fonts.body, &line_txt[..char_to_byte(line_txt, local_ci)]);
                            let ly = box_r.top + 3.0 + caret_line as f32 * row_h;
                            let cx = (lx + lw).min(box_r.right - 5.0);
                            p.fill_rect(cx, ly + 1.0, cx + 1.5, ly + row_h - 2.0, rgba(1.0, 1.0, 1.0, 0.98));
                        }
                    }

                    if active_tab.searching && active_tab.filtered.is_empty() {
                        p.text("Searching…", &fonts.body, D2D_RECT_F { left: mc.left + 20.0, top: lay.list_top + 12.0, right: mc.right - 20.0, bottom: lay.list_top + 44.0 }, text_dim);
                    } else if active_tab.filtered.is_empty() {
                        p.text(if active_tab.search_input.text.is_empty() { "This folder is empty." } else { "No results found." }, &fonts.body, D2D_RECT_F { left: mc.left + 20.0, top: lay.list_top + 12.0, right: mc.right - 20.0, bottom: lay.list_top + 44.0 }, text_dim);
                    }
                    unsafe { ctx.PopAxisAlignedClip(); }
                }
                unsafe { ctx.PopAxisAlignedClip(); }

                // ۶. نوار وضعیت (اختیاری طبق Options)
                if opts.show_status_bar {
                    let (status_txt, status_col) = if let Some((msg, ts)) = &status_toast {
                        if ts.elapsed().as_secs_f32() < 2.2 { (msg.clone(), accent) }
                        else { (format!("{} items", active_tab.entries.len()), text_dim) }
                    } else if theme.is_meglass() && shot_mode { ("Capture paused  •  F12".to_string(), accent) }
                        else if active_tab.searching { (format!("Searching…  {} found", active_tab.filtered.len()), text_dim) }
                        else if active_tab.is_this_pc() && !active_tab.recursive_active { (format!("{} folders, {} drives", quick_folders.len(), drives.len()), text_dim) }
                        else if active_tab.recursive_active { (format!("{} items", active_tab.filtered.len()), text_dim) }
                        else if !active_tab.search_input.text.is_empty() { (format!("{} of {} items", active_tab.filtered.len(), active_tab.entries.len()), text_dim) }
                        else if active_tab.selected_count() > 0 { (format!("{} items   |   {} selected", active_tab.entries.len(), active_tab.selected_count()), text_dim) }
                        else { (format!("{} items", active_tab.entries.len()), text_dim) };
                    p.text(&status_txt, &fonts.small, D2D_RECT_F { left: SIDEBAR_W + 14.0, top: h - STATUS_H, right: w - 82.0, bottom: h }, status_col);
                    let (det_active, lg_active) = (view_mode == ViewMode::Details, view_mode == ViewMode::LargeIcons);
                    if det_active || hover == HitZone::QuickViewDetails { p.draw_rr(qd_r, 5.0, if det_active { rgba(1.0, 1.0, 1.0, 0.14) } else { hover_bg }, if det_active { border_hi } else { rgba(0.0, 0.0, 0.0, 0.0) }); }
                    if lg_active || hover == HitZone::QuickViewLarge { p.draw_rr(ql_r, 5.0, if lg_active { rgba(1.0, 1.0, 1.0, 0.14) } else { hover_bg }, if lg_active { border_hi } else { rgba(0.0, 0.0, 0.0, 0.0) }); }
                    p.text(IC_LIST, &fonts.icon_sm, qd_r, if det_active { text_hi } else { text_dim });
                    p.text(IC_DESKTOP, &fonts.icon_sm, ql_r, if lg_active { text_hi } else { text_dim });
                }

                // ۷. دراپ‌داون مسیرهای اخیر
                if let Some(dr) = addr_dd {
                    p.draw_rr(dr, 10.0, rgba(0.08, 0.085, 0.11, 0.96), border_hi);
                    for (i, rp) in recent_paths.iter().enumerate() {
                        let y = dr.top + 4.0 + i as f32 * 32.0;
                        let ir = D2D_RECT_F { left: dr.left + 6.0, top: y + 1.0, right: dr.right - 6.0, bottom: y + 31.0 };
                        if hover == HitZone::AddrRecent(i) { p.fill_rr(ir, 6.0, rgba(1.0, 1.0, 1.0, 0.12)); }
                        p.text(rp, &fonts.body, D2D_RECT_F { left: ir.left + 10.0, top: ir.top, right: ir.right - 10.0, bottom: ir.bottom }, text_hi);
                    }
                }

                // ۸. پنل Appearance
                if settings_open {
                    p.draw_rr(pr, 14.0, rgba(0.055, 0.06, 0.085, 0.94), border_hi);
                    p.fill_rect(pr.left + 14.0, pr.top + 0.8, pr.right - 14.0, pr.top + 1.6, rgba(1.0, 1.0, 1.0, 0.24));
                    p.text("Appearance", &fonts.title, D2D_RECT_F { left: pr.left + 16.0, top: pr.top + 10.0, right: pr.right - 16.0, bottom: pr.top + 38.0 }, text_hi);
                    for (i, t) in ALL_THEMES.iter().enumerate() {
                        let br = preset_rects[i];
                        let is_act = *t == theme;
                        let ta = if t.is_meglass() { rgba(1.0, 0.48, 0.18, 1.0) } else { rgba(0.32, 0.72, 1.0, 1.0) };
                        p.draw_rr(br, 7.0, if is_act { rgba(ta.r, ta.g, ta.b, 0.24) } else if hover == HitZone::ThemePreset(i) { hover_bg } else { rgba(1.0, 1.0, 1.0, 0.06) }, if is_act { ta } else { border });
                        p.text(t.name(), &fonts.small, D2D_RECT_F { left: br.left + 10.0, top: br.top, right: br.right - 6.0, bottom: br.bottom }, if is_act { text_hi } else { text_mid });
                    }
                    if theme.is_meglass() {
                        p.fill_rect(pr.left + 16.0, pr.top + 158.0, pr.right - 16.0, pr.top + 159.0, divider);
                        for (i, (label, val, val_txt)) in [
                            ("Frost", glass.frost, format!("{:.0}", glass.frost * 100.0)),
                            ("Refraction", glass.refraction, format!("{:.0}", glass.refraction * 100.0)),
                            ("Saturation", glass.saturation / 2.2, format!("{:.0}%", glass.saturation * 100.0)),
                            ("Tint", glass.tint, format!("{:.0}", glass.tint * 100.0)),
                        ].iter().enumerate() {
                            let ly = pr.top + 170.0 + i as f32 * 48.0;
                            p.text(label, &fonts.body, D2D_RECT_F { left: pr.left + 16.0, top: ly, right: pr.right - 72.0, bottom: ly + 20.0 }, text_mid);
                            p.text(val_txt, &fonts.small, D2D_RECT_F { left: pr.right - 70.0, top: ly, right: pr.right - 16.0, bottom: ly + 20.0 }, accent);
                            let srec = slider_rects[i];
                            p.fill_rr(srec, 3.5, rgba(1.0, 1.0, 1.0, 0.16));
                            let fw = (srec.right - srec.left) * val.clamp(0.0, 1.0);
                            p.fill_rr(D2D_RECT_F { left: srec.left, top: srec.top, right: srec.left + fw, bottom: srec.bottom }, 3.5, accent);
                            p.fill_rr(D2D_RECT_F { left: srec.left + fw - 6.5, top: srec.top - 3.5, right: srec.left + fw + 6.5, bottom: srec.bottom + 3.5 }, 6.5, rgba(1.0, 1.0, 1.0, 0.98));
                        }
                    }
                }

                // ۹. منوی راست‌کلیک
                draw_context_menus(hwnd, &p, fonts, ctx_menu.as_ref(), closing_ctx.as_ref(), hover_ctx_item, hover_sub_item, w, h, accent, border_hi, raw_cache, gpu_cache);

                // ۱۰. پنجره‌ی Properties
                if let Some(pd) = props_dialog.as_mut() {
                    draw_props_dialog(hwnd, &p, fonts, pd, raw_cache, gpu_cache, props_hover, w, h, accent, border, border_hi, divider, hover_bg, text_hi, text_mid, text_dim);
                }

                // ۱۱. پنجره‌ی File Explorer Options اختصاصیِ خودمون
                if let Some(od) = options_dialog.as_ref() {
                    draw_options_dialog(&p, fonts, od, options_hover, w, h, accent, border, border_hi, divider, hover_bg, text_hi, text_mid, text_dim);
                }
            };

            match &mut state.backend {
                RenderBackend::Classic(classic) => {
                    if classic.render(hwnd, draw_all) {
                        state.thumb_gpu_cache.clear();
                        if let Some(pd) = &mut state.props_dialog { pd.donut_gpu = None; }
                    }
                }
                RenderBackend::MeGlass(mg) => mg.render(hwnd, glass, |ctx, _rw, _rh| draw_all(ctx)),
            }
        }
    });
}

fn toggle_shot_mode(hwnd: HWND) {
    let updated = APP.with(|cell| {
        if let Some(s) = cell.borrow_mut().as_mut() {
            if !s.theme.is_meglass() { return None; }
            s.shot_mode = !s.shot_mode;
            if let RenderBackend::MeGlass(mg) = &mut s.backend { mg.set_capture_enabled(!s.shot_mode); }
            return Some((s.theme, s.shot_mode));
        }
        None
    });
    if let Some((theme, shot_mode)) = updated { apply_window_chrome(hwnd, theme, shot_mode); repaint(hwnd); }
}

fn sync_search_results(is_done: bool) {
    let snapshot = SEARCH_BUF.lock().ok().and_then(|g| g.as_ref().map(|b| (b.generation, b.tab_idx, b.entries.clone(), b.done)));
    if let Some((generation, tab_idx, entries, buf_done)) = snapshot {
        if SEARCH_GEN.load(Ordering::Relaxed) == generation {
            APP.with(|cell| {
                if let Some(state) = cell.borrow_mut().as_mut() {
                    let opts = state.options;
                    let filtered_entries: Vec<FileEntry> = entries
                        .into_iter()
                        .filter(|e| opts.search_system_dirs || !is_protected_name(&e.name))
                        .collect();
                    if let Some(tab) = state.tabs.get_mut(tab_idx) {
                        let prev_sel = tab.selected;
                        tab.entries = filtered_entries;
                        tab.filtered = (0..tab.entries.len()).collect();
                        tab.recursive_active = true;
                        tab.searching = !(is_done || buf_done);
                        if prev_sel.is_none() && !tab.filtered.is_empty() { tab.selected = Some(0); }
                    }
                }
            });
        }
    }
}

fn run_ctx_action(hwnd: HWND, action: CtxAction, target_path: String, target_is_dir: bool) {
    let mut file_to_open: Option<String> = None;
    let mut clip_text: Option<String> = None;
    let mut delete_targets: Vec<String> = Vec::new();
    let mut term_target: Option<String> = None;
    let mut shortcut_dir: Option<String> = None;
    let mut do_about = false;
    let mut do_net_loc = false;
    let mut cleanup_dl: Option<String> = None;
    let mut do_optimize = false;
    let mut format_dl: Option<String> = None;

    APP.with(|cell| {
        if let Some(state) = cell.borrow_mut().as_mut() {
            match action {
                CtxAction::Open => if target_is_dir { state.navigate_active(&target_path, true, 1.0); } else { file_to_open = Some(target_path); },
                CtxAction::OpenNewTab => state.add_tab_at(&target_path),
                CtxAction::OpenTerminal => term_target = Some(target_path),
                CtxAction::Cut => {
                    let paths = state.tab().selected_paths();
                    let list = if paths.len() > 1 && target_path != THIS_PC_PATH { paths } else { vec![target_path] };
                    state.file_clip = Some((list, true));
                    state.show_toast("Cut to clipboard");
                }
                CtxAction::Copy => {
                    let paths = state.tab().selected_paths();
                    let list = if paths.len() > 1 && target_path != THIS_PC_PATH { paths } else { vec![target_path] };
                    state.file_clip = Some((list, false));
                    state.show_toast("Copied to clipboard");
                }
                CtxAction::CopyPath => { clip_text = Some(target_path); state.show_toast("Path copied"); }
                CtxAction::Delete => {
                    let paths = state.tab().selected_paths();
                    if paths.len() > 1 && !state.tab().is_this_pc() { delete_targets = paths; }
                    else { delete_targets = vec![target_path]; }
                }
                CtxAction::Rename => if let Some(fidx) = state.tab().selected { state.begin_rename(fidx); },
                CtxAction::Properties => {
                    if target_path == THIS_PC_PATH {
                        do_about = true;
                    } else {
                        state.set_focus(FocusField::None);
                        state.dragging_props = None;
                        state.props_dialog = Some(build_props_dialog(hwnd, &target_path));
                    }
                }
                CtxAction::AddNetworkLocation => do_net_loc = true,
                CtxAction::Cleanup => cleanup_dl = Some(state.active_drive_letter().unwrap_or_else(|| "C:".to_string())),
                CtxAction::Optimize => do_optimize = true,
                CtxAction::Format => format_dl = state.active_drive_letter(),
                CtxAction::PinQuickAccess => {
                    let cur = state.tab().current_path.clone();
                    if cur != THIS_PC_PATH && !state.sidebar.iter().any(|s| s.path.eq_ignore_ascii_case(&cur)) {
                        let lbl = Path::new(&cur).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| cur.clone());
                        let leaked: &'static str = Box::leak(lbl.into_boxed_str());
                        state.sidebar.insert(6.min(state.sidebar.len()), SidebarEntry { label: leaked, path: cur, icon: IC_LINK, accent: rgba(0.45, 0.80, 1.0, 1.0) });
                        state.show_toast("Pinned to Quick access");
                    }
                }
                CtxAction::SelectAll => state.tab_mut().select_all(),
                CtxAction::SelectNone => state.tab_mut().select_none(),
                CtxAction::InvertSelection => state.tab_mut().invert_selection(),
                CtxAction::FolderOptions => {
                    state.set_focus(FocusField::None);
                    state.dragging_options = None;
                    state.options_dialog = Some(OptionsDialog::new(state.options));
                }
                CtxAction::Paste => if let Some((srcs, is_cut)) = state.file_clip.clone() {
                    let dest = state.tab().current_path.clone();
                    paste_files(&dest, &srcs, is_cut);
                    if is_cut { state.file_clip = None; }
                    let (sb, sa, opts) = (state.sort_by, state.sort_asc, state.options);
                    state.tab_mut().refresh(sb, sa, opts);
                    state.clamp_active_scroll();
                },
                CtxAction::NewFolder => {
                    let dir = state.tab().current_path.clone();
                    if let Some(new_name) = create_new_folder(&dir) {
                        let (sb, sa, opts) = (state.sort_by, state.sort_asc, state.options);
                        state.tab_mut().refresh(sb, sa, opts);
                        let tab = state.tab_mut();
                        if let Some(pos) = tab.filtered.iter().position(|&ei| tab.entries[ei].name == new_name) { tab.selected = Some(pos); }
                    }
                }
                CtxAction::NewShortcut => shortcut_dir = Some(state.tab().current_path.clone()),
                CtxAction::NewShellItem(idx) => {
                    let dir = state.tab().current_path.clone();
                    if let Some(ni) = state.new_items.get(idx).cloned() {
                        if let Some(new_name) = create_from_shell_new(&dir, &ni) {
                            let (sb, sa, opts) = (state.sort_by, state.sort_asc, state.options);
                            state.tab_mut().refresh(sb, sa, opts);
                            let tab = state.tab_mut();
                            if let Some(pos) = tab.filtered.iter().position(|&ei| tab.entries[ei].name == new_name) { tab.selected = Some(pos); }
                        }
                    }
                }
                CtxAction::Refresh => {
                    state.drives = load_drives();
                    state.new_items = load_shell_new_items();
                    state.thumb_raw_cache.clear();
                    state.thumb_gpu_cache.clear();
                    let (sb, sa, opts) = (state.sort_by, state.sort_asc, state.options);
                    state.tab_mut().refresh(sb, sa, opts);
                    state.clamp_active_scroll();
                    state.trigger_nav_anim(1.0);
                }
                CtxAction::SetView(vm) => state.set_view_mode(vm),
                CtxAction::SetSort(sb) => { state.sort_by = sb; let sa = state.sort_asc; state.tab_mut().apply_sort(sb, sa); }
                CtxAction::ToggleSortAsc => { state.sort_asc = !state.sort_asc; let (sb, sa) = (state.sort_by, state.sort_asc); state.tab_mut().apply_sort(sb, sa); }
            }
        }
    });

    if do_about { open_system_about(hwnd); }
    if do_net_loc { launch_add_network_location(); }
    if let Some(dl) = cleanup_dl { launch_disk_cleanup(&dl); }
    if do_optimize { launch_disk_optimize(); }
    if let Some(dl) = format_dl { launch_format_drive(hwnd, &dl); }
    if let Some(p) = file_to_open { open_with_windows(hwnd, &p); }
    if let Some(p) = term_target { open_in_terminal(&p); }
    if let Some(txt) = clip_text { copy_to_clipboard(hwnd, &txt); }
    if let Some(d) = shortcut_dir { create_new_shortcut(&d); }
    if !delete_targets.is_empty() {
        for p in delete_targets { send_to_recycle_bin(hwnd, &p); }
        APP.with(|cell| {
            if let Some(s) = cell.borrow_mut().as_mut() {
                let (sb, sa, opts) = (s.sort_by, s.sort_asc, s.options);
                s.tab_mut().refresh(sb, sa, opts);
                s.clamp_active_scroll();
            }
        });
    }
    sync_caret_timer(hwnd);
    ensure_anim_timer(hwnd);
    repaint(hwnd);
}

fn trigger_auto_search(hwnd: HWND) {
    let job = APP.with(|cell| {
        if let Some(s) = cell.borrow_mut().as_mut() {
            if !s.options.search_recursive { return None; }
            let q = s.tab().search_input.text.trim().to_string();
            if q.len() >= 2 {
                let (idx, root) = (s.active_tab, s.tab().current_path.clone());
                let tab = s.tab_mut();
                tab.searching = true;
                tab.recursive_active = true;
                tab.scroll = 0.0;
                return Some((idx, root, q));
            }
        }
        None
    });
    if let Some((idx, root, q)) = job { spawn_parallel_search(hwnd, idx, root, q); repaint(hwnd); }
}

fn commit_props_rename(state: &mut AppState) {
    let renamed = state.props_dialog.as_mut().and_then(|pd| pd.apply_changes());
    if let Some(new_name) = renamed {
        let (sb, sa, opts) = (state.sort_by, state.sort_asc, state.options);
        state.tab_mut().refresh(sb, sa, opts);
        let tab = state.tab_mut();
        if let Some(pos) = tab.filtered.iter().position(|&ei| tab.entries[ei].name == new_name) {
            tab.selected = Some(pos);
        }
    }
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_CREATE => {
            let cfg = load_config();
            let is_mg = cfg.active.is_meglass();
            if let Ok(state) = init_app(hwnd, cfg) {
                let (theme, shot_mode) = (state.theme, state.shot_mode);
                APP.with(|cell| *cell.borrow_mut() = Some(state));
                apply_window_chrome(hwnd, theme, shot_mode);
            }
            unsafe { let _ = SetWindowPos(hwnd, None, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_FRAMECHANGED); }
            if is_mg { unsafe { let _ = SetTimer(Some(hwnd), TIMER_FRAME, 16, None); } } else { ensure_anim_timer(hwnd); }
            LRESULT(0)
        }
        WM_NCCALCSIZE => {
            if wparam.0 != 0 {
                unsafe {
                    if IsZoomed(hwnd).as_bool() {
                        let params = &mut *(lparam.0 as *mut NCCALCSIZE_PARAMS);
                        let pad = GetSystemMetrics(SM_CXFRAME) + GetSystemMetrics(SM_CXPADDEDBORDER);
                        params.rgrc[0].left += pad; params.rgrc[0].top += pad; params.rgrc[0].right -= pad; params.rgrc[0].bottom -= pad;
                    }
                }
                return LRESULT(0);
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_NCPAINT => LRESULT(0),
        WM_NCACTIVATE => {
            if unsafe { !IsIconic(hwnd).as_bool() } { return LRESULT(1); }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_NCHITTEST => {
            let mut pt = POINT { x: (lparam.0 & 0xFFFF) as i16 as i32, y: ((lparam.0 >> 16) & 0xFFFF) as i16 as i32 };
            unsafe { let _ = ScreenToClient(hwnd, &mut pt); }
            let mut rc = RECT::default();
            unsafe { let _ = GetClientRect(hwnd, &mut rc); }
            let (w, h) = (rc.right - rc.left, rc.bottom - rc.top);
            let border = 6;
            if unsafe { !IsZoomed(hwnd).as_bool() } {
                let (left, right, top, bottom) = (pt.x < border, pt.x >= w - border, pt.y < border, pt.y >= h - border);
                if top && left { return LRESULT(HTTOPLEFT as isize); } if top && right { return LRESULT(HTTOPRIGHT as isize); }
                if bottom && left { return LRESULT(HTBOTTOMLEFT as isize); } if bottom && right { return LRESULT(HTBOTTOMRIGHT as isize); }
                if left { return LRESULT(HTLEFT as isize); } if right { return LRESULT(HTRIGHT as isize); }
                if top { return LRESULT(HTTOP as isize); } if bottom { return LRESULT(HTBOTTOM as isize); }
            }
            if pt.y >= 0 && (pt.y as f32) < TAB_BAR_H {
                let strip_end = APP.with(|c| c.borrow().as_ref().map(|s| s.tab_strip_end_x()).unwrap_or(280.0));
                if (pt.x as f32) > strip_end && (pt.x as f32) < (w as f32 - WIN_CTRLS_W) { return LRESULT(HTCAPTION as isize); }
            }
            LRESULT(HTCLIENT as isize)
        }
        WM_PROPS_READY => {
            let changed = APP.with(|cell| cell.borrow_mut().as_mut().and_then(|s| s.props_dialog.as_mut()).map(|pd| pd.apply_ready_result()).unwrap_or(false));
            if changed { repaint(hwnd); }
            LRESULT(0)
        }
        WM_THUMB_READY => {
            let batch = thumbs::drain_ready();
            if !batch.is_empty() {
                APP.with(|cell| {
                    if let Some(state) = cell.borrow_mut().as_mut() {
                        if state.thumb_raw_cache.len() > 360 { state.thumb_raw_cache.clear(); state.thumb_gpu_cache.clear(); }
                        for (k, v) in batch { state.thumb_raw_cache.insert(k, v); }
                    }
                });
                repaint(hwnd);
            }
            LRESULT(0)
        }
        WM_TIMER => {
            let tid = wparam.0;
            if tid == TIMER_FRAME {
                if unsafe { !IsIconic(hwnd).as_bool() } && APP.with(|c| c.borrow().as_ref().map(|s| s.theme.is_meglass() && !s.shot_mode).unwrap_or(false)) { repaint(hwnd); }
            } else if tid == TIMER_ANIM {
                let still_anim = APP.with(|c| c.borrow().as_ref().map(|s| s.is_animating()).unwrap_or(false));
                repaint(hwnd);
                if !still_anim { unsafe { let _ = KillTimer(Some(hwnd), TIMER_ANIM); } }
            } else if tid == TIMER_SEARCH {
                unsafe { let _ = KillTimer(Some(hwnd), TIMER_SEARCH); }
                trigger_auto_search(hwnd);
            } else if tid == TIMER_CARET {
                let active = APP.with(|c| c.borrow().as_ref().map(|s| s.has_active_caret()).unwrap_or(false));
                if active { repaint(hwnd); } else { unsafe { let _ = KillTimer(Some(hwnd), TIMER_CARET); } }
            }
            LRESULT(0)
        }
        WM_SEARCH_UPDATE => { sync_search_results(false); repaint(hwnd); LRESULT(0) }
        WM_SEARCH_DONE => { sync_search_results(true); repaint(hwnd); LRESULT(0) }
        WM_ERASEBKGND => LRESULT(1),
        WM_SIZE => {
            let (width, height) = ((lparam.0 & 0xFFFF) as u32, ((lparam.0 >> 16) & 0xFFFF) as u32);
            if width > 0 && height > 0 {
                APP.with(|cell| {
                    if let Some(state) = cell.borrow_mut().as_mut() {
                        state.width = width as f32;
                        state.height = height as f32;
                        state.clamp_active_scroll();
                        match &mut state.backend { RenderBackend::Classic(c) => c.resize(width, height), RenderBackend::MeGlass(mg) => mg.resize(width, height) }
                    }
                });
                repaint(hwnd);
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let (x, y) = ((lparam.0 & 0xFFFF) as i16 as f32, ((lparam.0 >> 16) & 0xFFFF) as i16 as f32);
            let mut need = false;
            APP.with(|cell| {
                if let Some(state) = cell.borrow_mut().as_mut() {
                    if let Some((ox, oy)) = state.dragging_options {
                        if let Some(od) = &mut state.options_dialog { od.pos = Some((x - ox, y - oy)); need = true; }
                    } else if let Some((ox, oy)) = state.dragging_props {
                        if let Some(pd) = &mut state.props_dialog { pd.pos = Some((x - ox, y - oy)); need = true; }
                    } else if let Some(i) = state.dragging_slider {
                        state.update_slider(i, x);
                        need = true;
                    } else {
                        let hit = state.hit_test(x, y);
                        if let Some(cm) = &mut state.ctx_menu {
                            if let HitZone::CtxItem(i) = hit {
                                if matches!(cm.items.get(i), Some(CtxEntry::Submenu { .. })) {
                                    if cm.open_sub != Some(i) { cm.open_sub = Some(i); cm.sub_open_time = Instant::now(); need = true; }
                                } else if cm.open_sub.is_some() { cm.open_sub = None; need = true; }
                            }
                        }
                        if state.options.single_click_open && state.ctx_menu.is_none() && state.props_dialog.is_none() && state.options_dialog.is_none() && state.rename.is_none() {
                            if let HitZone::FileRow(fi) = hit {
                                if state.tab().selected != Some(fi) {
                                    state.tab_mut().selected_multi.clear();
                                    state.tab_mut().selected = Some(fi);
                                    need = true;
                                }
                            }
                        }
                        if hit != state.hover { state.hover = hit; need = true; }
                    }
                }
            });
            if need { ensure_anim_timer(hwnd); repaint(hwnd); }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let was_drag = APP.with(|cell| {
                if let Some(s) = cell.borrow_mut().as_mut() {
                    let mut released = false;
                    if s.dragging_options.take().is_some() { released = true; }
                    if s.dragging_props.take().is_some() { released = true; }
                    if s.dragging_slider.take().is_some() { save_config(s.theme, s.view_mode, &s.tab().current_path, &s.glass); released = true; }
                    return released;
                }
                false
            });
            if was_drag { unsafe { let _ = ReleaseCapture(); } }
            LRESULT(0)
        }
        WM_XBUTTONDOWN => {
            let btn = (wparam.0 >> 16) as u16;
            APP.with(|cell| {
                if let Some(state) = cell.borrow_mut().as_mut() {
                    if state.props_dialog.is_some() || state.options_dialog.is_some() { return; }
                    state.close_ctx_menu(); state.settings_open = false;
                    let (sb, sa, opts) = (state.sort_by, state.sort_asc, state.options);
                    if btn == XBUTTON1_VAL { if state.tab_mut().go_back(sb, sa, opts) { state.trigger_nav_anim(-1.0); } }
                    else if btn == XBUTTON2_VAL { if state.tab_mut().go_forward(sb, sa, opts) { state.trigger_nav_anim(1.0); } }
                }
            });
            ensure_anim_timer(hwnd); repaint(hwnd); LRESULT(1)
        }
        WM_XBUTTONUP => LRESULT(1),
        WM_RBUTTONDOWN => {
            let (x, y) = ((lparam.0 & 0xFFFF) as i16 as f32, ((lparam.0 >> 16) & 0xFFFF) as i16 as f32);
            APP.with(|cell| {
                if let Some(state) = cell.borrow_mut().as_mut() {
                    if state.props_dialog.is_some() || state.options_dialog.is_some() { return; }
                    state.set_focus(FocusField::None);
                    match state.hit_test_base(x, y) {
                        HitZone::FileRow(i) => {
                            if state.rename.is_some() { state.commit_rename(); }
                            if !state.tab().is_selected(i) {
                                state.tab_mut().selected_multi.clear();
                                state.tab_mut().selected = Some(i);
                            }
                            if let Some(e) = state.tab().selected_entry() {
                                let (p, d) = (e.full_path.clone(), e.is_dir);
                                state.open_context_menu(x, y, p, d, false);
                            }
                        }
                        HitZone::ThisPcFolder(i) => { state.tab_mut().pc_selected = Some(PcSelection::Folder(i)); if let Some(f) = state.quick_folders.get(i) { let p = f.path.clone(); state.open_context_menu(x, y, p, true, false); } }
                        HitZone::ThisPcDrive(i) => { state.tab_mut().pc_selected = Some(PcSelection::Drive(i)); if let Some(d) = state.drives.get(i) { let p = d.path.clone(); state.open_context_menu(x, y, p, true, false); } }
                        _ => {
                            let mc = state.main_card_rect();
                            if in_rect(mc, x, y) { let p = state.tab().current_path.clone(); state.open_context_menu(x, y, p, true, true); }
                            else { state.close_ctx_menu(); }
                        }
                    }
                    if state.ctx_menu.is_some() { state.request_new_icons(hwnd); }
                }
            });
            sync_caret_timer(hwnd); ensure_anim_timer(hwnd); repaint(hwnd); LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let (x, y) = ((lparam.0 & 0xFFFF) as i16 as f32, ((lparam.0 >> 16) & 0xFFFF) as i16 as f32);
            let (mut new_chrome, mut do_relaunch, mut do_toggle_shot, mut capture_mouse) = (None, false, false, false);
            let mut win_action: Option<WinAction> = None;
            let mut pending_ctx: Option<(CtxAction, String, bool)> = None;
            let mut single_click_file: Option<String> = None;
            let (mut open_with_path, mut cleanup_letter, mut check_letter, mut do_optimize) = (None, None, None, false);

            APP.with(|cell| {
                if let Some(state) = cell.borrow_mut().as_mut() {
                    if let Some(rn_snap) = state.rename.clone() {
                        let lay = state.view_layout();
                        let item_r = lay.item_rect(rn_snap.fidx, state.tab().scroll);
                        let clip_r = state.list_clip_rect();
                        let (box_r, lines, row_h) = compute_rename_box(&state.fonts, state.view_mode, item_r, clip_r, &rn_snap);
                        if in_rect(box_r, x, y) {
                            let li = (((y - (box_r.top + 3.0)) / row_h).floor() as isize).clamp(0, lines.len().saturating_sub(1) as isize) as usize;
                            let (ref line_txt, start_ci) = lines[li];
                            let lx = rename_line_x(&state.fonts, state.view_mode, box_r, line_txt);
                            let local_ci = caret_index_from_x(&state.fonts, &state.fonts.body, line_txt, x - lx);
                            if let Some(rn) = &mut state.rename {
                                rn.caret = (start_ci + local_ci).min(char_len(&rn.input));
                                rn.replace_all = false;
                                rn.blink = Instant::now();
                            }
                            return;
                        } else {
                            state.commit_rename();
                        }
                    }

                    // پنجره‌ی اختصاصی File Explorer Options
                    if state.options_dialog.is_some() {
                        let (hit, pl) = {
                            let od = state.options_dialog.as_ref().unwrap();
                            (od.hit_test(state.width, state.height, x, y), od.layout(state.width, state.height))
                        };
                        match hit {
                            OptionsHit::Close | OptionsHit::Cancel => state.close_options_dialog(),
                            OptionsHit::Ok => { state.apply_options_dialog(); state.close_options_dialog(); }
                            OptionsHit::Apply => state.apply_options_dialog(),
                            OptionsHit::Tab(idx) => if let Some(&(tid, _, _)) = pl.tabs.get(idx) {
                                if let Some(od) = &mut state.options_dialog { od.tab = tid; }
                            },
                            OptionsHit::OpenToToggle => if let Some(od) = &mut state.options_dialog { od.pending.open_to_this_pc = !od.pending.open_to_this_pc; },
                            OptionsHit::SameWindow => if let Some(od) = &mut state.options_dialog { od.pending.same_window = true; },
                            OptionsHit::OwnWindow => if let Some(od) = &mut state.options_dialog { od.pending.same_window = false; },
                            OptionsHit::SingleClick => if let Some(od) = &mut state.options_dialog { od.pending.single_click_open = true; },
                            OptionsHit::DoubleClick => if let Some(od) = &mut state.options_dialog { od.pending.single_click_open = false; },
                            OptionsHit::UnderlineAlways => if let Some(od) = &mut state.options_dialog { od.pending.underline_always = true; },
                            OptionsHit::UnderlineHover => if let Some(od) = &mut state.options_dialog { od.pending.underline_always = false; },
                            OptionsHit::ShowRecent => if let Some(od) = &mut state.options_dialog { od.pending.show_recent_paths = !od.pending.show_recent_paths; },
                            OptionsHit::ClearHistory => { state.recent_paths.clear(); state.show_toast("History cleared"); }
                            OptionsHit::ViewCheck(i) => if let Some(od) = &mut state.options_dialog {
                                let p = &mut od.pending;
                                match i {
                                    0 => p.show_hidden = !p.show_hidden,
                                    1 => p.hide_protected_os = !p.hide_protected_os,
                                    2 => p.hide_extensions = !p.hide_extensions,
                                    3 => p.show_sizes = !p.show_sizes,
                                    4 => p.show_drive_letters = !p.show_drive_letters,
                                    5 => p.show_status_bar = !p.show_status_bar,
                                    _ => {}
                                }
                            },
                            OptionsHit::SearchCheck(i) => if let Some(od) = &mut state.options_dialog {
                                let p = &mut od.pending;
                                match i {
                                    0 => p.search_recursive = !p.search_recursive,
                                    1 => p.search_hidden = !p.search_hidden,
                                    2 => p.search_system_dirs = !p.search_system_dirs,
                                    _ => {}
                                }
                            },
                            OptionsHit::RestoreDefaults => if let Some(od) = &mut state.options_dialog { od.pending = ExplorerOptions::default(); },
                            OptionsHit::TitleBar => {
                                state.dragging_options = Some((x - pl.win.left, y - pl.win.top));
                                capture_mouse = true;
                            }
                            OptionsHit::None => if !in_rect(pl.win, x, y) {
                                let is_dirty = state.options_dialog.as_ref().map(|o| o.is_dirty()).unwrap_or(false);
                                if !is_dirty { state.close_options_dialog(); }
                            },
                        }
                        return;
                    }

                    if state.props_dialog.is_some() {
                        let (hit, pl) = {
                            let pd = state.props_dialog.as_ref().unwrap();
                            (pd.hit_test(state.width, state.height, x, y), pd.layout(state.width, state.height))
                        };
                        match hit {
                            PropsHit::Close | PropsHit::Cancel => state.close_props_dialog(),
                            PropsHit::Ok => { commit_props_rename(state); state.close_props_dialog(); }
                            PropsHit::Apply => commit_props_rename(state),
                            PropsHit::Tab(idx) => if let Some(&(tid, _, _)) = pl.tabs.get(idx) {
                                if let Some(pd) = &mut state.props_dialog { pd.tab = tid; pd.name_input.blur(); }
                            },
                            PropsHit::NameBox => if let Some(pd) = &mut state.props_dialog {
                                if !pd.is_drive { pd.name_input.focus_at_x(&state.fonts, &state.fonts.small, x - (pl.name_box.left + 8.0)); }
                            },
                            PropsHit::ChangeOpenWith => if let Some(pd) = &state.props_dialog { open_with_path = Some(pd.path.clone()); },
                            PropsHit::ToggleRO => if let Some(pd) = &mut state.props_dialog { pd.pending_attrs ^= FILE_ATTRIBUTE_READONLY.0; },
                            PropsHit::ToggleHidden => if let Some(pd) = &mut state.props_dialog { pd.pending_attrs ^= FILE_ATTRIBUTE_HIDDEN.0; },
                            PropsHit::ToggleArchive => if let Some(pd) = &mut state.props_dialog { pd.pending_attrs ^= FILE_ATTRIBUTE_ARCHIVE.0; },
                            PropsHit::DiskCleanup => if let Some(pd) = &state.props_dialog { cleanup_letter = Some(pd.drive_letter.clone()); },
                            PropsHit::CheckDrive => if let Some(pd) = &state.props_dialog { check_letter = Some(pd.drive_letter.clone()); },
                            PropsHit::OptimizeDrive => do_optimize = true,
                            PropsHit::TitleBar => {
                                if let Some(pd) = &mut state.props_dialog { pd.name_input.blur(); }
                                state.dragging_props = Some((x - pl.win.left, y - pl.win.top));
                                capture_mouse = true;
                            }
                            PropsHit::None => {
                                if let Some(pd) = &mut state.props_dialog { pd.name_input.blur(); }
                                if !in_rect(pl.win, x, y) {
                                    let is_dirty = state.props_dialog.as_ref().map(|p| p.is_dirty()).unwrap_or(false);
                                    if !is_dirty { state.close_props_dialog(); }
                                }
                            }
                        }
                        return;
                    }

                    match state.hit_test(x, y) {
                        HitZone::WinMin => win_action = Some(WinAction::Minimize),
                        HitZone::WinMax => win_action = Some(WinAction::MaxToggle),
                        HitZone::WinClose => win_action = Some(WinAction::Close),
                        HitZone::CtxItem(i) => if let Some(cm) = &mut state.ctx_menu {
                            match cm.items.get(i).cloned() {
                                Some(CtxEntry::Item { action, enabled: true, .. }) => {
                                    let (tp, td) = (cm.target_path.clone(), cm.target_is_dir);
                                    state.close_ctx_menu();
                                    pending_ctx = Some((action, tp, td));
                                }
                                Some(CtxEntry::Submenu { .. }) => { cm.open_sub = Some(i); cm.sub_open_time = Instant::now(); }
                                _ => {}
                            }
                        },
                        HitZone::SubItem(si) => {
                            let picked = state.ctx_menu.as_ref().and_then(|cm| {
                                let oi = cm.open_sub?;
                                let CtxEntry::Submenu { items, .. } = cm.items.get(oi)? else { return None };
                                let CtxEntry::Item { action, enabled: true, .. } = items.get(si)? else { return None };
                                Some((*action, cm.target_path.clone(), cm.target_is_dir))
                            });
                            if let Some(p) = picked { state.close_ctx_menu(); pending_ctx = Some(p); }
                        }
                        HitZone::BtnShot => do_toggle_shot = true,
                        HitZone::QuickViewDetails => state.set_view_mode(ViewMode::Details),
                        HitZone::QuickViewLarge => state.set_view_mode(ViewMode::LargeIcons),
                        HitZone::ThemeBtn | HitZone::SidebarSettings => { state.close_ctx_menu(); state.settings_open = !state.settings_open; state.set_focus(FocusField::None); }
                        HitZone::ThemePreset(i) => {
                            let chosen = ALL_THEMES[i];
                            let switching_engine = chosen.is_meglass() != state.theme.is_meglass();
                            state.theme = chosen;
                            save_config(chosen, state.view_mode, &state.tab().current_path, &state.glass);
                            if switching_engine { do_relaunch = true; } else { new_chrome = Some((chosen, state.shot_mode)); }
                        }
                        HitZone::PanelSlider(i) => { state.dragging_slider = Some(i); state.update_slider(i, x); capture_mouse = true; }
                        HitZone::AddrRecent(i) => if let Some(p) = state.recent_paths.get(i).cloned() { state.navigate_active(&p, true, 1.0); state.set_focus(FocusField::None); },
                        HitZone::AddrClear => { state.addr_input.clear(); state.set_focus(FocusField::Address); state.addr_input.focused = true; }
                        other => {
                            state.close_ctx_menu();
                            if state.settings_open && !in_rect(state.panel_rect(), x, y) { state.settings_open = false; }
                            match other {
                                HitZone::Tab(i) => state.switch_tab(i),
                                HitZone::TabClose(i) => state.close_tab(i),
                                HitZone::TabAdd => state.add_tab_at(THIS_PC_PATH),
                                HitZone::CmdNew => { state.open_new_dropdown(); state.request_new_icons(hwnd); }
                                HitZone::CmdBtn(i) => if state.cmd_btn_enabled(i) {
                                    match i {
                                        0 => { let paths = state.tab().selected_paths(); if !paths.is_empty() { state.file_clip = Some((paths, true)); state.show_toast("Cut to clipboard"); } }
                                        1 => { let paths = state.tab().selected_paths(); if !paths.is_empty() { state.file_clip = Some((paths, false)); state.show_toast("Copied to clipboard"); } }
                                        2 => pending_ctx = Some((CtxAction::Paste, state.tab().current_path.clone(), true)),
                                        3 => if let Some(fidx) = state.tab().selected { state.begin_rename(fidx); },
                                        4 => {
                                            let paths = state.tab().selected_paths();
                                            let txt = if !paths.is_empty() { paths.join("\n") } else {
                                                match state.tab().pc_selected {
                                                    Some(PcSelection::Folder(fi)) => state.quick_folders.get(fi).map(|f| f.path.clone()).unwrap_or_default(),
                                                    Some(PcSelection::Drive(di)) => state.drives.get(di).map(|d| d.path.clone()).unwrap_or_default(),
                                                    None => String::new(),
                                                }
                                            };
                                            if !txt.is_empty() { copy_to_clipboard(hwnd, &txt); state.show_toast("Path copied for sharing"); }
                                        }
                                        5 => {
                                            let paths = state.tab().selected_paths();
                                            for p in paths { send_to_recycle_bin(hwnd, &p); }
                                            let (sb, sa, opts) = (state.sort_by, state.sort_asc, state.options);
                                            state.tab_mut().refresh(sb, sa, opts);
                                            state.clamp_active_scroll();
                                        }
                                        6 => state.open_cmd_dropdown(6, build_sort_entries(state.sort_by, state.sort_asc)),
                                        7 => state.open_cmd_dropdown(7, build_view_entries(state.view_mode)),
                                        8 => {
                                            let dl = state.active_drive_letter();
                                            let can_drive = dl.is_some();
                                            let can_fmt = dl.as_deref().map(|d| !d.eq_ignore_ascii_case("C:")).unwrap_or(false);
                                            let cur = state.tab().current_path.clone();
                                            let can_pin = cur != THIS_PC_PATH && !state.sidebar.iter().any(|s| s.path.eq_ignore_ascii_case(&cur));
                                            let has_items = !state.tab().filtered.is_empty();
                                            state.open_cmd_dropdown(8, build_more_entries(can_drive, can_fmt, can_pin, has_items));
                                        }
                                        _ => {}
                                    }
                                },
                                HitZone::BtnBack => { state.set_focus(FocusField::None); let (sb, sa, opts) = (state.sort_by, state.sort_asc, state.options); if state.tab_mut().go_back(sb, sa, opts) { state.trigger_nav_anim(-1.0); } }
                                HitZone::BtnForward => { state.set_focus(FocusField::None); let (sb, sa, opts) = (state.sort_by, state.sort_asc, state.options); if state.tab_mut().go_forward(sb, sa, opts) { state.trigger_nav_anim(1.0); } }
                                HitZone::BtnUp => { state.set_focus(FocusField::None); let (sb, sa, opts) = (state.sort_by, state.sort_asc, state.options); if state.tab_mut().go_up(sb, sa, opts) { state.trigger_nav_anim(-1.0); } }
                                HitZone::BtnRefresh => { state.drives = load_drives(); state.new_items = load_shell_new_items(); state.thumb_raw_cache.clear(); state.thumb_gpu_cache.clear(); let (sb, sa, opts) = (state.sort_by, state.sort_asc, state.options); state.tab_mut().refresh(sb, sa, opts); state.clamp_active_scroll(); state.trigger_nav_anim(1.0); }
                                HitZone::Breadcrumb(i) => { let crumbs = state.build_breadcrumbs(); if let Some(c) = crumbs.get(i) { let target = c.path.clone(); state.set_focus(FocusField::None); state.navigate_active(&target, true, -1.0); } }
                                HitZone::AddressBarEmpty => {
                                    let ar = state.addr_rect();
                                    if state.focus != FocusField::Address {
                                        let initial = if state.tab().is_this_pc() { String::new() } else { state.tab().current_path.clone() };
                                        state.addr_input.set_text(initial);
                                        state.set_focus(FocusField::Address);
                                        state.addr_input.focus_select_all();
                                    } else {
                                        state.addr_input.focus_at_x(&state.fonts, &state.fonts.body, x - (ar.left + 14.0));
                                    }
                                }
                                HitZone::SearchBox => if let Some(sr) = state.search_rect() {
                                    state.set_focus(FocusField::Search);
                                    let idx = state.active_tab;
                                    state.tabs[idx].search_input.focus_at_x(&state.fonts, &state.fonts.small, x - (sr.left + 32.0));
                                },
                                HitZone::SearchClear => {
                                    SEARCH_GEN.fetch_add(1, Ordering::Relaxed);
                                    unsafe { let _ = KillTimer(Some(hwnd), TIMER_SEARCH); }
                                    let p = state.tab().current_path.clone();
                                    let (sb, sa, opts) = (state.sort_by, state.sort_asc, state.options);
                                    let tab = state.tab_mut();
                                    tab.search_input.clear();
                                    tab.entries = if p == THIS_PC_PATH { Vec::new() } else { let mut e = read_entries_opts(&p, opts); sort_entries(&mut e, sb, sa); e };
                                    tab.rebuild_local_filter();
                                    state.set_focus(FocusField::Search);
                                }
                                HitZone::SidebarItem(i) => if let Some(item) = state.sidebar.get(i) { let p = item.path.clone(); state.set_focus(FocusField::None); state.navigate_active(&p, true, 1.0); },
                                HitZone::ThisPcFolder(i) => {
                                    state.set_focus(FocusField::None);
                                    state.tab_mut().pc_selected = Some(PcSelection::Folder(i));
                                    if state.options.single_click_open {
                                        if let Some(f) = state.quick_folders.get(i) {
                                            let p = f.path.clone();
                                            if state.options.same_window { state.navigate_active(&p, true, 1.0); } else { state.add_tab_at(&p); }
                                        }
                                    }
                                }
                                HitZone::ThisPcDrive(i) => {
                                    state.set_focus(FocusField::None);
                                    state.tab_mut().pc_selected = Some(PcSelection::Drive(i));
                                    if state.options.single_click_open {
                                        if let Some(d) = state.drives.get(i) {
                                            let p = d.path.clone();
                                            if state.options.same_window { state.navigate_active(&p, true, 1.0); } else { state.add_tab_at(&p); }
                                        }
                                    }
                                }
                                HitZone::FileRow(i) => {
                                    if state.options.single_click_open {
                                        state.tab_mut().selected_multi.clear();
                                        state.tab_mut().selected = Some(i);
                                        if let Some(entry) = state.tab().selected_entry() {
                                            let target = entry.full_path.clone();
                                            if entry.is_dir {
                                                if state.options.same_window { state.navigate_active(&target, true, 1.0); } else { state.add_tab_at(&target); }
                                            } else {
                                                single_click_file = Some(target);
                                            }
                                        }
                                    } else {
                                        let now = Instant::now();
                                        let already_selected = state.tab().selected == Some(i) && state.tab().selected_count() == 1;
                                        let was_recent = state.last_click.map(|(li, t)| li == i && now.duration_since(t) < Duration::from_millis(900)).unwrap_or(false);
                                        state.set_focus(FocusField::None);
                                        state.tab_mut().selected_multi.clear();
                                        state.tab_mut().selected = Some(i);
                                        if already_selected && was_recent && state.rename_hit_name(i, x, y) {
                                            state.begin_rename(i);
                                        } else {
                                            state.last_click = Some((i, now));
                                        }
                                    }
                                }
                                HitZone::ListEmpty | HitZone::None => {
                                    state.set_focus(FocusField::None);
                                    state.tab_mut().select_none();
                                    state.tab_mut().pc_selected = None;
                                }
                                _ => {}
                            }
                        }
                    }
                }
            });

            if let Some(p) = single_click_file { open_with_windows(hwnd, &p); }
            if let Some(p) = open_with_path { open_with_picker(&p); }
            if let Some(d) = cleanup_letter { launch_disk_cleanup(&d); }
            if let Some(d) = check_letter { launch_disk_check(hwnd, &d); }
            if do_optimize { launch_disk_optimize(); }
            if let Some(act) = win_action {
                unsafe {
                    match act {
                        WinAction::Minimize => { let _ = ShowWindow(hwnd, SW_MINIMIZE); }
                        WinAction::MaxToggle => { if IsZoomed(hwnd).as_bool() { let _ = ShowWindow(hwnd, SW_RESTORE); } else { let _ = ShowWindow(hwnd, SW_MAXIMIZE); } }
                        WinAction::Close => { let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)); }
                    }
                }
                return LRESULT(0);
            }
            if let Some((action, tp, td)) = pending_ctx { run_ctx_action(hwnd, action, tp, td); return LRESULT(0); }
            if do_relaunch { relaunch_self(); return LRESULT(0); }
            if do_toggle_shot { toggle_shot_mode(hwnd); return LRESULT(0); }
            if capture_mouse { unsafe { SetCapture(hwnd); } }
            if let Some((t, sm)) = new_chrome { apply_window_chrome(hwnd, t, sm); }
            sync_caret_timer(hwnd);
            ensure_anim_timer(hwnd);
            repaint(hwnd);
            LRESULT(0)
        }
        WM_LBUTTONDBLCLK => {
            let (x, y) = ((lparam.0 & 0xFFFF) as i16 as f32, ((lparam.0 >> 16) & 0xFFFF) as i16 as f32);
            let mut file_to_open = None;
            APP.with(|cell| {
                if let Some(state) = cell.borrow_mut().as_mut() {
                    if !state.settings_open && state.ctx_menu.is_none() && state.props_dialog.is_none() && state.options_dialog.is_none() {
                        match state.hit_test_base(x, y) {
                            HitZone::ThisPcFolder(i) => if let Some(f) = state.quick_folders.get(i) {
                                let p = f.path.clone();
                                if state.options.same_window { state.navigate_active(&p, true, 1.0); } else { state.add_tab_at(&p); }
                            },
                            HitZone::ThisPcDrive(i) => if let Some(d) = state.drives.get(i) {
                                let p = d.path.clone();
                                if state.options.same_window { state.navigate_active(&p, true, 1.0); } else { state.add_tab_at(&p); }
                            },
                            HitZone::FileRow(i) => {
                                let renaming_this = state.rename.as_ref().map(|r| r.fidx == i).unwrap_or(false);
                                if !renaming_this {
                                    state.tab_mut().selected_multi.clear();
                                    state.tab_mut().selected = Some(i);
                                    if let Some(entry) = state.tab().selected_entry() {
                                        let target = entry.full_path.clone();
                                        if entry.is_dir {
                                            if state.options.same_window { state.navigate_active(&target, true, 1.0); } else { state.add_tab_at(&target); }
                                        } else { file_to_open = Some(target); }
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                }
            });
            if let Some(path) = file_to_open { open_with_windows(hwnd, &path); }
            ensure_anim_timer(hwnd); repaint(hwnd); LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) as u16 as i16) as f32;
            APP.with(|cell| {
                if let Some(state) = cell.borrow_mut().as_mut() {
                    if !state.settings_open && state.ctx_menu.is_none() && state.props_dialog.is_none() && state.options_dialog.is_none() {
                        let step = match state.view_mode { ViewMode::List => 112.0, ViewMode::ExtraLargeIcons | ViewMode::LargeIcons => 90.0, _ => 72.0 };
                        state.tab_mut().scroll -= (delta / 120.0) * step;
                        state.clamp_active_scroll();
                    }
                }
            });
            repaint(hwnd); LRESULT(0)
        }
        WM_KILLFOCUS => {
            APP.with(|cell| { if let Some(state) = cell.borrow_mut().as_mut() { if state.rename.is_some() { state.commit_rename(); } } });
            sync_caret_timer(hwnd); repaint(hwnd); LRESULT(0)
        }
        WM_CHAR => {
            if let Some(ch) = char::from_u32(wparam.0 as u32) {
                if !ch.is_control() {
                    let mut should_search = false;
                    APP.with(|cell| {
                        if let Some(state) = cell.borrow_mut().as_mut() {
                            if state.options_dialog.is_some() { return; }
                            if let Some(rn) = &mut state.rename {
                                if is_valid_filename_char(ch) {
                                    if rn.replace_all { rn.input.clear(); rn.caret = 0; rn.replace_all = false; }
                                    let b = char_to_byte(&rn.input, rn.caret.min(char_len(&rn.input)));
                                    rn.input.insert(b, ch);
                                    rn.caret = (rn.caret + 1).min(char_len(&rn.input));
                                    rn.blink = Instant::now();
                                }
                                return;
                            }
                            if let Some(pd) = &mut state.props_dialog {
                                if !pd.is_drive && pd.name_input.focused { pd.name_input.insert_char(ch, true); }
                                return;
                            }
                            match state.focus {
                                FocusField::Address => { state.addr_input.insert_char(ch, false); }
                                FocusField::Search => {
                                    let (sb, sa, opts) = (state.sort_by, state.sort_asc, state.options);
                                    let tab = state.tab_mut();
                                    if tab.search_input.insert_char(ch, false) {
                                        if !tab.is_this_pc() {
                                            if tab.recursive_active {
                                                let p = tab.current_path.clone();
                                                let mut e = read_entries_opts(&p, opts);
                                                sort_entries(&mut e, sb, sa);
                                                tab.entries = e;
                                            }
                                            tab.rebuild_local_filter();
                                        }
                                        should_search = true;
                                    }
                                }
                                FocusField::None => {}
                            }
                        }
                    });
                    if should_search { schedule_live_search(hwnd); }
                    repaint(hwnd);
                }
            }
            LRESULT(0)
        }
        WM_SYSKEYDOWN => {
            if VIRTUAL_KEY(wparam.0 as u16) == VK_RETURN {
                let target = APP.with(|cell| {
                    cell.borrow().as_ref().and_then(|s| {
                        if s.tab().is_this_pc() && !s.tab().recursive_active {
                            match s.tab().pc_selected {
                                Some(PcSelection::Folder(i)) => s.quick_folders.get(i).map(|f| (f.path.clone(), true)),
                                Some(PcSelection::Drive(i)) => s.drives.get(i).map(|d| (d.path.clone(), true)),
                                None => Some((THIS_PC_PATH.to_string(), true)),
                            }
                        } else if let Some(e) = s.tab().selected_entry() {
                            Some((e.full_path.clone(), e.is_dir))
                        } else if !s.tab().is_this_pc() {
                            Some((s.tab().current_path.clone(), true))
                        } else { None }
                    })
                });
                if let Some((tp, td)) = target { run_ctx_action(hwnd, CtxAction::Properties, tp, td); }
                return LRESULT(0);
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_KEYDOWN => {
            let vk = VIRTUAL_KEY(wparam.0 as u16);
            if vk == VK_F12 { toggle_shot_mode(hwnd); return LRESULT(0); }
            let (ctrl, shift) = unsafe { (GetKeyState(VK_CONTROL.0 as i32) < 0, GetKeyState(VK_SHIFT.0 as i32) < 0) };
            let (mut pending_ctx, mut reschedule_search, mut instant_search) = (None, false, false);
            APP.with(|cell| {
                if let Some(state) = cell.borrow_mut().as_mut() {
                    if state.options_dialog.is_some() {
                        match vk {
                            VK_ESCAPE => state.close_options_dialog(),
                            VK_RETURN => { state.apply_options_dialog(); state.close_options_dialog(); }
                            _ => {}
                        }
                        return;
                    }
                    if state.rename.is_some() {
                        match vk {
                            VK_ESCAPE => state.cancel_rename(),
                            VK_RETURN => state.commit_rename(),
                            VK_LEFT => if let Some(rn) = &mut state.rename {
                                if rn.replace_all { rn.replace_all = false; rn.caret = 0; } else { rn.caret = rn.caret.saturating_sub(1); }
                                rn.blink = Instant::now();
                            },
                            VK_RIGHT => if let Some(rn) = &mut state.rename {
                                let len = char_len(&rn.input);
                                if rn.replace_all { rn.replace_all = false; rn.caret = len; } else { rn.caret = (rn.caret + 1).min(len); }
                                rn.blink = Instant::now();
                            },
                            VK_HOME => if let Some(rn) = &mut state.rename { rn.replace_all = false; rn.caret = 0; rn.blink = Instant::now(); },
                            VK_END => if let Some(rn) = &mut state.rename { rn.replace_all = false; rn.caret = char_len(&rn.input); rn.blink = Instant::now(); },
                            VK_BACK => if let Some(rn) = &mut state.rename {
                                if rn.replace_all { rn.input.clear(); rn.caret = 0; rn.replace_all = false; }
                                else if rn.caret > 0 {
                                    let prev = rn.caret - 1;
                                    let (b0, b1) = (char_to_byte(&rn.input, prev), char_to_byte(&rn.input, rn.caret));
                                    rn.input.replace_range(b0..b1, "");
                                    rn.caret = prev;
                                }
                                rn.blink = Instant::now();
                            },
                            VK_DELETE => if let Some(rn) = &mut state.rename {
                                if rn.replace_all { rn.input.clear(); rn.caret = 0; rn.replace_all = false; }
                                else if rn.caret < char_len(&rn.input) {
                                    let (b0, b1) = (char_to_byte(&rn.input, rn.caret), char_to_byte(&rn.input, rn.caret + 1));
                                    rn.input.replace_range(b0..b1, "");
                                }
                                rn.blink = Instant::now();
                            },
                            _ if ctrl && vk.0 == 0x41 => if let Some(rn) = &mut state.rename { rn.replace_all = true; rn.caret = char_len(&rn.input); rn.blink = Instant::now(); },
                            _ => {}
                        }
                        return;
                    }
                    if state.props_dialog.is_some() {
                        match vk {
                            VK_ESCAPE => state.close_props_dialog(),
                            VK_RETURN => { commit_props_rename(state); state.close_props_dialog(); }
                            VK_LEFT => if let Some(pd) = &mut state.props_dialog { if !pd.is_drive && pd.name_input.focused { pd.name_input.move_left(); } }
                            VK_RIGHT => if let Some(pd) = &mut state.props_dialog { if !pd.is_drive && pd.name_input.focused { pd.name_input.move_right(); } }
                            VK_HOME => if let Some(pd) = &mut state.props_dialog { if !pd.is_drive && pd.name_input.focused { pd.name_input.move_home(); } }
                            VK_END => if let Some(pd) = &mut state.props_dialog { if !pd.is_drive && pd.name_input.focused { pd.name_input.move_end(); } }
                            VK_BACK => if let Some(pd) = &mut state.props_dialog { if !pd.is_drive && pd.name_input.focused { pd.name_input.backspace(); } }
                            VK_DELETE => if let Some(pd) = &mut state.props_dialog { if !pd.is_drive && pd.name_input.focused { pd.name_input.delete(); } }
                            _ if ctrl && vk.0 == 0x41 => if let Some(pd) = &mut state.props_dialog { if !pd.is_drive && pd.name_input.focused { pd.name_input.select_all_text(); } }
                            _ => {}
                        }
                        return;
                    }
                    match state.focus {
                        FocusField::Address => match vk {
                            VK_RETURN => { let target = state.addr_input.text.clone(); if state.navigate_active(&target, true, 1.0) { state.set_focus(FocusField::None); } }
                            VK_ESCAPE => state.set_focus(FocusField::None),
                            VK_LEFT => state.addr_input.move_left(),
                            VK_RIGHT => state.addr_input.move_right(),
                            VK_HOME => state.addr_input.move_home(),
                            VK_END => state.addr_input.move_end(),
                            VK_BACK => { state.addr_input.backspace(); }
                            VK_DELETE => { state.addr_input.delete(); }
                            _ if ctrl && vk.0 == 0x41 => state.addr_input.select_all_text(),
                            _ => {}
                        },
                        FocusField::Search => match vk {
                            VK_RETURN => instant_search = true,
                            VK_ESCAPE => {
                                SEARCH_GEN.fetch_add(1, Ordering::Relaxed);
                                unsafe { let _ = KillTimer(Some(hwnd), TIMER_SEARCH); }
                                let p = state.tab().current_path.clone();
                                let (sb, sa, opts) = (state.sort_by, state.sort_asc, state.options);
                                let tab = state.tab_mut();
                                tab.search_input.clear();
                                tab.entries = if p == THIS_PC_PATH { Vec::new() } else { let mut e = read_entries_opts(&p, opts); sort_entries(&mut e, sb, sa); e };
                                tab.rebuild_local_filter();
                                state.set_focus(FocusField::None);
                            }
                            VK_LEFT => state.tab_mut().search_input.move_left(),
                            VK_RIGHT => state.tab_mut().search_input.move_right(),
                            VK_HOME => state.tab_mut().search_input.move_home(),
                            VK_END => state.tab_mut().search_input.move_end(),
                            VK_BACK | VK_DELETE => {
                                let (sb, sa, opts) = (state.sort_by, state.sort_asc, state.options);
                                let tab = state.tab_mut();
                                let changed = if vk == VK_BACK { tab.search_input.backspace() } else { tab.search_input.delete() };
                                if changed {
                                    SEARCH_GEN.fetch_add(1, Ordering::Relaxed);
                                    if !tab.is_this_pc() {
                                        if tab.recursive_active {
                                            let p = tab.current_path.clone();
                                            let mut e = read_entries_opts(&p, opts);
                                            sort_entries(&mut e, sb, sa);
                                            tab.entries = e;
                                        }
                                        tab.rebuild_local_filter();
                                    } else if tab.search_input.text.is_empty() {
                                        tab.entries.clear();
                                        tab.rebuild_local_filter();
                                    }
                                    if tab.search_input.text.trim().len() >= 2 { reschedule_search = true; }
                                }
                            }
                            _ if ctrl && vk.0 == 0x41 => state.tab_mut().search_input.select_all_text(),
                            _ => {}
                        },
                        FocusField::None => {
                            if ctrl && shift && (0x31..=0x38).contains(&vk.0) { state.set_view_mode(ViewMode::from_idx((vk.0 - 0x31) as usize)); }
                            else if ctrl {
                                match vk.0 {
                                    0x41 => if !state.tab().is_this_pc() { state.tab_mut().select_all(); },
                                    0x43 => if let Some(e) = state.tab().selected_entry() { pending_ctx = Some((CtxAction::Copy, e.full_path.clone(), e.is_dir)); },
                                    0x58 => if let Some(e) = state.tab().selected_entry() { pending_ctx = Some((CtxAction::Cut, e.full_path.clone(), e.is_dir)); },
                                    0x56 => pending_ctx = Some((CtxAction::Paste, state.tab().current_path.clone(), true)),
                                    _ => {}
                                }
                            } else {
                                let (lay, count) = (state.view_layout(), state.tab().filtered.len());
                                match vk {
                                    VK_ESCAPE => { state.settings_open = false; state.close_ctx_menu(); }
                                    VK_DELETE => if let Some(e) = state.tab().selected_entry() { pending_ctx = Some((CtxAction::Delete, e.full_path.clone(), e.is_dir)); },
                                    VK_RIGHT if count > 0 => { let step = if lay.col_major { lay.rows } else { 1 }; let next = state.tab().selected.map(|i| (i + step).min(count - 1)).unwrap_or(0); state.tab_mut().selected_multi.clear(); state.tab_mut().selected = Some(next); }
                                    VK_LEFT if count > 0 => { let step = if lay.col_major { lay.rows } else { 1 }; let next = state.tab().selected.map(|i| i.saturating_sub(step)).unwrap_or(0); state.tab_mut().selected_multi.clear(); state.tab_mut().selected = Some(next); }
                                    VK_DOWN if count > 0 => { let step = if lay.col_major { 1 } else { lay.cols }; let next = state.tab().selected.map(|i| (i + step).min(count - 1)).unwrap_or(0); state.tab_mut().selected_multi.clear(); state.tab_mut().selected = Some(next); }
                                    VK_UP if count > 0 => { let step = if lay.col_major { 1 } else { lay.cols }; let next = state.tab().selected.map(|i| i.saturating_sub(step)).unwrap_or(0); state.tab_mut().selected_multi.clear(); state.tab_mut().selected = Some(next); }
                                    VK_RETURN => {
                                        if state.tab().is_this_pc() && !state.tab().recursive_active {
                                            match state.tab().pc_selected {
                                                Some(PcSelection::Folder(i)) => if let Some(f) = state.quick_folders.get(i) { let p = f.path.clone(); state.navigate_active(&p, true, 1.0); },
                                                Some(PcSelection::Drive(i)) => if let Some(d) = state.drives.get(i) { let p = d.path.clone(); state.navigate_active(&p, true, 1.0); },
                                                None => {}
                                            }
                                        } else if let Some(entry) = state.tab().selected_entry() { pending_ctx = Some((CtxAction::Open, entry.full_path.clone(), entry.is_dir)); }
                                    }
                                    VK_BACK => { let (sb, sa, opts) = (state.sort_by, state.sort_asc, state.options); if state.tab_mut().go_up(sb, sa, opts) { state.trigger_nav_anim(-1.0); } }
                                    VK_F5 => pending_ctx = Some((CtxAction::Refresh, state.tab().current_path.clone(), true)),
                                    _ if vk.0 == 0x71 => if let Some(fidx) = state.tab().selected { state.begin_rename(fidx); },
                                    _ => {}
                                }
                            }
                        }
                    }
                }
            });
            if let Some((action, tp, td)) = pending_ctx { run_ctx_action(hwnd, action, tp, td); return LRESULT(0); }
            if instant_search { unsafe { let _ = KillTimer(Some(hwnd), TIMER_SEARCH); } trigger_auto_search(hwnd); } else if reschedule_search { schedule_live_search(hwnd); }
            sync_caret_timer(hwnd);
            ensure_anim_timer(hwnd);
            repaint(hwnd);
            LRESULT(0)
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            unsafe { let _ = BeginPaint(hwnd, &mut ps); }
            render_frame(hwnd);
            unsafe { let _ = EndPaint(hwnd, &ps); }
            LRESULT(0)
        }
        WM_DESTROY => unsafe {
            let _ = KillTimer(Some(hwnd), TIMER_FRAME);
            let _ = KillTimer(Some(hwnd), TIMER_ANIM);
            let _ = KillTimer(Some(hwnd), TIMER_SEARCH);
            let _ = KillTimer(Some(hwnd), TIMER_CARET);
            APP.with(|cell| {
                if let Some(s) = cell.borrow().as_ref() { save_config(s.theme, s.view_mode, &s.tab().current_path, &s.glass); }
                *cell.borrow_mut() = None;
            });
            PostQuitMessage(0);
            LRESULT(0)
        },
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn main() -> Result<()> {
    let startup_cfg = load_config();
    let ex_style = if startup_cfg.active.is_meglass() { WINDOW_EX_STYLE::default() } else { WS_EX_LAYERED };
    unsafe {
        let hinstance = GetModuleHandleW(None)?;
        let class_name = w!("ExplorustWindow");
        let wc = WNDCLASSW {
            style: CS_DBLCLKS,
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinstance.into(),
            lpszClassName: class_name,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            hbrBackground: HBRUSH(GetStockObject(BLACK_BRUSH).0),
            ..Default::default()
        };
        RegisterClassW(&wc);
        let hwnd = CreateWindowExW(ex_style, class_name, w!("Explorust"), WS_OVERLAPPEDWINDOW, CW_USEDEFAULT, CW_USEDEFAULT, 1240, 750, None, None, Some(hinstance.into()), None)?;
        let _ = ShowWindow(hwnd, SW_SHOW);
        repaint(hwnd);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).into() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    Ok(())
}