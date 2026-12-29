#![windows_subsystem = "windows"]

mod meglass;
mod thumbs;

use meglass::{MeGlassEngine, MeGlassParams};
use thumbs::{ThumbKey, WM_THUMB_READY};

use std::{
    cell::RefCell,
    collections::{HashMap, VecDeque},
    env,
    f32::consts::{FRAC_PI_2, TAU},
    fs,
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
            Registry::{
                RegCloseKey, RegEnumKeyExW, RegOpenKeyExW, RegQueryValueExW, HKEY,
                HKEY_CLASSES_ROOT, KEY_READ, REG_BINARY, REG_EXPAND_SZ, REG_SZ, REG_VALUE_TYPE,
            },
        },
        UI::{
            Controls::MARGINS,
            Input::KeyboardAndMouse::{
                GetKeyState, ReleaseCapture, SetCapture, VIRTUAL_KEY, VK_BACK, VK_CONTROL,
                VK_DELETE, VK_DOWN, VK_ESCAPE, VK_F12, VK_F5, VK_LEFT, VK_RETURN, VK_RIGHT,
                VK_SHIFT, VK_UP,
            },
            Shell::{SHFileOperationW, ShellExecuteW, FOF_ALLOWUNDO, FO_DELETE, SHFILEOPSTRUCTW},
            WindowsAndMessaging::*,
        },
    },
};

// ===== ثابت‌ها =====
const THIS_PC_PATH: &str = "This PC";
const WM_SEARCH_UPDATE: u32 = 0x8000 + 1;
const WM_SEARCH_DONE: u32 = 0x8000 + 2;
const WM_PROPS_READY: u32 = 0x8000 + 4;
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
const WIN_CTRLS_W: f32 = WIN_BTN_W * 3.0;
const SIDEBAR_W: f32 = 216.0;
const CMD_BAR_H: f32 = 42.0;
const HEADER_H: f32 = 32.0;
const STATUS_H: f32 = 30.0;
const THEME_BTN_W: f32 = 164.0;
const SHOT_BTN_W: f32 = 34.0;
const PANEL_W: f32 = 292.0;
const CTX_W: f32 = 248.0;
const SUB_W: f32 = 296.0;
const CTX_ITEM_H: f32 = 30.0;
const CTX_SEP_H: f32 = 9.0;

const PROPS_W: f32 = 408.0;
const PROPS_H: f32 = 524.0;
const PROPS_TITLE_H: f32 = 36.0;
const PROPS_TABS_H: f32 = 32.0;

const NAV_ANIM_SECS: f32 = 0.24;
const TAB_ANIM_SECS: f32 = 0.22;
const CTX_PANEL_SECS: f32 = 0.24;
const CTX_ITEM_SECS: f32 = 0.25;
const CTX_STAGGER: f32 = 0.014;
const CTX_CLOSE_SECS: f32 = 0.14;
const PROPS_ANIM_SECS: f32 = 0.24;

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

fn ease_out_back_amt(t: f32, c1: f32) -> f32 {
    let c3 = c1 + 1.0;
    let u = t.clamp(0.0, 1.0) - 1.0;
    1.0 + c3 * u * u * u + c1 * u * u
}
fn ease_out_back(t: f32) -> f32 {
    ease_out_back_amt(t, 1.45)
}
fn ease_out_cubic(t: f32) -> f32 {
    let u = 1.0 - t.clamp(0.0, 1.0);
    1.0 - u * u * u
}

#[derive(Clone, Copy, PartialEq)]
enum ThemeMode { ObsidianGlass, LiquidGlass, FrostedDark, SolidDark, MeGlass }

const ALL_THEMES: [ThemeMode; 5] = [
    ThemeMode::ObsidianGlass, ThemeMode::LiquidGlass, ThemeMode::FrostedDark, ThemeMode::SolidDark, ThemeMode::MeGlass,
];

impl ThemeMode {
    fn name(self) -> &'static str {
        match self { ThemeMode::ObsidianGlass => "Obsidian Glass", ThemeMode::LiquidGlass => "Liquid Glass", ThemeMode::FrostedDark => "Frosted Dark", ThemeMode::SolidDark => "Solid Dark", ThemeMode::MeGlass => "MeGlass" }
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

#[derive(Clone, Copy, PartialEq)] enum SortBy { Name, Date, Type, Size }
#[derive(Clone, Copy)] enum WinAction { Minimize, MaxToggle, Close }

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
                    if nums.len() == 4 { cfg.meglass.frost = nums[0].clamp(0.0, 1.0); cfg.meglass.refraction = nums[1].clamp(0.0, 1.0); cfg.meglass.saturation = nums[2].clamp(0.0, 2.5); cfg.meglass.tint = nums[3].clamp(0.0, 1.0); }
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
    fn new(ctx: &'a ID2D1RenderTarget) -> Option<Self> { Some(Self { ctx, brush: unsafe { ctx.CreateSolidColorBrush(&rgba(1.0, 1.0, 1.0, 1.0), None).ok()? } }) }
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
    /// آیکون واقعی شل برای یک آیتم منوی New (از کش thumbs)؛ اگر آماده نبود false
    #[allow(clippy::too_many_arguments)]
    fn new_item_shell_icon(&self, hwnd: HWND, raw_cache: &HashMap<ThumbKey, Option<thumbs::RawThumb>>, gpu_cache: &mut HashMap<ThumbKey, Option<ID2D1Bitmap>>, x: f32, y: f32, size: f32, ext: &str, icon_path: &str, a: f32) -> bool {
        let _ = icon_path;
        let key = ThumbKey { path: format!("__newicon__{ext}"), size: 32, icon_only: true };
        if let Some(bmp) = get_or_upload_bmp(hwnd, self.ctx, raw_cache, gpu_cache, &key, false) {
            let slot = D2D_RECT_F { left: x, top: y, right: x + size, bottom: y + size };
            self.draw_bitmap_contain(&bmp, slot, a);
            return true;
        }
        false
    }
    fn draw_bitmap_contain(&self, bmp: &ID2D1Bitmap, slot: D2D_RECT_F, alpha: f32) {
        let sz = unsafe { bmp.GetSize() }; if sz.width <= 0.0 || sz.height <= 0.0 { return; }
        let (sw, sh) = ((slot.right - slot.left).max(1.0), (slot.bottom - slot.top).max(1.0));
        let scale = (sw / sz.width).min(sh / sz.height);
        let (dw, dh) = (sz.width * scale, sz.height * scale);
        let (dl, dt) = (slot.left + (sw - dw) * 0.5, slot.top + (sh - dh) * 0.5);
        unsafe { self.ctx.DrawBitmap(bmp, Some(&D2D_RECT_F { left: dl, top: dt, right: dl + dw, bottom: dt + dh }), alpha, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None); }
    }
    fn folder_icon(&self, x: f32, y: f32, size: f32, a: f32) {
        let (s, top) = (size / 18.0, y + size * 0.10);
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
    /// آیکون رنگی داخلی (fallback وقتی آیکون واقعی شل هنوز نرسیده)
    fn new_item_icon(&self, fonts: &UiFonts, x: f32, y: f32, size: f32, ext: &str, a: f32) {
        let le = ext.to_ascii_lowercase();
        let rect = D2D_RECT_F { left: x + 1.0, top: y + 1.0, right: x + size - 1.0, bottom: y + size - 1.0 };
        match le.as_str() {
            ".lnk" => {
                self.draw_rr(rect, 3.0, with_alpha(rgba(0.95, 0.97, 1.0, 0.94), a), with_alpha(rgba(0.18, 0.54, 0.94, 0.9), a));
                self.text("\u{E72A}", &fonts.icon_win, rect, with_alpha(rgba(0.08, 0.45, 0.90, 1.0), a));
            }
            ".docx" | ".doc" => {
                self.fill_rr(rect, 3.0, with_alpha(rgba(0.16, 0.44, 0.82, 1.0), a));
                self.text("W", &fonts.center_small, rect, with_alpha(rgba(1.0, 1.0, 1.0, 1.0), a));
            }
            ".xlsx" | ".xls" => {
                self.fill_rr(rect, 3.0, with_alpha(rgba(0.13, 0.56, 0.31, 1.0), a));
                self.text("X", &fonts.center_small, rect, with_alpha(rgba(1.0, 1.0, 1.0, 1.0), a));
            }
            ".pptx" | ".ppt" => {
                self.fill_rr(rect, 3.0, with_alpha(rgba(0.84, 0.33, 0.16, 1.0), a));
                self.text("P", &fonts.center_small, rect, with_alpha(rgba(1.0, 1.0, 1.0, 1.0), a));
            }
            ".accdb" | ".mdb" => {
                self.fill_rr(rect, 3.0, with_alpha(rgba(0.64, 0.22, 0.26, 1.0), a));
                self.text("A", &fonts.center_small, rect, with_alpha(rgba(1.0, 1.0, 1.0, 1.0), a));
            }
            ".pub" => {
                self.fill_rr(rect, 3.0, with_alpha(rgba(0.05, 0.52, 0.49, 1.0), a));
                self.text("Pu", &fonts.center_small, rect, with_alpha(rgba(1.0, 1.0, 1.0, 1.0), a));
            }
            ".rar" | ".zip" | ".7z" => {
                let h3 = (size - 4.0) / 3.0;
                self.fill_rect(x + 2.0, y + 2.0, x + size - 2.0, y + 2.0 + h3, with_alpha(rgba(0.76, 0.16, 0.38, 1.0), a));
                self.fill_rect(x + 2.0, y + 2.0 + h3, x + size - 2.0, y + 2.0 + h3 * 2.0, with_alpha(rgba(0.18, 0.36, 0.80, 1.0), a));
                self.fill_rect(x + 2.0, y + 2.0 + h3 * 2.0, x + size - 2.0, y + size - 2.0, with_alpha(rgba(0.18, 0.64, 0.36, 1.0), a));
                self.fill_rect(x + size * 0.42, y + 1.5, x + size * 0.58, y + size - 1.5, with_alpha(rgba(0.95, 0.82, 0.32, 0.95), a));
            }
            ".bmp" | ".png" | ".jpg" | ".jpeg" => {
                self.draw_rr(rect, 3.0, with_alpha(rgba(0.92, 0.96, 1.0, 0.92), a), with_alpha(rgba(0.30, 0.58, 0.92, 0.8), a));
                self.fill_rect(x + 3.5, y + size * 0.55, x + size - 3.5, y + size - 3.5, with_alpha(rgba(0.14, 0.52, 0.88, 1.0), a));
            }
            ".txt" | ".md" | ".rtf" => {
                self.draw_rr(rect, 2.5, with_alpha(rgba(0.92, 0.94, 0.97, 0.90), a), with_alpha(rgba(0.60, 0.66, 0.75, 0.80), a));
                self.fill_rect(x + 4.0, y + 5.5, x + size - 4.0, y + 7.0, with_alpha(rgba(0.35, 0.40, 0.48, 0.85), a));
                self.fill_rect(x + 4.0, y + 9.0, x + size - 4.0, y + 10.5, with_alpha(rgba(0.35, 0.40, 0.48, 0.85), a));
                self.fill_rect(x + 4.0, y + 12.5, x + size - 6.5, y + 14.0, with_alpha(rgba(0.35, 0.40, 0.48, 0.70), a));
            }
            _ => self.file_icon(x, y, size, ext.trim_start_matches('.').to_uppercase().as_str(), a),
        }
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
#[derive(Clone, Copy, PartialEq)] enum CtxAction { Open, OpenNewTab, OpenTerminal, Cut, Copy, Paste, CopyPath, Delete, Rename, NewFolder, NewShortcut, NewShellItem(usize), Refresh, Properties, SetView(ViewMode), SetSort(SortBy), ToggleSortAsc }
#[derive(Clone)] enum CtxEntry { Sep, Item { label: String, icon: &'static str, hint: &'static str, action: CtxAction, dot: bool, enabled: bool, file_ext: Option<String> }, Submenu { label: &'static str, icon: &'static str, items: Vec<CtxEntry> } }

struct ContextMenu {
    x: f32, y: f32, target_path: String, target_is_dir: bool,
    items: Vec<CtxEntry>, open_sub: Option<usize>,
    open_time: Instant, sub_open_time: Instant,
}
impl ContextMenu {
    fn open_duration(count: usize) -> f32 {
        (CTX_ITEM_SECS + count as f32 * CTX_STAGGER + 0.02).max(CTX_PANEL_SECS)
    }
}
struct ClosingMenu { x: f32, y: f32, items: Vec<CtxEntry>, start: Instant }

/// حالت تغییر نام درجا (F2 / منوی راست‌کلیک / دو کلیک آرام روی اسم)
#[derive(Clone)]
struct RenameState {
    fidx: usize,
    path: String,
    is_dir: bool,
    input: String,
    /// انتخاب کل متن (اولین کاراکتر تایپ‌شده جایگزین کل اسم می‌شود)
    replace_all: bool,
}

// ===== پنجره‌ی Properties شبیه ویندوز =====
#[derive(Clone, Copy, PartialEq)]
enum PropsTab { General, Tools, Details }

struct PropsLayout {
    win: D2D_RECT_F,
    title: D2D_RECT_F,
    close: D2D_RECT_F,
    tabs: Vec<(PropsTab, &'static str, D2D_RECT_F)>,
    body: D2D_RECT_F,
    name_box: D2D_RECT_F,
    change_open_with: D2D_RECT_F,
    ro: D2D_RECT_F,
    hid: D2D_RECT_F,
    arc: D2D_RECT_F,
    cleanup_btn: D2D_RECT_F,
    check_btn: D2D_RECT_F,
    optimize_btn: D2D_RECT_F,
    ok: D2D_RECT_F,
    cancel: D2D_RECT_F,
    apply: D2D_RECT_F,
}

impl PropsLayout {
    fn compute(win: D2D_RECT_F, is_dir: bool, is_drive: bool) -> Self {
        let title = D2D_RECT_F { left: win.left, top: win.top, right: win.right - 40.0, bottom: win.top + PROPS_TITLE_H };
        let close = D2D_RECT_F { left: win.right - 38.0, top: win.top + 5.0, right: win.right - 8.0, bottom: win.top + PROPS_TITLE_H - 4.0 };
        let body = D2D_RECT_F { left: win.left + 12.0, top: win.top + PROPS_TITLE_H + PROPS_TABS_H, right: win.right - 12.0, bottom: win.bottom - 52.0 };
        let tab_top = body.top - PROPS_TABS_H + 4.0;
        let defs: &[(PropsTab, &str, f32)] = if is_drive {
            &[(PropsTab::General, "General", 74.0), (PropsTab::Tools, "Tools", 66.0), (PropsTab::Details, "Details", 72.0)]
        } else {
            &[(PropsTab::General, "General", 74.0), (PropsTab::Details, "Details", 72.0)]
        };
        let mut tx = body.left + 2.0;
        let mut tabs = Vec::with_capacity(defs.len());
        for &(id, lbl, tw) in defs {
            tabs.push((id, lbl, D2D_RECT_F { left: tx, top: tab_top, right: tx + tw, bottom: body.top + 1.0 }));
            tx += tw + 4.0;
        }
        let (bx, by, bw) = (body.left, body.top, body.right - body.left);
        let name_box = D2D_RECT_F { left: bx + 64.0, top: by + 20.0, right: bx + bw - 14.0, bottom: by + 48.0 };
        let change_open_with = D2D_RECT_F { left: bx + bw - 92.0, top: by + 98.0, right: bx + bw - 14.0, bottom: by + 124.0 };
        let attr_y = if is_dir { by + 318.0 } else { by + 334.0 };
        let ro = D2D_RECT_F { left: bx + 108.0, top: attr_y, right: bx + 202.0, bottom: attr_y + 24.0 };
        let hid = D2D_RECT_F { left: bx + 208.0, top: attr_y, right: bx + 286.0, bottom: attr_y + 24.0 };
        let arc = D2D_RECT_F { left: bx + 290.0, top: attr_y, right: bx + 372.0, bottom: attr_y + 24.0 };
        let cleanup_btn = D2D_RECT_F { left: bx + bw - 120.0, top: by + 362.0, right: bx + bw - 14.0, bottom: by + 390.0 };
        let check_btn = D2D_RECT_F { left: bx + bw - 108.0, top: by + 100.0, right: bx + bw - 26.0, bottom: by + 128.0 };
        let optimize_btn = D2D_RECT_F { left: bx + bw - 108.0, top: by + 240.0, right: bx + bw - 26.0, bottom: by + 268.0 };
        let (btn_y, btn_h, btn_w) = (win.bottom - 40.0, 28.0, 80.0);
        let apply = D2D_RECT_F { left: win.right - 12.0 - btn_w, top: btn_y, right: win.right - 12.0, bottom: btn_y + btn_h };
        let cancel = D2D_RECT_F { left: apply.left - 8.0 - btn_w, top: btn_y, right: apply.left - 8.0, bottom: btn_y + btn_h };
        let ok = D2D_RECT_F { left: cancel.left - 8.0 - btn_w, top: btn_y, right: cancel.left - 8.0, bottom: btn_y + btn_h };
        Self { win, title, close, tabs, body, name_box, change_open_with, ro, hid, arc, cleanup_btn, check_btn, optimize_btn, ok, cancel, apply }
    }
}

struct PropsDialog {
    path: String,
    orig_name: String,
    name: String,
    name_input: String,
    editing_name: bool,
    name_replace_all: bool,
    location: String,
    kind: String,
    ext: String,
    is_dir: bool,
    is_drive: bool,
    drive_letter: String,
    drive_type: String,
    file_system: String,
    volume_serial: String,
    max_comp_len: u32,
    cluster_size: u64,
    bytes_per_sector: u32,
    sectors_per_cluster: u32,
    drive_total: u64,
    drive_free: u64,
    size_bytes: u64,
    size_on_disk: u64,
    files_count: u64,
    folders_count: u64,
    calculating: bool,
    created: String,
    modified: String,
    accessed: String,
    orig_attrs: u32,
    pending_attrs: u32,
    tab: PropsTab,
    pos: Option<(f32, f32)>,
    donut_raw: Option<Vec<u8>>,
    donut_gpu: Option<ID2D1Bitmap>,
    open_time: Instant,
}
impl PropsDialog {
    fn is_dirty(&self) -> bool {
        let attr_changed = !self.is_drive && self.pending_attrs != self.orig_attrs;
        let trimmed = self.name_input.trim();
        let name_changed = !self.is_drive && !trimmed.is_empty() && trimmed != self.orig_name;
        attr_changed || name_changed
    }
}

struct PropsCalcResult { generation: u64, size: u64, size_on_disk: u64, files: u64, folders: u64 }
static PROPS_GEN: AtomicU64 = AtomicU64::new(1);
static PROPS_OUT: Mutex<Option<PropsCalcResult>> = Mutex::new(None);

#[derive(Clone, Copy, PartialEq)]
enum HitZone {
    None,
    /// فضای خالی داخل لیست فایل‌ها (برای لغو انتخاب)
    ListEmpty,
    WinMin, WinMax, WinClose,
    Tab(usize), TabClose(usize), TabAdd,
    BtnBack, BtnForward, BtnUp, BtnRefresh,
    Breadcrumb(usize), AddressBarEmpty, AddrClear, AddrRecent(usize),
    SearchBox, SearchClear,
    BtnShot, ThemeBtn, ThemePreset(usize), PanelSlider(usize),
    QuickViewDetails, QuickViewLarge,
    CtxItem(usize), SubItem(usize),
    PropsClose, PropsTab(usize), PropsNameBox, PropsChangeOpenWith,
    PropsToggleRO, PropsToggleHidden, PropsToggleArchive,
    PropsDiskCleanup, PropsCheckDrive, PropsOptimizeDrive,
    PropsOk, PropsCancel, PropsApply,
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
            ViewMode::LargeIcons      => (124.0, 148.0, 4.0, 8.0, 10.0, 10.0, false),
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

struct UiFonts { dwrite: IDWriteFactory, body: IDWriteTextFormat, small: IDWriteTextFormat, semi: IDWriteTextFormat, title: IDWriteTextFormat, wrap_center: IDWriteTextFormat, center_small: IDWriteTextFormat, center_semi: IDWriteTextFormat, icon_win: IDWriteTextFormat, icon_sm: IDWriteTextFormat, icon_md: IDWriteTextFormat, icon_lg: IDWriteTextFormat }
impl UiFonts {
    fn measure_width(&self, fmt: &IDWriteTextFormat, text: &str) -> f32 {
        let u16s: Vec<u16> = text.encode_utf16().collect();
        unsafe {
            let Ok(layout) = self.dwrite.CreateTextLayout(&u16s, fmt, 2000.0, 40.0) else { return text.len() as f32 * 7.2; };
            let mut m = DWRITE_TEXT_METRICS::default();
            if layout.GetMetrics(&mut m).is_ok() { m.widthIncludingTrailingWhitespace } else { text.len() as f32 * 7.2 }
        }
    }
    /// چند خطِ متن با حداکثر عرض `max_w` و حداکثر `max_lines` خط جا می‌شود؟
    fn fits_in(&self, fmt: &IDWriteTextFormat, text: &str, max_w: f32, max_h: f32) -> bool {
        let u16s: Vec<u16> = text.encode_utf16().collect();
        unsafe {
            let Ok(layout) = self.dwrite.CreateTextLayout(&u16s, fmt, max_w.max(1.0), max_h.max(1.0)) else { return true };
            let mut m = DWRITE_TEXT_METRICS::default();
            if layout.GetMetrics(&mut m).is_err() { return true; }
            m.lineCount as f32 * m.height <= max_h + 0.5
        }
    }
    /// کوتاه کردن نام از «آخرین کلمه» با «...» تا در عرض داده‌شده جا شود
    fn fit_name(&self, fmt: &IDWriteTextFormat, name: &str, max_w: f32, max_h: f32) -> String {
        if self.fits_in(fmt, name, max_w, max_h) { return name.to_string(); }
        // کوتاه‌سازی کلمه‌به‌کلمه از انتها
        let mut end = name.len();
        loop {
            // آخرین مرز کلمه قبل از end
            let mut cut = end;
            while cut > 0 && !name[..cut].ends_with(' ') { cut -= 1; }
            if cut == 0 { break; }
            let cand = format!("{}...", name[..cut].trim_end());
            if self.fits_in(fmt, &cand, max_w, max_h) { return cand; }
            end = cut;
            if end == 0 { break; }
        }
        // اگر حتی یک کلمه هم جا نشد: برش کاراکتری
        let chars: Vec<char> = name.chars().collect();
        let mut n = chars.len();
        while n > 1 {
            n -= 1;
            let cand: String = chars[..n].iter().collect::<String>() + "...";
            if self.fits_in(fmt, &cand, max_w, max_h) { return cand; }
        }
        "...".to_string()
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
    ctx_menu: Option<ContextMenu>, closing_ctx: Option<ClosingMenu>,
    new_items: Vec<NewShellItem>,
    rename: Option<RenameState>,
    rename_blink: Instant,
    last_click: Option<(usize, Instant)>,
    props_dialog: Option<PropsDialog>, dragging_props: Option<(f32, f32)>,
    hover: HitZone, width: f32, height: f32, fonts: UiFonts,
}
thread_local! { static APP: RefCell<Option<AppState>> = const { RefCell::new(None) }; }

fn rgba(r: f32, g: f32, b: f32, a: f32) -> D2D1_COLOR_F { D2D1_COLOR_F { r, g, b, a } }
fn with_alpha(c: D2D1_COLOR_F, mul: f32) -> D2D1_COLOR_F { D2D1_COLOR_F { r: c.r, g: c.g, b: c.b, a: (c.a * mul).clamp(0.0, 1.0) } }
fn format_size(bytes: u64) -> String { if bytes < 1024 { format!("{bytes} B") } else if bytes < 1024 * 1024 { format!("{:.0} KB", (bytes as f64 / 1024.0).max(1.0)) } else if bytes < 1024 * 1024 * 1024 { format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0)) } else { format!("{:.2} GB", bytes as f64 / (1024.0 * 1024.0 * 1024.0)) } }
fn format_size_precise(bytes: u64) -> String {
    if bytes < 1024 { format!("{bytes} bytes") }
    else if bytes < 1024 * 1024 { format!("{:.1} KB", bytes as f64 / 1024.0) }
    else if bytes < 1024 * 1024 * 1024 { format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0)) }
    else { format!("{:.2} GB", bytes as f64 / (1024.0 * 1024.0 * 1024.0)) }
}
fn format_bytes_commas(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, ch) in s.chars().rev().enumerate() {
        if i > 0 && i % 3 == 0 { out.push(','); }
        out.push(ch);
    }
    out.chars().rev().collect()
}
fn civil_from_days(days: i64) -> (i64, u64, u64) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}
fn unix_secs_to_windows_date(secs: i64) -> String {
    let (days, tod) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    let (hour, min, sec) = (tod / 3600, (tod % 3600) / 60, tod % 60);
    let (y, m, d) = civil_from_days(days);
    let wd = ["Thursday", "Friday", "Saturday", "Sunday", "Monday", "Tuesday", "Wednesday"][days.rem_euclid(7) as usize];
    let mo = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"][(m.saturating_sub(1) as usize).min(11)];
    let (h12, ampm) = if hour == 0 { (12, "AM") } else if hour < 12 { (hour, "AM") } else if hour == 12 { (12, "PM") } else { (hour - 12, "PM") };
    format!("{wd}, {mo} {d}, {y:04}, {h12}:{min:02}:{sec:02} {ampm}")
}
fn unix_secs_to_relative(secs: i64) -> String {
    let diff = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0) - secs;
    if diff >= 0 { if diff < 60 { return "just now".to_string(); } if diff < 3600 { return format!("{} m ago", diff / 60); } if diff < 86_400 { return format!("{} h ago", diff / 3600); } if diff < 86_400 * 7 { return format!("{} d ago", diff / 86_400); } }
    let (days, tod) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    let (hour, min) = (tod / 3600, (tod % 3600) / 60);
    let (y, m, d) = civil_from_days(days);
    format!("{d:02}.{m:02}.{y:04}  {hour:02}:{min:02}")
}
fn filetime_to_secs(ft: FILETIME) -> i64 {
    let raw = ((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64);
    if raw == 0 { return 0; }
    (raw.saturating_sub(116_444_736_000_000_000) / 10_000_000) as i64
}
fn filetime_parts(ft: FILETIME) -> (i64, String) { let s = filetime_to_secs(ft); if s == 0 { (0, String::new()) } else { (s, unix_secs_to_relative(s)) } }
fn extract_ext(name: &str, is_dir: bool) -> String { if is_dir { String::new() } else { name.rsplit_once('.').map(|(_, e)| e.to_uppercase()).unwrap_or_default() } }
fn round_to_cluster(size: u64, cluster: u64) -> u64 {
    if size == 0 { 0 } else { let c = cluster.max(512); ((size + c - 1) / c) * c }
}
fn drive_root_of(path: &str) -> String {
    let bytes = path.as_bytes();
    if bytes.len() >= 2 && bytes[1] == b':' {
        format!("{}:\\", bytes[0] as char)
    } else {
        r"C:\".to_string()
    }
}
fn utf16_buf_to_string(buf: &[u16]) -> String {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len])
}
fn query_cluster_size(root: &str) -> (u64, u32, u32) {
    let mut wide: Vec<u16> = root.encode_utf16().collect();
    wide.push(0);
    let (mut spc, mut bps, mut fc, mut tc) = (0u32, 0u32, 0u32, 0u32);
    unsafe {
        if GetDiskFreeSpaceW(PCWSTR(wide.as_ptr()), Some(&mut spc), Some(&mut bps), Some(&mut fc), Some(&mut tc)).is_ok() && spc > 0 && bps > 0 {
            return ((spc as u64) * (bps as u64), spc, bps);
        }
    }
    (4096, 8, 512)
}
fn query_volume_info(root: &str) -> (String, String, String, String, u32) {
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
        (drive_type, label, if fs.is_empty() { "Unknown".to_string() } else { fs }, serial_s, max_comp)
    } else {
        (drive_type, String::new(), "Unknown".to_string(), "—".to_string(), 255)
    }
}

