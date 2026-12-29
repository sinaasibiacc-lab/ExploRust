#![windows_subsystem = "windows"]

mod meglass;
mod thumbs;

use meglass::{MeGlassEngine, MeGlassParams};
use thumbs::{ThumbKey, WM_THUMB_READY};

use std::{
    cell::RefCell,
    collections::{HashMap, VecDeque},
    env, fs,
    path::{Path, PathBuf},
    process::Command,
    ptr::copy_nonoverlapping,
    sync::{
        atomic::{AtomicU64, AtomicUsize, Ordering},
        Arc, Condvar, Mutex,
    },
    thread,
    time::{Instant, SystemTime, UNIX_EPOCH},
};

use windows::{
    core::*,
    Win32::{
        Foundation::*,
        Graphics::{
            Direct2D::{Common::*, *},
            DirectWrite::*,
            Dwm::*,
            Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
            Gdi::{BeginPaint, EndPaint, GetStockObject, InvalidateRect, ScreenToClient, BLACK_BRUSH, HBRUSH, PAINTSTRUCT},
        },
        Storage::FileSystem::*,
        System::{
            DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData},
            LibraryLoader::GetModuleHandleW,
            Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE},
        },
        UI::{
            Controls::MARGINS,
            Input::KeyboardAndMouse::{
                GetKeyState, ReleaseCapture, SetCapture, VIRTUAL_KEY, VK_BACK, VK_CONTROL,
                VK_DELETE, VK_DOWN, VK_ESCAPE, VK_F12, VK_F5, VK_LEFT, VK_RETURN, VK_RIGHT,
                VK_SHIFT, VK_UP,
            },
            Shell::{
                SHFileOperationW, ShellExecuteExW, ShellExecuteW, FOF_ALLOWUNDO, FO_DELETE,
                SEE_MASK_INVOKEIDLIST, SHELLEXECUTEINFOW, SHFILEOPSTRUCTW,
            },
            WindowsAndMessaging::*,
        },
    },
};

// ===== ثابت‌ها =====
const THIS_PC_PATH: &str = "This PC";
const WM_SEARCH_UPDATE: u32 = 0x8000 + 1;
const WM_SEARCH_DONE: u32 = 0x8000 + 2;
const CF_UNICODETEXT_FMT: u32 = 13;
const XBUTTON1_VAL: u16 = 0x0001;
const XBUTTON2_VAL: u16 = 0x0002;
const TIMER_FRAME: usize = 1;
const TIMER_ANIM: usize = 2;
const TIMER_SEARCH: usize = 3;

const TAB_BAR_H: f32 = 42.0;
const NAV_BAR_H: f32 = 46.0;
const TOP_H: f32 = TAB_BAR_H + NAV_BAR_H;
const WIN_BTN_W: f32 = 46.0;
const WIN_CTRLS_W: f32 = WIN_BTN_W * 3.0; // 138
const SIDEBAR_W: f32 = 216.0;
const CMD_BAR_H: f32 = 42.0;
const HEADER_H: f32 = 32.0;
const STATUS_H: f32 = 30.0;
const THEME_BTN_W: f32 = 164.0;
const SHOT_BTN_W: f32 = 34.0;
const PANEL_W: f32 = 292.0;
const CTX_W: f32 = 244.0;
const SUB_W: f32 = 266.0;
const CTX_ITEM_H: f32 = 30.0;
const CTX_SEP_H: f32 = 9.0;

const NAV_ANIM_SECS: f32 = 0.24;
const TAB_ANIM_SECS: f32 = 0.22;

// ===== آیکون‌های Windows 11 (Segoe Fluent Icons) =====
const IC_WIN_MIN: &str = "\u{E921}";
const IC_WIN_MAX: &str = "\u{E922}";
const IC_WIN_RESTORE: &str = "\u{E923}";
const IC_WIN_CLOSE: &str = "\u{E8BB}";
const IC_BACK: &str = "\u{E72B}";
const IC_FORWARD: &str = "\u{E72A}";
const IC_UP: &str = "\u{E74A}";
const IC_REFRESH: &str = "\u{E72C}";
const IC_SEARCH: &str = "\u{E721}";
const IC_ADD: &str = "\u{E710}";
const IC_CLOSE: &str = "\u{E711}";
const IC_CHEVRON_DOWN: &str = "\u{E70D}";
const IC_CHEVRON_RIGHT: &str = "\u{E76C}";
const IC_HOME: &str = "\u{E80F}";
const IC_FOLDER: &str = "\u{E8B7}";
const IC_OPEN: &str = "\u{E8E5}";
const IC_DESKTOP: &str = "\u{E7F4}";
const IC_DOWNLOAD: &str = "\u{E896}";
const IC_DOC: &str = "\u{E8A5}";
const IC_PICTURE: &str = "\u{EB9F}";
const IC_MUSIC: &str = "\u{E8D6}";
const IC_VIDEO: &str = "\u{E714}";
const IC_DRIVE: &str = "\u{EDA2}";
const IC_CUT: &str = "\u{E8C6}";
const IC_COPY: &str = "\u{E8C8}";
const IC_PASTE: &str = "\u{E77F}";
const IC_RENAME: &str = "\u{E8AC}";
const IC_DELETE: &str = "\u{E74D}";
const IC_SORT: &str = "\u{E8CB}";
const IC_SETTINGS: &str = "\u{E713}";
const IC_MORE: &str = "\u{E712}";
const IC_SHARE: &str = "\u{E72D}";
const IC_LIST: &str = "\u{E8FD}";
const IC_GRID: &str = "\u{E80A}";
const IC_TILES: &str = "\u{E8A9}";
const IC_CONTENT: &str = "\u{E8F1}";
const IC_CAMERA: &str = "\u{E722}";
const IC_TERMINAL: &str = "\u{E756}";
const IC_INFO: &str = "\u{E946}";
const IC_CHECK: &str = "\u{E73E}";
const IC_LINK: &str = "\u{E71B}";

fn ease_out_back(t: f32) -> f32 {
    let c1 = 1.45;
    let c3 = c1 + 1.0;
    let u = t.clamp(0.0, 1.0) - 1.0;
    1.0 + c3 * u * u * u + c1 * u * u
}
fn ease_out_cubic(t: f32) -> f32 {
    let u = 1.0 - t.clamp(0.0, 1.0);
    1.0 - u * u * u
}

#[derive(Clone, Copy, PartialEq)]
enum ThemeMode { ObsidianGlass, LiquidGlass, FrostedDark, SolidDark, MeGlass }

const ALL_THEMES: [ThemeMode; 5] = [
    ThemeMode::ObsidianGlass,
    ThemeMode::LiquidGlass,
    ThemeMode::FrostedDark,
    ThemeMode::SolidDark,
    ThemeMode::MeGlass,
];

impl ThemeMode {
    fn name(self) -> &'static str {
        match self {
            ThemeMode::ObsidianGlass => "Obsidian Glass",
            ThemeMode::LiquidGlass => "Liquid Glass",
            ThemeMode::FrostedDark => "Frosted Dark",
            ThemeMode::SolidDark => "Solid Dark",
            ThemeMode::MeGlass => "MeGlass",
        }
    }
    fn is_meglass(self) -> bool { self == ThemeMode::MeGlass }
    fn card_alpha(self) -> f32 { match self { ThemeMode::ObsidianGlass => 0.78, ThemeMode::LiquidGlass => 0.42, ThemeMode::FrostedDark => 0.62, ThemeMode::SolidDark => 1.0, ThemeMode::MeGlass => 0.54 } }
    fn classic_base_alpha(self) -> f32 { match self { ThemeMode::ObsidianGlass => 0.72, ThemeMode::LiquidGlass => 0.24, ThemeMode::FrostedDark => 0.50, ThemeMode::SolidDark => 1.0, ThemeMode::MeGlass => 0.0 } }
    fn classic_window_alpha(self) -> u8 { match self { ThemeMode::ObsidianGlass => 242, ThemeMode::LiquidGlass => 214, ThemeMode::FrostedDark => 255, ThemeMode::SolidDark => 255, ThemeMode::MeGlass => 255 } }
    fn classic_backdrop(self) -> DWM_SYSTEMBACKDROP_TYPE { match self { ThemeMode::ObsidianGlass | ThemeMode::LiquidGlass => DWMSBT_TRANSIENTWINDOW, ThemeMode::FrostedDark => DWMSBT_TABBEDWINDOW, ThemeMode::SolidDark | ThemeMode::MeGlass => DWMSBT_NONE } }
}

#[derive(Clone, Copy, PartialEq)]
enum ViewMode { ExtraLargeIcons, LargeIcons, MediumIcons, SmallIcons, List, Details, Tiles, Content }

const ALL_VIEWS: [ViewMode; 8] = [
    ViewMode::ExtraLargeIcons, ViewMode::LargeIcons, ViewMode::MediumIcons, ViewMode::SmallIcons,
    ViewMode::List, ViewMode::Details, ViewMode::Tiles, ViewMode::Content,
];

impl ViewMode {
    fn from_idx(i: usize) -> Self { ALL_VIEWS.get(i).copied().unwrap_or(ViewMode::Details) }
    fn to_idx(self) -> usize { ALL_VIEWS.iter().position(|&v| v == self).unwrap_or(5) }
    fn has_header(self) -> bool { self == ViewMode::Details }
}

#[derive(Clone, Copy, PartialEq)]
enum SortBy { Name, Date, Type, Size }

#[derive(Clone, Copy)]
enum WinAction { Minimize, MaxToggle, Close }

struct SavedConfig { active: ThemeMode, view_mode: ViewMode, last_path: String, meglass: MeGlassParams }

fn settings_path() -> Option<PathBuf> {
    let dir = Path::new(&env::var("APPDATA").ok()?).join("Explorust");
    let _ = fs::create_dir_all(&dir);
    Some(dir.join("settings.cfg"))
}
fn load_config() -> SavedConfig {
    let mut cfg = SavedConfig { active: ThemeMode::ObsidianGlass, view_mode: ViewMode::Details, last_path: THIS_PC_PATH.to_string(), meglass: MeGlassParams::default() };
    if let Some(p) = settings_path() {
        if let Ok(txt) = fs::read_to_string(p) {
            for line in txt.lines() {
                let Some((k, v)) = line.split_once('=') else { continue };
                let (k, v) = (k.trim(), v.trim());
                if k == "active" { if let Ok(i) = v.parse::<usize>() { if i < ALL_THEMES.len() { cfg.active = ALL_THEMES[i]; } } }
                else if k == "view" { if let Ok(i) = v.parse::<usize>() { cfg.view_mode = ViewMode::from_idx(i); } }
                else if k == "path" { if v == THIS_PC_PATH || Path::new(v).exists() { cfg.last_path = v.to_string(); } }
                else if k == "meglass" {
                    let nums: Vec<f32> = v.split(',').filter_map(|s| s.parse().ok()).collect();
                    if nums.len() == 4 {
                        cfg.meglass.frost = nums[0].clamp(0.0, 1.0);
                        cfg.meglass.refraction = nums[1].clamp(0.0, 1.0);
                        cfg.meglass.saturation = nums[2].clamp(0.0, 2.5);
                        cfg.meglass.tint = nums[3].clamp(0.0, 1.0);
                    }
                }
            }
        }
    }
    cfg
}
fn save_config(active: ThemeMode, view_mode: ViewMode, last_path: &str, g: &MeGlassParams) {
    let Some(p) = settings_path() else { return };
    let idx = ALL_THEMES.iter().position(|t| *t == active).unwrap_or(0);
    let _ = fs::write(p, format!("active={idx}\nview={}\npath={last_path}\nmeglass={:.3},{:.3},{:.3},{:.3}\n", view_mode.to_idx(), g.frost, g.refraction, g.saturation, g.tint));
}

struct Painter<'a> { ctx: &'a ID2D1RenderTarget, brush: ID2D1SolidColorBrush }

impl<'a> Painter<'a> {
    fn new(ctx: &'a ID2D1RenderTarget) -> Option<Self> {
        let brush = unsafe { ctx.CreateSolidColorBrush(&rgba(1.0, 1.0, 1.0, 1.0), None).ok()? };
        Some(Self { ctx, brush })
    }
    #[inline] fn set(&self, col: D2D1_COLOR_F) { unsafe { self.brush.SetColor(&col); } }
    #[inline] fn fill_rect(&self, l: f32, t: f32, r: f32, b: f32, col: D2D1_COLOR_F) { if col.a <= 0.002 { return; } self.set(col); unsafe { self.ctx.FillRectangle(&D2D_RECT_F { left: l, top: t, right: r, bottom: b }, &self.brush); } }
    #[inline] fn fill_rr(&self, rect: D2D_RECT_F, rad: f32, col: D2D1_COLOR_F) { if col.a <= 0.002 { return; } self.set(col); unsafe { self.ctx.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect, radiusX: rad, radiusY: rad }, &self.brush); } }
    #[inline] fn draw_rr(&self, rect: D2D_RECT_F, rad: f32, fill: D2D1_COLOR_F, border: D2D1_COLOR_F) {
        let rr = D2D1_ROUNDED_RECT { rect, radiusX: rad, radiusY: rad };
        if fill.a > 0.002 { self.set(fill); unsafe { self.ctx.FillRoundedRectangle(&rr, &self.brush); } }
        if border.a > 0.002 { self.set(border); unsafe { self.ctx.DrawRoundedRectangle(&rr, &self.brush, 1.0, None); } }
    }
    #[inline] fn text(&self, s: &str, fmt: &IDWriteTextFormat, rect: D2D_RECT_F, col: D2D1_COLOR_F) {
        if col.a <= 0.002 || s.is_empty() { return; }
        self.set(col);
        let u16s: Vec<u16> = s.encode_utf16().collect();
        unsafe { self.ctx.DrawText(&u16s, fmt, &rect, &self.brush, D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL); }
    }
    fn draw_bitmap_contain(&self, bmp: &ID2D1Bitmap, slot: D2D_RECT_F, alpha: f32) {
        let sz = unsafe { bmp.GetSize() };
        if sz.width <= 0.0 || sz.height <= 0.0 { return; }
        let (sw, sh) = ((slot.right - slot.left).max(1.0), (slot.bottom - slot.top).max(1.0));
        let scale = (sw / sz.width).min(sh / sz.height);
        let (dw, dh) = (sz.width * scale, sz.height * scale);
        let (dl, dt) = (slot.left + (sw - dw) * 0.5, slot.top + (sh - dh) * 0.5);
        unsafe { self.ctx.DrawBitmap(bmp, Some(&D2D_RECT_F { left: dl, top: dt, right: dl + dw, bottom: dt + dh }), alpha, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None); }
    }
    fn folder_icon(&self, x: f32, y: f32, size: f32, a: f32) {
        let s = size / 18.0;
        let top = y + size * 0.10;
        self.fill_rr(D2D_RECT_F { left: x, top, right: x + 8.6 * s, bottom: top + 5.2 * s }, (1.6 * s).max(1.2), with_alpha(rgba(0.84, 0.58, 0.14, 1.0), a));
        self.fill_rr(D2D_RECT_F { left: x, top: top + 2.6 * s, right: x + 18.0 * s, bottom: top + 14.4 * s }, (2.2 * s).max(1.8), with_alpha(rgba(0.99, 0.78, 0.24, 1.0), a));
        self.fill_rr(D2D_RECT_F { left: x + 0.9 * s, top: top + 3.2 * s, right: x + 17.1 * s, bottom: top + 5.4 * s }, (1.1 * s).max(0.8), with_alpha(rgba(1.0, 0.92, 0.58, 0.42), a));
    }
    fn file_icon(&self, x: f32, y: f32, size: f32, ext: &str, a: f32) {
        let s = size / 18.0;
        let accent = match ext {
            "RS" => rgba(0.98, 0.48, 0.24, 0.98), "TOML" | "JSON" | "YAML" => rgba(0.36, 0.76, 1.0, 0.98),
            "MP3" | "FLAC" | "WAV" => rgba(0.28, 0.88, 0.70, 0.98), "PDF" => rgba(0.96, 0.36, 0.38, 0.98),
            "PSD" => rgba(0.34, 0.62, 1.0, 0.98), "MP4" | "MKV" | "MOV" => rgba(0.76, 0.50, 0.98, 0.98),
            "PNG" | "JPG" | "JPEG" | "WEBP" => rgba(0.42, 0.86, 0.98, 0.98), "ZIP" | "RAR" | "7Z" => rgba(0.98, 0.76, 0.28, 0.98),
            "MD" | "TXT" => rgba(0.86, 0.90, 0.94, 0.90), _ => rgba(0.62, 0.70, 0.78, 0.85),
        };
        self.draw_rr(D2D_RECT_F { left: x + 2.0 * s, top: y + 0.8 * s, right: x + 16.0 * s, bottom: y + 16.6 * s }, (2.2 * s).max(1.8), with_alpha(rgba(0.92, 0.95, 1.0, 0.14), a), with_alpha(rgba(1.0, 1.0, 1.0, 0.38), a));
        self.fill_rect(x + 4.4 * s, y + 6.0 * s, x + 13.6 * s, y + 7.9 * s, with_alpha(accent, a));
        self.fill_rect(x + 4.4 * s, y + 9.8 * s, x + 11.4 * s, y + 11.2 * s, with_alpha(rgba(1.0, 1.0, 1.0, 0.44), a));
    }
}

fn thumb_bucket(size: f32) -> u32 { if size >= 72.0 { 160 } else if size >= 34.0 { 96 } else { 32 } }

