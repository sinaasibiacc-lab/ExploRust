use std::{
    env, fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use windows::Win32::{
    Foundation::FILETIME,
    Graphics::{
        Direct2D::Common::D2D1_COLOR_F,
        Dwm::{DWM_SYSTEMBACKDROP_TYPE, DWMSBT_NONE, DWMSBT_TABBEDWINDOW, DWMSBT_TRANSIENTWINDOW},
    },
};

use crate::meglass::MeGlassParams;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn FileTimeToLocalFileTime(lp_file_time: *const FILETIME, lp_local_file_time: *mut FILETIME) -> i32;
}

// ===== ثابت‌های عمومی و پیام‌های پنجره =====
pub const THIS_PC_PATH: &str = "This PC";
pub const WM_SEARCH_UPDATE: u32 = 0x8000 + 1;
pub const WM_SEARCH_DONE: u32 = 0x8000 + 2;
pub const WM_PROPS_READY: u32 = 0x8000 + 4;
pub const CF_UNICODETEXT_FMT: u32 = 13;
pub const XBUTTON1_VAL: u16 = 0x0001;
pub const XBUTTON2_VAL: u16 = 0x0002;
pub const TIMER_FRAME: usize = 1;
pub const TIMER_ANIM: usize = 2;
pub const TIMER_SEARCH: usize = 3;
pub const TIMER_CARET: usize = 4;

// ===== ابعاد رابط کاربری =====
pub const TAB_BAR_H: f32 = 42.0;
pub const NAV_BAR_H: f32 = 46.0;
pub const TOP_H: f32 = TAB_BAR_H + NAV_BAR_H;
pub const WIN_BTN_W: f32 = 46.0;
pub const WIN_CTRLS_W: f32 = WIN_BTN_W * 3.0;
pub const SIDEBAR_W: f32 = 216.0;
pub const CMD_BAR_H: f32 = 42.0;
pub const HEADER_H: f32 = 32.0;
pub const STATUS_H: f32 = 30.0;
pub const THEME_BTN_W: f32 = 164.0;
pub const SHOT_BTN_W: f32 = 34.0;
pub const PANEL_W: f32 = 292.0;
pub const CTX_W: f32 = 248.0;
pub const SUB_W: f32 = 296.0;
pub const CTX_ITEM_H: f32 = 30.0;
pub const CTX_SEP_H: f32 = 9.0;

pub const PROPS_W: f32 = 408.0;
pub const PROPS_H: f32 = 524.0;
pub const PROPS_TITLE_H: f32 = 36.0;
pub const PROPS_TABS_H: f32 = 32.0;

// ===== زمان‌بندی انیمیشن‌ها =====
pub const NAV_ANIM_SECS: f32 = 0.24;
pub const TAB_ANIM_SECS: f32 = 0.22;
pub const CTX_PANEL_SECS: f32 = 0.24;
pub const CTX_ITEM_SECS: f32 = 0.25;
pub const CTX_STAGGER: f32 = 0.014;
pub const CTX_CLOSE_SECS: f32 = 0.14;
pub const PROPS_ANIM_SECS: f32 = 0.24;

// ===== آیکون‌های Windows 11 (Segoe Fluent Icons) =====
pub const IC_WIN_MIN: &str = "\u{E921}";
pub const IC_WIN_MAX: &str = "\u{E922}";
pub const IC_WIN_RESTORE: &str = "\u{E923}";
pub const IC_WIN_CLOSE: &str = "\u{E8BB}";
pub const IC_BACK: &str = "\u{E72B}";
pub const IC_FORWARD: &str = "\u{E72A}";
pub const IC_UP: &str = "\u{E74A}";
pub const IC_REFRESH: &str = "\u{E72C}";
pub const IC_SEARCH: &str = "\u{E721}";
pub const IC_ADD: &str = "\u{E710}";
pub const IC_CLOSE: &str = "\u{E711}";
pub const IC_CHEVRON_DOWN: &str = "\u{E70D}";
pub const IC_CHEVRON_RIGHT: &str = "\u{E76C}";
pub const IC_HOME: &str = "\u{E80F}";
pub const IC_FOLDER: &str = "\u{E8B7}";
pub const IC_OPEN: &str = "\u{E8E5}";
pub const IC_DESKTOP: &str = "\u{E7F4}";
pub const IC_DOWNLOAD: &str = "\u{E896}";
pub const IC_DOC: &str = "\u{E8A5}";
pub const IC_PICTURE: &str = "\u{EB9F}";
pub const IC_MUSIC: &str = "\u{E8D6}";
pub const IC_VIDEO: &str = "\u{E714}";
pub const IC_DRIVE: &str = "\u{EDA2}";
pub const IC_CUT: &str = "\u{E8C6}";
pub const IC_COPY: &str = "\u{E8C8}";
pub const IC_PASTE: &str = "\u{E77F}";
pub const IC_RENAME: &str = "\u{E8AC}";
pub const IC_DELETE: &str = "\u{E74D}";
pub const IC_SORT: &str = "\u{E8CB}";
pub const IC_SETTINGS: &str = "\u{E713}";
pub const IC_MORE: &str = "\u{E712}";
pub const IC_SHARE: &str = "\u{E72D}";
pub const IC_LIST: &str = "\u{E8FD}";
pub const IC_GRID: &str = "\u{E80A}";
pub const IC_TILES: &str = "\u{E8A9}";
pub const IC_CONTENT: &str = "\u{E8F1}";
pub const IC_CAMERA: &str = "\u{E722}";
pub const IC_TERMINAL: &str = "\u{E756}";
pub const IC_INFO: &str = "\u{E946}";
pub const IC_CHECK: &str = "\u{E73E}";
pub const IC_LINK: &str = "\u{E71B}";