// تولید نمودار دونات آنتی‌الیاس (4x supersampled Premultiplied BGRA) شبیه Properties ویندوز
fn build_donut_bgra(size: u32, used_ratio: f32, warn: bool) -> Vec<u8> {
    let mut out = vec![0u8; (size * size * 4) as usize];
    let cx = size as f32 * 0.5;
    let cy = size as f32 * 0.5;
    let r_out = size as f32 * 0.45;
    let r_in = size as f32 * 0.285;
    let ratio = used_ratio.clamp(0.0, 1.0);
    let sweep = ratio * TAU;
    let has_gap = ratio > 0.015 && ratio < 0.985;
    let gap_angle = if has_gap { 0.028 } else { 0.0 };

    let used_rgb = if warn { (0.95f32, 0.30f32, 0.32f32) } else { (0.14f32, 0.57f32, 0.96f32) };
    let used_hi  = if warn { (1.00f32, 0.46f32, 0.44f32) } else { (0.34f32, 0.72f32, 1.00f32) };
    let free_rgb = (0.31f32, 0.34f32, 0.41f32);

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
                        if ang < 0.0 { ang += TAU; }
                        let in_used = ang < sweep;
                        let near_gap = has_gap && ((ang - sweep).abs() < gap_angle || ang < gap_angle * 0.5 || ang > TAU - gap_angle * 0.5);
                        if near_gap {
                            continue;
                        }
                        let (r, g, b, a) = if in_used {
                            let t = ((dist - r_in) / (r_out - r_in)).clamp(0.0, 1.0);
                            let shade = 0.85 + 0.15 * t;
                            let r = (used_rgb.0 + (used_hi.0 - used_rgb.0) * (1.0 - t) * 0.4) * shade;
                            let g = (used_rgb.1 + (used_hi.1 - used_rgb.1) * (1.0 - t) * 0.4) * shade;
                            let b = (used_rgb.2 + (used_hi.2 - used_rgb.2) * (1.0 - t) * 0.4) * shade;
                            (r, g, b, 1.0)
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
            out[idx]     = ((ab * inv_n).clamp(0.0, 1.0) * 255.0) as u8;
            out[idx + 1] = ((ag * inv_n).clamp(0.0, 1.0) * 255.0) as u8;
            out[idx + 2] = ((ar * inv_n).clamp(0.0, 1.0) * 255.0) as u8;
            out[idx + 3] = ((aa * inv_n).clamp(0.0, 1.0) * 255.0) as u8;
        }
    }
    out
}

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

fn spawn_props_folder_calc(hwnd: HWND, root: String, cluster_size: u64) {
    let generation = PROPS_GEN.fetch_add(1, Ordering::Relaxed) + 1;
    let hwnd_raw = hwnd.0 as isize;
    thread::spawn(move || {
        let (mut size, mut size_on_disk, mut files, mut folders) = (0u64, 0u64, 0u64, 0u64);
        let mut stack = vec![root];
        while let Some(dir) = stack.pop() {
            if PROPS_GEN.load(Ordering::Relaxed) != generation { return; }
            win32_enum_dir(&dir, |name, is_dir, sz, _| {
                if is_dir {
                    folders += 1;
                    let full = if dir.ends_with('\\') { format!("{dir}{name}") } else { format!("{dir}\\{name}") };
                    stack.push(full);
                } else {
                    files += 1;
                    size += sz;
                    size_on_disk += round_to_cluster(sz, cluster_size);
                }
            });
        }
        if PROPS_GEN.load(Ordering::Relaxed) == generation {
            if let Ok(mut g) = PROPS_OUT.lock() {
                *g = Some(PropsCalcResult { generation, size, size_on_disk, files, folders });
            }
            unsafe { let _ = PostMessageW(Some(HWND(hwnd_raw as _)), WM_PROPS_READY, WPARAM(0), LPARAM(0)); }
        }
    });
}