fn get_or_upload_bmp(hwnd: HWND, ctx: &ID2D1RenderTarget, raw_cache: &HashMap<ThumbKey, Option<thumbs::RawThumb>>, gpu_cache: &mut HashMap<ThumbKey, Option<ID2D1Bitmap>>, key: &ThumbKey, is_audio: bool) -> Option<ID2D1Bitmap> {
    if let Some(cached) = gpu_cache.get(key) { return cached.clone(); }
    if let Some(raw_opt) = raw_cache.get(key) {
        let bmp = raw_opt.as_ref().and_then(|img| unsafe {
            let props = D2D1_BITMAP_PROPERTIES { pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED }, dpiX: 96.0, dpiY: 96.0 };
            ctx.CreateBitmap(D2D_SIZE_U { width: img.w, height: img.h }, Some(img.bgra.as_ptr() as *const _), img.w * 4, &props).ok()
        });
        gpu_cache.insert(key.clone(), bmp.clone());
        return bmp;
    }
    thumbs::request(hwnd, &key.path, key.size, key.icon_only, is_audio);
    None
}

#[allow(clippy::too_many_arguments)]
fn draw_entry_visual(hwnd: HWND, p: &Painter, raw_cache: &HashMap<ThumbKey, Option<thumbs::RawThumb>>, gpu_cache: &mut HashMap<ThumbKey, Option<ID2D1Bitmap>>, entry: &FileEntry, x: f32, y: f32, size: f32, alpha: f32, want_badge: bool) {
    let key = ThumbKey { path: entry.full_path.clone(), size: thumb_bucket(size), icon_only: false };
    let is_audio = !entry.is_dir && thumbs::is_audio_ext(&entry.ext);
    let slot = D2D_RECT_F { left: x, top: y, right: x + size, bottom: y + size };
    if let Some(bmp) = get_or_upload_bmp(hwnd, p.ctx, raw_cache, gpu_cache, &key, is_audio) { p.draw_bitmap_contain(&bmp, slot, alpha); }
    else if entry.is_dir { p.folder_icon(x, y, size, alpha); } else { p.file_icon(x, y, size, &entry.ext, alpha); }
    if want_badge && !entry.is_dir && thumbs::is_visual_ext(&entry.ext) {
        let bkey = ThumbKey { path: entry.full_path.clone(), size: 32, icon_only: true };
        if let Some(bbmp) = get_or_upload_bmp(hwnd, p.ctx, raw_cache, gpu_cache, &bkey, false) {
            let bsz = (size * 0.34).clamp(16.0, 32.0);
            p.draw_bitmap_contain(&bbmp, D2D_RECT_F { left: x + size - bsz + 2.0, top: y + size - bsz + 2.0, right: x + size + 2.0, bottom: y + size + 2.0 }, alpha);
        }
    }
}

struct ClassicBackend { factory: ID2D1Factory, rt: Option<ID2D1HwndRenderTarget> }

impl ClassicBackend {
    fn new(hwnd: HWND) -> Result<Self> { let factory: ID2D1Factory = unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)? }; let rt = Self::create_rt(&factory, hwnd).ok(); Ok(Self { factory, rt }) }
    fn create_rt(factory: &ID2D1Factory, hwnd: HWND) -> Result<ID2D1HwndRenderTarget> {
        unsafe {
            let mut rc = RECT::default(); let _ = GetClientRect(hwnd, &mut rc);
            let rt_props = D2D1_RENDER_TARGET_PROPERTIES { pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED }, dpiX: 96.0, dpiY: 96.0, ..Default::default() };
            let hwnd_props = D2D1_HWND_RENDER_TARGET_PROPERTIES { hwnd, pixelSize: D2D_SIZE_U { width: (rc.right - rc.left).max(1) as u32, height: (rc.bottom - rc.top).max(1) as u32 }, presentOptions: D2D1_PRESENT_OPTIONS_NONE };
            let rt = factory.CreateHwndRenderTarget(&rt_props, &hwnd_props)?;
            rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            Ok(rt)
        }
    }
    fn resize(&mut self, w: u32, h: u32) { if let Some(rt) = &self.rt { unsafe { let _ = rt.Resize(&D2D_SIZE_U { width: w.max(1), height: h.max(1) }); } } }
    fn render(&mut self, hwnd: HWND, draw_ui: impl FnOnce(&ID2D1RenderTarget)) -> bool {
        let mut recreated = false;
        if self.rt.is_none() { self.rt = Self::create_rt(&self.factory, hwnd).ok(); recreated = true; }
        let Some(rt) = self.rt.clone() else { return recreated };
        unsafe { rt.BeginDraw(); draw_ui(&rt); if rt.EndDraw(None, None).is_err() { self.rt = None; recreated = true; } }
        recreated
    }
}

enum RenderBackend { Classic(ClassicBackend), MeGlass(MeGlassEngine) }
#[derive(Clone, Copy, PartialEq)] enum FocusField { None, Address, Search }
#[derive(Clone, Copy, PartialEq)] enum PcSelection { Folder(usize), Drive(usize) }
#[derive(Clone, Copy, PartialEq)] enum CtxAction { Open, OpenNewTab, OpenTerminal, OpenInExplorer, Cut, Copy, Paste, CopyPath, Delete, NewFolder, NewTextFile, Refresh, Properties, SetView(ViewMode), SetSort(SortBy), ToggleSortAsc }
#[derive(Clone)] enum CtxEntry { Sep, Item { label: &'static str, icon: &'static str, hint: &'static str, action: CtxAction, dot: bool, enabled: bool }, Submenu { label: &'static str, icon: &'static str, items: Vec<CtxEntry> } }
struct ContextMenu { x: f32, y: f32, target_path: String, target_is_dir: bool, items: Vec<CtxEntry>, open_sub: Option<usize> }

#[derive(Clone, Copy, PartialEq)]
enum HitZone {
    None,
    WinMin, WinMax, WinClose,
    Tab(usize), TabClose(usize), TabAdd,
    BtnBack, BtnForward, BtnUp, BtnRefresh,
    Breadcrumb(usize), AddressBarEmpty, AddrClear, AddrRecent(usize),
    SearchBox, SearchClear,
    BtnShot, ThemeBtn, ThemePreset(usize), PanelSlider(usize),
    QuickViewDetails, QuickViewLarge,
    CtxItem(usize), SubItem(usize),
    SidebarItem(usize), SidebarSettings,
    ThisPcFolder(usize), ThisPcDrive(usize),
    FileRow(usize),
}

struct SidebarEntry { label: &'static str, path: String, icon: &'static str, accent: D2D1_COLOR_F }
struct QuickFolder { label: &'static str, path: String, icon: &'static str, accent: D2D1_COLOR_F }
struct DriveInfo { label: String, path: String, total: u64, free: u64 }
struct Crumb { label: String, path: String, rect: D2D_RECT_F }
#[derive(Clone)] struct FileEntry { name: String, full_path: String, is_dir: bool, ext: String, size_bytes: u64, size_text: String, modified_secs: i64, modified_text: String }
struct SearchBuffer { generation: u64, tab_idx: usize, entries: Vec<FileEntry>, done: bool }
static SEARCH_GEN: AtomicU64 = AtomicU64::new(1);
static SEARCH_BUF: Mutex<Option<SearchBuffer>> = Mutex::new(None);
struct ClosingTab { slot: usize, title: String, is_pc: bool, start_w: f32, start: Instant }

struct ViewLayout { list_x: f32, list_top: f32, avail_w: f32, avail_h: f32, cols: usize, rows: usize, cell_w: f32, cell_h: f32, gap_x: f32, gap_y: f32, pad_x: f32, pad_y: f32, col_major: bool }

impl ViewLayout {
    fn compute(mode: ViewMode, mc: D2D_RECT_F, count: usize) -> Self {
        let (list_x, list_top) = (mc.left + 2.0, mc.top + CMD_BAR_H + if mode.has_header() { HEADER_H + 4.0 } else { 8.0 });
        let (avail_w, avail_h) = ((mc.right - mc.left - 16.0).max(160.0), (mc.bottom - 8.0 - list_top).max(60.0));
        let (cell_w, cell_h, gap_x, gap_y, pad_x, pad_y, col_major) = match mode {
            ViewMode::ExtraLargeIcons => (176.0, 178.0, 10.0, 10.0, 12.0, 10.0, false),
            ViewMode::LargeIcons      => (124.0, 126.0, 8.0, 8.0, 12.0, 10.0, false),
            ViewMode::MediumIcons     => (98.0, 98.0, 6.0, 6.0, 12.0, 8.0, false),
            ViewMode::SmallIcons      => (200.0, 28.0, 8.0, 2.0, 10.0, 6.0, false),
            ViewMode::List            => (224.0, 26.0, 10.0, 2.0, 10.0, 6.0, true),
            ViewMode::Details         => (avail_w, 32.0, 0.0, 0.0, 6.0, 2.0, false),
            ViewMode::Tiles           => (254.0, 64.0, 10.0, 8.0, 12.0, 8.0, false),
            ViewMode::Content         => (avail_w, 56.0, 0.0, 2.0, 8.0, 4.0, false),
        };
        if col_major {
            let rows = (((avail_h - pad_y * 2.0 + gap_y) / (cell_h + gap_y)).floor() as usize).max(1);
            Self { list_x, list_top, avail_w, avail_h, cols: ((count + rows - 1) / rows).max(1), rows, cell_w, cell_h, gap_x, gap_y, pad_x, pad_y, col_major: true }
        } else {
            let cols = match mode { ViewMode::Details | ViewMode::Content => 1, _ => (((avail_w - pad_x * 2.0 + gap_x) / (cell_w + gap_x)).floor() as usize).max(1) };
            Self { list_x, list_top, avail_w, avail_h, cols, rows: ((count + cols - 1) / cols).max(1), cell_w, cell_h, gap_x, gap_y, pad_x, pad_y, col_major: false }
        }
    }
    fn item_rect(&self, idx: usize, scroll: f32) -> D2D_RECT_F {
        if self.col_major { let (c, r) = (idx / self.rows, idx % self.rows); let (x, y) = (self.list_x + self.pad_x + c as f32 * (self.cell_w + self.gap_x) - scroll, self.list_top + self.pad_y + r as f32 * (self.cell_h + self.gap_y)); D2D_RECT_F { left: x, top: y, right: x + self.cell_w, bottom: y + self.cell_h } }
        else { let (c, r) = (idx % self.cols, idx / self.cols); let (x, y) = (self.list_x + self.pad_x + c as f32 * (self.cell_w + self.gap_x), self.list_top + self.pad_y + r as f32 * (self.cell_h + self.gap_y) - scroll); D2D_RECT_F { left: x, top: y, right: x + self.cell_w, bottom: y + self.cell_h } }
    }
    fn max_scroll(&self, count: usize) -> f32 {
        if count == 0 { return 0.0; }
        let ext = if self.col_major { let cols = (count + self.rows - 1) / self.rows; self.pad_x * 2.0 + cols as f32 * self.cell_w + cols.saturating_sub(1) as f32 * self.gap_x }
            else { let rows = (count + self.cols - 1) / self.cols; self.pad_y * 2.0 + rows as f32 * self.cell_h + rows.saturating_sub(1) as f32 * self.gap_y };
        (ext - if self.col_major { self.avail_w } else { self.avail_h }).max(0.0)
    }
    fn hit_index(&self, x: f32, y: f32, scroll: f32, count: usize) -> Option<usize> {
        if self.col_major {
            let (lx, ly) = (x - (self.list_x + self.pad_x) + scroll, y - (self.list_top + self.pad_y));
            if lx < 0.0 || ly < 0.0 { return None; }
            let (col, row) = ((lx / (self.cell_w + self.gap_x)).floor() as usize, (ly / (self.cell_h + self.gap_y)).floor() as usize);
            if row >= self.rows || lx - col as f32 * (self.cell_w + self.gap_x) > self.cell_w || ly - row as f32 * (self.cell_h + self.gap_y) > self.cell_h { return None; }
            let idx = col * self.rows + row; (idx < count).then_some(idx)
        } else {
            let (lx, ly) = (x - (self.list_x + self.pad_x), y - (self.list_top + self.pad_y) + scroll);
            if lx < 0.0 || ly < 0.0 { return None; }
            let (col, row) = ((lx / (self.cell_w + self.gap_x)).floor() as usize, (ly / (self.cell_h + self.gap_y)).floor() as usize);
            if col >= self.cols || lx - col as f32 * (self.cell_w + self.gap_x) > self.cell_w || ly - row as f32 * (self.cell_h + self.gap_y) > self.cell_h { return None; }
            let idx = row * self.cols + col; (idx < count).then_some(idx)
        }
    }
}

struct TabState {
    current_path: String, history: Vec<String>, history_idx: usize,
    entries: Vec<FileEntry>, filtered: Vec<usize>, search_query: String,
    recursive_active: bool, searching: bool, selected: Option<usize>,
    pc_selected: Option<PcSelection>, scroll: f32, open_time: Instant,
}
impl TabState {
    fn new(path: &str, sb: SortBy, sa: bool) -> Self {
        let mut entries = if path == THIS_PC_PATH { Vec::new() } else { read_entries_fast(path) };
        sort_entries(&mut entries, sb, sa);
        let filtered: Vec<usize> = (0..entries.len()).collect();
        let selected = (!filtered.is_empty()).then_some(0);
        Self { current_path: path.to_string(), history: vec![path.to_string()], history_idx: 0, entries, filtered, search_query: String::new(), recursive_active: false, searching: false, selected, pc_selected: None, scroll: 0.0, open_time: Instant::now() }
    }
    fn is_this_pc(&self) -> bool { self.current_path == THIS_PC_PATH }
    fn title(&self) -> String { if self.is_this_pc() { return "This PC".to_string(); } Path::new(&self.current_path).file_name().map(|n| n.to_string_lossy().into_owned()).filter(|s| !s.is_empty()).unwrap_or_else(|| self.current_path.clone()) }
    fn rebuild_local_filter(&mut self) {
        self.recursive_active = false; self.searching = false;
        let q = self.search_query.to_lowercase();
        self.filtered = if q.is_empty() { (0..self.entries.len()).collect() } else { self.entries.iter().enumerate().filter(|(_, e)| e.name.to_lowercase().contains(&q)).map(|(i, _)| i).collect() };
        self.selected = (!self.filtered.is_empty()).then_some(0); self.scroll = 0.0;
    }
    fn navigate(&mut self, path: &str, push_history: bool, sb: SortBy, sa: bool) -> bool {
        let trimmed = path.trim();
        if trimmed != THIS_PC_PATH && (trimmed.is_empty() || !Path::new(trimmed).exists()) { return false; }
        SEARCH_GEN.fetch_add(1, Ordering::Relaxed);
        let clean = trimmed.to_string();
        let mut entries = if clean == THIS_PC_PATH { Vec::new() } else { read_entries_fast(&clean) };
        sort_entries(&mut entries, sb, sa);
        self.entries = entries; self.current_path = clean.clone(); self.search_query.clear(); self.pc_selected = None; self.rebuild_local_filter();
        if push_history { self.history.truncate(self.history_idx + 1); if self.history.last() != Some(&clean) { self.history.push(clean); self.history_idx = self.history.len() - 1; } }
        true
    }
    fn go_back(&mut self, sb: SortBy, sa: bool) -> bool { if self.history_idx > 0 { self.history_idx -= 1; let p = self.history[self.history_idx].clone(); return self.navigate(&p, false, sb, sa); } false }
    fn go_forward(&mut self, sb: SortBy, sa: bool) -> bool { if self.history_idx + 1 < self.history.len() { self.history_idx += 1; let p = self.history[self.history_idx].clone(); return self.navigate(&p, false, sb, sa); } false }
    fn go_up(&mut self, sb: SortBy, sa: bool) -> bool {
        if self.is_this_pc() { return false; }
        if let Some(parent) = Path::new(&self.current_path).parent() { let p = parent.to_string_lossy().into_owned(); if !p.is_empty() && p != self.current_path { return self.navigate(&p, true, sb, sa); } }
        self.navigate(THIS_PC_PATH, true, sb, sa)
    }
    fn refresh(&mut self, sb: SortBy, sa: bool) { if !self.is_this_pc() { let p = self.current_path.clone(); let mut entries = read_entries_fast(&p); sort_entries(&mut entries, sb, sa); self.entries = entries; self.rebuild_local_filter(); } }
    fn apply_sort(&mut self, sb: SortBy, sa: bool) {
        sort_entries(&mut self.entries, sb, sa);
        if self.recursive_active { self.filtered = (0..self.entries.len()).collect(); }
        else { let q = self.search_query.to_lowercase(); self.filtered = if q.is_empty() { (0..self.entries.len()).collect() } else { self.entries.iter().enumerate().filter(|(_, e)| e.name.to_lowercase().contains(&q)).map(|(i, _)| i).collect() }; }
    }
    fn selected_entry(&self) -> Option<&FileEntry> { let fidx = self.selected?; self.entries.get(*self.filtered.get(fidx)?) }
}

fn sort_entries(entries: &mut [FileEntry], by: SortBy, asc: bool) {
    entries.sort_by(|a, b| {
        match (a.is_dir, b.is_dir) { (true, false) => return std::cmp::Ordering::Less, (false, true) => return std::cmp::Ordering::Greater, _ => {} }
        let ord = match by { SortBy::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()), SortBy::Date => a.modified_secs.cmp(&b.modified_secs), SortBy::Type => a.ext.cmp(&b.ext).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())), SortBy::Size => a.size_bytes.cmp(&b.size_bytes) };
        if asc { ord } else { ord.reverse() }
    });
}

struct UiFonts { dwrite: IDWriteFactory, body: IDWriteTextFormat, small: IDWriteTextFormat, semi: IDWriteTextFormat, title: IDWriteTextFormat, wrap_center: IDWriteTextFormat, icon_win: IDWriteTextFormat, icon_sm: IDWriteTextFormat, icon_md: IDWriteTextFormat, icon_lg: IDWriteTextFormat }
impl UiFonts {
    fn measure_width(&self, fmt: &IDWriteTextFormat, text: &str) -> f32 {
        let u16s: Vec<u16> = text.encode_utf16().collect();
        unsafe {
            let Ok(layout) = self.dwrite.CreateTextLayout(&u16s, fmt, 2000.0, 40.0) else { return text.len() as f32 * 7.2; };
            let mut m = DWRITE_TEXT_METRICS::default();
            if layout.GetMetrics(&mut m).is_ok() { m.widthIncludingTrailingWhitespace } else { text.len() as f32 * 7.2 }
        }
    }
}