// ===== توابع Easing =====
pub fn ease_out_back_amt(t: f32, c1: f32) -> f32 {
    let c3 = c1 + 1.0;
    let u = t.clamp(0.0, 1.0) - 1.0;
    1.0 + c3 * u * u * u + c1 * u * u
}

pub fn ease_out_back(t: f32) -> f32 {
    ease_out_back_amt(t, 1.45)
}

pub fn ease_out_cubic(t: f32) -> f32 {
    let u = 1.0 - t.clamp(0.0, 1.0);
    1.0 - u * u * u
}

// ===== وضعیت پنجره =====
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum WindowMode {
    Normal = 0,
    Maximized = 1,
    Fullscreen = 2,
}

impl WindowMode {
    pub fn from_u8(v: u8) -> Self {
        match v {
            1 => WindowMode::Maximized,
            2 => WindowMode::Fullscreen,
            _ => WindowMode::Normal,
        }
    }
}

// ===== تم، حالت نمایش و مرتب‌سازی =====
#[derive(Clone, Copy, PartialEq)]
pub enum ThemeMode {
    ObsidianGlass,
    LiquidGlass,
    FrostedDark,
    SolidDark,
    MeGlass,
}

pub const ALL_THEMES: [ThemeMode; 5] = [
    ThemeMode::ObsidianGlass,
    ThemeMode::LiquidGlass,
    ThemeMode::FrostedDark,
    ThemeMode::SolidDark,
    ThemeMode::MeGlass,
];