fn build_props_dialog(hwnd: HWND, path: &str) -> PropsDialog {
    let is_drive = path.len() <= 3 && path.ends_with('\\');
    let root = drive_root_of(path);
    let (cluster_size, sectors_per_cluster, bytes_per_sector) = query_cluster_size(&root);
    let (drive_type, vol_label, file_system, volume_serial, max_comp_len) = query_volume_info(&root);

    let mut attr_data = WIN32_FILE_ATTRIBUTE_DATA::default();
    let mut wide: Vec<u16> = path.encode_utf16().collect(); wide.push(0);
    let has_attr = unsafe { GetFileAttributesExW(PCWSTR(wide.as_ptr()), GetFileExInfoStandard, &mut attr_data as *mut _ as *mut _).is_ok() };

    let attrs = if has_attr { attr_data.dwFileAttributes } else { 0 };
    let is_dir = is_drive || (attrs & FILE_ATTRIBUTE_DIRECTORY.0) != 0;
    let (drive_total, drive_free) = if is_drive { query_drive_space(path) } else { (0, 0) };
    let size_bytes = if is_dir { 0 } else { ((attr_data.nFileSizeHigh as u64) << 32) | (attr_data.nFileSizeLow as u64) };
    let size_on_disk = if is_dir { 0 } else { round_to_cluster(size_bytes, cluster_size) };

    let drive_letter = root.chars().next().map(|c| format!("{c}:")).unwrap_or_else(|| "C:".to_string());
    let p = Path::new(path);
    let display_name = if is_drive {
        if !vol_label.is_empty() { format!("{vol_label} ({drive_letter})") }
        else if path.starts_with("C:") { format!("Local Disk ({drive_letter})") }
        else { format!("New Volume ({drive_letter})") }
    } else {
        p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.to_string())
    };
    let name_input = if is_drive {
        if !vol_label.is_empty() { vol_label }
        else if path.starts_with("C:") { "Local Disk".to_string() }
        else { "New Volume".to_string() }
    } else {
        display_name.clone()
    };

    let location = if is_drive { "This PC".to_string() } else { p.parent().map(|pr| pr.to_string_lossy().into_owned()).unwrap_or_default() };
    let ext = extract_ext(&display_name, is_dir);
    let kind = if is_drive {
        drive_type.clone()
    } else if is_dir {
        "File folder".to_string()
    } else if ext.is_empty() {
        "File".to_string()
    } else {
        format!("{ext} File (.{})", ext.to_lowercase())
    };
    let fmt_ft = |ft: FILETIME| { let s = filetime_to_secs(ft); if s == 0 { "—".to_string() } else { unix_secs_to_windows_date(s) } };

    let donut_raw = if is_drive {
        let used = drive_total.saturating_sub(drive_free);
        let ratio = if drive_total > 0 { (used as f32 / drive_total as f32).clamp(0.0, 1.0) } else { 0.0 };
        Some(build_donut_bgra(160, ratio, ratio > 0.90))
    } else {
        None
    };

    if is_dir && !is_drive {
        spawn_props_folder_calc(hwnd, path.to_string(), cluster_size);
    }

    PropsDialog {
        path: path.to_string(),
        orig_name: name_input.clone(),
        name: display_name,
        name_input,
        editing_name: false,
        name_replace_all: false,
        location,
        kind,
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
        pos: None,
        donut_raw,
        donut_gpu: None,
        open_time: Instant::now(),
    }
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
fn open_with_picker(path: &str) { let _ = Command::new("rundll32.exe").args(["shell32.dll,OpenAs_RunDLL", path]).spawn(); }
fn launch_disk_cleanup(drive_letter: &str) { let _ = Command::new("cleanmgr.exe").args(["/d", drive_letter]).spawn(); }
fn launch_disk_optimize() { let _ = Command::new("dfrgui.exe").spawn(); }
fn launch_disk_check(hwnd: HWND, drive_letter: &str) {
    let args = format!("/k chkdsk {drive_letter}");
    let mut w_args: Vec<u16> = args.encode_utf16().collect();
    w_args.push(0);
    unsafe {
        let _ = ShellExecuteW(Some(hwnd), w!("runas"), w!("cmd.exe"), PCWSTR(w_args.as_ptr()), None, SW_SHOWNORMAL);
    }
}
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

// ===== منوی New داینامیک از رجیستری (HKCR\.ext\ShellNew) =====
#[derive(Clone)]
enum NewPayload {
    TemplateFile(PathBuf),
    BinaryData(Vec<u8>),
    EmptyFile,
}

#[derive(Clone)]
struct NewShellItem {
    label: String,
    ext: String,
    payload: NewPayload,
    /// مسیر برنامه‌ی پیش‌فرض پسوند (از ProgId) — برای گرفتن آیکون واقعی شل
    icon_path: String,
    /// آیتم‌هایی که خود ویندوز با هندلر می‌سازد (Shortcut, Contact, ...)
    shell_handler: bool,
}

fn reg_open_read(parent: HKEY, subkey: &str) -> Option<HKEY> {
    let mut wide: Vec<u16> = subkey.encode_utf16().collect();
    wide.push(0);
    let mut hk = HKEY::default();
    let err = unsafe { RegOpenKeyExW(parent, PCWSTR(wide.as_ptr()), Some(0), KEY_READ, &mut hk) };
    (err == ERROR_SUCCESS).then_some(hk)
}

fn reg_read_value(hkey: HKEY, name: &str) -> Option<(REG_VALUE_TYPE, Vec<u8>)> {
    let mut wide: Vec<u16> = name.encode_utf16().collect();
    wide.push(0);
    let mut ty = REG_VALUE_TYPE::default();
    let mut len = 0u32;
    let err = unsafe { RegQueryValueExW(hkey, PCWSTR(wide.as_ptr()), None, Some(&mut ty), None, Some(&mut len)) };
    if err != ERROR_SUCCESS {
        return None;
    }
    let mut buf = vec![0u8; len as usize];
    if len > 0 {
        let err2 = unsafe { RegQueryValueExW(hkey, PCWSTR(wide.as_ptr()), None, Some(&mut ty), Some(buf.as_mut_ptr()), Some(&mut len)) };
        if err2 != ERROR_SUCCESS {
            return None;
        }
        buf.truncate(len as usize);
    }
    Some((ty, buf))
}

fn reg_read_string(hkey: HKEY, name: &str) -> Option<String> {
    let (ty, data) = reg_read_value(hkey, name)?;
    if ty != REG_SZ && ty != REG_EXPAND_SZ {
        return None;
    }
    let u16s: Vec<u16> = data.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
    let end = u16s.iter().position(|&c| c == 0).unwrap_or(u16s.len());
    Some(String::from_utf16_lossy(&u16s[..end]).trim().to_string())
}

fn reg_get_string(parent: HKEY, subkey: &str, name: &str) -> Option<String> {
    let hk = reg_open_read(parent, subkey)?;
    let v = reg_read_string(hk, name);
    unsafe { let _ = RegCloseKey(hk); }
    v
}

fn reg_subkeys(parent: HKEY, subkey: &str) -> Vec<String> {
    let Some(hk) = reg_open_read(parent, subkey) else { return Vec::new() };
    let mut out = Vec::new();
    let mut idx = 0u32;
    let mut buf = vec![0u16; 256];
    loop {
        let mut len = buf.len() as u32;
        let err = unsafe { RegEnumKeyExW(hk, idx, Some(PWSTR(buf.as_mut_ptr())), &mut len, None, None, None, None) };
        if err != ERROR_SUCCESS { break; }
        idx += 1;
        out.push(String::from_utf16_lossy(&buf[..len as usize]));
    }
    unsafe { let _ = RegCloseKey(hk); }
    out
}