struct AppState {
    backend: RenderBackend, glass: MeGlassParams,
    thumb_raw_cache: HashMap<ThumbKey, Option<thumbs::RawThumb>>,
    thumb_gpu_cache: HashMap<ThumbKey, Option<ID2D1Bitmap>>,
    tabs: Vec<TabState>, active_tab: usize, closing_tab: Option<ClosingTab>,
    nav_start: Instant, nav_dir: f32, tab_switch_start: Instant, tab_from_x: f32, tab_from_w: f32,
    view_mode: ViewMode, sort_by: SortBy, sort_asc: bool,
    file_clip: Option<(Vec<String>, bool)>, recent_paths: Vec<String>,
    sidebar: Vec<SidebarEntry>, quick_folders: Vec<QuickFolder>, drives: Vec<DriveInfo>,
    focus: FocusField, addr_input: String, addr_replace_all: bool,
    theme: ThemeMode, shot_mode: bool, settings_open: bool, dragging_slider: Option<usize>,
    ctx_menu: Option<ContextMenu>, hover: HitZone, width: f32, height: f32, fonts: UiFonts,
}
thread_local! { static APP: RefCell<Option<AppState>> = const { RefCell::new(None) }; }

fn rgba(r: f32, g: f32, b: f32, a: f32) -> D2D1_COLOR_F { D2D1_COLOR_F { r, g, b, a } }
fn with_alpha(c: D2D1_COLOR_F, mul: f32) -> D2D1_COLOR_F { D2D1_COLOR_F { r: c.r, g: c.g, b: c.b, a: (c.a * mul).clamp(0.0, 1.0) } }
fn format_size(bytes: u64) -> String { if bytes < 1024 { format!("{bytes} B") } else if bytes < 1024 * 1024 { format!("{:.0} KB", (bytes as f64 / 1024.0).max(1.0)) } else if bytes < 1024 * 1024 * 1024 { format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0)) } else { format!("{:.1} GB", bytes as f64 / (1024.0 * 1024.0 * 1024.0)) } }
fn unix_secs_to_relative(secs: i64) -> String {
    let diff = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0) - secs;
    if diff >= 0 { if diff < 60 { return "just now".to_string(); } if diff < 3600 { return format!("{} m ago", diff / 60); } if diff < 86_400 { return format!("{} h ago", diff / 3600); } if diff < 86_400 * 7 { return format!("{} d ago", diff / 86_400); } }
    let (days, tod) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    let (hour, min) = (tod / 3600, (tod % 3600) / 60);
    let z = days + 719_468; let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64; let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400; let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); let mp = (5 * doy + 2) / 153;
    let (d, m) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
    format!("{d:02}.{m:02}.{:04}  {hour:02}:{min:02}", if m <= 2 { y + 1 } else { y })
}
fn filetime_parts(ft: FILETIME) -> (i64, String) { let raw = ((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64); if raw == 0 { return (0, String::new()); } let secs = (raw.saturating_sub(116_444_736_000_000_000) / 10_000_000) as i64; (secs, unix_secs_to_relative(secs)) }
fn extract_ext(name: &str, is_dir: bool) -> String { if is_dir { String::new() } else { name.rsplit_once('.').map(|(_, e)| e.to_uppercase()).unwrap_or_default() } }

fn win32_enum_dir(dir: &str, mut on_item: impl FnMut(&str, bool, u64, FILETIME)) {
    let pattern = if dir.ends_with('\\') { format!("{dir}*") } else { format!("{dir}\\*") };
    let mut wide: Vec<u16> = pattern.encode_utf16().collect(); wide.push(0);
    let mut data = WIN32_FIND_DATAW::default();
    unsafe {
        let Ok(handle) = FindFirstFileExW(PCWSTR(wide.as_ptr()), FindExInfoBasic, &mut data as *mut _ as *mut _, FindExSearchNameMatch, None, FIND_FIRST_EX_LARGE_FETCH) else { return; };
        loop {
            let len = data.cFileName.iter().position(|&c| c == 0).unwrap_or(data.cFileName.len());
            let name = String::from_utf16_lossy(&data.cFileName[..len]);
            if name != "." && name != ".." { on_item(&name, (data.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY.0) != 0, ((data.nFileSizeHigh as u64) << 32) | (data.nFileSizeLow as u64), data.ftLastWriteTime); }
            if FindNextFileW(handle, &mut data).is_err() { break; }
        }
        let _ = FindClose(handle);
    }
}
fn read_entries_fast(path: &str) -> Vec<FileEntry> {
    let mut out = Vec::new();
    win32_enum_dir(path, |name, is_dir, size, ft| {
        let full_path = if path.ends_with('\\') { format!("{path}{name}") } else { format!("{path}\\{name}") };
        let (secs, modified_text) = filetime_parts(ft);
        out.push(FileEntry { name: name.to_string(), full_path, is_dir, ext: extract_ext(name, is_dir), size_bytes: if is_dir { 0 } else { size }, size_text: if is_dir { String::new() } else { format_size(size) }, modified_secs: secs, modified_text });
    });
    out
}
fn should_skip_dir_on_root_scan(lower_name: &str) -> bool { matches!(lower_name, "$recycle.bin" | "system volume information" | "$windows.~bt" | "$windows.~ws" | "recovery" | "winsxs" | "servicing" | "installer" | "config.msi") }

fn spawn_parallel_search(hwnd: HWND, tab_idx: usize, root: String, query: String) {
    let generation = SEARCH_GEN.fetch_add(1, Ordering::Relaxed) + 1;
    let hwnd_raw = hwnd.0 as isize; let q_lower = Arc::new(query.to_lowercase());
    let is_root_scan = root == THIS_PC_PATH || root.len() <= 3;
    let mut initial_dirs: VecDeque<(String, usize)> = VecDeque::new();
    if root == THIS_PC_PATH { for d in ['C', 'D', 'E', 'F', 'G'] { let p = format!(r"{d}:\"); if Path::new(&p).exists() { initial_dirs.push_back((p, 0)); } } } else { initial_dirs.push_back((root.clone(), 0)); }
    if let Ok(mut buf) = SEARCH_BUF.lock() { *buf = Some(SearchBuffer { generation, tab_idx, entries: Vec::new(), done: false }); }
    let workers = thread::available_parallelism().map(|n| n.get().clamp(2, 8)).unwrap_or(4);
    let queue = Arc::new((Mutex::new((initial_dirs, 0usize)), Condvar::new()));
    let hit_count = Arc::new(AtomicUsize::new(0)); let root_arc = Arc::new(root);
    thread::spawn(move || {
        let mut handles = Vec::new();
        for _ in 0..workers {
            let (q, q_lower, hit_count, root_arc) = (Arc::clone(&queue), Arc::clone(&q_lower), Arc::clone(&hit_count), Arc::clone(&root_arc));
            handles.push(thread::spawn(move || {
                let (mut local_hits, mut last_flush) = (Vec::new(), Instant::now());
                loop {
                    if SEARCH_GEN.load(Ordering::Relaxed) != generation || hit_count.load(Ordering::Relaxed) >= 400 { break; }
                    let next_dir = {
                        let (lock, cv) = &*q; let mut guard = match lock.lock() { Ok(g) => g, Err(_) => break };
                        loop {
                            if SEARCH_GEN.load(Ordering::Relaxed) != generation || hit_count.load(Ordering::Relaxed) >= 400 { cv.notify_all(); return; }
                            if let Some(item) = guard.0.pop_front() { guard.1 += 1; break Some(item); }
                            if guard.1 == 0 { cv.notify_all(); break None; }
                            guard = match cv.wait(guard) { Ok(g) => g, Err(_) => return };
                        }
                    };
                    let Some((dir, depth)) = next_dir else { break };
                    let mut subdirs = Vec::new();
                    win32_enum_dir(&dir, |name, is_dir, size, ft| {
                        let lower = name.to_lowercase(); if is_dir && is_root_scan && should_skip_dir_on_root_scan(&lower) { return; }
                        let full = if dir.ends_with('\\') { format!("{dir}{name}") } else { format!("{dir}\\{name}") };
                        if lower.contains(q_lower.as_str()) && hit_count.fetch_add(1, Ordering::Relaxed) < 400 {
                            let display = if root_arc.as_str() == THIS_PC_PATH { full.clone() } else { full.strip_prefix(root_arc.as_str()).map(|s| s.trim_start_matches('\\').to_string()).unwrap_or_else(|| name.to_string()) };
                            let (secs, modified_text) = filetime_parts(ft);
                            local_hits.push(FileEntry { name: display, full_path: full.clone(), is_dir, ext: extract_ext(name, is_dir), size_bytes: if is_dir { 0 } else { size }, size_text: if is_dir { String::new() } else { format_size(size) }, modified_secs: secs, modified_text });
                        }
                        if is_dir && depth < 7 && hit_count.load(Ordering::Relaxed) < 400 { subdirs.push((full, depth + 1)); }
                    });
                    if !local_hits.is_empty() && (local_hits.len() >= 12 || last_flush.elapsed().as_millis() >= 60) {
                        if SEARCH_GEN.load(Ordering::Relaxed) == generation {
                            if let Ok(mut buf) = SEARCH_BUF.lock() { if let Some(b) = buf.as_mut() { if b.generation == generation { b.entries.append(&mut local_hits); } } }
                            unsafe { let _ = PostMessageW(Some(HWND(hwnd_raw as _)), WM_SEARCH_UPDATE, WPARAM(0), LPARAM(0)); }
                            last_flush = Instant::now();
                        } else { local_hits.clear(); }
                    }
                    let (lock, cv) = &*q; if let Ok(mut guard) = lock.lock() { guard.1 = guard.1.saturating_sub(1); for s in subdirs { guard.0.push_back(s); } cv.notify_all(); }
                }
                if !local_hits.is_empty() && SEARCH_GEN.load(Ordering::Relaxed) == generation {
                    if let Ok(mut buf) = SEARCH_BUF.lock() { if let Some(b) = buf.as_mut() { if b.generation == generation { b.entries.append(&mut local_hits); } } }
                    unsafe { let _ = PostMessageW(Some(HWND(hwnd_raw as _)), WM_SEARCH_UPDATE, WPARAM(0), LPARAM(0)); }
                }
            }));
        }
        for h in handles { let _ = h.join(); }
        if SEARCH_GEN.load(Ordering::Relaxed) == generation {
            if let Ok(mut buf) = SEARCH_BUF.lock() { if let Some(b) = buf.as_mut() { if b.generation == generation { b.done = true; } } }
            unsafe { let _ = PostMessageW(Some(HWND(hwnd_raw as _)), WM_SEARCH_DONE, WPARAM(0), LPARAM(0)); }
        }
    });
}

fn query_drive_space(path: &str) -> (u64, u64) { let mut wide: Vec<u16> = path.encode_utf16().collect(); wide.push(0); let (mut a, mut t, mut f) = (0u64, 0u64, 0u64); unsafe { if GetDiskFreeSpaceExW(PCWSTR(wide.as_ptr()), Some(&mut a), Some(&mut t), Some(&mut f)).is_ok() { return (t, a); } } (0, 0) }
fn load_drives() -> Vec<DriveInfo> { let mut v = Vec::new(); for l in ['C', 'D', 'E', 'F', 'G'] { let p = format!(r"{l}:\"); if Path::new(&p).exists() { let (t, f) = query_drive_space(&p); v.push(DriveInfo { label: if l == 'C' { format!("Local Disk ({l}:)") } else { format!("New Volume ({l}:)") }, path: p, total: t, free: f }); } } v }
fn build_quick_folders() -> Vec<QuickFolder> {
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
fn build_sidebar(quick: &[QuickFolder], drives: &[DriveInfo]) -> Vec<SidebarEntry> {
    let mut list = Vec::new();
    for q in quick { list.push(SidebarEntry { label: q.label, path: q.path.clone(), icon: q.icon, accent: q.accent }); }
    list.push(SidebarEntry { label: "This PC", path: THIS_PC_PATH.to_string(), icon: IC_HOME, accent: rgba(0.86, 0.60, 1.0, 0.95) });
    for d in drives { list.push(SidebarEntry { label: if d.path.starts_with("C:") { "Local Disk (C:)" } else if d.path.starts_with("D:") { "New Volume (D:)" } else if d.path.starts_with("E:") { "Volume (E:)" } else { "Drive" }, path: d.path.clone(), icon: IC_DRIVE, accent: rgba(0.55, 0.78, 1.0, 0.95) }); }
    list
}

fn apply_window_chrome(hwnd: HWND, theme: ThemeMode, shot_mode: bool) {
    unsafe {
        let dark_mode: i32 = 1; let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &dark_mode as *const _ as _, size_of_val(&dark_mode) as u32);
        let corners = DWMWCP_ROUND; let _ = DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, &corners as *const _ as _, size_of_val(&corners) as u32);
        let border_color: u32 = 0x00_2B_2B_32; let _ = DwmSetWindowAttribute(hwnd, DWMWA_BORDER_COLOR, &border_color as *const _ as _, size_of_val(&border_color) as u32);
        if theme.is_meglass() {
            let _ = SetWindowDisplayAffinity(hwnd, if shot_mode { WDA_NONE } else { WDA_EXCLUDEFROMCAPTURE });
        } else {
            let _ = SetWindowDisplayAffinity(hwnd, WDA_NONE);
            let margins = MARGINS { cxLeftWidth: -1, cxRightWidth: -1, cyTopHeight: -1, cyBottomHeight: -1 };
            let _ = DwmExtendFrameIntoClientArea(hwnd, &margins);
            let backdrop = theme.classic_backdrop(); let _ = DwmSetWindowAttribute(hwnd, DWMWA_SYSTEMBACKDROP_TYPE, &backdrop as *const _ as _, size_of_val(&backdrop) as u32);
            let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), theme.classic_window_alpha(), LWA_ALPHA);
        }
    }
}

fn open_with_windows(hwnd: HWND, path: &str) { let mut w: Vec<u16> = path.encode_utf16().collect(); w.push(0); unsafe { let _ = ShellExecuteW(Some(hwnd), w!("open"), PCWSTR(w.as_ptr()), None, None, SW_SHOWNORMAL); } }
fn show_in_windows_explorer(hwnd: HWND, path: &str, is_dir: bool) { let arg = if is_dir && path.len() <= 3 { format!("\"{path}\"") } else { format!("/select,\"{path}\"") }; let mut w: Vec<u16> = arg.encode_utf16().collect(); w.push(0); unsafe { let _ = ShellExecuteW(Some(hwnd), w!("open"), w!("explorer.exe"), PCWSTR(w.as_ptr()), None, SW_SHOWNORMAL); } }
fn open_properties_dialog(hwnd: HWND, path: &str) { let mut w: Vec<u16> = path.encode_utf16().collect(); w.push(0); unsafe { let mut info = SHELLEXECUTEINFOW { cbSize: size_of::<SHELLEXECUTEINFOW>() as u32, fMask: SEE_MASK_INVOKEIDLIST, hwnd, lpVerb: w!("properties"), lpFile: PCWSTR(w.as_ptr()), nShow: SW_SHOW.0, ..Default::default() }; let _ = ShellExecuteExW(&mut info); } }
fn send_to_recycle_bin(hwnd: HWND, path: &str) { let mut w: Vec<u16> = path.encode_utf16().collect(); w.push(0); w.push(0); unsafe { let mut op = SHFILEOPSTRUCTW { hwnd, wFunc: FO_DELETE, pFrom: PCWSTR(w.as_ptr()), fFlags: FOF_ALLOWUNDO.0 as u16, ..Default::default() }; let _ = SHFileOperationW(&mut op); } }
fn open_in_terminal(dir: &str) { let target = if dir == THIS_PC_PATH { env::var("USERPROFILE").unwrap_or_else(|_| r"C:\".to_string()) } else { dir.to_string() }; if Command::new("wt.exe").arg("-d").arg(&target).spawn().is_err() { let _ = Command::new("powershell.exe").current_dir(&target).spawn(); } }
fn copy_to_clipboard(hwnd: HWND, text: &str) {
    let mut wide: Vec<u16> = text.encode_utf16().collect(); wide.push(0); let len = wide.len() * size_of::<u16>();
    unsafe {
        if OpenClipboard(Some(hwnd)).is_err() { return; } let _ = EmptyClipboard();
        if let Ok(hm) = GlobalAlloc(GMEM_MOVEABLE, len) { let p = GlobalLock(hm) as *mut u16; if !p.is_null() { copy_nonoverlapping(wide.as_ptr(), p, wide.len()); let _ = GlobalUnlock(hm); let _ = SetClipboardData(CF_UNICODETEXT_FMT, Some(HANDLE(hm.0))); } }
        let _ = CloseClipboard();
    }
}
fn create_new_folder(dir: &str) -> Option<String> { if dir == THIS_PC_PATH || !Path::new(dir).exists() { return None; } let b = PathBuf::from(dir); for n in 1..=500 { let name = if n == 1 { "New Folder".to_string() } else { format!("New Folder ({n})") }; let t = b.join(&name); if !t.exists() && fs::create_dir(&t).is_ok() { return Some(name); } } None }
fn create_new_text_file(dir: &str) -> Option<String> { if dir == THIS_PC_PATH || !Path::new(dir).exists() { return None; } let b = PathBuf::from(dir); for n in 1..=500 { let name = if n == 1 { "New Text Document.txt".to_string() } else { format!("New Text Document ({n}).txt") }; let t = b.join(&name); if !t.exists() && fs::write(&t, b"").is_ok() { return Some(name); } } None }
fn copy_dir_recursive(src: &Path, dst: &Path) -> std::io::Result<()> { fs::create_dir_all(dst)?; for e in fs::read_dir(src)? { let e = e?; if e.file_type()?.is_dir() { copy_dir_recursive(&e.path(), &dst.join(e.file_name()))?; } else { let _ = fs::copy(e.path(), dst.join(e.file_name())); } } Ok(()) }
fn paste_files(dest_dir: &str, srcs: &[String], is_cut: bool) {
    if dest_dir == THIS_PC_PATH || !Path::new(dest_dir).exists() { return; } let dest = Path::new(dest_dir);
    for s in srcs {
        let src = Path::new(s); let Some(fname) = src.file_name().map(|n| n.to_string_lossy().into_owned()) else { continue };
        let mut target = dest.join(&fname);
        if target.exists() && !is_cut { let (st, ex) = match fname.rsplit_once('.') { Some((a, b)) if src.is_file() => (a.to_string(), format!(".{b}")), _ => (fname.clone(), String::new()) }; for n in 1..=200 { let p = dest.join(if n == 1 { format!("{st} - Copy{ex}") } else { format!("{st} - Copy ({n}){ex}") }); if !p.exists() { target = p; break; } } }
        if is_cut { if fs::rename(src, &target).is_err() { if src.is_dir() { if copy_dir_recursive(src, &target).is_ok() { let _ = fs::remove_dir_all(src); } } else if fs::copy(src, &target).is_ok() { let _ = fs::remove_file(src); } } }
        else if src.is_dir() { let _ = copy_dir_recursive(src, &target); } else { let _ = fs::copy(src, &target); }
    }
}
fn relaunch_self() { if let Ok(exe) = env::current_exe() { let _ = Command::new(exe).spawn(); } unsafe { PostQuitMessage(0); } }
fn ctx_menu_height(items: &[CtxEntry]) -> f32 { 8.0 + items.iter().map(|e| if matches!(e, CtxEntry::Sep) { CTX_SEP_H } else { CTX_ITEM_H }).sum::<f32>() }

impl AppState {
    fn tab(&self) -> &TabState { &self.tabs[self.active_tab] }
    fn tab_mut(&mut self) -> &mut TabState { &mut self.tabs[self.active_tab] }
    fn view_layout(&self) -> ViewLayout { ViewLayout::compute(self.view_mode, self.main_card_rect(), self.tab().filtered.len()) }
    fn clamp_active_scroll(&mut self) { let max_s = self.view_layout().max_scroll(self.tab().filtered.len()); self.tab_mut().scroll = self.tab().scroll.clamp(0.0, max_s); }
    fn set_view_mode(&mut self, vm: ViewMode) { self.view_mode = vm; self.tab_mut().scroll = 0.0; self.trigger_nav_anim(1.0); save_config(self.theme, self.view_mode, &self.tab().current_path, &self.glass); }
    fn record_recent(&mut self, path: &str) { if path == THIS_PC_PATH || path.is_empty() { return; } self.recent_paths.retain(|p| !p.eq_ignore_ascii_case(path)); self.recent_paths.insert(0, path.to_string()); self.recent_paths.truncate(6); }
    fn trigger_nav_anim(&mut self, dir: f32) { self.nav_start = Instant::now(); self.nav_dir = dir; }
    fn is_animating(&self) -> bool { self.nav_start.elapsed().as_secs_f32() < NAV_ANIM_SECS || self.tab_switch_start.elapsed().as_secs_f32() < TAB_ANIM_SECS || self.tabs.iter().any(|t| t.open_time.elapsed().as_secs_f32() < TAB_ANIM_SECS) || self.closing_tab.as_ref().map(|ct| ct.start.elapsed().as_secs_f32() < TAB_ANIM_SECS * 0.85).unwrap_or(false) }

    fn panel_height(&self) -> f32 { if self.theme.is_meglass() { 366.0 } else { 164.0 } }
    fn main_card_rect(&self) -> D2D_RECT_F { D2D_RECT_F { left: SIDEBAR_W + 6.0, top: TOP_H + 4.0, right: self.width - 10.0, bottom: self.height - STATUS_H - 6.0 } }
    fn sidebar_row_y(i: usize) -> f32 { let extra = if i >= 6 { 14.0 } else { 0.0 }; TOP_H + 30.0 + i as f32 * 32.0 + extra }
    fn settings_btn_rect(&self) -> D2D_RECT_F { D2D_RECT_F { left: 10.0, top: self.height - STATUS_H - 42.0, right: SIDEBAR_W - 10.0, bottom: self.height - STATUS_H - 10.0 } }
    fn quick_details_rect(&self) -> D2D_RECT_F { D2D_RECT_F { left: self.width - 66.0, top: self.height - STATUS_H + 4.0, right: self.width - 40.0, bottom: self.height - 4.0 } }
    fn quick_large_rect(&self) -> D2D_RECT_F { D2D_RECT_F { left: self.width - 36.0, top: self.height - STATUS_H + 4.0, right: self.width - 10.0, bottom: self.height - 4.0 } }

    // دکمه‌های − □ × اختصاصی هم‌ردیف تب‌ها!
    fn win_btn_rect(&self, from_right: usize) -> D2D_RECT_F {
        let left = self.width - WIN_BTN_W * from_right as f32;
        D2D_RECT_F { left, top: 0.0, right: left + WIN_BTN_W, bottom: TAB_BAR_H - 4.0 }
    }

    // رزرو جای دکمه‌های − □ × و + و فضای خالیِ کشیدن پنجره
    fn base_tab_width(&self) -> f32 {
        let count = self.tabs.len().max(1) as f32;
        let avail = (self.width - WIN_CTRLS_W - 96.0).max(160.0);
        (avail / count - 8.0).clamp(92.0, 214.0)
    }

    fn tab_layout(&self) -> (Vec<D2D_RECT_F>, Option<(D2D_RECT_F, String, bool, f32)>, D2D_RECT_F) {
        let tw = self.base_tab_width();
        let mut rects = Vec::with_capacity(self.tabs.len());
        let (mut x, mut ghost) = (10.0, None);
        let closing_active = self.closing_tab.as_ref().and_then(|ct| { let p = ct.start.elapsed().as_secs_f32() / (TAB_ANIM_SECS * 0.85); if p < 1.0 { Some((ct, p)) } else { None } });
        for (i, tab) in self.tabs.iter().enumerate() {
            if let Some((ct, p)) = closing_active { if ct.slot == i { let ease = 1.0 - ease_out_cubic(p); let gw = (ct.start_w * ease).max(0.0); ghost = Some((D2D_RECT_F { left: x, top: 6.0, right: x + gw, bottom: TAB_BAR_H }, ct.title.clone(), ct.is_pc, ease)); if gw > 1.0 { x += gw + 8.0 * ease; } } }
            let open_t = (tab.open_time.elapsed().as_secs_f32() / TAB_ANIM_SECS).clamp(0.0, 1.0);
            let cur_w = tw * if open_t < 1.0 { ease_out_back(open_t).max(0.15) } else { 1.0 };
            rects.push(D2D_RECT_F { left: x, top: 6.0, right: x + cur_w, bottom: TAB_BAR_H });
            x += cur_w + 8.0;
        }
        if let Some((ct, p)) = closing_active { if ct.slot >= self.tabs.len() { let ease = 1.0 - ease_out_cubic(p); let gw = (ct.start_w * ease).max(0.0); ghost = Some((D2D_RECT_F { left: x, top: 6.0, right: x + gw, bottom: TAB_BAR_H }, ct.title.clone(), ct.is_pc, ease)); if gw > 1.0 { x += gw + 8.0 * ease; } } }
        (rects, ghost, D2D_RECT_F { left: x + 2.0, top: 7.0, right: x + 32.0, bottom: TAB_BAR_H - 5.0 })
    }

    fn tab_strip_end_x(&self) -> f32 {
        self.tab_layout().2.right + 6.0
    }

    fn addr_rect(&self) -> D2D_RECT_F { let search_w = if self.width > 740.0 { 246.0 } else { 0.0 }; D2D_RECT_F { left: 156.0, top: TAB_BAR_H + 6.0, right: (self.width - 12.0 - if search_w > 0.0 { search_w + 10.0 } else { 0.0 }).max(260.0), bottom: TAB_BAR_H + NAV_BAR_H - 6.0 } }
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
                let (label, full) = if idx == 0 && part.ends_with(':') { accum = format!("{part}\\"); (if part.eq_ignore_ascii_case("C:") { format!("Local Disk ({part})") } else { format!("New Volume ({part})") }, accum.clone()) }
                    else { if !accum.ends_with('\\') { accum.push('\\'); } accum.push_str(part); (part.to_string(), accum.clone()) };
                if x >= max_r - 20.0 { break; }
                let w = self.fonts.measure_width(&self.fonts.body, &label) + 16.0;
                crumbs.push(Crumb { label, path: full, rect: D2D_RECT_F { left: x, top, right: (x + w).min(max_r), bottom: bot } });
                x += w + 18.0;
            }
        }
        crumbs
    }
    fn addr_dropdown_rect(&self) -> Option<D2D_RECT_F> { if self.focus != FocusField::Address || self.recent_paths.is_empty() { return None; } let ar = self.addr_rect(); Some(D2D_RECT_F { left: ar.left, top: ar.bottom + 3.0, right: ar.right, bottom: ar.bottom + 3.0 + 8.0 + self.recent_paths.len() as f32 * 32.0 }) }
    fn search_rect(&self) -> Option<D2D_RECT_F> { if self.width <= 740.0 { return None; } let ar = self.addr_rect(); Some(D2D_RECT_F { left: ar.right + 10.0, top: TAB_BAR_H + 6.0, right: self.width - 12.0, bottom: TAB_BAR_H + NAV_BAR_H - 6.0 }) }
    fn theme_btn_rect(&self) -> D2D_RECT_F { let mc = self.main_card_rect(); D2D_RECT_F { left: mc.right - THEME_BTN_W - 10.0, top: mc.top + 6.0, right: mc.right - 10.0, bottom: mc.top + CMD_BAR_H - 6.0 } }
    fn shot_btn_rect(&self) -> Option<D2D_RECT_F> { if !self.theme.is_meglass() { return None; } let tb = self.theme_btn_rect(); Some(D2D_RECT_F { left: tb.left - SHOT_BTN_W - 8.0, top: tb.top, right: tb.left - 8.0, bottom: tb.bottom }) }
    fn panel_rect(&self) -> D2D_RECT_F { let mc = self.main_card_rect(); let ph = self.panel_height(); let left = (mc.right - PANEL_W - 10.0).max(12.0); let top = (mc.top + CMD_BAR_H + 6.0).min((self.height - ph - 12.0).max(12.0)); D2D_RECT_F { left, top, right: left + PANEL_W, bottom: top + ph } }
    fn preset_rect(&self, i: usize) -> D2D_RECT_F { let pr = self.panel_rect(); let (col, row) = (i % 2, i / 2); let bw = (PANEL_W - 36.0) / 2.0; let (x, y) = (pr.left + 14.0 + col as f32 * (bw + 8.0), pr.top + 46.0 + row as f32 * 36.0); D2D_RECT_F { left: x, top: y, right: x + bw, bottom: y + 29.0 } }
    fn slider_rect(&self, i: usize) -> D2D_RECT_F { let pr = self.panel_rect(); let y = pr.top + 170.0 + i as f32 * 48.0; D2D_RECT_F { left: pr.left + 16.0, top: y + 24.0, right: pr.right - 16.0, bottom: y + 31.0 } }
    fn update_slider(&mut self, i: usize, x: f32) { let sr = self.slider_rect(i); let t = ((x - sr.left) / (sr.right - sr.left)).clamp(0.0, 1.0); match i { 0 => self.glass.frost = t, 1 => self.glass.refraction = t, 2 => self.glass.saturation = t * 2.2, 3 => self.glass.tint = t, _ => {} } }
    fn submenu_rect(cm: &ContextMenu, win_w: f32, win_h: f32) -> Option<(D2D_RECT_F, &[CtxEntry])> {
        let sub_idx = cm.open_sub?;
        let CtxEntry::Submenu { items, .. } = cm.items.get(sub_idx)? else { return None };
        let mut y = cm.y + 4.0;
        for (i, e) in cm.items.iter().enumerate() { if i == sub_idx { break; } y += if matches!(e, CtxEntry::Sep) { CTX_SEP_H } else { CTX_ITEM_H }; }
        let sh = ctx_menu_height(items);
        let sx = if cm.x + CTX_W + SUB_W + 6.0 <= win_w { cm.x + CTX_W - 2.0 } else { (cm.x - SUB_W + 2.0).max(8.0) };
        let sy = y.min((win_h - sh - 8.0).max(8.0));
        Some((D2D_RECT_F { left: sx, top: sy, right: sx + SUB_W, bottom: sy + sh }, items))
    }
    fn this_pc_folder_rect(&self, i: usize) -> D2D_RECT_F { let mc = self.main_card_rect(); let cols = (((mc.right - mc.left - 36.0).max(220.0) + 12.0) / 228.0).floor().max(1.0) as usize; let (col, row) = (i % cols, i / cols); let (x, y) = (mc.left + 18.0 + col as f32 * 228.0, mc.top + CMD_BAR_H + 44.0 + row as f32 * 66.0); D2D_RECT_F { left: x, top: y, right: x + 216.0, bottom: y + 54.0 } }
    fn this_pc_drive_rect(&self, i: usize) -> D2D_RECT_F { let mc = self.main_card_rect(); let avail = (mc.right - mc.left - 36.0).max(220.0); let f_cols = ((avail + 12.0) / 228.0).floor().max(1.0) as usize; let f_rows = (self.quick_folders.len() + f_cols - 1) / f_cols; let d_cols = ((avail + 12.0) / 260.0).floor().max(1.0) as usize; let (col, row) = (i % d_cols, i / d_cols); let (x, y) = (mc.left + 18.0 + col as f32 * 260.0, mc.top + CMD_BAR_H + 44.0 + f_rows as f32 * 66.0 + 42.0 + row as f32 * 82.0); D2D_RECT_F { left: x, top: y, right: x + 248.0, bottom: y + 70.0 } }
    fn in_rect(r: D2D_RECT_F, x: f32, y: f32) -> bool { x >= r.left && x <= r.right && y >= r.top && y <= r.bottom }

    fn open_context_menu(&mut self, x: f32, y: f32, target_path: String, target_is_dir: bool, is_empty_space: bool) {
        let (has_clip, is_pc) = (self.file_clip.is_some(), target_path == THIS_PC_PATH);
        let item = |label, icon, hint, action, enabled| CtxEntry::Item { label, icon, hint, action, dot: false, enabled };
        let vitem = |label, icon, hint, vm: ViewMode, cur: ViewMode| CtxEntry::Item { label, icon, hint, action: CtxAction::SetView(vm), dot: vm == cur, enabled: true };
        let sitem = |label, action, active| CtxEntry::Item { label, icon: if active { IC_CHECK } else { "" }, hint: "", action, dot: false, enabled: true };
        let view_sub = vec![
            vitem("Extra large icons", IC_DESKTOP, "Ctrl+Shift+1", ViewMode::ExtraLargeIcons, self.view_mode),
            vitem("Large icons", IC_DESKTOP, "Ctrl+Shift+2", ViewMode::LargeIcons, self.view_mode),
            vitem("Medium icons", IC_GRID, "Ctrl+Shift+3", ViewMode::MediumIcons, self.view_mode),
            vitem("Small icons", IC_GRID, "Ctrl+Shift+4", ViewMode::SmallIcons, self.view_mode),
            vitem("List", IC_LIST, "Ctrl+Shift+5", ViewMode::List, self.view_mode),
            vitem("Details", IC_LIST, "Ctrl+Shift+6", ViewMode::Details, self.view_mode),
            vitem("Tiles", IC_TILES, "Ctrl+Shift+7", ViewMode::Tiles, self.view_mode),
            vitem("Content", IC_CONTENT, "Ctrl+Shift+8", ViewMode::Content, self.view_mode),
        ];
        let sort_sub = vec![
            sitem("Name", CtxAction::SetSort(SortBy::Name), self.sort_by == SortBy::Name),
            sitem("Date modified", CtxAction::SetSort(SortBy::Date), self.sort_by == SortBy::Date),
            sitem("Type", CtxAction::SetSort(SortBy::Type), self.sort_by == SortBy::Type),
            sitem("Size", CtxAction::SetSort(SortBy::Size), self.sort_by == SortBy::Size),
            CtxEntry::Sep, sitem("Ascending", CtxAction::ToggleSortAsc, self.sort_asc),
        ];
        let new_sub = vec![item("Folder", IC_FOLDER, "", CtxAction::NewFolder, !is_pc), item("Text Document", IC_DOC, "", CtxAction::NewTextFile, !is_pc)];
        let items = if is_empty_space {
            vec![
                CtxEntry::Submenu { label: "View", icon: IC_GRID, items: view_sub },
                CtxEntry::Submenu { label: "Sort by", icon: IC_SORT, items: sort_sub },
                item("Refresh", IC_REFRESH, "F5", CtxAction::Refresh, true), CtxEntry::Sep,
                item("Paste", IC_PASTE, "Ctrl+V", CtxAction::Paste, has_clip && !is_pc),
                item("Open in Terminal", IC_TERMINAL, "", CtxAction::OpenTerminal, !is_pc),
                item("Open in Explorer", IC_OPEN, "", CtxAction::OpenInExplorer, !is_pc),
                item("Copy folder path", IC_LINK, "", CtxAction::CopyPath, !is_pc), CtxEntry::Sep,
                CtxEntry::Submenu { label: "New", icon: IC_ADD, items: new_sub }, CtxEntry::Sep,
                item("Properties", IC_INFO, "", CtxAction::Properties, !is_pc),
            ]
        } else {
            let mut v = vec![item("Open", IC_OPEN, "Enter", CtxAction::Open, true)];
            if target_is_dir { v.push(item("Open in new tab", IC_ADD, "", CtxAction::OpenNewTab, true)); v.push(item("Open in Terminal", IC_TERMINAL, "", CtxAction::OpenTerminal, true)); }
            v.push(item("Show in Explorer", IC_FOLDER, "", CtxAction::OpenInExplorer, true)); v.push(CtxEntry::Sep);
            v.push(item("Cut", IC_CUT, "Ctrl+X", CtxAction::Cut, target_path.len() > 3));
            v.push(item("Copy", IC_COPY, "Ctrl+C", CtxAction::Copy, target_path.len() > 3));
            v.push(item("Copy path", IC_LINK, "", CtxAction::CopyPath, true));
            if target_path.len() > 3 { v.push(item("Delete", IC_DELETE, "Del", CtxAction::Delete, true)); }
            v.push(CtxEntry::Sep); v.push(item("Properties", IC_INFO, "", CtxAction::Properties, true)); v
        };
        let h = ctx_menu_height(&items);
        self.settings_open = false;
        self.ctx_menu = Some(ContextMenu { x: x.min((self.width - CTX_W - 8.0).max(8.0)), y: y.min((self.height - h - 8.0).max(8.0)), target_path, target_is_dir, items, open_sub: None });
    }

    fn hit_list(entries: &[CtxEntry], top_y: f32, y: f32) -> Option<usize> {
        let mut cy = top_y + 4.0;
        for (i, e) in entries.iter().enumerate() { let h = if matches!(e, CtxEntry::Sep) { CTX_SEP_H } else { CTX_ITEM_H }; if y >= cy && y < cy + h && !matches!(e, CtxEntry::Sep) { return Some(i); } cy += h; }
        None
    }
    fn hit_test(&self, x: f32, y: f32) -> HitZone {
        if let Some(cm) = &self.ctx_menu {
            if let Some((sr, sitems)) = Self::submenu_rect(cm, self.width, self.height) { if Self::in_rect(sr, x, y) { return Self::hit_list(sitems, sr.top, y).map(HitZone::SubItem).unwrap_or(HitZone::None); } }
            let mr = D2D_RECT_F { left: cm.x, top: cm.y, right: cm.x + CTX_W, bottom: cm.y + ctx_menu_height(&cm.items) };
            if Self::in_rect(mr, x, y) { if let Some(idx) = Self::hit_list(&cm.items, mr.top, y) { return HitZone::CtxItem(idx); } }
            return HitZone::None;
        }
        if y >= 0.0 && y < TAB_BAR_H {
            if Self::in_rect(self.win_btn_rect(1), x, y) { return HitZone::WinClose; }
            if Self::in_rect(self.win_btn_rect(2), x, y) { return HitZone::WinMax; }
            if Self::in_rect(self.win_btn_rect(3), x, y) { return HitZone::WinMin; }
        }
        if let Some(dr) = self.addr_dropdown_rect() { if Self::in_rect(dr, x, y) { let idx = ((y - dr.top - 4.0) / 32.0).floor() as isize; if idx >= 0 && (idx as usize) < self.recent_paths.len() { return HitZone::AddrRecent(idx as usize); } } }
        if self.settings_open {
            if Self::in_rect(self.theme_btn_rect(), x, y) { return HitZone::ThemeBtn; }
            if let Some(sb) = self.shot_btn_rect() { if Self::in_rect(sb, x, y) { return HitZone::BtnShot; } }
            if Self::in_rect(self.settings_btn_rect(), x, y) { return HitZone::SidebarSettings; }
            if Self::in_rect(self.panel_rect(), x, y) {
                for i in 0..ALL_THEMES.len() { if Self::in_rect(self.preset_rect(i), x, y) { return HitZone::ThemePreset(i); } }
                if self.theme.is_meglass() { for i in 0..4 { let sr = self.slider_rect(i); if x >= sr.left - 10.0 && x <= sr.right + 10.0 && y >= sr.top - 12.0 && y <= sr.bottom + 12.0 { return HitZone::PanelSlider(i); } } }
            }
            return HitZone::None;
        }
        self.hit_test_base(x, y)
    }
    fn hit_test_base(&self, x: f32, y: f32) -> HitZone {
        if Self::in_rect(self.quick_details_rect(), x, y) { return HitZone::QuickViewDetails; }
        if Self::in_rect(self.quick_large_rect(), x, y) { return HitZone::QuickViewLarge; }
        if y >= 0.0 && y < TAB_BAR_H {
            if Self::in_rect(self.win_btn_rect(1), x, y) { return HitZone::WinClose; }
            if Self::in_rect(self.win_btn_rect(2), x, y) { return HitZone::WinMax; }
            if Self::in_rect(self.win_btn_rect(3), x, y) { return HitZone::WinMin; }
            let (tab_rects, _, add_r) = self.tab_layout();
            for (i, tr) in tab_rects.iter().enumerate() { if Self::in_rect(*tr, x, y) { if self.tabs.len() > 1 && x >= tr.right - 26.0 && x <= tr.right - 4.0 { return HitZone::TabClose(i); } return HitZone::Tab(i); } }
            if Self::in_rect(add_r, x, y) { return HitZone::TabAdd; }
            return HitZone::None;
        }
        if y >= TAB_BAR_H + 6.0 && y <= TAB_BAR_H + NAV_BAR_H - 6.0 {
            if x >= 12.0 && x < 44.0 { return HitZone::BtnBack; } if x >= 46.0 && x < 78.0 { return HitZone::BtnForward; }
            if x >= 80.0 && x < 112.0 { return HitZone::BtnUp; } if x >= 114.0 && x < 146.0 { return HitZone::BtnRefresh; }
        }
        let ar = self.addr_rect();
        if Self::in_rect(ar, x, y) {
            if self.focus == FocusField::Address { return if x >= ar.right - 28.0 { HitZone::AddrClear } else { HitZone::AddressBarEmpty }; }
            for (i, c) in self.build_breadcrumbs().iter().enumerate() { if Self::in_rect(c.rect, x, y) { return HitZone::Breadcrumb(i); } }
            return HitZone::AddressBarEmpty;
        }
        if let Some(sr) = self.search_rect() { if Self::in_rect(sr, x, y) { return if !self.tab().search_query.is_empty() && x >= sr.right - 28.0 { HitZone::SearchClear } else { HitZone::SearchBox }; } }
        if let Some(sb) = self.shot_btn_rect() { if Self::in_rect(sb, x, y) { return HitZone::BtnShot; } }
        if Self::in_rect(self.theme_btn_rect(), x, y) { return HitZone::ThemeBtn; }
        if Self::in_rect(self.settings_btn_rect(), x, y) { return HitZone::SidebarSettings; }
        if x >= 10.0 && x <= SIDEBAR_W - 10.0 && y >= TOP_H && y < self.height - STATUS_H - 46.0 {
            for i in 0..self.sidebar.len() { let ry = Self::sidebar_row_y(i); if y >= ry && y <= ry + 29.0 { return HitZone::SidebarItem(i); } }
        }
        if self.tab().is_this_pc() && !self.tab().recursive_active && !self.tab().searching {
            for i in 0..self.quick_folders.len() { if Self::in_rect(self.this_pc_folder_rect(i), x, y) { return HitZone::ThisPcFolder(i); } }
            for i in 0..self.drives.len() { if Self::in_rect(self.this_pc_drive_rect(i), x, y) { return HitZone::ThisPcDrive(i); } }
            return HitZone::None;
        }
        let mc = self.main_card_rect(); let lay = self.view_layout();
        if x >= mc.left + 4.0 && x <= mc.right - 4.0 && y >= lay.list_top && y < mc.bottom - 4.0 {
            if let Some(idx) = lay.hit_index(x, y, self.tab().scroll, self.tab().filtered.len()) { return HitZone::FileRow(idx); }
        }
        HitZone::None
    }

    fn navigate_active(&mut self, path: &str, push_history: bool, dir: f32) -> bool { let (sb, sa) = (self.sort_by, self.sort_asc); if self.tab_mut().navigate(path, push_history, sb, sa) { self.record_recent(path); self.trigger_nav_anim(dir); return true; } false }
    fn switch_tab(&mut self, i: usize) { if i >= self.tabs.len() || i == self.active_tab { return; } let (rects, _, _) = self.tab_layout(); if let Some(old_r) = rects.get(self.active_tab) { self.tab_from_x = old_r.left; self.tab_from_w = old_r.right - old_r.left; } let dir = if i > self.active_tab { 1.0 } else { -1.0 }; self.active_tab = i; self.tab_switch_start = Instant::now(); self.trigger_nav_anim(dir); self.focus = FocusField::None; }
    fn add_tab_at(&mut self, path: &str) { let (rects, _, _) = self.tab_layout(); if let Some(old_r) = rects.get(self.active_tab) { self.tab_from_x = old_r.left; self.tab_from_w = old_r.right - old_r.left; } self.tabs.push(TabState::new(path, self.sort_by, self.sort_asc)); self.active_tab = self.tabs.len() - 1; self.tab_switch_start = Instant::now(); self.trigger_nav_anim(1.0); self.focus = FocusField::None; }
    fn close_tab(&mut self, i: usize) {
        if self.tabs.len() <= 1 || i >= self.tabs.len() { return; }
        let (rects, _, _) = self.tab_layout(); let old_w = rects.get(i).map(|r| r.right - r.left).unwrap_or(160.0);
        if let Some(act_r) = rects.get(self.active_tab) { self.tab_from_x = act_r.left; self.tab_from_w = act_r.right - act_r.left; }
        let removed = self.tabs.remove(i);
        self.closing_tab = Some(ClosingTab { slot: i, title: removed.title(), is_pc: removed.is_this_pc(), start_w: old_w, start: Instant::now() });
        if self.active_tab >= self.tabs.len() { self.active_tab = self.tabs.len() - 1; } else if i < self.active_tab { self.active_tab -= 1; }
        self.tab_switch_start = Instant::now(); self.trigger_nav_anim(-1.0); self.focus = FocusField::None;
    }
}

fn ensure_anim_timer(hwnd: HWND) { if APP.with(|c| c.borrow().as_ref().map(|s| !s.theme.is_meglass() && s.is_animating()).unwrap_or(false)) { unsafe { let _ = SetTimer(Some(hwnd), TIMER_ANIM, 12, None); } } }
fn schedule_live_search(hwnd: HWND) { unsafe { let _ = KillTimer(Some(hwnd), TIMER_SEARCH); let _ = SetTimer(Some(hwnd), TIMER_SEARCH, 220, None); } }

fn init_app(hwnd: HWND, cfg: SavedConfig) -> Result<AppState> {
    unsafe {
        let mut rc = RECT::default(); let _ = GetClientRect(hwnd, &mut rc);
        let (w, h) = ((rc.right - rc.left).max(1) as u32, (rc.bottom - rc.top).max(1) as u32);
        let backend = if cfg.active.is_meglass() { RenderBackend::MeGlass(MeGlassEngine::new(hwnd, w, h)?) } else { RenderBackend::Classic(ClassicBackend::new(hwnd)?) };
        let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
        let make_fmt = |family: PCWSTR, size: f32, weight: DWRITE_FONT_WEIGHT, center: bool, wrap: bool| -> Result<IDWriteTextFormat> {
            let f = dwrite.CreateTextFormat(family, None, weight, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, w!("en-us"))?;
            let _ = f.SetParagraphAlignment(if wrap { DWRITE_PARAGRAPH_ALIGNMENT_NEAR } else { DWRITE_PARAGRAPH_ALIGNMENT_CENTER });
            if center { let _ = f.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER); }
            let _ = f.SetWordWrapping(if wrap { DWRITE_WORD_WRAPPING_WRAP } else { DWRITE_WORD_WRAPPING_NO_WRAP });
            Ok(f)
        };
        let fonts = UiFonts {
            dwrite: dwrite.clone(),
            body: make_fmt(w!("Segoe UI Variable Text"), 13.0, DWRITE_FONT_WEIGHT_NORMAL, false, false)?,
            small: make_fmt(w!("Segoe UI Variable Text"), 11.5, DWRITE_FONT_WEIGHT_NORMAL, false, false)?,
            semi: make_fmt(w!("Segoe UI Variable Text"), 12.5, DWRITE_FONT_WEIGHT_SEMI_BOLD, false, false)?,
            title: make_fmt(w!("Segoe UI Variable Text"), 13.5, DWRITE_FONT_WEIGHT_SEMI_BOLD, false, false)?,
            wrap_center: make_fmt(w!("Segoe UI Variable Text"), 12.0, DWRITE_FONT_WEIGHT_NORMAL, true, true)?,
            icon_win: make_fmt(w!("Segoe Fluent Icons"), 10.5, DWRITE_FONT_WEIGHT_NORMAL, true, false)?,
            icon_sm: make_fmt(w!("Segoe Fluent Icons"), 13.0, DWRITE_FONT_WEIGHT_NORMAL, true, false)?,
            icon_md: make_fmt(w!("Segoe Fluent Icons"), 15.5, DWRITE_FONT_WEIGHT_NORMAL, true, false)?,
            icon_lg: make_fmt(w!("Segoe Fluent Icons"), 24.0, DWRITE_FONT_WEIGHT_NORMAL, true, false)?,
        };
        let (quick_folders, drives) = (build_quick_folders(), load_drives());
        let sidebar = build_sidebar(&quick_folders, &drives);
        let mut recent_paths = Vec::new();
        if cfg.last_path != THIS_PC_PATH { recent_paths.push(cfg.last_path.clone()); }
        for q in &quick_folders { if recent_paths.len() < 5 && !recent_paths.contains(&q.path) { recent_paths.push(q.path.clone()); } }
        let now = Instant::now();
        Ok(AppState {
            backend, glass: cfg.meglass, thumb_raw_cache: HashMap::new(), thumb_gpu_cache: HashMap::new(),
            tabs: vec![TabState::new(&cfg.last_path, SortBy::Name, true)], active_tab: 0, closing_tab: None,
            nav_start: now, nav_dir: 1.0, tab_switch_start: now, tab_from_x: 10.0, tab_from_w: 180.0,
            view_mode: cfg.view_mode, sort_by: SortBy::Name, sort_asc: true, file_clip: None, recent_paths,
            sidebar, quick_folders, drives, focus: FocusField::None, addr_input: String::new(), addr_replace_all: false,
            theme: cfg.active, shot_mode: false, settings_open: false, dragging_slider: None, ctx_menu: None,
            hover: HitZone::None, width: w as f32, height: h as f32, fonts,
        })
    }
}

fn draw_ctx_entries(p: &Painter, fonts: &UiFonts, entries: &[CtxEntry], x: f32, top_y: f32, w: f32, hover_match: impl Fn(usize) -> bool, accent: D2D1_COLOR_F, open_sub: Option<usize>) {
    let (text_hi, text_mid, text_dim, divider) = (rgba(0.98, 0.98, 0.99, 1.0), rgba(0.84, 0.86, 0.91, 0.90), rgba(0.68, 0.71, 0.78, 0.60), rgba(1.0, 1.0, 1.0, 0.09));
    let mut cy = top_y + 4.0;
    for (i, entry) in entries.iter().enumerate() {
        match entry {
            CtxEntry::Sep => { p.fill_rect(x + 12.0, cy + 4.0, x + w - 12.0, cy + 5.0, divider); cy += CTX_SEP_H; }
            CtxEntry::Item { label, icon, hint, dot, enabled, .. } => {
                let ir = D2D_RECT_F { left: x + 5.0, top: cy + 1.0, right: x + w - 5.0, bottom: cy + CTX_ITEM_H - 1.0 };
                if *enabled && hover_match(i) { p.fill_rr(ir, 6.0, rgba(accent.r, accent.g, accent.b, 0.22)); }
                let fg = if !*enabled { rgba(1.0, 1.0, 1.0, 0.30) } else { text_hi };
                if *dot { p.fill_rr(D2D_RECT_F { left: ir.left + 6.0, top: ir.top + 11.5, right: ir.left + 11.0, bottom: ir.top + 16.5 }, 2.5, accent); }
                let (ic_left, txt_left, hint_w) = if w > 250.0 { (ir.left + 16.0, ir.left + 42.0, 88.0) } else { (ir.left + 4.0, ir.left + 32.0, 52.0) };
                if !icon.is_empty() { p.text(icon, &fonts.icon_sm, D2D_RECT_F { left: ic_left, top: ir.top, right: ic_left + 22.0, bottom: ir.bottom }, if *dot { accent } else if *enabled { text_mid } else { rgba(1.0, 1.0, 1.0, 0.25) }); }
                p.text(label, &fonts.body, D2D_RECT_F { left: txt_left, top: ir.top, right: ir.right - hint_w, bottom: ir.bottom }, fg);
                if !hint.is_empty() { p.text(hint, &fonts.small, D2D_RECT_F { left: ir.right - hint_w, top: ir.top, right: ir.right - 8.0, bottom: ir.bottom }, text_dim); }
                cy += CTX_ITEM_H;
            }
            CtxEntry::Submenu { label, icon, .. } => {
                let ir = D2D_RECT_F { left: x + 5.0, top: cy + 1.0, right: x + w - 5.0, bottom: cy + CTX_ITEM_H - 1.0 };
                if hover_match(i) || open_sub == Some(i) { p.fill_rr(ir, 6.0, rgba(accent.r, accent.g, accent.b, 0.22)); }
                p.text(icon, &fonts.icon_sm, D2D_RECT_F { left: ir.left + 4.0, top: ir.top, right: ir.left + 28.0, bottom: ir.bottom }, text_mid);
                p.text(label, &fonts.body, D2D_RECT_F { left: ir.left + 32.0, top: ir.top, right: ir.right - 26.0, bottom: ir.bottom }, text_hi);
                p.text(IC_CHEVRON_RIGHT, &fonts.icon_sm, D2D_RECT_F { left: ir.right - 24.0, top: ir.top, right: ir.right - 4.0, bottom: ir.bottom }, text_dim);
                cy += CTX_ITEM_H;
            }
        }
    }
}

fn render_frame(hwnd: HWND) {
    let is_max = unsafe { IsZoomed(hwnd).as_bool() };
    APP.with(|cell| {
        if let Some(state) = cell.borrow_mut().as_mut() {
            if let Some(ct) = &state.closing_tab { if ct.start.elapsed().as_secs_f32() >= TAB_ANIM_SECS * 0.85 { state.closing_tab = None; } }
            if let RenderBackend::Classic(c) = &state.backend { if c.rt.is_none() { state.thumb_gpu_cache.clear(); } }

            let (w, h, theme, ca, glass, shot_mode, view_mode) = (state.width, state.height, state.theme, state.theme.card_alpha(), state.glass, state.shot_mode, state.view_mode);
            let (mc, lay, set_r, qd_r, ql_r, ar, sr, sb, tb, pr) = (state.main_card_rect(), state.view_layout(), state.settings_btn_rect(), state.quick_details_rect(), state.quick_large_rect(), state.addr_rect(), state.search_rect(), state.shot_btn_rect(), state.theme_btn_rect(), state.panel_rect());
            let (w_min_r, w_max_r, w_cls_r) = (state.win_btn_rect(3), state.win_btn_rect(2), state.win_btn_rect(1));
            let (crumbs, addr_dd) = (state.build_breadcrumbs(), state.addr_dropdown_rect());
            let (tab_rects, ghost_tab, add_r) = state.tab_layout();
            let tab_meta: Vec<(D2D_RECT_F, String, bool, bool, f32)> = (0..state.tabs.len()).map(|i| { let ot = (state.tabs[i].open_time.elapsed().as_secs_f32() / TAB_ANIM_SECS).clamp(0.0, 1.0); (tab_rects[i], state.tabs[i].title(), state.tabs[i].is_this_pc(), i == state.active_tab, ease_out_cubic(ot)) }).collect();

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

            let active_tab = &state.tabs[state.active_tab];
            let (hover, focus, addr_input, addr_replace_all) = (state.hover, state.focus, &state.addr_input, state.addr_replace_all);
            let (recent_paths, settings_open, sidebar, quick_folders, drives, ctx_menu, fonts) = (&state.recent_paths, state.settings_open, &state.sidebar, &state.quick_folders, &state.drives, &state.ctx_menu, &state.fonts);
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

                // ۱. نوار تب‌های یکپارچه در بالاترین خط پنجره (دقیقاً مثل Windows 11 File Explorer!)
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
                    if tab_meta.len() > 1 && tw > 58.0 { let cr = D2D_RECT_F { left: tr.right - 24.0, top: tr.top + 5.0, right: tr.right - 5.0, bottom: tr.bottom - 5.0 }; if hover == HitZone::TabClose(i) { p.fill_rr(cr, 5.0, rgba(1.0, 1.0, 1.0, 0.16)); } p.text(IC_CLOSE, &fonts.icon_sm, cr, with_alpha(text_dim, *alpha)); }
                }
                p.draw_rr(add_r, 15.0, if hover == HitZone::TabAdd { hover_bg } else { pill_bg }, border);
                p.text(IC_ADD, &fonts.icon_sm, add_r, text_hi);

                // دکمه‌های − □ × اختصاصی (بدون تداخل با ویندوز!)
                if hover == HitZone::WinMin { p.fill_rect(w_min_r.left, w_min_r.top, w_min_r.right, w_min_r.bottom, rgba(1.0, 1.0, 1.0, 0.10)); }
                if hover == HitZone::WinMax { p.fill_rect(w_max_r.left, w_max_r.top, w_max_r.right, w_max_r.bottom, rgba(1.0, 1.0, 1.0, 0.10)); }
                if hover == HitZone::WinClose { p.fill_rect(w_cls_r.left, w_cls_r.top, w_cls_r.right, w_cls_r.bottom, rgba(0.77, 0.17, 0.11, 1.0)); }
                p.text(IC_WIN_MIN, &fonts.icon_win, w_min_r, text_hi);
                p.text(if is_max { IC_WIN_RESTORE } else { IC_WIN_MAX }, &fonts.icon_win, w_max_r, text_hi);
                p.text(IC_WIN_CLOSE, &fonts.icon_win, w_cls_r, text_hi);

                // ۲. ناوبری و Breadcrumb
                for (zone, x, glyph, enabled) in [(HitZone::BtnBack, 12.0, IC_BACK, active_tab.history_idx > 0), (HitZone::BtnForward, 46.0, IC_FORWARD, active_tab.history_idx + 1 < active_tab.history.len()), (HitZone::BtnUp, 80.0, IC_UP, !active_tab.is_this_pc()), (HitZone::BtnRefresh, 114.0, IC_REFRESH, true)] {
                    let r = D2D_RECT_F { left: x, top: TAB_BAR_H + 6.0, right: x + 32.0, bottom: TAB_BAR_H + NAV_BAR_H - 6.0 };
                    if enabled && hover == zone { p.fill_rr(r, 7.0, hover_bg); }
                    p.text(glyph, &fonts.icon_sm, r, if enabled { text_hi } else { rgba(1.0, 1.0, 1.0, 0.28) });
                }
                let addr_focused = focus == FocusField::Address;
                p.draw_rr(ar, 10.0, if addr_focused { rgba(0.05, 0.06, 0.09, 0.94) } else { pill_bg }, if addr_focused { accent } else { border });
                if addr_focused {
                    if addr_replace_all && !addr_input.is_empty() {
                        let tw = fonts.measure_width(&fonts.body, addr_input).min(ar.right - ar.left - 56.0);
                        p.fill_rr(D2D_RECT_F { left: ar.left + 12.0, top: ar.top + 6.0, right: ar.left + 18.0 + tw, bottom: ar.bottom - 6.0 }, 3.0, rgba(0.0, 0.47, 0.84, 0.95));
                        p.text(addr_input, &fonts.body, D2D_RECT_F { left: ar.left + 15.0, top: ar.top, right: ar.right - 34.0, bottom: ar.bottom }, text_hi);
                    } else { p.text(&format!("{addr_input}|"), &fonts.body, D2D_RECT_F { left: ar.left + 14.0, top: ar.top, right: ar.right - 34.0, bottom: ar.bottom }, text_hi); }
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
                    let q = &active_tab.search_query;
                    p.draw_rr(sr, 10.0, if s_focused { rgba(0.05, 0.06, 0.09, 0.94) } else { pill_bg }, if s_focused { accent } else { border });
                    p.text(IC_SEARCH, &fonts.icon_sm, D2D_RECT_F { left: sr.left + 6.0, top: sr.top, right: sr.left + 30.0, bottom: sr.bottom }, text_dim);
                    p.text(&if !q.is_empty() || s_focused { if s_focused { format!("{q}|") } else { q.clone() } } else { format!("Search {}", active_tab.title()) }, &fonts.small, D2D_RECT_F { left: sr.left + 32.0, top: sr.top, right: sr.right - 28.0, bottom: sr.bottom }, if !q.is_empty() || s_focused { text_hi } else { text_dim });
                    if !q.is_empty() { let cr = D2D_RECT_F { left: sr.right - 26.0, top: sr.top + 5.0, right: sr.right - 5.0, bottom: sr.bottom - 5.0 }; if hover == HitZone::SearchClear { p.fill_rr(cr, 5.0, hover_bg); } p.text(IC_CLOSE, &fonts.icon_sm, cr, text_mid); }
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
                if settings_open || hover == HitZone::SidebarSettings { p.draw_rr(set_r, 9.0, if settings_open { rgba(accent.r, accent.g, accent.b, 0.22) } else { hover_bg }, if settings_open { accent } else { border }); }
                p.text(IC_SETTINGS, &fonts.icon_md, D2D_RECT_F { left: set_r.left + 8.0, top: set_r.top, right: set_r.left + 32.0, bottom: set_r.bottom }, if settings_open { accent } else { text_mid });
                p.text("Appearance", &fonts.body, D2D_RECT_F { left: set_r.left + 38.0, top: set_r.top, right: set_r.right - 8.0, bottom: set_r.bottom }, text_hi);

                // ۴. کارت اصلی
                p.draw_rr(mc, 14.0, card_bg, border);
                p.fill_rect(mc.left + 14.0, mc.top + 0.8, mc.right - 14.0, mc.top + 1.6, rgba(1.0, 1.0, 1.0, 0.16));
                let cb_mid = mc.top + CMD_BAR_H;
                p.text(IC_ADD, &fonts.icon_sm, D2D_RECT_F { left: mc.left + 12.0, top: mc.top, right: mc.left + 32.0, bottom: cb_mid }, text_hi);
                p.text("New", &fonts.body, D2D_RECT_F { left: mc.left + 34.0, top: mc.top, right: mc.left + 72.0, bottom: cb_mid }, text_hi);
                p.text(IC_CHEVRON_DOWN, &fonts.icon_sm, D2D_RECT_F { left: mc.left + 66.0, top: mc.top, right: mc.left + 84.0, bottom: cb_mid }, text_dim);
                p.fill_rect(mc.left + 90.0, mc.top + 11.0, mc.left + 91.0, cb_mid - 11.0, divider);
                let cmd_limit = sb.map(|r| r.left).unwrap_or(tb.left) - 12.0;
                for (i, ic) in [IC_CUT, IC_COPY, IC_PASTE, IC_RENAME, IC_SHARE, IC_DELETE, IC_SORT, IC_LIST, IC_MORE].iter().enumerate() { let x = mc.left + 102.0 + i as f32 * 34.0; if x + 28.0 < cmd_limit { p.text(ic, &fonts.icon_md, D2D_RECT_F { left: x, top: mc.top, right: x + 28.0, bottom: cb_mid }, text_dim); } }
                if let Some(sb_r) = sb { let active_sb = shot_mode || hover == HitZone::BtnShot; p.draw_rr(sb_r, 8.0, if shot_mode { rgba(1.0, 0.48, 0.18, 0.32) } else if active_sb { hover_bg } else { pill_bg }, if shot_mode { accent } else { border }); p.text(IC_CAMERA, &fonts.icon_sm, sb_r, if shot_mode { accent } else { text_hi }); }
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
                        let base_r = folder_rects[i]; let t = ((nav_elapsed - i as f32 * 0.015) / NAV_ANIM_SECS).clamp(0.0, 1.0); let (b, a) = (ease_out_back(t), ease_out_cubic(t));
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
                            let base_r = drive_rects[i]; let t = ((nav_elapsed - 0.03 - i as f32 * 0.02) / NAV_ANIM_SECS).clamp(0.0, 1.0); let (b, a) = (ease_out_back(t), ease_out_cubic(t));
                            let (cx, cy, s) = ((base_r.left + base_r.right) * 0.5, (base_r.top + base_r.bottom) * 0.5, 0.92 + 0.08 * b);
                            let (hw, hh, dy) = ((base_r.right - base_r.left) * 0.5 * s, (base_r.bottom - base_r.top) * 0.5 * s, (1.0 - b) * 12.0 * nav_dir);
                            let r = D2D_RECT_F { left: cx - hw, top: cy - hh + dy, right: cx + hw, bottom: cy + hh + dy };
                            let (sel, hov) = (active_tab.pc_selected == Some(PcSelection::Drive(i)), hover == HitZone::ThisPcDrive(i));
                            p.draw_rr(r, 10.0, with_alpha(if sel { rgba(accent.r, accent.g, accent.b, 0.20) } else if hov { select_bg } else { rgba(1.0, 1.0, 1.0, 0.05) }, a), with_alpha(if sel { accent } else if hov { border_hi } else { border }, a));
                            p.text(IC_DRIVE, &fonts.icon_lg, D2D_RECT_F { left: r.left + 10.0, top: r.top + 10.0, right: r.left + 48.0, bottom: r.bottom - 10.0 }, with_alpha(text_mid, a));
                            p.text(&d.label, &fonts.semi, D2D_RECT_F { left: r.left + 54.0, top: r.top + 8.0, right: r.right - 10.0, bottom: r.top + 29.0 }, with_alpha(text_hi, a));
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
                        p.text("Size", &fonts.small, D2D_RECT_F { left: size_x, top: cb_mid + 2.0, right: mc.right - 16.0, bottom: cb_mid + HEADER_H }, text_dim);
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
                        if active_tab.selected == Some(fidx) { p.draw_rr(r, 7.0, with_alpha(select_bg, a_all), with_alpha(border_hi, a_all)); } else if hover == HitZone::FileRow(fidx) { p.fill_rr(r, 7.0, with_alpha(hover_bg, a_all)); }
                        let kind = if entry.is_dir { "File folder".to_string() } else if entry.ext.is_empty() { "File".to_string() } else { format!("{} File", entry.ext) };

                        match view_mode {
                            ViewMode::ExtraLargeIcons => { draw_entry_visual(hwnd, &p, raw_cache, gpu_cache, entry, (r.left + r.right - 104.0) * 0.5, r.top + 14.0, 104.0, a_all, true); p.text(&entry.name, &fonts.wrap_center, D2D_RECT_F { left: r.left + 8.0, top: r.top + 128.0, right: r.right - 8.0, bottom: r.bottom - 6.0 }, with_alpha(text_hi, a_all)); }
                            ViewMode::LargeIcons => { draw_entry_visual(hwnd, &p, raw_cache, gpu_cache, entry, (r.left + r.right - 64.0) * 0.5, r.top + 10.0, 64.0, a_all, true); p.text(&entry.name, &fonts.wrap_center, D2D_RECT_F { left: r.left + 6.0, top: r.top + 82.0, right: r.right - 6.0, bottom: r.bottom - 4.0 }, with_alpha(text_hi, a_all)); }
                            ViewMode::MediumIcons => { draw_entry_visual(hwnd, &p, raw_cache, gpu_cache, entry, (r.left + r.right - 44.0) * 0.5, r.top + 8.0, 44.0, a_all, true); p.text(&entry.name, &fonts.wrap_center, D2D_RECT_F { left: r.left + 4.0, top: r.top + 58.0, right: r.right - 4.0, bottom: r.bottom - 3.0 }, with_alpha(text_hi, a_all)); }
                            ViewMode::SmallIcons | ViewMode::List => { draw_entry_visual(hwnd, &p, raw_cache, gpu_cache, entry, r.left + 6.0, (r.top + r.bottom - 20.0) * 0.5, 20.0, a_all, false); p.text(&entry.name, &fonts.body, D2D_RECT_F { left: r.left + 32.0, top: r.top, right: r.right - 6.0, bottom: r.bottom }, with_alpha(text_hi, a_all)); }
                            ViewMode::Details => {
                                draw_entry_visual(hwnd, &p, raw_cache, gpu_cache, entry, r.left + 10.0, (r.top + r.bottom - 20.0) * 0.5, 20.0, a_all, false);
                                p.text(&entry.name, &fonts.body, D2D_RECT_F { left: r.left + 38.0, top: r.top, right: date_x - 10.0, bottom: r.bottom }, with_alpha(text_hi, a_all));
                                if mc.right - mc.left > 560.0 { p.text(&entry.modified_text, &fonts.small, D2D_RECT_F { left: date_x, top: r.top, right: type_x - 8.0, bottom: r.bottom }, with_alpha(text_dim, a_all)); }
                                p.text(&kind, &fonts.small, D2D_RECT_F { left: type_x, top: r.top, right: size_x - 8.0, bottom: r.bottom }, with_alpha(text_dim, a_all));
                                p.text(&entry.size_text, &fonts.small, D2D_RECT_F { left: size_x, top: r.top, right: mc.right - 16.0, bottom: r.bottom }, with_alpha(text_dim, a_all));
                            }
                            ViewMode::Tiles => {
                                draw_entry_visual(hwnd, &p, raw_cache, gpu_cache, entry, r.left + 10.0, (r.top + r.bottom - 44.0) * 0.5, 44.0, a_all, true);
                                p.text(&entry.name, &fonts.semi, D2D_RECT_F { left: r.left + 62.0, top: r.top + 8.0, right: r.right - 8.0, bottom: r.top + 27.0 }, with_alpha(text_hi, a_all));
                                p.text(&kind, &fonts.small, D2D_RECT_F { left: r.left + 62.0, top: r.top + 26.0, right: r.right - 8.0, bottom: r.top + 43.0 }, with_alpha(text_dim, a_all));
                                if !entry.size_text.is_empty() { p.text(&entry.size_text, &fonts.small, D2D_RECT_F { left: r.left + 62.0, top: r.top + 41.0, right: r.right - 8.0, bottom: r.bottom - 4.0 }, with_alpha(text_dim, a_all)); }
                            }
                            ViewMode::Content => {
                                draw_entry_visual(hwnd, &p, raw_cache, gpu_cache, entry, r.left + 12.0, (r.top + r.bottom - 38.0) * 0.5, 38.0, a_all, false);
                                p.text(&entry.name, &fonts.semi, D2D_RECT_F { left: r.left + 60.0, top: r.top + 8.0, right: r.right - 220.0, bottom: r.top + 29.0 }, with_alpha(text_hi, a_all));
                                p.text(&format!("Type: {kind}"), &fonts.small, D2D_RECT_F { left: r.left + 60.0, top: r.top + 28.0, right: r.right - 220.0, bottom: r.bottom - 8.0 }, with_alpha(text_dim, a_all));
                                p.text(&format!("Date modified: {}", entry.modified_text), &fonts.small, D2D_RECT_F { left: r.right - 210.0, top: r.top + 8.0, right: r.right - 14.0, bottom: r.top + 29.0 }, with_alpha(text_dim, a_all));
                                if !entry.size_text.is_empty() { p.text(&format!("Size: {}", entry.size_text), &fonts.small, D2D_RECT_F { left: r.right - 210.0, top: r.top + 28.0, right: r.right - 14.0, bottom: r.bottom - 8.0 }, with_alpha(text_dim, a_all)); }
                                p.fill_rect(r.left + 12.0, r.bottom - 1.0, r.right - 12.0, r.bottom, with_alpha(divider, a_all));
                            }
                        }
                    }
                    if active_tab.searching && active_tab.filtered.is_empty() { p.text("Searching…", &fonts.body, D2D_RECT_F { left: mc.left + 20.0, top: lay.list_top + 12.0, right: mc.right - 20.0, bottom: lay.list_top + 44.0 }, text_dim); }
                    else if active_tab.filtered.is_empty() { p.text(if active_tab.search_query.is_empty() { "This folder is empty." } else { "No results found." }, &fonts.body, D2D_RECT_F { left: mc.left + 20.0, top: lay.list_top + 12.0, right: mc.right - 20.0, bottom: lay.list_top + 44.0 }, text_dim); }
                    unsafe { ctx.PopAxisAlignedClip(); }
                }
                unsafe { ctx.PopAxisAlignedClip(); }

                // ۶. نوار وضعیت + ۲ دکمه‌ی سریع View
                let (status_txt, status_col) = if theme.is_meglass() && shot_mode { ("Capture paused  •  F12".to_string(), accent) }
                    else if active_tab.searching { (format!("Searching…  {} found", active_tab.filtered.len()), text_dim) }
                    else if active_tab.is_this_pc() && !active_tab.recursive_active { (format!("{} folders, {} drives", quick_folders.len(), drives.len()), text_dim) }
                    else if active_tab.recursive_active { (format!("{} items", active_tab.filtered.len()), text_dim) }
                    else if !active_tab.search_query.is_empty() { (format!("{} of {} items", active_tab.filtered.len(), active_tab.entries.len()), text_dim) }
                    else if active_tab.selected.is_some() { (format!("{} items   |   1 item selected", active_tab.entries.len()), text_dim) }
                    else { (format!("{} items", active_tab.entries.len()), text_dim) };
                p.text(&status_txt, &fonts.small, D2D_RECT_F { left: SIDEBAR_W + 14.0, top: h - STATUS_H, right: w - 82.0, bottom: h }, status_col);
                let (det_active, lg_active) = (view_mode == ViewMode::Details, view_mode == ViewMode::LargeIcons);
                if det_active || hover == HitZone::QuickViewDetails { p.draw_rr(qd_r, 5.0, if det_active { rgba(1.0, 1.0, 1.0, 0.14) } else { hover_bg }, if det_active { border_hi } else { rgba(0.0, 0.0, 0.0, 0.0) }); }
                if lg_active || hover == HitZone::QuickViewLarge { p.draw_rr(ql_r, 5.0, if lg_active { rgba(1.0, 1.0, 1.0, 0.14) } else { hover_bg }, if lg_active { border_hi } else { rgba(0.0, 0.0, 0.0, 0.0) }); }
                p.text(IC_LIST, &fonts.icon_sm, qd_r, if det_active { text_hi } else { text_dim });
                p.text(IC_DESKTOP, &fonts.icon_sm, ql_r, if lg_active { text_hi } else { text_dim });

                // ۷. دراپ‌داون مسیرهای اخیر
                if let Some(dr) = addr_dd {
                    p.draw_rr(dr, 10.0, rgba(0.08, 0.085, 0.11, 0.96), border_hi);
                    for (i, rp) in recent_paths.iter().enumerate() { let y = dr.top + 4.0 + i as f32 * 32.0; let ir = D2D_RECT_F { left: dr.left + 6.0, top: y + 1.0, right: dr.right - 6.0, bottom: y + 31.0 }; if hover == HitZone::AddrRecent(i) { p.fill_rr(ir, 6.0, rgba(1.0, 1.0, 1.0, 0.12)); } p.text(rp, &fonts.body, D2D_RECT_F { left: ir.left + 10.0, top: ir.top, right: ir.right - 10.0, bottom: ir.bottom }, text_hi); }
                }

                // ۸. پنل Appearance
                if settings_open {
                    p.draw_rr(pr, 14.0, rgba(0.055, 0.06, 0.085, 0.94), border_hi);
                    p.fill_rect(pr.left + 14.0, pr.top + 0.8, pr.right - 14.0, pr.top + 1.6, rgba(1.0, 1.0, 1.0, 0.24));
                    p.text("Appearance", &fonts.title, D2D_RECT_F { left: pr.left + 16.0, top: pr.top + 10.0, right: pr.right - 16.0, bottom: pr.top + 38.0 }, text_hi);
                    for (i, t) in ALL_THEMES.iter().enumerate() {
                        let br = preset_rects[i]; let is_act = *t == theme;
                        let ta = if t.is_meglass() { rgba(1.0, 0.48, 0.18, 1.0) } else { rgba(0.32, 0.72, 1.0, 1.0) };
                        p.draw_rr(br, 7.0, if is_act { rgba(ta.r, ta.g, ta.b, 0.24) } else if hover == HitZone::ThemePreset(i) { hover_bg } else { rgba(1.0, 1.0, 1.0, 0.06) }, if is_act { ta } else { border });
                        p.text(t.name(), &fonts.small, D2D_RECT_F { left: br.left + 10.0, top: br.top, right: br.right - 6.0, bottom: br.bottom }, if is_act { text_hi } else { text_mid });
                    }
                    if theme.is_meglass() {
                        p.fill_rect(pr.left + 16.0, pr.top + 158.0, pr.right - 16.0, pr.top + 159.0, divider);
                        for (i, (label, val, val_txt)) in [("Frost", glass.frost, format!("{:.0}", glass.frost * 100.0)), ("Refraction", glass.refraction, format!("{:.0}", glass.refraction * 100.0)), ("Saturation", glass.saturation / 2.2, format!("{:.0}%", glass.saturation * 100.0)), ("Tint", glass.tint, format!("{:.0}", glass.tint * 100.0))].iter().enumerate() {
                            let ly = pr.top + 170.0 + i as f32 * 48.0;
                            p.text(label, &fonts.body, D2D_RECT_F { left: pr.left + 16.0, top: ly, right: pr.right - 72.0, bottom: ly + 20.0 }, text_mid);
                            p.text(val_txt, &fonts.small, D2D_RECT_F { left: pr.right - 70.0, top: ly, right: pr.right - 16.0, bottom: ly + 20.0 }, accent);
                            let srec = slider_rects[i]; p.fill_rr(srec, 3.5, rgba(1.0, 1.0, 1.0, 0.16));
                            let fw = (srec.right - srec.left) * val.clamp(0.0, 1.0);
                            p.fill_rr(D2D_RECT_F { left: srec.left, top: srec.top, right: srec.left + fw, bottom: srec.bottom }, 3.5, accent);
                            p.fill_rr(D2D_RECT_F { left: srec.left + fw - 6.5, top: srec.top - 3.5, right: srec.left + fw + 6.5, bottom: srec.bottom + 3.5 }, 6.5, rgba(1.0, 1.0, 1.0, 0.98));
                        }
                    }
                }

                // ۹. منوی راست‌کلیک + زیرمنو
                if let Some(cm) = ctx_menu {
                    let mr = D2D_RECT_F { left: cm.x, top: cm.y, right: cm.x + CTX_W, bottom: cm.y + ctx_menu_height(&cm.items) };
                    p.draw_rr(mr, 10.0, rgba(0.075, 0.08, 0.105, 0.97), border_hi);
                    p.fill_rect(mr.left + 10.0, mr.top + 0.8, mr.right - 10.0, mr.top + 1.6, rgba(1.0, 1.0, 1.0, 0.20));
                    draw_ctx_entries(&p, fonts, &cm.items, mr.left, mr.top, CTX_W, |i| hover == HitZone::CtxItem(i), accent, cm.open_sub);
                    if let Some((sr, sitems)) = AppState::submenu_rect(cm, w, h) {
                        p.draw_rr(sr, 10.0, rgba(0.075, 0.08, 0.105, 0.98), border_hi);
                        p.fill_rect(sr.left + 10.0, sr.top + 0.8, sr.right - 10.0, sr.top + 1.6, rgba(1.0, 1.0, 1.0, 0.20));
                        draw_ctx_entries(&p, fonts, sitems, sr.left, sr.top, SUB_W, |i| hover == HitZone::SubItem(i), accent, None);
                    }
                }
            };

            match &mut state.backend {
                RenderBackend::Classic(classic) => { if classic.render(hwnd, draw_all) { state.thumb_gpu_cache.clear(); } }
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
fn repaint(hwnd: HWND) { unsafe { let _ = InvalidateRect(Some(hwnd), None, false); } }

fn sync_search_results(is_done: bool) {
    let snapshot = SEARCH_BUF.lock().ok().and_then(|g| g.as_ref().map(|b| (b.generation, b.tab_idx, b.entries.clone(), b.done)));
    if let Some((generation, tab_idx, entries, buf_done)) = snapshot {
        if SEARCH_GEN.load(Ordering::Relaxed) == generation {
            APP.with(|cell| {
                if let Some(state) = cell.borrow_mut().as_mut() {
                    if let Some(tab) = state.tabs.get_mut(tab_idx) {
                        let prev_sel = tab.selected; tab.entries = entries; tab.filtered = (0..tab.entries.len()).collect();
                        tab.recursive_active = true; tab.searching = !(is_done || buf_done);
                        if prev_sel.is_none() && !tab.filtered.is_empty() { tab.selected = Some(0); }
                    }
                }
            });
        }
    }
}

fn run_ctx_action(hwnd: HWND, action: CtxAction, target_path: String, target_is_dir: bool) {
    let (mut file_to_open, mut explorer_target, mut clip_text, mut props_target, mut delete_target, mut term_target) = (None, None, None, None, None, None);
    APP.with(|cell| {
        if let Some(state) = cell.borrow_mut().as_mut() {
            match action {
                CtxAction::Open => { if target_is_dir { state.navigate_active(&target_path, true, 1.0); } else { file_to_open = Some(target_path); } }
                CtxAction::OpenNewTab => state.add_tab_at(&target_path),
                CtxAction::OpenTerminal => term_target = Some(target_path),
                CtxAction::OpenInExplorer => explorer_target = Some((target_path, target_is_dir)),
                CtxAction::Cut => state.file_clip = Some((vec![target_path], true)),
                CtxAction::Copy => state.file_clip = Some((vec![target_path], false)),
                CtxAction::CopyPath => clip_text = Some(target_path),
                CtxAction::Delete => delete_target = Some(target_path),
                CtxAction::Properties => props_target = Some(target_path),
                CtxAction::Paste => if let Some((srcs, is_cut)) = state.file_clip.clone() { let dest = state.tab().current_path.clone(); paste_files(&dest, &srcs, is_cut); if is_cut { state.file_clip = None; } let (sb, sa) = (state.sort_by, state.sort_asc); state.tab_mut().refresh(sb, sa); state.clamp_active_scroll(); },
                CtxAction::NewFolder => { let dir = state.tab().current_path.clone(); if let Some(new_name) = create_new_folder(&dir) { let (sb, sa) = (state.sort_by, state.sort_asc); state.tab_mut().refresh(sb, sa); let tab = state.tab_mut(); if let Some(pos) = tab.filtered.iter().position(|&ei| tab.entries[ei].name == new_name) { tab.selected = Some(pos); } } }
                CtxAction::NewTextFile => { let dir = state.tab().current_path.clone(); if let Some(new_name) = create_new_text_file(&dir) { let (sb, sa) = (state.sort_by, state.sort_asc); state.tab_mut().refresh(sb, sa); let tab = state.tab_mut(); if let Some(pos) = tab.filtered.iter().position(|&ei| tab.entries[ei].name == new_name) { tab.selected = Some(pos); } } }
                CtxAction::Refresh => { state.drives = load_drives(); state.thumb_raw_cache.clear(); state.thumb_gpu_cache.clear(); let (sb, sa) = (state.sort_by, state.sort_asc); state.tab_mut().refresh(sb, sa); state.clamp_active_scroll(); state.trigger_nav_anim(1.0); }
                CtxAction::SetView(vm) => state.set_view_mode(vm),
                CtxAction::SetSort(sb) => { state.sort_by = sb; let sa = state.sort_asc; state.tab_mut().apply_sort(sb, sa); }
                CtxAction::ToggleSortAsc => { state.sort_asc = !state.sort_asc; let (sb, sa) = (state.sort_by, state.sort_asc); state.tab_mut().apply_sort(sb, sa); }
            }
        }
    });
    if let Some(p) = file_to_open { open_with_windows(hwnd, &p); }
    if let Some(p) = term_target { open_in_terminal(&p); }
    if let Some((p, is_dir)) = explorer_target { show_in_windows_explorer(hwnd, &p, is_dir); }
    if let Some(txt) = clip_text { copy_to_clipboard(hwnd, &txt); }
    if let Some(p) = props_target { open_properties_dialog(hwnd, &p); }
    if let Some(p) = delete_target { send_to_recycle_bin(hwnd, &p); APP.with(|cell| { if let Some(s) = cell.borrow_mut().as_mut() { let (sb, sa) = (s.sort_by, s.sort_asc); s.tab_mut().refresh(sb, sa); s.clamp_active_scroll(); } }); }
    ensure_anim_timer(hwnd); repaint(hwnd);
}

fn trigger_auto_search(hwnd: HWND) {
    let job = APP.with(|cell| { if let Some(s) = cell.borrow_mut().as_mut() { let q = s.tab().search_query.trim().to_string(); if q.len() >= 2 { let (idx, root) = (s.active_tab, s.tab().current_path.clone()); let tab = s.tab_mut(); tab.searching = true; tab.recursive_active = true; tab.scroll = 0.0; return Some((idx, root, q)); } } None });
    if let Some((idx, root, q)) = job { spawn_parallel_search(hwnd, idx, root, q); repaint(hwnd); }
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
            unsafe {
                let _ = SetWindowPos(hwnd, None, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_FRAMECHANGED);
            }
            if is_mg { unsafe { let _ = SetTimer(Some(hwnd), TIMER_FRAME, 16, None); } } else { ensure_anim_timer(hwnd); }
            LRESULT(0)
        }
        // حذف کامل نوار عنوان آبی و دکمه‌های دوتایی DWM!
        WM_NCCALCSIZE => {
            if wparam.0 != 0 {
                unsafe {
                    if IsZoomed(hwnd).as_bool() {
                        let params = &mut *(lparam.0 as *mut NCCALCSIZE_PARAMS);
                        let pad = GetSystemMetrics(SM_CXFRAME) + GetSystemMetrics(SM_CXPADDEDBORDER);
                        params.rgrc[0].left += pad;
                        params.rgrc[0].top += pad;
                        params.rgrc[0].right -= pad;
                        params.rgrc[0].bottom -= pad;
                    }
                }
                return LRESULT(0);
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_NCPAINT => LRESULT(0),
        WM_NCACTIVATE => {
            if unsafe { !IsIconic(hwnd).as_bool() } {
                return LRESULT(1);
            }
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
                if top && left { return LRESULT(HTTOPLEFT as isize); }
                if top && right { return LRESULT(HTTOPRIGHT as isize); }
                if bottom && left { return LRESULT(HTBOTTOMLEFT as isize); }
                if bottom && right { return LRESULT(HTBOTTOMRIGHT as isize); }
                if left { return LRESULT(HTLEFT as isize); }
                if right { return LRESULT(HTRIGHT as isize); }
                if top { return LRESULT(HTTOP as isize); }
                if bottom { return LRESULT(HTBOTTOM as isize); }
            }

            if pt.y >= 0 && (pt.y as f32) < TAB_BAR_H {
                let strip_end = APP.with(|c| c.borrow().as_ref().map(|s| s.tab_strip_end_x()).unwrap_or(280.0));
                let ctrls_start = w as f32 - WIN_CTRLS_W;
                if (pt.x as f32) > strip_end && (pt.x as f32) < ctrls_start {
                    return LRESULT(HTCAPTION as isize);
                }
            }
            LRESULT(HTCLIENT as isize)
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
            } else if tid == TIMER_SEARCH { unsafe { let _ = KillTimer(Some(hwnd), TIMER_SEARCH); } trigger_auto_search(hwnd); }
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
                        state.width = width as f32; state.height = height as f32; state.clamp_active_scroll();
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
                    if let Some(i) = state.dragging_slider { state.update_slider(i, x); need = true; }
                    else {
                        let hit = state.hit_test(x, y);
                        if let Some(cm) = &mut state.ctx_menu {
                            if let HitZone::CtxItem(i) = hit {
                                if matches!(cm.items.get(i), Some(CtxEntry::Submenu { .. })) { if cm.open_sub != Some(i) { cm.open_sub = Some(i); need = true; } }
                                else if cm.open_sub.is_some() { cm.open_sub = None; need = true; }
                            }
                        }
                        if hit != state.hover { state.hover = hit; need = true; }
                    }
                }
            });
            if need { repaint(hwnd); }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let was_drag = APP.with(|cell| { if let Some(s) = cell.borrow_mut().as_mut() { if s.dragging_slider.take().is_some() { save_config(s.theme, s.view_mode, &s.tab().current_path, &s.glass); return true; } } false });
            if was_drag { unsafe { let _ = ReleaseCapture(); } }
            LRESULT(0)
        }
        WM_XBUTTONDOWN => {
            let btn = (wparam.0 >> 16) as u16;
            APP.with(|cell| {
                if let Some(state) = cell.borrow_mut().as_mut() {
                    state.ctx_menu = None; state.settings_open = false; let (sb, sa) = (state.sort_by, state.sort_asc);
                    if btn == XBUTTON1_VAL { if state.tab_mut().go_back(sb, sa) { state.trigger_nav_anim(-1.0); } }
                    else if btn == XBUTTON2_VAL { if state.tab_mut().go_forward(sb, sa) { state.trigger_nav_anim(1.0); } }
                }
            });
            ensure_anim_timer(hwnd); repaint(hwnd); LRESULT(1)
        }
        WM_XBUTTONUP => LRESULT(1),
        WM_RBUTTONDOWN => {
            let (x, y) = ((lparam.0 & 0xFFFF) as i16 as f32, ((lparam.0 >> 16) & 0xFFFF) as i16 as f32);
            APP.with(|cell| {
                if let Some(state) = cell.borrow_mut().as_mut() {
                    state.focus = FocusField::None;
                    match state.hit_test_base(x, y) {
                        HitZone::FileRow(i) => { state.tab_mut().selected = Some(i); if let Some(e) = state.tab().selected_entry() { let (p, d) = (e.full_path.clone(), e.is_dir); state.open_context_menu(x, y, p, d, false); } }
                        HitZone::ThisPcFolder(i) => { state.tab_mut().pc_selected = Some(PcSelection::Folder(i)); if let Some(f) = state.quick_folders.get(i) { let p = f.path.clone(); state.open_context_menu(x, y, p, true, false); } }
                        HitZone::ThisPcDrive(i) => { state.tab_mut().pc_selected = Some(PcSelection::Drive(i)); if let Some(d) = state.drives.get(i) { let p = d.path.clone(); state.open_context_menu(x, y, p, true, false); } }
                        _ => { let mc = state.main_card_rect(); if AppState::in_rect(mc, x, y) { let p = state.tab().current_path.clone(); state.open_context_menu(x, y, p, true, true); } else { state.ctx_menu = None; } }
                    }
                }
            });
            repaint(hwnd); LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let (x, y) = ((lparam.0 & 0xFFFF) as i16 as f32, ((lparam.0 >> 16) & 0xFFFF) as i16 as f32);
            let (mut new_chrome, mut do_relaunch, mut do_toggle_shot, mut capture_mouse) = (None, false, false, false);
            let mut win_action: Option<WinAction> = None;
            let mut pending_ctx: Option<(CtxAction, String, bool)> = None;

            APP.with(|cell| {
                if let Some(state) = cell.borrow_mut().as_mut() {
                    match state.hit_test(x, y) {
                        HitZone::WinMin => win_action = Some(WinAction::Minimize),
                        HitZone::WinMax => win_action = Some(WinAction::MaxToggle),
                        HitZone::WinClose => win_action = Some(WinAction::Close),
                        HitZone::CtxItem(i) => if let Some(cm) = &mut state.ctx_menu { match cm.items.get(i).cloned() { Some(CtxEntry::Item { action, enabled: true, .. }) => { let (tp, td) = (cm.target_path.clone(), cm.target_is_dir); state.ctx_menu = None; pending_ctx = Some((action, tp, td)); } Some(CtxEntry::Submenu { .. }) => cm.open_sub = Some(i), _ => {} } },
                        HitZone::SubItem(si) => if let Some(cm) = state.ctx_menu.take() { if let Some(oi) = cm.open_sub { if let Some(CtxEntry::Submenu { items, .. }) = cm.items.get(oi) { if let Some(CtxEntry::Item { action, enabled: true, .. }) = items.get(si) { pending_ctx = Some((*action, cm.target_path, cm.target_is_dir)); } } } },
                        HitZone::BtnShot => do_toggle_shot = true,
                        HitZone::QuickViewDetails => state.set_view_mode(ViewMode::Details),
                        HitZone::QuickViewLarge => state.set_view_mode(ViewMode::LargeIcons),
                        HitZone::ThemeBtn | HitZone::SidebarSettings => { state.ctx_menu = None; state.settings_open = !state.settings_open; state.focus = FocusField::None; }
                        HitZone::ThemePreset(i) => {
                            let chosen = ALL_THEMES[i]; let switching_engine = chosen.is_meglass() != state.theme.is_meglass();
                            state.theme = chosen; save_config(chosen, state.view_mode, &state.tab().current_path, &state.glass);
                            if switching_engine { do_relaunch = true; } else { new_chrome = Some((chosen, state.shot_mode)); }
                        }
                        HitZone::PanelSlider(i) => { state.dragging_slider = Some(i); state.update_slider(i, x); capture_mouse = true; }
                        HitZone::AddrRecent(i) => if let Some(p) = state.recent_paths.get(i).cloned() { state.navigate_active(&p, true, 1.0); state.focus = FocusField::None; },
                        HitZone::AddrClear => { state.addr_input.clear(); state.addr_replace_all = false; state.focus = FocusField::Address; }
                        other => {
                            state.ctx_menu = None;
                            if state.settings_open && !AppState::in_rect(state.panel_rect(), x, y) { state.settings_open = false; }
                            match other {
                                HitZone::Tab(i) => state.switch_tab(i),
                                HitZone::TabClose(i) => state.close_tab(i),
                                HitZone::TabAdd => state.add_tab_at(THIS_PC_PATH),
                                HitZone::BtnBack => { state.focus = FocusField::None; let (sb, sa) = (state.sort_by, state.sort_asc); if state.tab_mut().go_back(sb, sa) { state.trigger_nav_anim(-1.0); } }
                                HitZone::BtnForward => { state.focus = FocusField::None; let (sb, sa) = (state.sort_by, state.sort_asc); if state.tab_mut().go_forward(sb, sa) { state.trigger_nav_anim(1.0); } }
                                HitZone::BtnUp => { state.focus = FocusField::None; let (sb, sa) = (state.sort_by, state.sort_asc); if state.tab_mut().go_up(sb, sa) { state.trigger_nav_anim(-1.0); } }
                                HitZone::BtnRefresh => { state.drives = load_drives(); state.thumb_raw_cache.clear(); state.thumb_gpu_cache.clear(); let (sb, sa) = (state.sort_by, state.sort_asc); state.tab_mut().refresh(sb, sa); state.clamp_active_scroll(); state.trigger_nav_anim(1.0); }
                                HitZone::Breadcrumb(i) => { let crumbs = state.build_breadcrumbs(); if let Some(c) = crumbs.get(i) { let target = c.path.clone(); state.focus = FocusField::None; state.navigate_active(&target, true, -1.0); } }
                                HitZone::AddressBarEmpty => if state.focus != FocusField::Address { state.addr_input = if state.tab().is_this_pc() { String::new() } else { state.tab().current_path.clone() }; state.addr_replace_all = true; state.focus = FocusField::Address; },
                                HitZone::SearchBox => state.focus = FocusField::Search,
                                HitZone::SearchClear => {
                                    SEARCH_GEN.fetch_add(1, Ordering::Relaxed); unsafe { let _ = KillTimer(Some(hwnd), TIMER_SEARCH); }
                                    let p = state.tab().current_path.clone(); let (sb, sa) = (state.sort_by, state.sort_asc);
                                    let tab = state.tab_mut(); tab.search_query.clear(); tab.entries = if p == THIS_PC_PATH { Vec::new() } else { let mut e = read_entries_fast(&p); sort_entries(&mut e, sb, sa); e };
                                    tab.rebuild_local_filter(); state.focus = FocusField::Search;
                                }
                                HitZone::SidebarItem(i) => if let Some(item) = state.sidebar.get(i) { let p = item.path.clone(); state.focus = FocusField::None; state.navigate_active(&p, true, 1.0); },
                                HitZone::ThisPcFolder(i) => { state.focus = FocusField::None; state.tab_mut().pc_selected = Some(PcSelection::Folder(i)); }
                                HitZone::ThisPcDrive(i) => { state.focus = FocusField::None; state.tab_mut().pc_selected = Some(PcSelection::Drive(i)); }
                                HitZone::FileRow(i) => { state.focus = FocusField::None; state.tab_mut().selected = Some(i); }
                                HitZone::None => { state.focus = FocusField::None; state.tab_mut().pc_selected = None; }
                                _ => {}
                            }
                        }
                    }
                }
            });

            // اجرای اکشن‌های پنجره کاملاً بیرون از borrow_mut()! (صفر کرش RefCell!)
            if let Some(act) = win_action {
                unsafe {
                    match act {
                        WinAction::Minimize => { let _ = ShowWindow(hwnd, SW_MINIMIZE); }
                        WinAction::MaxToggle => {
                            if IsZoomed(hwnd).as_bool() { let _ = ShowWindow(hwnd, SW_RESTORE); } else { let _ = ShowWindow(hwnd, SW_MAXIMIZE); }
                        }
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
            ensure_anim_timer(hwnd); repaint(hwnd); LRESULT(0)
        }
        WM_LBUTTONDBLCLK => {
            let (x, y) = ((lparam.0 & 0xFFFF) as i16 as f32, ((lparam.0 >> 16) & 0xFFFF) as i16 as f32);
            let mut file_to_open = None;
            APP.with(|cell| {
                if let Some(state) = cell.borrow_mut().as_mut() {
                    if !state.settings_open && state.ctx_menu.is_none() {
                        match state.hit_test_base(x, y) {
                            HitZone::ThisPcFolder(i) => if let Some(f) = state.quick_folders.get(i) { let p = f.path.clone(); state.navigate_active(&p, true, 1.0); },
                            HitZone::ThisPcDrive(i) => if let Some(d) = state.drives.get(i) { let p = d.path.clone(); state.navigate_active(&p, true, 1.0); },
                            HitZone::FileRow(i) => { state.tab_mut().selected = Some(i); if let Some(entry) = state.tab().selected_entry() { let target = entry.full_path.clone(); if entry.is_dir { state.navigate_active(&target, true, 1.0); } else { file_to_open = Some(target); } } }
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
            APP.with(|cell| { if let Some(state) = cell.borrow_mut().as_mut() { if !state.settings_open && state.ctx_menu.is_none() { let step = match state.view_mode { ViewMode::List => 112.0, ViewMode::ExtraLargeIcons | ViewMode::LargeIcons => 90.0, _ => 72.0 }; state.tab_mut().scroll -= (delta / 120.0) * step; state.clamp_active_scroll(); } } });
            repaint(hwnd); LRESULT(0)
        }
        WM_CHAR => {
            if let Some(ch) = char::from_u32(wparam.0 as u32) {
                if !ch.is_control() {
                    let mut should_search = false;
                    APP.with(|cell| {
                        if let Some(state) = cell.borrow_mut().as_mut() {
                            match state.focus {
                                FocusField::Address => { if state.addr_replace_all { state.addr_input.clear(); state.addr_replace_all = false; } state.addr_input.push(ch); }
                                FocusField::Search => {
                                    let (sb, sa) = (state.sort_by, state.sort_asc); let tab = state.tab_mut(); tab.search_query.push(ch);
                                    if !tab.is_this_pc() { if tab.recursive_active { let p = tab.current_path.clone(); let mut e = read_entries_fast(&p); sort_entries(&mut e, sb, sa); tab.entries = e; } tab.rebuild_local_filter(); }
                                    should_search = true;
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
        WM_KEYDOWN => {
            let vk = VIRTUAL_KEY(wparam.0 as u16);
            if vk == VK_F12 { toggle_shot_mode(hwnd); return LRESULT(0); }
            let (ctrl, shift) = unsafe { (GetKeyState(VK_CONTROL.0 as i32) < 0, GetKeyState(VK_SHIFT.0 as i32) < 0) };
            let (mut pending_ctx, mut reschedule_search, mut instant_search) = (None, false, false);
            APP.with(|cell| {
                if let Some(state) = cell.borrow_mut().as_mut() {
                    match state.focus {
                        FocusField::Address => match vk {
                            VK_RETURN => { let target = state.addr_input.clone(); if state.navigate_active(&target, true, 1.0) { state.focus = FocusField::None; } }
                            VK_ESCAPE => state.focus = FocusField::None,
                            VK_BACK => { if state.addr_replace_all { state.addr_input.clear(); state.addr_replace_all = false; } else { state.addr_input.pop(); } }
                            _ => {}
                        },
                        FocusField::Search => match vk {
                            VK_RETURN => instant_search = true,
                            VK_ESCAPE => { SEARCH_GEN.fetch_add(1, Ordering::Relaxed); unsafe { let _ = KillTimer(Some(hwnd), TIMER_SEARCH); } let p = state.tab().current_path.clone(); let (sb, sa) = (state.sort_by, state.sort_asc); let tab = state.tab_mut(); tab.search_query.clear(); tab.entries = if p == THIS_PC_PATH { Vec::new() } else { let mut e = read_entries_fast(&p); sort_entries(&mut e, sb, sa); e }; tab.rebuild_local_filter(); state.focus = FocusField::None; }
                            VK_BACK => { SEARCH_GEN.fetch_add(1, Ordering::Relaxed); let (sb, sa) = (state.sort_by, state.sort_asc); let tab = state.tab_mut(); tab.search_query.pop(); if !tab.is_this_pc() { if tab.recursive_active { let p = tab.current_path.clone(); let mut e = read_entries_fast(&p); sort_entries(&mut e, sb, sa); tab.entries = e; } tab.rebuild_local_filter(); } else if tab.search_query.is_empty() { tab.entries.clear(); tab.rebuild_local_filter(); } if tab.search_query.trim().len() >= 2 { reschedule_search = true; } }
                            _ => {}
                        },
                        FocusField::None => {
                            if ctrl && shift && (0x31..=0x38).contains(&vk.0) { state.set_view_mode(ViewMode::from_idx((vk.0 - 0x31) as usize)); }
                            else if ctrl { match vk.0 { 0x43 => if let Some(e) = state.tab().selected_entry() { pending_ctx = Some((CtxAction::Copy, e.full_path.clone(), e.is_dir)); }, 0x58 => if let Some(e) = state.tab().selected_entry() { pending_ctx = Some((CtxAction::Cut, e.full_path.clone(), e.is_dir)); }, 0x56 => pending_ctx = Some((CtxAction::Paste, state.tab().current_path.clone(), true)), _ => {} } }
                            else {
                                let (lay, count) = (state.view_layout(), state.tab().filtered.len());
                                match vk {
                                    VK_ESCAPE => { state.settings_open = false; state.ctx_menu = None; }
                                    VK_DELETE => if let Some(e) = state.tab().selected_entry() { pending_ctx = Some((CtxAction::Delete, e.full_path.clone(), e.is_dir)); },
                                    VK_RIGHT if count > 0 => { let step = if lay.col_major { lay.rows } else { 1 }; let next = state.tab().selected.map(|i| (i + step).min(count - 1)).unwrap_or(0); state.tab_mut().selected = Some(next); }
                                    VK_LEFT if count > 0 => { let step = if lay.col_major { lay.rows } else { 1 }; let prev = state.tab().selected.map(|i| i.saturating_sub(step)).unwrap_or(0); state.tab_mut().selected = Some(prev); }
                                    VK_DOWN if count > 0 => { let step = if lay.col_major { 1 } else { lay.cols }; let next = state.tab().selected.map(|i| (i + step).min(count - 1)).unwrap_or(0); state.tab_mut().selected = Some(next); }
                                    VK_UP if count > 0 => { let step = if lay.col_major { 1 } else { lay.cols }; let prev = state.tab().selected.map(|i| i.saturating_sub(step)).unwrap_or(0); state.tab_mut().selected = Some(prev); }
                                    VK_RETURN => {
                                        if state.tab().is_this_pc() && !state.tab().recursive_active { match state.tab().pc_selected { Some(PcSelection::Folder(i)) => if let Some(f) = state.quick_folders.get(i) { let p = f.path.clone(); state.navigate_active(&p, true, 1.0); }, Some(PcSelection::Drive(i)) => if let Some(d) = state.drives.get(i) { let p = d.path.clone(); state.navigate_active(&p, true, 1.0); }, None => {} } }
                                        else if let Some(entry) = state.tab().selected_entry() { pending_ctx = Some((CtxAction::Open, entry.full_path.clone(), entry.is_dir)); }
                                    }
                                    VK_BACK => { let (sb, sa) = (state.sort_by, state.sort_asc); if state.tab_mut().go_up(sb, sa) { state.trigger_nav_anim(-1.0); } }
                                    VK_F5 => pending_ctx = Some((CtxAction::Refresh, state.tab().current_path.clone(), true)),
                                    _ => {}
                                }
                            }
                        }
                    }
                }
            });
            if let Some((action, tp, td)) = pending_ctx { run_ctx_action(hwnd, action, tp, td); return LRESULT(0); }
            if instant_search { unsafe { let _ = KillTimer(Some(hwnd), TIMER_SEARCH); } trigger_auto_search(hwnd); } else if reschedule_search { schedule_live_search(hwnd); }
            ensure_anim_timer(hwnd); repaint(hwnd); LRESULT(0)
        }
        WM_PAINT => { let mut ps = PAINTSTRUCT::default(); unsafe { let _ = BeginPaint(hwnd, &mut ps); } render_frame(hwnd); unsafe { let _ = EndPaint(hwnd, &ps); } LRESULT(0) }
        WM_DESTROY => unsafe {
            let _ = KillTimer(Some(hwnd), TIMER_FRAME); let _ = KillTimer(Some(hwnd), TIMER_ANIM); let _ = KillTimer(Some(hwnd), TIMER_SEARCH);
            APP.with(|cell| { if let Some(s) = cell.borrow().as_ref() { save_config(s.theme, s.view_mode, &s.tab().current_path, &s.glass); } *cell.borrow_mut() = None; });
            PostQuitMessage(0); LRESULT(0)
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
        let wc = WNDCLASSW { style: CS_DBLCLKS, lpfnWndProc: Some(wnd_proc), hInstance: hinstance.into(), lpszClassName: class_name, hCursor: LoadCursorW(None, IDC_ARROW)?, hbrBackground: HBRUSH(GetStockObject(BLACK_BRUSH).0), ..Default::default() };
        RegisterClassW(&wc);
        let hwnd = CreateWindowExW(ex_style, class_name, w!("Explorust"), WS_OVERLAPPEDWINDOW, CW_USEDEFAULT, CW_USEDEFAULT, 1240, 750, None, None, Some(hinstance.into()), None)?;
        let _ = ShowWindow(hwnd, SW_SHOW);
        repaint(hwnd);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).into() { let _ = TranslateMessage(&msg); DispatchMessageW(&msg); }
    }
    Ok(())
}