impl ThemeMode {
    pub fn name(self) -> &'static str {
        match self {
            ThemeMode::ObsidianGlass => "Obsidian Glass",
            ThemeMode::LiquidGlass => "Liquid Glass",
            ThemeMode::FrostedDark => "Frosted Dark",
            ThemeMode::SolidDark => "Solid Dark",
            ThemeMode::MeGlass => "MeGlass",
        }
    }
    pub fn is_meglass(self) -> bool { self == ThemeMode::MeGlass }
    pub fn card_alpha(self) -> f32 {
        match self {
            ThemeMode::ObsidianGlass => 0.78,
            ThemeMode::LiquidGlass => 0.42,
            ThemeMode::FrostedDark => 0.62,
            ThemeMode::SolidDark => 1.0,
            ThemeMode::MeGlass => 0.54,
        }
    }
    pub fn classic_base_alpha(self) -> f32 {
        match self {
            ThemeMode::ObsidianGlass => 0.72,
            ThemeMode::LiquidGlass => 0.24,
            ThemeMode::FrostedDark => 0.50,
            ThemeMode::SolidDark => 1.0,
            ThemeMode::MeGlass => 0.0,
        }
    }
    pub fn classic_window_alpha(self) -> u8 {
        match self {
            ThemeMode::ObsidianGlass => 242,
            ThemeMode::LiquidGlass => 214,
            ThemeMode::FrostedDark => 255,
            ThemeMode::SolidDark => 255,
            ThemeMode::MeGlass => 255,
        }
    }
    pub fn classic_backdrop(self) -> DWM_SYSTEMBACKDROP_TYPE {
        match self {
            ThemeMode::ObsidianGlass | ThemeMode::LiquidGlass => DWMSBT_TRANSIENTWINDOW,
            ThemeMode::FrostedDark => DWMSBT_TABBEDWINDOW,
            ThemeMode::SolidDark | ThemeMode::MeGlass => DWMSBT_NONE,
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum ViewMode {
    ExtraLargeIcons,
    LargeIcons,
    MediumIcons,
    SmallIcons,
    List,
    Details,
    Tiles,
    Content,
}

pub const ALL_VIEWS: [ViewMode; 8] = [
    ViewMode::ExtraLargeIcons,
    ViewMode::LargeIcons,
    ViewMode::MediumIcons,
    ViewMode::SmallIcons,
    ViewMode::List,
    ViewMode::Details,
    ViewMode::Tiles,
    ViewMode::Content,
];

impl ViewMode {
    pub fn from_idx(i: usize) -> Self { ALL_VIEWS.get(i).copied().unwrap_or(ViewMode::Details) }
    pub fn to_idx(self) -> usize { ALL_VIEWS.iter().position(|&v| v == self).unwrap_or(5) }
    pub fn has_header(self) -> bool { self == ViewMode::Details }
}

#[derive(Clone, Copy, PartialEq)]
pub enum SortBy { Name, Date, Type, Size }

// ===== ذخیره‌ی تنظیمات =====
pub struct SavedConfig {
    pub active: ThemeMode,
    pub view_mode: ViewMode,
    pub last_path: String,
    pub meglass: MeGlassParams,
    pub win_mode: WindowMode,
    pub win_rect: Option<[i32; 4]>, // [x, y, w, h]
}

fn settings_path() -> Option<PathBuf> {
    let dir = Path::new(&env::var("APPDATA").ok()?).join("Explorust");
    let _ = fs::create_dir_all(&dir);
    Some(dir.join("settings.cfg"))
}

pub fn load_config() -> SavedConfig {
    let mut cfg = SavedConfig {
        active: ThemeMode::ObsidianGlass,
        view_mode: ViewMode::Details,
        last_path: THIS_PC_PATH.to_string(),
        meglass: MeGlassParams::default(),
        win_mode: WindowMode::Normal,
        win_rect: None,
    };
    if let Some(p) = settings_path() {
        if let Ok(txt) = fs::read_to_string(p) {
            for line in txt.lines() {
                let Some((k, v)) = line.split_once('=') else { continue };
                let (k, v) = (k.trim(), v.trim());
                if k == "active" {
                    if let Ok(i) = v.parse::<usize>() {
                        if i < ALL_THEMES.len() { cfg.active = ALL_THEMES[i]; }
                    }
                } else if k == "view" {
                    if let Ok(i) = v.parse::<usize>() { cfg.view_mode = ViewMode::from_idx(i); }
                } else if k == "path" {
                    if v == THIS_PC_PATH || Path::new(v).exists() { cfg.last_path = v.to_string(); }
                } else if k == "meglass" {
                    let nums: Vec<f32> = v.split(',').filter_map(|s| s.parse().ok()).collect();
                    if nums.len() == 4 {
                        cfg.meglass.frost = nums[0].clamp(0.0, 1.0);
                        cfg.meglass.refraction = nums[1].clamp(0.0, 1.0);
                        cfg.meglass.saturation = nums[2].clamp(0.0, 2.5);
                        cfg.meglass.tint = nums[3].clamp(0.0, 1.0);
                    }
                } else if k == "win_mode" {
                    if let Ok(m) = v.parse::<u8>() { cfg.win_mode = WindowMode::from_u8(m); }
                } else if k == "win_rect" {
                    let nums: Vec<i32> = v.split(',').filter_map(|s| s.parse().ok()).collect();
                    if nums.len() == 4 && nums[2] >= 400 && nums[3] >= 300 {
                        cfg.win_rect = Some([nums[0], nums[1], nums[2], nums[3]]);
                    }
                }
            }
        }
    }
    cfg
}

pub fn save_config(
    active: ThemeMode,
    view_mode: ViewMode,
    last_path: &str,
    g: &MeGlassParams,
    win_mode: WindowMode,
    win_rect: [i32; 4],
) {
    let Some(p) = settings_path() else { return };
    let idx = ALL_THEMES.iter().position(|t| *t == active).unwrap_or(0);
    let _ = fs::write(
        p,
        format!(
            "active={idx}\nview={}\npath={last_path}\nmeglass={:.3},{:.3},{:.3},{:.3}\nwin_mode={}\nwin_rect={},{},{},{}\n",
            view_mode.to_idx(),
            g.frost, g.refraction, g.saturation, g.tint,
            win_mode as u8,
            win_rect[0], win_rect[1], win_rect[2], win_rect[3],
        ),
    );
}

// ===== رنگ، رشته، حجم و تاریخ =====
pub fn rgba(r: f32, g: f32, b: f32, a: f32) -> D2D1_COLOR_F { D2D1_COLOR_F { r, g, b, a } }
pub fn with_alpha(c: D2D1_COLOR_F, mul: f32) -> D2D1_COLOR_F { D2D1_COLOR_F { r: c.r, g: c.g, b: c.b, a: (c.a * mul).clamp(0.0, 1.0) } }

pub fn format_size(bytes: u64) -> String {
    if bytes < 1024 { format!("{bytes} B") }
    else if bytes < 1024 * 1024 { format!("{:.0} KB", (bytes as f64 / 1024.0).max(1.0)) }
    else if bytes < 1024 * 1024 * 1024 { format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0)) }
    else { format!("{:.2} GB", bytes as f64 / (1024.0 * 1024.0 * 1024.0)) }
}