fn expand_env_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '%' {
            if let Some(j) = chars[i + 1..].iter().position(|&c| c == '%') {
                let key: String = chars[i + 1..i + 1 + j].iter().collect();
                if let Ok(val) = env::var(&key) {
                    out.push_str(&val);
                    i += j + 2;
                    continue;
                }
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

fn resolve_shell_new_template(raw: &str) -> Option<PathBuf> {
    let expanded = expand_env_str(raw);
    let p = Path::new(&expanded);
    if p.is_absolute() && p.exists() {
        return Some(p.to_path_buf());
    }
    for env_key in ["USERPROFILE", "ALLUSERSPROFILE", "WINDIR"] {
        if let Ok(base) = env::var(env_key) {
            let candidate = if env_key == "WINDIR" {
                Path::new(&base).join("ShellNew").join(&expanded)
            } else {
                Path::new(&base).join("Templates").join(&expanded)
            };
            if candidate.exists() {
                return Some(candidate);
            }
        }
    }
    None
}

fn fallback_new_label(ext: &str) -> Option<&'static str> {
    match ext.to_ascii_lowercase().as_str() {
        ".bmp" => Some("Bitmap image"),
        ".txt" => Some("Text Document"),
        ".rtf" => Some("Rich Text Document"),
        ".docx" => Some("Microsoft Word Document"),
        ".xlsx" => Some("Microsoft Excel Worksheet"),
        ".pptx" => Some("Microsoft PowerPoint Presentation"),
        ".accdb" | ".mdb" => Some("Microsoft Access Database"),
        ".pub" => Some("Microsoft Publisher Document"),
        ".rar" => Some("WinRAR archive"),
        ".zip" => Some("WinRAR ZIP archive"),
        _ => None,
    }
}

/// نام دوستانه‌ی نوع فایل برای همین پسوند (تا لیبل منوی New مثل ویندوز ۱۱ درست باشه)
fn friendly_label_for(ext: &str, prog_id: &str) -> String {
    // 1) نام فایل تمپلیت
    if let Some(t) = fallback_new_label(ext) {
        return t.to_string();
    }
    // 2) نام کلاس ProgId
    if !prog_id.is_empty() {
        if let Some(name) = reg_get_string(HKEY_CLASSES_ROOT, prog_id, "") {
            if !name.is_empty() && !name.starts_with('@') && !name.contains('\\') {
                return name;
            }
        }
    }
    // 3) نام زیرکلید ProgId (مثل WinRAR.ZIP → WinRAR ZIP archive)
    if let Some(rest) = prog_id.rsplit('.').next() {
        let r = rest.trim();
        if !r.is_empty() && r.chars().next().map(|c| c.is_uppercase()).unwrap_or(false) {
            return format!("{r} File");
        }
    }
    format!("{} File", ext.trim_start_matches('.').to_uppercase())
}

/// مسیر برنامه‌ی پیش‌فرض برای پسوند (برای گرفتن آیکون واقعی شل)
fn icon_source_for(ext: &str, prog_id: &str) -> String {
    let candidates = [
        format!("{ext}\\shell\\open\\command"),
        format!("{prog_id}\\shell\\open\\command"),
        format!("{ext}\\DefaultIcon"),
        format!("{prog_id}\\DefaultIcon"),
    ];
    for key in candidates {
        if let Some(v) = reg_get_string(HKEY_CLASSES_ROOT, &key, "") {
            let v = v.trim().to_string();
            // مسیر برنامه: اگر با کوتیشن شروع شود تا کوتیشن بعدی، وگرنه تا اولین فاصله
            let prog = if v.starts_with('"') {
                v.trim_start_matches('"').split('"').next().unwrap_or("").to_string()
            } else {
                v.split_whitespace().next().unwrap_or("").to_string()
            };
            // حذف ,0 / ,104 از انتهای DefaultIcon
            let prog = prog.split(',').next().unwrap_or("").trim().to_string();
            let expanded = expand_env_str(&prog);
            if expanded.len() > 3 && Path::new(&expanded).exists() {
                return expanded;
            }
        }
    }
    String::new()
}

/// پسوندهایی که ویندوز با هندلر خودش می‌سازد و کلید ShellNew ندارند
fn builtin_new_items() -> Vec<NewShellItem> {
    vec![
        NewShellItem { label: "Text Document".to_string(), ext: ".txt".to_string(), payload: NewPayload::EmptyFile, icon_path: String::new(), shell_handler: false },
        NewShellItem { label: "Bitmap image".to_string(), ext: ".bmp".to_string(), payload: NewPayload::EmptyFile, icon_path: String::new(), shell_handler: false },
    ]
}

fn load_shell_new_items() -> Vec<NewShellItem> {
    let mut out = Vec::new();
    let mut seen_labels = std::collections::HashSet::new();
    let mut seen_exts = std::collections::HashSet::new();
    let mut idx = 0u32;
    let mut name_buf = vec![0u16; 128];

    loop {
        let mut name_len = name_buf.len() as u32;
        let err = unsafe {
            RegEnumKeyExW(
                HKEY_CLASSES_ROOT,
                idx,
                Some(PWSTR(name_buf.as_mut_ptr())),
                &mut name_len,
                None,
                None,
                None,
                None,
            )
        };
        if err != ERROR_SUCCESS {
            break;
        }
        idx += 1;

        let ext = String::from_utf16_lossy(&name_buf[..name_len as usize]);
        if !ext.starts_with('.') || ext.len() > 16 {
            continue;
        }
        let lower_ext = ext.to_ascii_lowercase();
        if seen_exts.contains(&lower_ext) {
            continue;
        }

        let Some(ext_key) = reg_open_read(HKEY_CLASSES_ROOT, &ext) else { continue };
        let prog_id = reg_read_string(ext_key, "").unwrap_or_default();

        // ShellNew می‌تواند زیر HKCR\.ext\ShellNew، یا HKCR\.ext\<ProgId>\ShellNew باشد
        let mut sn_key = reg_open_read(ext_key, "ShellNew");
        if sn_key.is_none() && !prog_id.is_empty() {
            sn_key = reg_open_read(HKEY_CLASSES_ROOT, &format!("{prog_id}\\ShellNew"));
        }
        // و در نسخه‌های جدید آفیس: HKCR\.ext\<ProgId>\.\<ProgId> ...\ShellNew
        if sn_key.is_none() {
            for sub in reg_subkeys(HKEY_CLASSES_ROOT, &ext) {
                let path = format!("{ext}\\{sub}");
                if let Some(k) = reg_open_read(HKEY_CLASSES_ROOT, &format!("{path}\\ShellNew")) {
                    sn_key = Some(k);
                    break;
                }
            }
        }

        let Some(sn_key) = sn_key else {
            unsafe { let _ = RegCloseKey(ext_key); }
            continue;
        };

        let payload = if let Some(fname) = reg_read_string(sn_key, "FileName").filter(|s| !s.is_empty()) {
            resolve_shell_new_template(&fname).map(NewPayload::TemplateFile)
        } else if let Some((ty, bytes)) = reg_read_value(sn_key, "Data") {
            if ty == REG_BINARY && !bytes.is_empty() { Some(NewPayload::BinaryData(bytes)) } else { None }
        } else if reg_read_value(sn_key, "NullFile").is_some() {
            Some(NewPayload::EmptyFile)
        } else {
            None
        };

        // MenuText اگر @dll,-id باشه باید از خود DLL خونده بشه (فعلاً نادیده)
        let menu_text = reg_read_string(sn_key, "MenuText").filter(|s| !s.is_empty() && !s.starts_with('@'));
        let has_handler = reg_read_string(sn_key, "Handler").is_some();
        unsafe { let _ = RegCloseKey(sn_key); }
        unsafe { let _ = RegCloseKey(ext_key); }

        let payload = match payload {
            Some(p) => p,
            None if has_handler => NewPayload::EmptyFile,
            None => continue,
        };

        let mut label = menu_text.unwrap_or_default();
        if label.is_empty() {
            label = friendly_label_for(&lower_ext, &prog_id);
        }
        if label.is_empty() {
            continue;
        }
        // فقط پسوندهایی که لیبل شناخته‌شده دارند (مثل ویندوز ۱۱) — از شر آیتم‌های ناشناس راحت می‌شویم
        let key_l = label.to_ascii_lowercase();
        if seen_labels.contains(&key_l) {
            continue;
        }
        seen_labels.insert(key_l);
        seen_exts.insert(lower_ext.clone());

        let icon_path = icon_source_for(&lower_ext, &prog_id);
        out.push(NewShellItem { label, ext: lower_ext, payload, icon_path, shell_handler: has_handler });
    }

    for b in builtin_new_items() {
        let kl = b.label.to_ascii_lowercase();
        if seen_labels.contains(&kl) || seen_exts.contains(&b.ext) { continue; }
        seen_labels.insert(kl);
        seen_exts.insert(b.ext.clone());
        out.push(b);
    }

    out
}

fn create_new_shortcut(dir: &str) {
    if dir == THIS_PC_PATH || !Path::new(dir).exists() {
        return;
    }
    let _ = Command::new("rundll32.exe").arg("appwiz.cpl,NewLinkHere").arg(dir).spawn();
}

fn create_from_shell_new(dir: &str, item: &NewShellItem) -> Option<String> {
    if dir == THIS_PC_PATH || !Path::new(dir).exists() {
        return None;
    }
    let base_dir = PathBuf::from(dir);
    let clean_label = item.label.trim_start_matches("New ").trim();
    for n in 1..=500 {
        let filename = if n == 1 {
            format!("New {clean_label}{}", item.ext)
        } else {
            format!("New {clean_label} ({n}){}", item.ext)
        };
        let target = base_dir.join(&filename);
        if target.exists() {
            continue;
        }
        let ok = match &item.payload {
            NewPayload::TemplateFile(src) => fs::copy(src, &target).is_ok(),
            NewPayload::BinaryData(bytes) => fs::write(&target, bytes).is_ok(),
            NewPayload::EmptyFile => fs::write(&target, b"").is_ok(),
        };
        if ok {
            return Some(filename);
        }
    }
    None
}
/// نام قابل ویرایش (برای فایل‌ها: بدون پسوند)
fn rename_stem(name: &str, is_dir: bool) -> String {
    if is_dir { return name.to_string(); }
    match name.rfind('.') {
        Some(i) if i > 0 => name[..i].to_string(),
        _ => name.to_string(),
    }
}
fn rename_ext(name: &str, is_dir: bool) -> String {
    if is_dir { return String::new(); }
    match name.rfind('.') {
        Some(i) if i > 0 => name[i..].to_string(),
        _ => String::new(),
    }
}

/// اعمال تغییر نام روی دیسک
fn apply_rename(path: &str, new_name: &str) -> Option<String> {
    let p = Path::new(path);
    let parent = p.parent()?;
    let new_name = new_name.trim();
    if new_name.is_empty() { return None; }
    let dst = parent.join(new_name);
    if dst.exists() && dst.as_path() != p { return None; }
    if fs::rename(p, &dst).is_err() { return None; }
    Some(dst.to_string_lossy().into_owned())
}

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
fn set_file_attrs(path: &str, attrs: u32) -> bool {
    let mut wide: Vec<u16> = path.encode_utf16().collect(); wide.push(0);
    unsafe { SetFileAttributesW(PCWSTR(wide.as_ptr()), FILE_FLAGS_AND_ATTRIBUTES(attrs)).is_ok() }
}
fn apply_props_changes(state: &mut AppState) {
    let mut need_refresh_name: Option<String> = None;
    if let Some(pd) = &mut state.props_dialog {
        if !pd.is_drive {
            if pd.pending_attrs != pd.orig_attrs && set_file_attrs(&pd.path, pd.pending_attrs) {
                pd.orig_attrs = pd.pending_attrs;
            }
            let new_name = pd.name_input.trim().to_string();
            if !new_name.is_empty() && new_name != pd.orig_name {
                if let Some(parent) = Path::new(&pd.path).parent() {
                    let dst = parent.join(&new_name);
                    if !dst.exists() && fs::rename(&pd.path, &dst).is_ok() {
                        pd.path = dst.to_string_lossy().into_owned();
                        pd.orig_name = new_name.clone();
                        pd.name = new_name.clone();
                        pd.name_input = new_name.clone();
                        pd.ext = extract_ext(&new_name, pd.is_dir);
                        pd.kind = if pd.is_dir {
                            "File folder".to_string()
                        } else if pd.ext.is_empty() {
                            "File".to_string()
                        } else {
                            format!("{} File (.{})", pd.ext, pd.ext.to_lowercase())
                        };
                        need_refresh_name = Some(new_name);
                    }
                }
            }
            pd.editing_name = false;
            pd.name_replace_all = false;
        }
    }
    if let Some(new_name) = need_refresh_name {
        let (sb, sa) = (state.sort_by, state.sort_asc);
        state.tab_mut().refresh(sb, sa);
        let tab = state.tab_mut();
        if let Some(pos) = tab.filtered.iter().position(|&ei| tab.entries[ei].name == new_name) {
            tab.selected = Some(pos);
        }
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

    fn close_ctx_menu(&mut self) {
        if let Some(cm) = self.ctx_menu.take() {
            self.closing_ctx = Some(ClosingMenu { x: cm.x, y: cm.y, items: cm.items, start: Instant::now() });
        }
    }
    fn close_props_dialog(&mut self) {
        PROPS_GEN.fetch_add(1, Ordering::Relaxed);
        self.props_dialog = None;
        self.dragging_props = None;
    }

    fn is_animating(&self) -> bool {
        if self.nav_start.elapsed().as_secs_f32() < NAV_ANIM_SECS { return true; }
        if self.tab_switch_start.elapsed().as_secs_f32() < TAB_ANIM_SECS { return true; }
        if self.tabs.iter().any(|t| t.open_time.elapsed().as_secs_f32() < TAB_ANIM_SECS) { return true; }
        if self.closing_tab.as_ref().map(|ct| ct.start.elapsed().as_secs_f32() < TAB_ANIM_SECS * 0.85).unwrap_or(false) { return true; }
        if let Some(cm) = &self.ctx_menu {
            if cm.open_time.elapsed().as_secs_f32() < ContextMenu::open_duration(cm.items.len()) { return true; }
            if let Some(oi) = cm.open_sub {
                if let Some(CtxEntry::Submenu { items, .. }) = cm.items.get(oi) {
                    if cm.sub_open_time.elapsed().as_secs_f32() < ContextMenu::open_duration(items.len()) { return true; }
                }
            }
        }
        if self.closing_ctx.as_ref().map(|cc| cc.start.elapsed().as_secs_f32() < CTX_CLOSE_SECS).unwrap_or(false) { return true; }
        if self.props_dialog.as_ref().map(|pd| pd.open_time.elapsed().as_secs_f32() < PROPS_ANIM_SECS).unwrap_or(false) { return true; }
        false
    }

    fn props_rect(&self) -> D2D_RECT_F {
        let (l, t) = if let Some(pd) = &self.props_dialog {
            if let Some((px, py)) = pd.pos {
                (px.clamp(8.0, (self.width - PROPS_W - 8.0).max(8.0)), py.clamp(8.0, (self.height - PROPS_H - 8.0).max(8.0)))
            } else {
                (((self.width - PROPS_W) * 0.5).max(8.0), ((self.height - PROPS_H) * 0.5).max(16.0))
            }
        } else {
            (((self.width - PROPS_W) * 0.5).max(8.0), ((self.height - PROPS_H) * 0.5).max(16.0))
        };
        D2D_RECT_F { left: l, top: t, right: l + PROPS_W, bottom: t + PROPS_H }
    }
    fn props_layout(&self) -> Option<PropsLayout> {
        let pd = self.props_dialog.as_ref()?;
        Some(PropsLayout::compute(self.props_rect(), pd.is_dir, pd.is_drive))
    }

    fn panel_height(&self) -> f32 { if self.theme.is_meglass() { 366.0 } else { 164.0 } }
    fn main_card_rect(&self) -> D2D_RECT_F { D2D_RECT_F { left: SIDEBAR_W + 6.0, top: TOP_H + 4.0, right: self.width - 10.0, bottom: self.height - STATUS_H - 6.0 } }
    fn sidebar_row_y(i: usize) -> f32 { let extra = if i >= 6 { 14.0 } else { 0.0 }; TOP_H + 30.0 + i as f32 * 32.0 + extra }
    fn settings_btn_rect(&self) -> D2D_RECT_F { D2D_RECT_F { left: 10.0, top: self.height - STATUS_H - 42.0, right: SIDEBAR_W - 10.0, bottom: self.height - STATUS_H - 10.0 } }
    fn quick_details_rect(&self) -> D2D_RECT_F { D2D_RECT_F { left: self.width - 66.0, top: self.height - STATUS_H + 4.0, right: self.width - 40.0, bottom: self.height - 4.0 } }
    fn quick_large_rect(&self) -> D2D_RECT_F { D2D_RECT_F { left: self.width - 36.0, top: self.height - STATUS_H + 4.0, right: self.width - 10.0, bottom: self.height - 4.0 } }
    fn win_btn_rect(&self, from_right: usize) -> D2D_RECT_F { let left = self.width - WIN_BTN_W * from_right as f32; D2D_RECT_F { left, top: 0.0, right: left + WIN_BTN_W, bottom: TAB_BAR_H - 4.0 } }
    fn base_tab_width(&self) -> f32 { let count = self.tabs.len().max(1) as f32; ((self.width - WIN_CTRLS_W - 96.0).max(160.0) / count - 8.0).clamp(92.0, 214.0) }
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
    fn tab_strip_end_x(&self) -> f32 { self.tab_layout().2.right + 6.0 }
    fn addr_rect(&self) -> D2D_RECT_F { let search_w = if self.width > 740.0 { 246.0 } else { 0.0 }; D2D_RECT_F { left: 156.0, top: TAB_BAR_H + 6.0, right: (self.width - 12.0 - if search_w > 0.0 { search_w + 10.0 } else { 0.0 }).max(260.0), bottom: TAB_BAR_H + NAV_BAR_H - 6.0 } }
    fn build_breadcrumbs(&self) -> Vec<Crumb> {
        let ar = self.addr_rect(); let (mut x, top, bot, max_r) = (ar.left + 38.0, ar.top + 4.0, ar.bottom - 4.0, ar.right - 36.0);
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
        let item = |label: &str, icon, hint, action, enabled| CtxEntry::Item { label: label.to_string(), icon, hint, action, dot: false, enabled, file_ext: None };
        let vitem = |label: &str, icon, hint, vm: ViewMode, cur: ViewMode| CtxEntry::Item { label: label.to_string(), icon, hint, action: CtxAction::SetView(vm), dot: vm == cur, enabled: true, file_ext: None };
        let sitem = |label: &str, action, active| CtxEntry::Item { label: label.to_string(), icon: if active { IC_CHECK } else { "" }, hint: "", action, dot: false, enabled: true, file_ext: None };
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
        let mut new_sub = vec![
            CtxEntry::Item { label: "Folder".to_string(), icon: "", hint: "", action: CtxAction::NewFolder, dot: false, enabled: !is_pc, file_ext: Some("__DIR__".to_string()) },
            CtxEntry::Item { label: "Shortcut".to_string(), icon: "", hint: "", action: CtxAction::NewShortcut, dot: false, enabled: !is_pc, file_ext: Some(".lnk".to_string()) },
        ];
        for (idx, ni) in self.new_items.iter().enumerate() {
            new_sub.push(CtxEntry::Item { label: ni.label.clone(), icon: "", hint: "", action: CtxAction::NewShellItem(idx), dot: false, enabled: !is_pc, file_ext: Some(ni.ext.clone()) });
        }
        // ترتیب دقیقاً مثل منوی New ویندوز ۱۱: Folder، Shortcut، سپس بقیه
        new_sub.sort_by(|a, b| {
            let rank = |e: &CtxEntry| match e {
                CtxEntry::Item { action: CtxAction::NewFolder, .. } => 0,
                CtxEntry::Item { action: CtxAction::NewShortcut, .. } => 1,
                _ => 2,
            };
            let (ra, rb) = (rank(a), rank(b));
            if ra != rb { return ra.cmp(&rb); }
            match (a, b) {
                (CtxEntry::Item { label: la, .. }, CtxEntry::Item { label: lb, .. }) => la.to_lowercase().cmp(&lb.to_lowercase()),
                _ => std::cmp::Ordering::Equal,
            }
        });
        let items = if is_empty_space {
            vec![
                CtxEntry::Submenu { label: "View", icon: IC_GRID, items: view_sub },
                CtxEntry::Submenu { label: "Sort by", icon: IC_SORT, items: sort_sub },
                item("Refresh", IC_REFRESH, "F5", CtxAction::Refresh, true), CtxEntry::Sep,
                item("Paste", IC_PASTE, "Ctrl+V", CtxAction::Paste, has_clip && !is_pc),
                item("Open in Terminal", IC_TERMINAL, "", CtxAction::OpenTerminal, !is_pc),
                item("Copy folder path", IC_LINK, "", CtxAction::CopyPath, !is_pc), CtxEntry::Sep,
                CtxEntry::Submenu { label: "New", icon: IC_ADD, items: new_sub }, CtxEntry::Sep,
                item("Properties", IC_INFO, "Alt+Enter", CtxAction::Properties, !is_pc),
            ]
        } else {
            let mut v = vec![item("Open", IC_OPEN, "Enter", CtxAction::Open, true)];
            if target_is_dir { v.push(item("Open in new tab", IC_ADD, "", CtxAction::OpenNewTab, true)); v.push(item("Open in Terminal", IC_TERMINAL, "", CtxAction::OpenTerminal, true)); }
            v.push(CtxEntry::Sep);
            v.push(item("Cut", IC_CUT, "Ctrl+X", CtxAction::Cut, target_path.len() > 3));
            v.push(item("Copy", IC_COPY, "Ctrl+C", CtxAction::Copy, target_path.len() > 3));
            v.push(item("Copy path", IC_LINK, "", CtxAction::CopyPath, true));
            if target_path.len() > 3 { v.push(item("Rename", IC_RENAME, "F2", CtxAction::Rename, true)); }
            if target_path.len() > 3 { v.push(item("Delete", IC_DELETE, "Del", CtxAction::Delete, true)); }
            v.push(CtxEntry::Sep); v.push(item("Properties", IC_INFO, "Alt+Enter", CtxAction::Properties, true)); v
        };
        let h = ctx_menu_height(&items);
        self.settings_open = false;
        self.closing_ctx = None;
        let now = Instant::now();
        self.ctx_menu = Some(ContextMenu { x: x.min((self.width - CTX_W - 8.0).max(8.0)), y: y.min((self.height - h - 8.0).max(8.0)), target_path, target_is_dir, items, open_sub: None, open_time: now, sub_open_time: now });
    }

    /// اسکرول کردن تا آیتم fidx دیده شود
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
    /// آیا نقطه‌ی (x,y) روی «اسم» آیتم fidx است؟ (برای دو کلیک آرام روی اسم)
    fn rename_hit_name(&self, fidx: usize, x: f32, y: f32) -> bool {
        let lay = self.view_layout();
        let r = lay.item_rect(fidx, self.tab().scroll);
        if !AppState::in_rect(r, x, y) { return false; }
        match self.view_mode {
            ViewMode::Details | ViewMode::SmallIcons | ViewMode::List => {
                // در این حالت‌ها اسم در نیمه‌ی چپ ردیف است
                x >= r.left && x <= r.left + (r.right - r.left) * 0.55
            }
            ViewMode::Tiles | ViewMode::Content => x >= r.left + 52.0 && x <= r.right,
            ViewMode::ExtraLargeIcons => y >= r.top + 128.0,
            ViewMode::LargeIcons => y >= r.top + 98.0,
            ViewMode::MediumIcons => y >= r.top + 58.0,
            _ => y >= r.top + (r.bottom - r.top) * 0.62,
        }
    }
    /// شروع تغییر نام درجا برای آیتم fidx
    fn begin_rename(&mut self, fidx: usize) {
        self.last_click = None;
        let tab = self.tab();
        let Some(&ei) = tab.filtered.get(fidx) else { return };
        let Some(entry) = tab.entries.get(ei) else { return };
        let (name, path, is_dir) = (entry.name.clone(), entry.full_path.clone(), entry.is_dir);
        let stem = rename_stem(&name, is_dir);
        self.focus = FocusField::None;
        self.rename = Some(RenameState { fidx, path, is_dir, input: stem, replace_all: true });
        self.rename_blink = Instant::now();
        self.ensure_visible(fidx);
    }
    /// اعمال rename فعلی (ذخیره روی دیسک) و بستن حالت ویرایش
    fn commit_rename(&mut self) {
        let Some(rn) = self.rename.take() else { return };
        let ext = rename_ext(Path::new(&rn.path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default().as_str(), rn.is_dir);
        let new_name = format!("{}{}", rn.input.trim(), ext);
        let old_name = Path::new(&rn.path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        if !new_name.is_empty() && new_name != old_name {
            let _ = apply_rename(&rn.path, &new_name);
            let (sb, sa) = (self.sort_by, self.sort_asc);
            self.tab_mut().refresh(sb, sa);
            let tab = self.tab_mut();
            if let Some(pos) = tab.filtered.iter().position(|&ei| tab.entries[ei].name == new_name) { tab.selected = Some(pos); }
        }
    }
    fn cancel_rename(&mut self) { self.rename = None; }

    /// درخواست آیکون واقعی شل برای آیتم‌های منوی New (فقط بار اول)
    fn request_new_icons(&self, hwnd: HWND) {
        let mut reqs: Vec<(String, String)> = Vec::new();
        for ni in &self.new_items {
            let src = if ni.icon_path.is_empty() || ni.shell_handler {
                // مسیر جعلی با پسوند واقعی تا شل آیکون خودِ نوع فایل را بدهد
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
    fn hit_list(entries: &[CtxEntry], top_y: f32, y: f32) -> Option<usize> {
        let mut cy = top_y + 4.0;
        for (i, e) in entries.iter().enumerate() { let h = if matches!(e, CtxEntry::Sep) { CTX_SEP_H } else { CTX_ITEM_H }; if y >= cy && y < cy + h && !matches!(e, CtxEntry::Sep) { return Some(i); } cy += h; }
        None
    }
    fn hit_test(&self, x: f32, y: f32) -> HitZone {
        if let (Some(pd), Some(pl)) = (&self.props_dialog, self.props_layout()) {
            if Self::in_rect(pl.close, x, y) { return HitZone::PropsClose; }
            for (idx, (_, _, tr)) in pl.tabs.iter().enumerate() {
                if Self::in_rect(*tr, x, y) { return HitZone::PropsTab(idx); }
            }
            if Self::in_rect(pl.ok, x, y) { return HitZone::PropsOk; }
            if Self::in_rect(pl.cancel, x, y) { return HitZone::PropsCancel; }
            if Self::in_rect(pl.apply, x, y) { return HitZone::PropsApply; }
            match pd.tab {
                PropsTab::General => {
                    if !pd.is_drive && Self::in_rect(pl.name_box, x, y) { return HitZone::PropsNameBox; }
                    if !pd.is_dir && !pd.is_drive && Self::in_rect(pl.change_open_with, x, y) { return HitZone::PropsChangeOpenWith; }
                    if !pd.is_drive {
                        if Self::in_rect(pl.ro, x, y) { return HitZone::PropsToggleRO; }
                        if Self::in_rect(pl.hid, x, y) { return HitZone::PropsToggleHidden; }
                        if Self::in_rect(pl.arc, x, y) { return HitZone::PropsToggleArchive; }
                    } else if Self::in_rect(pl.cleanup_btn, x, y) {
                        return HitZone::PropsDiskCleanup;
                    }
                }
                PropsTab::Tools if pd.is_drive => {
                    if Self::in_rect(pl.check_btn, x, y) { return HitZone::PropsCheckDrive; }
                    if Self::in_rect(pl.optimize_btn, x, y) { return HitZone::PropsOptimizeDrive; }
                }
                _ => {}
            }
            return HitZone::None;
        }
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
            return HitZone::ListEmpty;
        }
        HitZone::None
    }

    fn navigate_active(&mut self, path: &str, push_history: bool, dir: f32) -> bool { self.last_click = None; let (sb, sa) = (self.sort_by, self.sort_asc); if self.tab_mut().navigate(path, push_history, sb, sa) { self.record_recent(path); self.trigger_nav_anim(dir); return true; } false }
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
            center_small: make_fmt(w!("Segoe UI Variable Text"), 11.0, DWRITE_FONT_WEIGHT_NORMAL, true, false)?,
            center_semi: make_fmt(w!("Segoe UI Variable Text"), 13.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, true, false)?,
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
            theme: cfg.active, shot_mode: false, settings_open: false, dragging_slider: None,
            ctx_menu: None, closing_ctx: None, new_items: load_shell_new_items(), rename: None, rename_blink: Instant::now(), last_click: None, props_dialog: None, dragging_props: None,
            hover: HitZone::None, width: w as f32, height: h as f32, fonts,
        })
    }
}

// رسم آیتم‌های Context Menu با انیمیشن صعودی از پایین به بالا + Morph + Bounce
#[allow(clippy::too_many_arguments)]
fn draw_ctx_entries(
    p: &Painter,
    fonts: &UiFonts,
    entries: &[CtxEntry],
    x: f32,
    top_y: f32,
    w: f32,
    hover_match: impl Fn(usize) -> bool,
    accent: D2D1_COLOR_F,
    open_sub: Option<usize>,
    elapsed: f32,
    base_alpha: f32,
    closing_shift: f32,
    hwnd: HWND,
    new_items: &[NewShellItem],
    raw_cache: &HashMap<ThumbKey, Option<thumbs::RawThumb>>,
    gpu_cache: &mut HashMap<ThumbKey, Option<ID2D1Bitmap>>,
) {
    let mut cy = top_y + 4.0;
    for (i, entry) in entries.iter().enumerate() {
        let is_sep = matches!(entry, CtxEntry::Sep);
        let row_h = if is_sep { CTX_SEP_H } else { CTX_ITEM_H };

        // انیمیشن پله‌ای: هر آیتم از پایین با Morph + Bounce به جای خودش میاد
        let (dy, alpha, morph) = if closing_shift > 0.0 {
            (closing_shift, base_alpha, 1.0)
        } else {
            let delay = i as f32 * CTX_STAGGER;
            let raw = ((elapsed - delay) / CTX_ITEM_SECS).clamp(0.0, 1.0);
            if raw <= 0.001 {
                cy += row_h;
                continue;
            }
            let b = ease_out_back_amt(raw, 1.65);
            let a = ease_out_cubic(raw) * base_alpha;
            // حرکت از پایین (+30..+65px) به سمت بالا و overshoot ملایم به بالا (-3..-6px) و نشستن سر جا (0)
            let rise = (1.0 - b) * (30.0 + i as f32 * 3.5);
            let sc = (0.90 + 0.10 * b).clamp(0.85, 1.06);
            (rise, a, sc)
        };

        let text_hi = with_alpha(rgba(0.98, 0.98, 0.99, 1.0), alpha);
        let text_mid = with_alpha(rgba(0.84, 0.86, 0.91, 0.90), alpha);
        let text_dim = with_alpha(rgba(0.68, 0.71, 0.78, 0.62), alpha);
        let divider = with_alpha(rgba(1.0, 1.0, 1.0, 0.09), alpha);

        match entry {
            CtxEntry::Sep => {
                let inset = 12.0 + (1.0 - morph.min(1.0)) * 28.0;
                p.fill_rect(x + inset, cy + dy + 4.0, x + w - inset, cy + dy + 5.0, divider);
            }
            CtxEntry::Item { label, icon, hint, dot, enabled, file_ext, .. } => {
                let base_ir = D2D_RECT_F { left: x + 5.0, top: cy + dy + 1.0, right: x + w - 5.0, bottom: cy + dy + CTX_ITEM_H - 1.0 };
                let icx = (base_ir.left + base_ir.right) * 0.5;
                let icy = (base_ir.top + base_ir.bottom) * 0.5;
                let hw = (base_ir.right - base_ir.left) * 0.5 * morph;
                let hh = (base_ir.bottom - base_ir.top) * 0.5 * morph.min(1.03);
                let ir = D2D_RECT_F { left: icx - hw, top: icy - hh, right: icx + hw, bottom: icy + hh };

                if *enabled && hover_match(i) {
                    p.fill_rr(ir, 6.0, with_alpha(rgba(accent.r, accent.g, accent.b, 0.22), alpha));
                }
                let fg = if !*enabled { with_alpha(rgba(1.0, 1.0, 1.0, 0.30), alpha) } else { text_hi };
                if *dot {
                    p.fill_rr(D2D_RECT_F { left: base_ir.left + 6.0, top: base_ir.top + 11.5, right: base_ir.left + 11.0, bottom: base_ir.top + 16.5 }, 2.5, with_alpha(accent, alpha));
                }
                let (ic_left, txt_left, hint_w) = if w > 250.0 { (base_ir.left + 16.0, base_ir.left + 42.0, 88.0) } else { (base_ir.left + 4.0, base_ir.left + 32.0, 62.0) };
                let hint_w = if hint.is_empty() { 10.0 } else { hint_w };
                if let Some(ext) = file_ext {
                    let ic_y = (base_ir.top + base_ir.bottom - 17.0) * 0.5;
                    let ia = if *enabled { alpha } else { alpha * 0.35 };
                    let icon_src = new_items.iter().find(|n| &n.ext == ext).map(|n| if n.shell_handler { "" } else { n.icon_path.as_str() }).unwrap_or("");
                    if ext == "__DIR__" {
                        p.folder_icon(ic_left + 1.0, ic_y, 17.0, ia);
                    } else if !p.new_item_shell_icon(hwnd, raw_cache, gpu_cache, ic_left + 1.0, ic_y, 17.0, ext, icon_src, ia) {
                        p.new_item_icon(fonts, ic_left + 1.0, ic_y, 17.0, ext, ia);
                    }
                } else if !icon.is_empty() {
                    p.text(icon, &fonts.icon_sm, D2D_RECT_F { left: ic_left, top: base_ir.top, right: ic_left + 22.0, bottom: base_ir.bottom }, if *dot { with_alpha(accent, alpha) } else if *enabled { text_mid } else { with_alpha(rgba(1.0, 1.0, 1.0, 0.25), alpha) });
                }
                p.text(label, &fonts.body, D2D_RECT_F { left: txt_left, top: base_ir.top, right: base_ir.right - hint_w, bottom: base_ir.bottom }, fg);
                if !hint.is_empty() {
                    p.text(hint, &fonts.small, D2D_RECT_F { left: base_ir.right - hint_w, top: base_ir.top, right: base_ir.right - 8.0, bottom: base_ir.bottom }, text_dim);
                }
            }
            CtxEntry::Submenu { label, icon, .. } => {
                let base_ir = D2D_RECT_F { left: x + 5.0, top: cy + dy + 1.0, right: x + w - 5.0, bottom: cy + dy + CTX_ITEM_H - 1.0 };
                let icx = (base_ir.left + base_ir.right) * 0.5;
                let icy = (base_ir.top + base_ir.bottom) * 0.5;
                let hw = (base_ir.right - base_ir.left) * 0.5 * morph;
                let hh = (base_ir.bottom - base_ir.top) * 0.5 * morph.min(1.03);
                let ir = D2D_RECT_F { left: icx - hw, top: icy - hh, right: icx + hw, bottom: icy + hh };

                if hover_match(i) || open_sub == Some(i) {
                    p.fill_rr(ir, 6.0, with_alpha(rgba(accent.r, accent.g, accent.b, 0.22), alpha));
                }
                p.text(icon, &fonts.icon_sm, D2D_RECT_F { left: base_ir.left + 4.0, top: base_ir.top, right: base_ir.left + 28.0, bottom: base_ir.bottom }, text_mid);
                p.text(label, &fonts.body, D2D_RECT_F { left: base_ir.left + 32.0, top: base_ir.top, right: base_ir.right - 26.0, bottom: base_ir.bottom }, text_hi);
                p.text(IC_CHEVRON_RIGHT, &fonts.icon_sm, D2D_RECT_F { left: base_ir.right - 24.0, top: base_ir.top, right: base_ir.right - 4.0, bottom: base_ir.bottom }, text_dim);
            }
        }
        cy += row_h;
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_props_checkbox(p: &Painter, fonts: &UiFonts, rect: D2D_RECT_F, label: &str, checked: bool, hovered: bool, accent: D2D1_COLOR_F, border_hi: D2D1_COLOR_F, hover_bg: D2D1_COLOR_F, text_hi: D2D1_COLOR_F, a: f32) {
    let cb = D2D_RECT_F { left: rect.left, top: rect.top + 4.0, right: rect.left + 16.0, bottom: rect.top + 20.0 };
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
fn draw_props_button(p: &Painter, fonts: &UiFonts, rect: D2D_RECT_F, label: &str, hovered: bool, enabled: bool, primary: bool, accent: D2D1_COLOR_F, border: D2D1_COLOR_F, a: f32) {
    let fill = if !enabled {
        rgba(1.0, 1.0, 1.0, 0.03)
    } else if primary {
        if hovered { rgba(accent.r, accent.g, accent.b, 0.36) } else { rgba(accent.r, accent.g, accent.b, 0.24) }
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
    let fg = if enabled { rgba(0.98, 0.98, 0.99, 1.0) } else { rgba(1.0, 1.0, 1.0, 0.32) };
    p.draw_rr(rect, 5.0, with_alpha(fill, a), with_alpha(brd, a));
    p.text(label, &fonts.center_small, rect, with_alpha(fg, a));
}

fn render_frame(hwnd: HWND) {
    let is_max = unsafe { IsZoomed(hwnd).as_bool() };
    APP.with(|cell| {
        if let Some(state) = cell.borrow_mut().as_mut() {
            if let Some(ct) = &state.closing_tab { if ct.start.elapsed().as_secs_f32() >= TAB_ANIM_SECS * 0.85 { state.closing_tab = None; } }
            if let Some(cc) = &state.closing_ctx { if cc.start.elapsed().as_secs_f32() >= CTX_CLOSE_SECS { state.closing_ctx = None; } }
            if let RenderBackend::Classic(c) = &state.backend {
                if c.rt.is_none() {
                    state.thumb_gpu_cache.clear();
                    if let Some(pd) = &mut state.props_dialog { pd.donut_gpu = None; }
                }
            }

            let (w, h, theme, ca, glass, shot_mode, view_mode) = (state.width, state.height, state.theme, state.theme.card_alpha(), state.glass, state.shot_mode, state.view_mode);
            let (mc, lay, set_r, qd_r, ql_r, ar, sr, sb, tb, pr) = (state.main_card_rect(), state.view_layout(), state.settings_btn_rect(), state.quick_details_rect(), state.quick_large_rect(), state.addr_rect(), state.search_rect(), state.shot_btn_rect(), state.theme_btn_rect(), state.panel_rect());
            let (w_min_r, w_max_r, w_cls_r) = (state.win_btn_rect(3), state.win_btn_rect(2), state.win_btn_rect(1));
            let pl_opt = state.props_layout();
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
            let (recent_paths, settings_open, sidebar, quick_folders, drives, ctx_menu, closing_ctx, fonts) = (&state.recent_paths, state.settings_open, &state.sidebar, &state.quick_folders, &state.drives, &state.ctx_menu, &state.closing_ctx, &state.fonts);
            let props_dialog = &mut state.props_dialog;
            let raw_cache = &state.thumb_raw_cache;
            let gpu_cache = &mut state.thumb_gpu_cache;
            let new_items = &state.new_items;
            let rename_st = state.rename.clone();
            let rename_blink = state.rename_blink.elapsed().as_secs_f32();

let mut draw_all = |ctx: &ID2D1RenderTarget| {
                if !theme.is_meglass() { unsafe { ctx.Clear(Some(&rgba(0.035, 0.038, 0.048, theme.classic_base_alpha()))); } }
                let Some(p) = Painter::new(ctx) else { return };

                let (card_bg, pill_bg) = (rgba(0.04, 0.044, 0.06, ca), rgba(0.04, 0.045, 0.06, (ca * 0.65).max(0.20)));
                let (border, border_hi, divider, hover_bg, select_bg) = (rgba(1.0, 1.0, 1.0, 0.13), rgba(1.0, 1.0, 1.0, 0.28), rgba(1.0, 1.0, 1.0, 0.09), rgba(1.0, 1.0, 1.0, 0.10), rgba(1.0, 1.0, 1.0, 0.15));
                let accent = if theme.is_meglass() { rgba(1.0, 0.48, 0.18, 1.0) } else { rgba(0.32, 0.72, 1.0, 1.0) };
                let blue = rgba(0.18, 0.56, 0.96, 1.0);
                let (text_hi, text_mid, text_dim) = (rgba(0.98, 0.98, 0.99, 1.0), rgba(0.86, 0.88, 0.92, 0.92), rgba(0.72, 0.75, 0.82, 0.72));

                // ۱. نوار تب‌ها + دکمه‌های − □ ×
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
                    let (date_x, type_x, size_x) = ((mc.right - 315.0).max(mc.left + 260.0), (mc.right - 175.0).max((mc.right - 315.0).max(mc.left + 260.0) + 110.0), (mc.right - 90.0).max((mc.right - 175.0).max((mc.right - 315.0).max(mc.left + 260.0) + 110.0) + 60.0));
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
                            ViewMode::ExtraLargeIcons => { draw_entry_visual(hwnd, &p, raw_cache, gpu_cache, entry, (r.left + r.right - 104.0) * 0.5, r.top + 14.0, 104.0, a_all, true); let (nw, nh) = (r.right - r.left - 16.0, r.bottom - 6.0 - (r.top + 128.0)); let nm = fonts.fit_name(&fonts.wrap_center, &entry.name, nw, nh); if rename_st.as_ref().map(|x| x.fidx) != Some(fidx) { p.text(&nm, &fonts.wrap_center, D2D_RECT_F { left: r.left + 8.0, top: r.top + 128.0, right: r.right - 8.0, bottom: r.bottom - 6.0 }, with_alpha(text_hi, a_all)); } }
                            ViewMode::LargeIcons => { draw_entry_visual(hwnd, &p, raw_cache, gpu_cache, entry, (r.left + r.right - 84.0) * 0.5, r.top + 8.0, 84.0, a_all, true); let (nw, nh) = (r.right - r.left - 8.0, r.bottom - 3.0 - (r.top + 98.0)); let nm = fonts.fit_name(&fonts.wrap_center, &entry.name, nw, nh); if rename_st.as_ref().map(|x| x.fidx) != Some(fidx) { p.text(&nm, &fonts.wrap_center, D2D_RECT_F { left: r.left + 4.0, top: r.top + 98.0, right: r.right - 4.0, bottom: r.bottom - 3.0 }, with_alpha(text_hi, a_all)); } }
                            ViewMode::MediumIcons => { draw_entry_visual(hwnd, &p, raw_cache, gpu_cache, entry, (r.left + r.right - 44.0) * 0.5, r.top + 8.0, 44.0, a_all, true); let (nw, nh) = (r.right - r.left - 8.0, r.bottom - 3.0 - (r.top + 58.0)); let nm = fonts.fit_name(&fonts.wrap_center, &entry.name, nw, nh); if rename_st.as_ref().map(|x| x.fidx) != Some(fidx) { p.text(&nm, &fonts.wrap_center, D2D_RECT_F { left: r.left + 4.0, top: r.top + 58.0, right: r.right - 4.0, bottom: r.bottom - 3.0 }, with_alpha(text_hi, a_all)); } }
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
                    // کادر تغییر نام درجا روی آیتم — شبیه Windows: متن کامل، شکسته در چند خط
                    if let Some(rn) = &rename_st {
                        let r = lay.item_rect(rn.fidx, active_tab.scroll);
                        let ext = if rn.is_dir { String::new() } else { rename_ext(Path::new(&rn.path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default().as_str(), false) };
                        let full = format!("{}{}", rn.input, ext);
                        let row_h = 17.0_f32;
                        let line_w = (r.right - r.left - 12.0).max(60.0);
                        // شکستن متن به خطوط با اندازه‌گیری واقعی
                        let mut lines: Vec<String> = Vec::new();
                        let mut cur = String::new();
                        for ch in full.chars() {
                            let cand = format!("{}{}", cur, ch);
                            if !cur.is_empty() && fonts.measure_width(&fonts.body, &cand) > line_w {
                                lines.push(std::mem::take(&mut cur));
                                cur = String::new();
                            }
                            cur.push(ch);
                        }
                        if !cur.is_empty() || lines.is_empty() { lines.push(cur); }
                        let box_h = lines.len() as f32 * row_h + 6.0;
                        // جای کادر: زیر آیکون (مرکزچین)، اگر از پایین زد بیرون → بالای آیتم
                        let mut by = if matches!(view_mode, ViewMode::Details | ViewMode::SmallIcons | ViewMode::List) {
                            (r.top + r.bottom) * 0.5 - box_h * 0.5
                        } else { r.top + 96.0 };
                        let max_bottom = clip_r.bottom - 4.0;
                        if by + box_h > max_bottom { by = (r.top - box_h - 4.0).max(clip_r.top + 4.0); }
                        // عرض کادر = عرض بلندترین خط
                        let widest = lines.iter().map(|l| fonts.measure_width(&fonts.body, l)).fold(0.0_f32, f32::max);
                        let box_w = (widest + 14.0).min(r.right - r.left + 16.0).max(line_w * 0.6);
                        let bx = ((r.left + r.right) * 0.5 - box_w * 0.5).clamp(clip_r.left + 4.0, clip_r.right - box_w - 4.0);
                        let box_r = D2D_RECT_F { left: bx, top: by, right: bx + box_w, bottom: by + box_h };
                        // پس‌زمینه‌ی تیره‌ی مات تا متن کامل خوانا باشد
                        p.draw_rr(box_r, 4.0, rgba(0.09, 0.10, 0.13, 0.97), with_alpha(accent, 0.85));
                        // هایلایت انتخاب (کل متن انتخاب‌شده)
                        if rn.replace_all {
                            for (li, line) in lines.iter().enumerate() {
                                let lw = fonts.measure_width(&fonts.body, line);
                                let ly = box_r.top + 3.0 + li as f32 * row_h;
                                let lx = box_r.left + 7.0;
                                p.fill_rr(D2D_RECT_F { left: lx - 1.0, top: ly, right: lx + lw + 1.0, bottom: ly + row_h - 2.0 }, 2.0, with_alpha(rgba(accent.r, accent.g, accent.b, 0.60), 1.0));
                            }
                        }
                        // متن خط به خط
                        for (li, line) in lines.iter().enumerate() {
                            let ly = box_r.top + 3.0 + li as f32 * row_h;
                            p.text(line, &fonts.body, D2D_RECT_F { left: box_r.left + 7.0, top: ly, right: box_r.right - 4.0, bottom: ly + row_h }, rgba(0.99, 0.99, 1.0, 1.0));
                        }
                        // مکان‌نمای چشمک‌زن انتهای متن
                        if !rn.replace_all && (rename_blink % 1.0) < 0.6 {
                            let li = lines.len().saturating_sub(1);
                            let lw = fonts.measure_width(&fonts.body, &lines[li]);
                            let ly = box_r.top + 3.0 + li as f32 * row_h;
                            let cx = (box_r.left + 7.0 + lw).min(box_r.right - 6.0);
                            p.fill_rect(cx, ly + 1.0, cx + 1.4, ly + row_h - 2.0, with_alpha(accent, 0.98));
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

                // ۹. بستن منوی راست‌کلیک: جمع شدن نرم به سمت بالا + Fade-out
                if let Some(cc) = closing_ctx {
                    let t = (cc.start.elapsed().as_secs_f32() / CTX_CLOSE_SECS).clamp(0.0, 1.0);
                    let e = ease_out_cubic(t);
                    let a = 1.0 - e;
                    if a > 0.02 {
                        let ch = ctx_menu_height(&cc.items);
                        let cur_h = (ch * (1.0 - e * 0.82)).max(8.0);
                        let rad = (cur_h * 0.5).min(10.0);
                        let mr = D2D_RECT_F { left: cc.x, top: cc.y, right: cc.x + CTX_W, bottom: cc.y + cur_h };
                        p.draw_rr(mr, rad, with_alpha(rgba(0.075, 0.08, 0.105, 0.97), a), with_alpha(border_hi, a));
                        unsafe { ctx.PushAxisAlignedClip(&mr, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE); }
                        draw_ctx_entries(&p, fonts, &cc.items, cc.x, cc.y, CTX_W, |_| false, accent, None, 10.0, a, e * 14.0, hwnd, new_items, raw_cache, gpu_cache);
                        unsafe { ctx.PopAxisAlignedClip(); }
                    }
                }

                // ۱۰. باز شدن منوی راست‌کلیک:
                // لبه‌ی بالا دقیقاً سر جای راست‌کلیک قفل می‌مونه، قاب با bounce به پایین باز میشه،
                // و آیتم‌ها از پایین ظاهر میشن و با morph + bounce به سمت بالا میان!
                if let Some(cm) = ctx_menu {
                    let elapsed = cm.open_time.elapsed().as_secs_f32();
                    let p_raw = (elapsed / CTX_PANEL_SECS).clamp(0.0, 1.0);
                    let p_b = ease_out_back_amt(p_raw, 1.25);
                    let p_a = ease_out_cubic(p_raw);
                    let mh = ctx_menu_height(&cm.items);
                    let cur_h = (mh * p_b).max(12.0);
                    let rad = (cur_h * 0.5).min(10.0);
                    let mr = D2D_RECT_F { left: cm.x, top: cm.y, right: cm.x + CTX_W, bottom: cm.y + cur_h };

                    p.draw_rr(mr, rad, with_alpha(rgba(0.075, 0.08, 0.105, 0.97), p_a), with_alpha(border_hi, p_a));
                    p.fill_rect(mr.left + 10.0, mr.top + 0.8, mr.right - 10.0, mr.top + 1.6, with_alpha(rgba(1.0, 1.0, 1.0, 0.24), p_a));
                    unsafe { ctx.PushAxisAlignedClip(&mr, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE); }
                    draw_ctx_entries(&p, fonts, &cm.items, cm.x, cm.y, CTX_W, |i| hover == HitZone::CtxItem(i), accent, cm.open_sub, elapsed, p_a, 0.0, hwnd, new_items, raw_cache, gpu_cache);
                    unsafe { ctx.PopAxisAlignedClip(); }

                    if let Some((sr_base, sitems)) = AppState::submenu_rect(cm, w, h) {
                        let s_elapsed = cm.sub_open_time.elapsed().as_secs_f32();
                        let sp_raw = (s_elapsed / CTX_PANEL_SECS).clamp(0.0, 1.0);
                        let sp_b = ease_out_back_amt(sp_raw, 1.25);
                        let sp_a = ease_out_cubic(sp_raw);
                        let sh = sr_base.bottom - sr_base.top;
                        let s_cur_h = (sh * sp_b).max(12.0);
                        let s_rad = (s_cur_h * 0.5).min(10.0);
                        let sr = D2D_RECT_F { left: sr_base.left, top: sr_base.top, right: sr_base.right, bottom: sr_base.top + s_cur_h };
                        p.draw_rr(sr, s_rad, with_alpha(rgba(0.075, 0.08, 0.105, 0.98), sp_a), with_alpha(border_hi, sp_a));
                        p.fill_rect(sr.left + 10.0, sr.top + 0.8, sr.right - 10.0, sr.top + 1.6, with_alpha(rgba(1.0, 1.0, 1.0, 0.24), sp_a));
                        unsafe { ctx.PushAxisAlignedClip(&sr, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE); }
                        draw_ctx_entries(&p, fonts, sitems, sr_base.left, sr_base.top, SUB_W, |i| hover == HitZone::SubItem(i), accent, None, s_elapsed, sp_a, 0.0, hwnd, new_items, raw_cache, gpu_cache);
                        unsafe { ctx.PopAxisAlignedClip(); }
                    }
                }

                // ۱۱. پنجره‌ی Properties شبیه Windows Properties (تب‌بندی + نمودار درایو + Rename + Tools + Details + OK/Cancel/Apply)
                if let (Some(pd), Some(pl)) = (props_dialog.as_mut(), pl_opt.as_ref()) {
                    let raw = (pd.open_time.elapsed().as_secs_f32() / PROPS_ANIM_SECS).clamp(0.0, 1.0);
                    let b = ease_out_back_amt(raw, 1.25);
                    let a = ease_out_cubic(raw);
                    p.fill_rect(0.0, 0.0, w, h, rgba(0.0, 0.0, 0.0, 0.34 * a));

                    let scale = 0.94 + 0.06 * b;
                    let (cx, cy) = ((pl.win.left + pl.win.right) * 0.5, (pl.win.top + pl.win.bottom) * 0.5);
                    let (hw, hh) = ((pl.win.right - pl.win.left) * 0.5 * scale, (pl.win.bottom - pl.win.top) * 0.5 * scale);
                    let frame_r = D2D_RECT_F { left: cx - hw, top: cy - hh, right: cx + hw, bottom: cy + hh };

                    // قاب اصلی پنجره
                    p.draw_rr(frame_r, 10.0, with_alpha(rgba(0.095, 0.10, 0.125, 0.98), a), with_alpha(rgba(1.0, 1.0, 1.0, 0.22), a));
                    p.fill_rect(frame_r.left + 12.0, frame_r.top + 0.8, frame_r.right - 12.0, frame_r.top + 1.6, with_alpha(rgba(1.0, 1.0, 1.0, 0.24), a));

                    // فقط وقتی تقریباً باز شده محتوا رو کامل داخل قاب کلیپ و رندر می‌کنیم
                    unsafe { ctx.PushAxisAlignedClip(&frame_r, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE); }

                    // نوار عنوان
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
                    draw_entry_visual(hwnd, &p, raw_cache, gpu_cache, &fake_entry, pl.win.left + 12.0, pl.win.top + 10.0, 16.0, a, false);
                    p.text(&format!("{} Properties", pd.name), &fonts.small, D2D_RECT_F { left: pl.win.left + 35.0, top: pl.win.top, right: pl.close.left - 8.0, bottom: pl.win.top + PROPS_TITLE_H }, with_alpha(text_hi, a));
                    if hover == HitZone::PropsClose {
                        p.fill_rr(pl.close, 5.0, with_alpha(rgba(0.84, 0.18, 0.16, 0.92), a));
                    }
                    p.text(IC_CLOSE, &fonts.icon_win, pl.close, with_alpha(text_mid, a));

                    // نوار تب‌ها (General | Tools | Details) متصل به کادر اصلی
                    let body_bg = rgba(0.125, 0.13, 0.16, 0.96);
                    let body_brd = rgba(1.0, 1.0, 1.0, 0.13);
                    for (idx, &(tid, lbl, tr)) in pl.tabs.iter().enumerate() {
                        let active = pd.tab == tid;
                        let hov = hover == HitZone::PropsTab(idx);
                        if active {
                            let active_r = D2D_RECT_F { left: tr.left, top: tr.top - 2.0, right: tr.right, bottom: tr.bottom + 2.0 };
                            p.draw_rr(active_r, 5.0, with_alpha(body_bg, a), with_alpha(body_brd, a));
                            // خط تاکیدی ظریف بالای تب فعال
                            p.fill_rect(active_r.left + 6.0, active_r.top + 1.0, active_r.right - 6.0, active_r.top + 3.0, with_alpha(accent, a));
                        } else {
                            let inactive_r = D2D_RECT_F { left: tr.left, top: tr.top + 1.0, right: tr.right, bottom: tr.bottom - 2.0 };
                            p.draw_rr(inactive_r, 5.0, with_alpha(if hov { rgba(1.0, 1.0, 1.0, 0.09) } else { rgba(1.0, 1.0, 1.0, 0.04) }, a), with_alpha(rgba(1.0, 1.0, 1.0, 0.08), a));
                        }
                        p.text(lbl, &fonts.center_small, D2D_RECT_F { left: tr.left, top: tr.top, right: tr.right, bottom: tr.bottom - 2.0 }, with_alpha(if active { text_hi } else { text_mid }, a));
                    }

                    // بدنه‌ی تب
                    p.draw_rr(pl.body, 6.0, with_alpha(body_bg, a), with_alpha(body_brd, a));
                    // پاک‌کردن خط جداکننده زیر تب فعال
                    // پاک‌کردن خط جداکننده زیر تب فعال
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
                            // آیکون + فیلد نام
                            draw_entry_visual(hwnd, &p, raw_cache, gpu_cache, &fake_entry, bx + 14.0, by + 15.0, 38.0, a, false);
                            let name_focused = !pd.is_drive && pd.editing_name;
                            p.draw_rr(
                                pl.name_box,
                                4.0,
                                with_alpha(if pd.is_drive { rgba(1.0, 1.0, 1.0, 0.03) } else if name_focused { rgba(0.06, 0.07, 0.095, 0.98) } else { rgba(1.0, 1.0, 1.0, 0.06) }, a),
                                with_alpha(if name_focused { accent } else { border }, a),
                            );
                            let name_txt_r = D2D_RECT_F { left: pl.name_box.left + 8.0, top: pl.name_box.top, right: pl.name_box.right - 8.0, bottom: pl.name_box.bottom };
                            if name_focused {
                                if pd.name_replace_all && !pd.name_input.is_empty() {
                                    let tw = fonts.measure_width(&fonts.small, &pd.name_input).min(name_txt_r.right - name_txt_r.left);
                                    p.fill_rr(D2D_RECT_F { left: name_txt_r.left - 2.0, top: name_txt_r.top + 5.0, right: name_txt_r.left + tw + 3.0, bottom: name_txt_r.bottom - 5.0 }, 2.0, with_alpha(rgba(0.0, 0.47, 0.84, 0.92), a));
                                    p.text(&pd.name_input, &fonts.small, name_txt_r, with_alpha(text_hi, a));
                                } else {
                                    p.text(&format!("{}|", pd.name_input), &fonts.small, name_txt_r, with_alpha(text_hi, a));
                                }
                            } else {
                                p.text(&pd.name_input, &fonts.small, name_txt_r, with_alpha(if pd.is_drive { text_mid } else { text_hi }, a));
                            }
                            row_divider(by + 64.0);

                            if pd.is_drive {
                                let used = pd.drive_total.saturating_sub(pd.drive_free);
                                let ratio = if pd.drive_total > 0 { (used as f32 / pd.drive_total as f32).clamp(0.0, 1.0) } else { 0.0 };
                                let used_col = if ratio > 0.90 { rgba(0.95, 0.30, 0.32, 1.0) } else { rgba(0.14, 0.57, 0.96, 1.0) };
                                let free_col = rgba(0.35, 0.39, 0.46, 1.0);

                                draw_kv("Type:", &pd.drive_type, by + 72.0);
                                draw_kv("File system:", &pd.file_system, by + 96.0);
                                row_divider(by + 124.0);

                                // مربع رنگی Used / Free / Capacity شبیه ویندوز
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

                                // آپلود و رسم نمودار دونات آنتی‌الیاس (4x supersampled)
                                if pd.donut_gpu.is_none() {
                                    if let Some(raw_px) = &pd.donut_raw {
                                        let props = D2D1_BITMAP_PROPERTIES {
                                            pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
                                            dpiX: 96.0,
                                            dpiY: 96.0,
                                        };
                                        pd.donut_gpu = unsafe { ctx.CreateBitmap(D2D_SIZE_U { width: 160, height: 160 }, Some(raw_px.as_ptr() as *const _), 160 * 4, &props).ok() };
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
                                draw_props_button(&p, fonts, pl.cleanup_btn, "Disk Cleanup", hover == HitZone::PropsDiskCleanup, true, false, accent, border_hi, a);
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
                                draw_props_checkbox(&p, fonts, pl.ro, "Read-only", (pd.pending_attrs & FILE_ATTRIBUTE_READONLY.0) != 0, hover == HitZone::PropsToggleRO, accent, border_hi, hover_bg, with_alpha(text_hi, a), a);
                                draw_props_checkbox(&p, fonts, pl.hid, "Hidden", (pd.pending_attrs & FILE_ATTRIBUTE_HIDDEN.0) != 0, hover == HitZone::PropsToggleHidden, accent, border_hi, hover_bg, with_alpha(text_hi, a), a);
                                draw_props_checkbox(&p, fonts, pl.arc, "Archive", (pd.pending_attrs & FILE_ATTRIBUTE_ARCHIVE.0) != 0, hover == HitZone::PropsToggleArchive, accent, border_hi, hover_bg, with_alpha(text_hi, a), a);
                                p.text("(Read-only applies to files in folder)", &fonts.small, D2D_RECT_F { left: bx + 108.0, top: by + 348.0, right: bx + bw - 14.0, bottom: by + 370.0 }, with_alpha(text_dim, a));
                            } else {
                                draw_kv("Type of file:", &pd.kind, by + 74.0);
                                p.text("Opens with:", &fonts.small, D2D_RECT_F { left: bx + 14.0, top: by + 100.0, right: bx + 106.0, bottom: by + 124.0 }, with_alpha(text_dim, a));
                                p.text("Default app", &fonts.small, D2D_RECT_F { left: bx + 108.0, top: by + 100.0, right: pl.change_open_with.left - 8.0, bottom: by + 124.0 }, with_alpha(text_hi, a));
                                draw_props_button(&p, fonts, pl.change_open_with, "Change…", hover == HitZone::PropsChangeOpenWith, true, false, accent, border_hi, a);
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
                                draw_props_checkbox(&p, fonts, pl.ro, "Read-only", (pd.pending_attrs & FILE_ATTRIBUTE_READONLY.0) != 0, hover == HitZone::PropsToggleRO, accent, border_hi, hover_bg, with_alpha(text_hi, a), a);
                                draw_props_checkbox(&p, fonts, pl.hid, "Hidden", (pd.pending_attrs & FILE_ATTRIBUTE_HIDDEN.0) != 0, hover == HitZone::PropsToggleHidden, accent, border_hi, hover_bg, with_alpha(text_hi, a), a);
                                draw_props_checkbox(&p, fonts, pl.arc, "Archive", (pd.pending_attrs & FILE_ATTRIBUTE_ARCHIVE.0) != 0, hover == HitZone::PropsToggleArchive, accent, border_hi, hover_bg, with_alpha(text_hi, a), a);
                            }
                        }
                        PropsTab::Tools => {
                            let card1 = D2D_RECT_F { left: bx + 14.0, top: by + 18.0, right: bx + bw - 14.0, bottom: by + 142.0 };
                            p.draw_rr(card1, 6.0, with_alpha(rgba(1.0, 1.0, 1.0, 0.03), a), with_alpha(border, a));
                            p.text("Error checking", &fonts.semi, D2D_RECT_F { left: card1.left + 14.0, top: card1.top + 10.0, right: card1.right - 14.0, bottom: card1.top + 32.0 }, with_alpha(text_hi, a));
                            p.text(&format!("This option will check drive ({}) for file system errors using chkdsk.", pd.drive_letter), &fonts.small, D2D_RECT_F { left: card1.left + 14.0, top: card1.top + 36.0, right: card1.right - 14.0, bottom: card1.top + 76.0 }, with_alpha(text_mid, a));
                            draw_props_button(&p, fonts, pl.check_btn, "Check", hover == HitZone::PropsCheckDrive, true, false, accent, border_hi, a);

                            let card2 = D2D_RECT_F { left: bx + 14.0, top: by + 158.0, right: bx + bw - 14.0, bottom: by + 282.0 };
                            p.draw_rr(card2, 6.0, with_alpha(rgba(1.0, 1.0, 1.0, 0.03), a), with_alpha(border, a));
                            p.text("Optimize and defragment drive", &fonts.semi, D2D_RECT_F { left: card2.left + 14.0, top: card2.top + 10.0, right: card2.right - 14.0, bottom: card2.top + 32.0 }, with_alpha(text_hi, a));
                            p.text("Optimizing your computer's drives can help it run more efficiently.", &fonts.small, D2D_RECT_F { left: card2.left + 14.0, top: card2.top + 36.0, right: card2.right - 14.0, bottom: card2.top + 76.0 }, with_alpha(text_mid, a));
                            draw_props_button(&p, fonts, pl.optimize_btn, "Optimize", hover == HitZone::PropsOptimizeDrive, true, false, accent, border_hi, a);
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
                                rows.push(("Label", pd.name_input.clone(), false));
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

                            unsafe { ctx.PushAxisAlignedClip(&D2D_RECT_F { left: table_r.left + 1.0, top: table_r.top + 27.0, right: table_r.right - 1.0, bottom: table_r.bottom - 1.0 }, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE); }
                            let mut ry = table_r.top + 27.0;
                            let mut zebra = false;
                            for (k, v, is_hdr) in rows {
                                if ry > table_r.bottom { break; }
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
                            unsafe { ctx.PopAxisAlignedClip(); }
                        }
                    }

                    // دکمه‌های استاندارد پایین: OK | Cancel | Apply
                    let dirty = pd.is_dirty();
                    draw_props_button(&p, fonts, pl.ok, "OK", hover == HitZone::PropsOk, true, true, accent, border_hi, a);
                    draw_props_button(&p, fonts, pl.cancel, "Cancel", hover == HitZone::PropsCancel, true, false, accent, border_hi, a);
                    draw_props_button(&p, fonts, pl.apply, "Apply", hover == HitZone::PropsApply, dirty, false, accent, border_hi, a);

                    unsafe { ctx.PopAxisAlignedClip(); }
                }
            };

            match &mut state.backend {
                RenderBackend::Classic(classic) => { if classic.render(hwnd, draw_all) { state.thumb_gpu_cache.clear(); if let Some(pd) = &mut state.props_dialog { pd.donut_gpu = None; } } }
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
    let (mut file_to_open, mut clip_text, mut delete_target, mut term_target) = (None, None, None, None);
    APP.with(|cell| {
        if let Some(state) = cell.borrow_mut().as_mut() {
            match action {
                CtxAction::Open => { if target_is_dir { state.navigate_active(&target_path, true, 1.0); } else { file_to_open = Some(target_path); } }
                CtxAction::OpenNewTab => state.add_tab_at(&target_path),
                CtxAction::OpenTerminal => term_target = Some(target_path),
                CtxAction::Cut => state.file_clip = Some((vec![target_path], true)),
                CtxAction::Copy => state.file_clip = Some((vec![target_path], false)),
                CtxAction::CopyPath => clip_text = Some(target_path),
                CtxAction::Delete => delete_target = Some(target_path),
                CtxAction::Properties => {
                    if target_path != THIS_PC_PATH {
                        state.dragging_props = None;
                        state.props_dialog = Some(build_props_dialog(hwnd, &target_path));
                    }
                }
                CtxAction::Paste => if let Some((srcs, is_cut)) = state.file_clip.clone() { let dest = state.tab().current_path.clone(); paste_files(&dest, &srcs, is_cut); if is_cut { state.file_clip = None; } let (sb, sa) = (state.sort_by, state.sort_asc); state.tab_mut().refresh(sb, sa); state.clamp_active_scroll(); },
                CtxAction::NewFolder => { let dir = state.tab().current_path.clone(); if let Some(new_name) = create_new_folder(&dir) { let (sb, sa) = (state.sort_by, state.sort_asc); state.tab_mut().refresh(sb, sa); let tab = state.tab_mut(); if let Some(pos) = tab.filtered.iter().position(|&ei| tab.entries[ei].name == new_name) { tab.selected = Some(pos); } } }
                CtxAction::Rename => {
                    let fidx = state.tab().selected.unwrap_or(0);
                    state.begin_rename(fidx);
                }
                CtxAction::NewShortcut => { let dir = state.tab().current_path.clone(); create_new_shortcut(&dir); }
                CtxAction::NewShellItem(idx) => {
                    let dir = state.tab().current_path.clone();
                    if let Some(ni) = state.new_items.get(idx).cloned() {
                        if let Some(new_name) = create_from_shell_new(&dir, &ni) {
                            let (sb, sa) = (state.sort_by, state.sort_asc);
                            state.tab_mut().refresh(sb, sa);
                            let tab = state.tab_mut();
                            if let Some(pos) = tab.filtered.iter().position(|&ei| tab.entries[ei].name == new_name) { tab.selected = Some(pos); }
                        }
                    }
                }
                CtxAction::Refresh => { state.drives = load_drives(); state.new_items = load_shell_new_items(); state.thumb_raw_cache.clear(); state.thumb_gpu_cache.clear(); let (sb, sa) = (state.sort_by, state.sort_asc); state.tab_mut().refresh(sb, sa); state.clamp_active_scroll(); state.trigger_nav_anim(1.0); }
                CtxAction::SetView(vm) => state.set_view_mode(vm),
                CtxAction::SetSort(sb) => { state.sort_by = sb; let sa = state.sort_asc; state.tab_mut().apply_sort(sb, sa); }
                CtxAction::ToggleSortAsc => { state.sort_asc = !state.sort_asc; let (sb, sa) = (state.sort_by, state.sort_asc); state.tab_mut().apply_sort(sb, sa); }
            }
        }
    });
    if let Some(p) = file_to_open { open_with_windows(hwnd, &p); }
    if let Some(p) = term_target { open_in_terminal(&p); }
    if let Some(txt) = clip_text { copy_to_clipboard(hwnd, &txt); }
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
        WM_NCACTIVATE => { if unsafe { !IsIconic(hwnd).as_bool() } { return LRESULT(1); } unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) } }
        WM_NCHITTEST => {
            let mut pt = POINT { x: (lparam.0 & 0xFFFF) as i16 as i32, y: ((lparam.0 >> 16) & 0xFFFF) as i16 as i32 };
            unsafe { let _ = ScreenToClient(hwnd, &mut pt); }
            let mut rc = RECT::default(); unsafe { let _ = GetClientRect(hwnd, &mut rc); }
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
            let res = PROPS_OUT.lock().ok().and_then(|mut g| g.take());
            if let Some(r) = res {
                if PROPS_GEN.load(Ordering::Relaxed) == r.generation {
                    APP.with(|cell| {
                        if let Some(s) = cell.borrow_mut().as_mut() {
                            if let Some(pd) = &mut s.props_dialog {
                                pd.size_bytes = r.size;
                                pd.size_on_disk = r.size_on_disk;
                                pd.files_count = r.files;
                                pd.folders_count = r.folders;
                                pd.calculating = false;
                            }
                        }
                    });
                    repaint(hwnd);
                }
            }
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
            } else if tid == TIMER_SEARCH { unsafe { let _ = KillTimer(Some(hwnd), TIMER_SEARCH); } trigger_auto_search(hwnd); }
            LRESULT(0)
        }
        WM_SEARCH_UPDATE => { sync_search_results(false); repaint(hwnd); LRESULT(0) }
        WM_SEARCH_DONE => { sync_search_results(true); repaint(hwnd); LRESULT(0) }
        WM_ERASEBKGND => LRESULT(1),
        WM_SIZE => {
            let (width, height) = ((lparam.0 & 0xFFFF) as u32, ((lparam.0 >> 16) & 0xFFFF) as u32);
            if width > 0 && height > 0 {
                APP.with(|cell| { if let Some(state) = cell.borrow_mut().as_mut() { state.width = width as f32; state.height = height as f32; state.clamp_active_scroll(); match &mut state.backend { RenderBackend::Classic(c) => c.resize(width, height), RenderBackend::MeGlass(mg) => mg.resize(width, height) } } });
                repaint(hwnd);
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let (x, y) = ((lparam.0 & 0xFFFF) as i16 as f32, ((lparam.0 >> 16) & 0xFFFF) as i16 as f32);
            let mut need = false;
            APP.with(|cell| {
                if let Some(state) = cell.borrow_mut().as_mut() {
                    if let Some((ox, oy)) = state.dragging_props {
                        if let Some(pd) = &mut state.props_dialog {
                            pd.pos = Some((x - ox, y - oy));
                            need = true;
                        }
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
                    if s.dragging_props.take().is_some() { released = true; }
                    if s.dragging_slider.take().is_some() {
                        save_config(s.theme, s.view_mode, &s.tab().current_path, &s.glass);
                        released = true;
                    }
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
                    if state.props_dialog.is_some() { return; }
                    state.close_ctx_menu(); state.settings_open = false; let (sb, sa) = (state.sort_by, state.sort_asc);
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
                    if state.props_dialog.is_some() { return; }
                    state.focus = FocusField::None;
                    match state.hit_test_base(x, y) {
                        HitZone::FileRow(i) => { if state.rename.is_some() { state.commit_rename(); } state.tab_mut().selected = Some(i); if let Some(e) = state.tab().selected_entry() { let (p, d) = (e.full_path.clone(), e.is_dir); state.open_context_menu(x, y, p, d, false); } }
                        HitZone::ThisPcFolder(i) => { state.tab_mut().pc_selected = Some(PcSelection::Folder(i)); if let Some(f) = state.quick_folders.get(i) { let p = f.path.clone(); state.open_context_menu(x, y, p, true, false); } }
                        HitZone::ThisPcDrive(i) => { state.tab_mut().pc_selected = Some(PcSelection::Drive(i)); if let Some(d) = state.drives.get(i) { let p = d.path.clone(); state.open_context_menu(x, y, p, true, false); } }
                        _ => { let mc = state.main_card_rect(); if AppState::in_rect(mc, x, y) { let p = state.tab().current_path.clone(); state.open_context_menu(x, y, p, true, true); } else { state.close_ctx_menu(); } }
                    }
                    if state.ctx_menu.is_some() { state.request_new_icons(hwnd); }
                }
            });
            ensure_anim_timer(hwnd); repaint(hwnd); LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let (x, y) = ((lparam.0 & 0xFFFF) as i16 as f32, ((lparam.0 >> 16) & 0xFFFF) as i16 as f32);
            let (mut new_chrome, mut do_relaunch, mut do_toggle_shot, mut capture_mouse) = (None, false, false, false);
            let mut win_action: Option<WinAction> = None;
            let mut pending_ctx: Option<(CtxAction, String, bool)> = None;
            let (mut open_with_path, mut cleanup_letter, mut check_letter, mut do_optimize) = (None, None, None, false);

            APP.with(|cell| {
                if let Some(state) = cell.borrow_mut().as_mut() {
                    if state.rename.is_some() {
                        // کلیک بیرون از کادر ویرایش → نام ذخیره می‌شود
                        let in_box = match state.rename.as_ref() {
                            Some(rn) => {
                                let lay = state.view_layout();
                                let r = lay.item_rect(rn.fidx, state.tab().scroll);
                                let by = if matches!(state.view_mode, ViewMode::Details | ViewMode::SmallIcons | ViewMode::List) { (r.top + r.bottom) * 0.5 - 12.0 } else { r.top + (r.bottom - r.top) * 0.66 };
                                x >= r.left + 4.0 && x <= r.right - 4.0 && y >= by && y <= by + 24.0
                            }
                            None => false,
                        };
                        if !in_box { state.commit_rename(); }
                    }
                    if let Some(pl) = state.props_layout() {
                        let hit = state.hit_test(x, y);
                        match hit {
                            HitZone::PropsClose | HitZone::PropsCancel => state.close_props_dialog(),
                            HitZone::PropsOk => {
                                apply_props_changes(state);
                                state.close_props_dialog();
                            }
                            HitZone::PropsApply => apply_props_changes(state),
                            HitZone::PropsTab(idx) => {
                                if let Some(&(tid, _, _)) = pl.tabs.get(idx) {
                                    if let Some(pd) = &mut state.props_dialog {
                                        pd.tab = tid;
                                        pd.editing_name = false;
                                        pd.name_replace_all = false;
                                    }
                                }
                            }
                            HitZone::PropsNameBox => {
                                if let Some(pd) = &mut state.props_dialog {
                                    if !pd.is_drive {
                                        pd.editing_name = true;
                                        pd.name_replace_all = true;
                                    }
                                }
                            }
                            HitZone::PropsChangeOpenWith => {
                                if let Some(pd) = &state.props_dialog {
                                    open_with_path = Some(pd.path.clone());
                                }
                            }
                            HitZone::PropsToggleRO => if let Some(pd) = &mut state.props_dialog { pd.pending_attrs ^= FILE_ATTRIBUTE_READONLY.0; },
                            HitZone::PropsToggleHidden => if let Some(pd) = &mut state.props_dialog { pd.pending_attrs ^= FILE_ATTRIBUTE_HIDDEN.0; },
                            HitZone::PropsToggleArchive => if let Some(pd) = &mut state.props_dialog { pd.pending_attrs ^= FILE_ATTRIBUTE_ARCHIVE.0; },
                            HitZone::PropsDiskCleanup => if let Some(pd) = &state.props_dialog { cleanup_letter = Some(pd.drive_letter.clone()); },
                            HitZone::PropsCheckDrive => if let Some(pd) = &state.props_dialog { check_letter = Some(pd.drive_letter.clone()); },
                            HitZone::PropsOptimizeDrive => do_optimize = true,
                            _ => {
                                if let Some(pd) = &mut state.props_dialog {
                                    pd.editing_name = false;
                                    pd.name_replace_all = false;
                                }
                                if AppState::in_rect(pl.title, x, y) {
                                    state.dragging_props = Some((x - pl.win.left, y - pl.win.top));
                                    capture_mouse = true;
                                } else if !AppState::in_rect(pl.win, x, y) {
                                    // فقط وقتی تغییری ذخیره نشده با کلیک بیرون بسته میشه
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
                        HitZone::CtxItem(i) => if let Some(cm) = &mut state.ctx_menu { match cm.items.get(i).cloned() { Some(CtxEntry::Item { action, enabled: true, .. }) => { let (tp, td) = (cm.target_path.clone(), cm.target_is_dir); state.close_ctx_menu(); pending_ctx = Some((action, tp, td)); } Some(CtxEntry::Submenu { .. }) => { cm.open_sub = Some(i); cm.sub_open_time = Instant::now(); } _ => {} } },
                        HitZone::SubItem(si) => {
                            let picked = state.ctx_menu.as_ref().and_then(|cm| {
                                let oi = cm.open_sub?;
                                let CtxEntry::Submenu { items, .. } = cm.items.get(oi)? else { return None };
                                let CtxEntry::Item { action, enabled: true, .. } = items.get(si)? else { return None };
                                Some((*action, cm.target_path.clone(), cm.target_is_dir))
                            });
                            if let Some(p) = picked {
                                state.close_ctx_menu();
                                pending_ctx = Some(p);
                            }
                        }
                        HitZone::BtnShot => do_toggle_shot = true,
                        HitZone::QuickViewDetails => state.set_view_mode(ViewMode::Details),
                        HitZone::QuickViewLarge => state.set_view_mode(ViewMode::LargeIcons),
                        HitZone::ThemeBtn | HitZone::SidebarSettings => { state.close_ctx_menu(); state.settings_open = !state.settings_open; state.focus = FocusField::None; }
                        HitZone::ThemePreset(i) => {
                            let chosen = ALL_THEMES[i]; let switching_engine = chosen.is_meglass() != state.theme.is_meglass();
                            state.theme = chosen; save_config(chosen, state.view_mode, &state.tab().current_path, &state.glass);
                            if switching_engine { do_relaunch = true; } else { new_chrome = Some((chosen, state.shot_mode)); }
                        }
                        HitZone::PanelSlider(i) => { state.dragging_slider = Some(i); state.update_slider(i, x); capture_mouse = true; }
                        HitZone::AddrRecent(i) => if let Some(p) = state.recent_paths.get(i).cloned() { state.navigate_active(&p, true, 1.0); state.focus = FocusField::None; },
                        HitZone::AddrClear => { state.addr_input.clear(); state.addr_replace_all = false; state.focus = FocusField::Address; }
                        other => {
                            state.close_ctx_menu();
                            if state.settings_open && !AppState::in_rect(state.panel_rect(), x, y) { state.settings_open = false; }
                            match other {
                                HitZone::Tab(i) => state.switch_tab(i),
                                HitZone::TabClose(i) => state.close_tab(i),
                                HitZone::TabAdd => state.add_tab_at(THIS_PC_PATH),
                                HitZone::BtnBack => { state.focus = FocusField::None; let (sb, sa) = (state.sort_by, state.sort_asc); if state.tab_mut().go_back(sb, sa) { state.trigger_nav_anim(-1.0); } }
                                HitZone::BtnForward => { state.focus = FocusField::None; let (sb, sa) = (state.sort_by, state.sort_asc); if state.tab_mut().go_forward(sb, sa) { state.trigger_nav_anim(1.0); } }
                                HitZone::BtnUp => { state.focus = FocusField::None; let (sb, sa) = (state.sort_by, state.sort_asc); if state.tab_mut().go_up(sb, sa) { state.trigger_nav_anim(-1.0); } }
                                HitZone::BtnRefresh => { state.drives = load_drives(); state.new_items = load_shell_new_items(); state.thumb_raw_cache.clear(); state.thumb_gpu_cache.clear(); let (sb, sa) = (state.sort_by, state.sort_asc); state.tab_mut().refresh(sb, sa); state.clamp_active_scroll(); state.trigger_nav_anim(1.0); }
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
                                HitZone::FileRow(i) => {
                                    let now = Instant::now();
                                    let already_selected = state.tab().selected == Some(i);
                                    let was_recent = state.last_click.map(|(li, t)| li == i && now.duration_since(t) < std::time::Duration::from_millis(700)).unwrap_or(false);
                                    state.focus = FocusField::None;
                                    if state.rename.is_some() { state.commit_rename(); }
                                    state.tab_mut().selected = Some(i);
                                    if already_selected && was_recent {
                                        // دو کلیک آرام پشت سر هم روی همان آیتم → تغییر نام
                                        let on_name = state.rename_hit_name(i, x, y);
                                        if on_name { state.begin_rename(i); }
                                    }
                                    state.last_click = Some((i, now));
                                }
                                HitZone::ListEmpty => { state.focus = FocusField::None; let tab = state.tab_mut(); tab.selected = None; tab.pc_selected = None; }
                                HitZone::None => { state.focus = FocusField::None; let tab = state.tab_mut(); tab.selected = None; tab.pc_selected = None; }
                                _ => {}
                            }
                        }
                    }
                }
            });

            if let Some(p) = open_with_path { open_with_picker(&p); }
            if let Some(d) = cleanup_letter { launch_disk_cleanup(&d); }
            if let Some(d) = check_letter { launch_disk_check(hwnd, &d); }
            if do_optimize { launch_disk_optimize(); }
            if let Some(act) = win_action {
                unsafe { match act { WinAction::Minimize => { let _ = ShowWindow(hwnd, SW_MINIMIZE); }, WinAction::MaxToggle => { if IsZoomed(hwnd).as_bool() { let _ = ShowWindow(hwnd, SW_RESTORE); } else { let _ = ShowWindow(hwnd, SW_MAXIMIZE); } }, WinAction::Close => { let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)); } } }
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
                    if !state.settings_open && state.ctx_menu.is_none() && state.props_dialog.is_none() {
                        match state.hit_test_base(x, y) {
                            HitZone::ThisPcFolder(i) => if let Some(f) = state.quick_folders.get(i) { let p = f.path.clone(); state.navigate_active(&p, true, 1.0); },
                            HitZone::ThisPcDrive(i) => if let Some(d) = state.drives.get(i) { let p = d.path.clone(); state.navigate_active(&p, true, 1.0); },
                            HitZone::FileRow(i) => {
                                let on_name = state.rename_hit_name(i, x, y);
                                let renaming_this = state.rename.as_ref().map(|r| r.fidx == i).unwrap_or(false);
                                if renaming_this && on_name {
                                    // در حال ویرایش نام روی همین آیتم → باز نکن
                                    state.tab_mut().selected = Some(i);
                                } else {
                                    state.tab_mut().selected = Some(i);
                                    if let Some(entry) = state.tab().selected_entry() { let target = entry.full_path.clone(); if entry.is_dir { state.navigate_active(&target, true, 1.0); } else { file_to_open = Some(target); } }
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
            APP.with(|cell| { if let Some(state) = cell.borrow_mut().as_mut() { if !state.settings_open && state.ctx_menu.is_none() && state.props_dialog.is_none() { let step = match state.view_mode { ViewMode::List => 112.0, ViewMode::ExtraLargeIcons | ViewMode::LargeIcons => 90.0, _ => 72.0 }; state.tab_mut().scroll -= (delta / 120.0) * step; state.clamp_active_scroll(); } } });
            repaint(hwnd); LRESULT(0)
        }
        WM_KILLFOCUS => { APP.with(|cell| { if let Some(state) = cell.borrow_mut().as_mut() { if state.rename.is_some() { state.commit_rename(); } } }); repaint(hwnd); LRESULT(0) }
        WM_CHAR => {
            if let Some(ch) = char::from_u32(wparam.0 as u32) {
                if !ch.is_control() {
                    let mut should_search = false;
                    APP.with(|cell| {
                        if let Some(state) = cell.borrow_mut().as_mut() {
                            if state.rename.is_some() {
                                if let Some(rn) = &mut state.rename {
                                    if !matches!(ch, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                                        if rn.replace_all { rn.input.clear(); rn.replace_all = false; }
                                        rn.input.push(ch);
                                        state.rename_blink = Instant::now();
                                    }
                                }
                                return;
                            }
                            if let Some(pd) = &mut state.props_dialog {
                                if !pd.is_drive && pd.editing_name && !matches!(ch, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                                    if pd.name_replace_all {
                                        pd.name_input.clear();
                                        pd.name_replace_all = false;
                                    }
                                    pd.name_input.push(ch);
                                }
                                return;
                            }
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
        WM_SYSKEYDOWN => {
            if VIRTUAL_KEY(wparam.0 as u16) == VK_RETURN {
                let target = APP.with(|cell| {
                    cell.borrow().as_ref().and_then(|s| {
                        if s.tab().is_this_pc() && !s.tab().recursive_active {
                            match s.tab().pc_selected {
                                Some(PcSelection::Folder(i)) => s.quick_folders.get(i).map(|f| (f.path.clone(), true)),
                                Some(PcSelection::Drive(i)) => s.drives.get(i).map(|d| (d.path.clone(), true)),
                                None => None,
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
                    if state.rename.is_some() {
                        match vk {
                            VK_ESCAPE => state.cancel_rename(),
                            VK_RETURN => state.commit_rename(),
                            VK_BACK => {
                                if let Some(rn) = &mut state.rename {
                                    if rn.replace_all { rn.input.clear(); rn.replace_all = false; } else { rn.input.pop(); }
                                }
                                state.rename_blink = Instant::now();
                            }
                            _ if ctrl && vk.0 == 0x41 => { if let Some(rn) = &mut state.rename { rn.replace_all = true; } state.rename_blink = Instant::now(); }
                            _ => {}
                        }
                        return;
                    }
                    if state.props_dialog.is_some() {
                        match vk {
                            VK_ESCAPE => state.close_props_dialog(),
                            VK_RETURN => {
                                apply_props_changes(state);
                                state.close_props_dialog();
                            }
                            VK_BACK => {
                                if let Some(pd) = &mut state.props_dialog {
                                    if !pd.is_drive && pd.editing_name {
                                        if pd.name_replace_all {
                                            pd.name_input.clear();
                                            pd.name_replace_all = false;
                                        } else {
                                            pd.name_input.pop();
                                        }
                                    }
                                }
                            }
                            _ if ctrl && vk.0 == 0x41 => {
                                if let Some(pd) = &mut state.props_dialog {
                                    if !pd.is_drive && pd.editing_name {
                                        pd.name_replace_all = true;
                                    }
                                }
                            }
                            _ => {}
                        }
                        return;
                    }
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
                                    VK_ESCAPE => { state.settings_open = false; state.close_ctx_menu(); }
                                    VK_DELETE => if let Some(e) = state.tab().selected_entry() { pending_ctx = Some((CtxAction::Delete, e.full_path.clone(), e.is_dir)); },
                                    VK_RIGHT if count > 0 => { let step = if lay.col_major { lay.rows } else { 1 }; state.tab_mut().selected = Some(state.tab().selected.map(|i| (i + step).min(count - 1)).unwrap_or(0)); }
                                    VK_LEFT if count > 0 => { let step = if lay.col_major { lay.rows } else { 1 }; state.tab_mut().selected = Some(state.tab().selected.map(|i| i.saturating_sub(step)).unwrap_or(0)); }
                                    VK_DOWN if count > 0 => { let step = if lay.col_major { 1 } else { lay.cols }; state.tab_mut().selected = Some(state.tab().selected.map(|i| (i + step).min(count - 1)).unwrap_or(0)); }
                                    VK_UP if count > 0 => { let step = if lay.col_major { 1 } else { lay.cols }; state.tab_mut().selected = Some(state.tab().selected.map(|i| i.saturating_sub(step)).unwrap_or(0)); }
                                    VK_RETURN => {
                                        if state.tab().is_this_pc() && !state.tab().recursive_active { match state.tab().pc_selected { Some(PcSelection::Folder(i)) => if let Some(f) = state.quick_folders.get(i) { let p = f.path.clone(); state.navigate_active(&p, true, 1.0); }, Some(PcSelection::Drive(i)) => if let Some(d) = state.drives.get(i) { let p = d.path.clone(); state.navigate_active(&p, true, 1.0); }, None => {} } }
                                        else if let Some(entry) = state.tab().selected_entry() { pending_ctx = Some((CtxAction::Open, entry.full_path.clone(), entry.is_dir)); }
                                    }
                                    VK_BACK => { let (sb, sa) = (state.sort_by, state.sort_asc); if state.tab_mut().go_up(sb, sa) { state.trigger_nav_anim(-1.0); } }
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