pub fn format_size_precise(bytes: u64) -> String {
    if bytes < 1024 { format!("{bytes} bytes") }
    else if bytes < 1024 * 1024 { format!("{:.1} KB", bytes as f64 / 1024.0) }
    else if bytes < 1024 * 1024 * 1024 { format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0)) }
    else { format!("{:.2} GB", bytes as f64 / (1024.0 * 1024.0 * 1024.0)) }
}

pub fn format_bytes_commas(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, ch) in s.chars().rev().enumerate() {
        if i > 0 && i % 3 == 0 { out.push(','); }
        out.push(ch);
    }
    out.chars().rev().collect()
}

pub fn civil_from_days(days: i64) -> (i64, u64, u64) {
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

fn utc_secs_to_local_secs(utc_secs: i64) -> i64 {
    let raw = utc_secs.saturating_mul(10_000_000).saturating_add(116_444_736_000_000_000);
    if raw <= 0 {
        return utc_secs;
    }
    let ft = FILETIME {
        dwLowDateTime: (raw as u64 & 0xFFFF_FFFF) as u32,
        dwHighDateTime: ((raw as u64 >> 32) & 0xFFFF_FFFF) as u32,
    };
    let mut local_ft = FILETIME::default();
    if unsafe { FileTimeToLocalFileTime(&ft, &mut local_ft) } != 0 {
        filetime_to_secs(local_ft)
    } else {
        utc_secs
    }
}

pub fn unix_secs_to_windows_date(secs: i64) -> String {
    let local = utc_secs_to_local_secs(secs);
    let (days, tod) = (local.div_euclid(86_400), local.rem_euclid(86_400));
    let (hour, min, sec) = (tod / 3600, (tod % 3600) / 60, tod % 60);
    let (y, m, d) = civil_from_days(days);
    let wd = ["Thursday", "Friday", "Saturday", "Sunday", "Monday", "Tuesday", "Wednesday"][days.rem_euclid(7) as usize];
    let mo = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"][(m.saturating_sub(1) as usize).min(11)];
    let (h12, ampm) = if hour == 0 { (12, "AM") } else if hour < 12 { (hour, "AM") } else if hour == 12 { (12, "PM") } else { (hour - 12, "PM") };
    format!("{wd}, {mo} {d}, {y:04}, {h12}:{min:02}:{sec:02} {ampm}")
}

pub fn unix_secs_to_relative(secs: i64) -> String {
    let diff = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0) - secs;
    if diff >= 0 {
        if diff < 60 { return "just now".to_string(); }
        if diff < 3600 { return format!("{} m ago", diff / 60); }
        if diff < 86_400 { return format!("{} h ago", diff / 3600); }
        if diff < 86_400 * 7 { return format!("{} d ago", diff / 86_400); }
    }
    let local = utc_secs_to_local_secs(secs);
    let (days, tod) = (local.div_euclid(86_400), local.rem_euclid(86_400));
    let (hour, min) = (tod / 3600, (tod % 3600) / 60);
    let (y, m, d) = civil_from_days(days);
    format!("{d:02}.{m:02}.{y:04}  {hour:02}:{min:02}")
}

pub fn filetime_to_secs(ft: FILETIME) -> i64 {
    let raw = ((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64);
    if raw == 0 { return 0; }
    (raw.saturating_sub(116_444_736_000_000_000) / 10_000_000) as i64
}

pub fn filetime_parts(ft: FILETIME) -> (i64, String) {
    let s = filetime_to_secs(ft);
    if s == 0 { (0, String::new()) } else { (s, unix_secs_to_relative(s)) }
}

pub fn extract_ext(name: &str, is_dir: bool) -> String {
    if is_dir { String::new() } else { name.rsplit_once('.').map(|(_, e)| e.to_uppercase()).unwrap_or_default() }
}

pub fn round_to_cluster(size: u64, cluster: u64) -> u64 {
    if size == 0 { 0 } else { let c = cluster.max(512); ((size + c - 1) / c) * c }
}

pub fn to_wide_z(s: &str) -> Vec<u16> { let mut v: Vec<u16> = s.encode_utf16().collect(); v.push(0); v }
pub fn utf16_buf_to_string(buf: &[u16]) -> String {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len])
}