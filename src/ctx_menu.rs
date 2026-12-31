use std::{cell::RefCell, collections::HashMap, time::Instant};

use windows::Win32::{
    Foundation::HWND,
    Graphics::{
        Direct2D::{
            Common::{
                D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_RECT_F,
                D2D_SIZE_U,
            },
            D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_BITMAP_PROPERTIES, ID2D1Bitmap,
            ID2D1RenderTarget,
        },
        Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
    },
};

use crate::{
    config::{
        ease_out_back_amt, ease_out_cubic, rgba, with_alpha, SortBy, ViewMode, CTX_CLOSE_SECS,
        CTX_ITEM_H, CTX_ITEM_SECS, CTX_PANEL_SECS, CTX_SEP_H, CTX_STAGGER, CTX_W, IC_ADD,
        IC_CHECK, IC_CHEVRON_RIGHT, IC_CONTENT, IC_DELETE, IC_DESKTOP, IC_GRID, IC_INFO, IC_LINK,
        IC_LIST, IC_PASTE, IC_REFRESH, IC_SETTINGS, IC_SORT, IC_TERMINAL, IC_TILES, SUB_W,
        THIS_PC_PATH,
    },
    gfx::{GpuThumbCache, Painter, UiFonts},
    shell_menu::{ShellItemKind, ShellMenuSession},
    shell_new::NewShellItem,
    thumbs::{RawThumb, ThumbKey},
};

const COMPACT_ITEM_H: f32 = 25.0;
const COMPACT_SEP_H: f32 = 7.0;

#[derive(Clone, Copy, PartialEq)]
pub enum CtxAction {
    Open,
    OpenNewTab,
    OpenNewWindow,
    OpenTerminal,
    Cut,
    Copy,
    Paste,
    CopyPath,
    CopyAsPath,
    Delete,
    Rename,
    NewFolder,
    NewShortcut,
    NewShellItem(usize),
    Refresh,
    Properties,
    SetView(ViewMode),
    SetSort(SortBy),
    ToggleSortAsc,
    ToggleGroupByDate,
    AddNetworkLocation,
    Cleanup,
    Optimize,
    Format,
    PinQuickAccess,
    SelectAll,
    SelectNone,
    InvertSelection,
    FolderOptions,
    ShellCmd(u32),
}

#[derive(Clone)]
pub enum CtxEntry {
    Sep,
    Item {
        label: String,
        icon: &'static str,
        hint: &'static str,
        action: CtxAction,
        dot: bool,
        enabled: bool,
        bold: bool,
        file_ext: Option<String>,
        shell_icon: Option<RawThumb>,
        icon_id: u64,
    },
    Submenu {
        label: String,
        icon: &'static str,
        lazy_hmenu: Option<(isize, u32)>,
        shell_icon: Option<RawThumb>,
        icon_id: u64,
        items: Vec<CtxEntry>,
    },
}

pub struct ContextMenu {
    pub x: f32,
    pub y: f32,
    pub target_path: String,
    pub target_is_dir: bool,
    pub items: Vec<CtxEntry>,
    pub open_sub: Option<usize>,
    pub open_time: Instant,
    pub sub_open_time: Instant,
    pub shell_session: Option<ShellMenuSession>,
    pub shell_bmps: RefCell<HashMap<u64, ID2D1Bitmap>>,
    next_icon_id: u64,
}

impl ContextMenu {
    pub fn from_items(
        x: f32,
        y: f32,
        target_path: String,
        target_is_dir: bool,
        items: Vec<CtxEntry>,
    ) -> Self {
        let now = Instant::now();
        Self {
            x,
            y,
            target_path,
            target_is_dir,
            items,
            open_sub: None,
            open_time: now,
            sub_open_time: now,
            shell_session: None,
            shell_bmps: RefCell::new(HashMap::new()),
            next_icon_id: 1,
        }
    }

    pub fn open_duration(count: usize) -> f32 {
        (CTX_ITEM_SECS + (count.min(10) as f32) * CTX_STAGGER + 0.02).max(CTX_PANEL_SECS)
    }

    pub fn is_animating(&self) -> bool {
        if self.open_time.elapsed().as_secs_f32() < Self::open_duration(self.items.len()) {
            return true;
        }
        if let Some(oi) = self.open_sub {
            if let Some(CtxEntry::Submenu { items, .. }) = self.items.get(oi) {
                if self.sub_open_time.elapsed().as_secs_f32() < Self::open_duration(items.len()) {
                    return true;
                }
            }
        }
        false
    }

    pub fn ensure_submenu_loaded(&mut self, sub_idx: usize) {
        let lazy = match self.items.get(sub_idx) {
            Some(CtxEntry::Submenu { lazy_hmenu: Some(lh), items, .. }) if items.is_empty() => *lh,
            _ => return,
        };
        let Some(session) = &self.shell_session else { return };
        let raw_items = session.populate_submenu(lazy.0, lazy.1);
        let mut next_id = self.next_icon_id;
        let built = convert_shell_items(raw_items, false, false, &mut next_id, false);
        self.next_icon_id = next_id;
        if let Some(CtxEntry::Submenu { lazy_hmenu, items, .. }) = self.items.get_mut(sub_idx) {
            *items = built;
            *lazy_hmenu = None;
        }
    }

    pub fn invoke_shell_cmd(&self, hwnd: HWND, cmd_id: u32) -> bool {
        self.shell_session
            .as_ref()
            .map(|s| s.invoke(hwnd, cmd_id))
            .unwrap_or(false)
    }

    pub fn into_closing(self) -> ClosingMenu {
        ClosingMenu {
            x: self.x,
            y: self.y,
            items: self.items,
            start: Instant::now(),
            shell_bmps: self.shell_bmps,
        }
    }
}

pub struct ClosingMenu {
    pub x: f32,
    pub y: f32,
    pub items: Vec<CtxEntry>,
    pub start: Instant,
    pub shell_bmps: RefCell<HashMap<u64, ID2D1Bitmap>>,
}

impl ClosingMenu {
    pub fn is_animating(&self) -> bool {
        self.start.elapsed().as_secs_f32() < CTX_CLOSE_SECS
    }
}

#[inline]
fn row_metrics(items: &[CtxEntry]) -> (f32, f32) {
    if items.len() > 14 {
        (COMPACT_ITEM_H, COMPACT_SEP_H)
    } else {
        (CTX_ITEM_H, CTX_SEP_H)
    }
}

pub fn ctx_menu_height(items: &[CtxEntry]) -> f32 {
    let (item_h, sep_h) = row_metrics(items);
    8.0 + items
        .iter()
        .map(|e| if matches!(e, CtxEntry::Sep) { sep_h } else { item_h })
        .sum::<f32>()
}

pub fn hit_list(entries: &[CtxEntry], top_y: f32, y: f32) -> Option<usize> {
    let (item_h, sep_h) = row_metrics(entries);
    let mut cy = top_y + 4.0;
    for (i, e) in entries.iter().enumerate() {
        let h = if matches!(e, CtxEntry::Sep) { sep_h } else { item_h };
        if y >= cy && y < cy + h && !matches!(e, CtxEntry::Sep) {
            return Some(i);
        }
        cy += h;
    }
    None
}

fn map_shell_action(verb: &str, label: &str, cmd_id: u32, is_dir: bool) -> CtxAction {
    let lbl = label.to_ascii_lowercase();
    match verb {
        "open" if is_dir => CtxAction::Open,
        "opennewwindow" => CtxAction::OpenNewWindow,
        "cut" => CtxAction::Cut,
        "copy" => CtxAction::Copy,
        "paste" => CtxAction::Paste,
        "delete" => CtxAction::Delete,
        "rename" => CtxAction::Rename,
        "properties" => CtxAction::Properties,
        "copyaspath" => CtxAction::CopyAsPath,
        "pintohome" => CtxAction::PinQuickAccess,
        _ => match lbl.as_str() {
            "open in new window" => CtxAction::OpenNewWindow,
            "copy as path" => CtxAction::CopyAsPath,
            "pin to quick access" => CtxAction::PinQuickAccess,
            _ => CtxAction::ShellCmd(cmd_id),
        },
    }
}

fn convert_shell_items(
    raw: Vec<ShellItemKind>,
    is_dir: bool,
    intercept_root: bool,
    next_id: &mut u64,
    inject_new_tab: bool,
) -> Vec<CtxEntry> {
    let mut out = Vec::with_capacity(raw.len() + usize::from(inject_new_tab));
    let mut inserted_new_tab = false;

    for item in raw {
        match item {
            ShellItemKind::Sep => {
                if !out.is_empty() && !matches!(out.last(), Some(CtxEntry::Sep)) {
                    out.push(CtxEntry::Sep);
                }
            }
            ShellItemKind::Command {
                label,
                cmd_id,
                verb,
                enabled,
                checked,
                default_bold,
                icon,
            } => {
                let action = if intercept_root {
                    map_shell_action(&verb, &label, cmd_id, is_dir)
                } else {
                    CtxAction::ShellCmd(cmd_id)
                };
                let icon_id = if icon.is_some() {
                    let id = *next_id;
                    *next_id += 1;
                    id
                } else {
                    0
                };
                let fallback_icon = if checked && icon.is_none() { IC_CHECK } else { "" };
                out.push(CtxEntry::Item {
                    label,
                    icon: fallback_icon,
                    hint: "",
                    action,
                    dot: false,
                    enabled,
                    bold: default_bold,
                    file_ext: None,
                    shell_icon: icon,
                    icon_id,
                });

                if inject_new_tab && !inserted_new_tab && action == CtxAction::Open {
                    out.push(CtxEntry::Item {
                        label: "Open in new tab".to_string(),
                        icon: "",
                        hint: "",
                        action: CtxAction::OpenNewTab,
                        dot: false,
                        enabled: true,
                        bold: false,
                        file_ext: None,
                        shell_icon: None,
                        icon_id: 0,
                    });
                    inserted_new_tab = true;
                }
            }
            ShellItemKind::Submenu { label, hmenu_raw, pos, icon } => {
                let icon_id = if icon.is_some() {
                    let id = *next_id;
                    *next_id += 1;
                    id
                } else {
                    0
                };
                out.push(CtxEntry::Submenu {
                    label,
                    icon: "",
                    lazy_hmenu: Some((hmenu_raw, pos)),
                    shell_icon: icon,
                    icon_id,
                    items: Vec::new(),
                });
            }
        }
    }

    while matches!(out.last(), Some(CtxEntry::Sep)) {
        out.pop();
    }
    out
}

pub fn build_new_entries(new_items: &[NewShellItem], enabled: bool) -> Vec<CtxEntry> {
    let mut list = vec![
        CtxEntry::Item {
            label: "Folder".to_string(),
            icon: "",
            hint: "",
            action: CtxAction::NewFolder,
            dot: false,
            enabled,
            bold: false,
            file_ext: Some("__DIR__".to_string()),
            shell_icon: None,
            icon_id: 0,
        },
        CtxEntry::Item {
            label: "Shortcut".to_string(),
            icon: "",
            hint: "",
            action: CtxAction::NewShortcut,
            dot: false,
            enabled,
            bold: false,
            file_ext: Some(".lnk".to_string()),
            shell_icon: None,
            icon_id: 0,
        },
    ];
    for (idx, ni) in new_items.iter().enumerate() {
        list.push(CtxEntry::Item {
            label: ni.label.clone(),
            icon: "",
            hint: "",
            action: CtxAction::NewShellItem(idx),
            dot: false,
            enabled,
            bold: false,
            file_ext: Some(ni.ext.clone()),
            shell_icon: None,
            icon_id: 0,
        });
    }
    list.sort_by(|a, b| {
        let rank = |e: &CtxEntry| match e {
            CtxEntry::Item { action: CtxAction::NewFolder, .. } => 0,
            CtxEntry::Item { action: CtxAction::NewShortcut, .. } => 1,
            _ => 2,
        };
        let (ra, rb) = (rank(a), rank(b));
        if ra != rb { return ra.cmp(&rb); }
        match (a, b) {
            (CtxEntry::Item { label: la, .. }, CtxEntry::Item { label: lb, .. }) => {
                la.to_lowercase().cmp(&lb.to_lowercase())
            }
            _ => std::cmp::Ordering::Equal,
        }
    });
    list
}

pub fn build_view_entries(view_mode: ViewMode) -> Vec<CtxEntry> {
    let vitem = |label: &str, icon, hint, vm: ViewMode| CtxEntry::Item {
        label: label.to_string(),
        icon,
        hint,
        action: CtxAction::SetView(vm),
        dot: vm == view_mode,
        enabled: true,
        bold: false,
        file_ext: None,
        shell_icon: None,
        icon_id: 0,
    };
    vec![
        vitem("Extra large icons", IC_DESKTOP, "Ctrl+Shift+1", ViewMode::ExtraLargeIcons),
        vitem("Large icons", IC_DESKTOP, "Ctrl+Shift+2", ViewMode::LargeIcons),
        vitem("Medium icons", IC_GRID, "Ctrl+Shift+3", ViewMode::MediumIcons),
        vitem("Small icons", IC_GRID, "Ctrl+Shift+4", ViewMode::SmallIcons),
        vitem("List", IC_LIST, "Ctrl+Shift+5", ViewMode::List),
        vitem("Details", IC_LIST, "Ctrl+Shift+6", ViewMode::Details),
        vitem("Tiles", IC_TILES, "Ctrl+Shift+7", ViewMode::Tiles),
        vitem("Content", IC_CONTENT, "Ctrl+Shift+8", ViewMode::Content),
    ]
}

pub fn build_sort_entries(sort_by: SortBy, sort_asc: bool) -> Vec<CtxEntry> {
    let sitem = |label: &str, action, active| CtxEntry::Item {
        label: label.to_string(),
        icon: if active { IC_CHECK } else { "" },
        hint: "",
        action,
        dot: false,
        enabled: true,
        bold: false,
        file_ext: None,
        shell_icon: None,
        icon_id: 0,
    };
    vec![
        sitem("Name", CtxAction::SetSort(SortBy::Name), sort_by == SortBy::Name),
        sitem("Date modified", CtxAction::SetSort(SortBy::Date), sort_by == SortBy::Date),
        sitem("Type", CtxAction::SetSort(SortBy::Type), sort_by == SortBy::Type),
        sitem("Size", CtxAction::SetSort(SortBy::Size), sort_by == SortBy::Size),
        CtxEntry::Sep,
        sitem("Ascending", CtxAction::ToggleSortAsc, sort_asc),
    ]
}

pub fn build_more_entries(can_drive_tools: bool, can_format: bool, can_pin: bool, has_items: bool) -> Vec<CtxEntry> {
    let item = |label: &str, icon, hint, action, enabled| CtxEntry::Item {
        label: label.to_string(),
        icon,
        hint,
        action,
        dot: false,
        enabled,
        bold: false,
        file_ext: None,
        shell_icon: None,
        icon_id: 0,
    };
    vec![
        item("Cleanup", IC_DELETE, "", CtxAction::Cleanup, can_drive_tools),
        item("Optimize", IC_SETTINGS, "", CtxAction::Optimize, can_drive_tools),
        item("Format", IC_REFRESH, "", CtxAction::Format, can_format),
        CtxEntry::Sep,
        item("Pin to Quick access", IC_LINK, "", CtxAction::PinQuickAccess, can_pin),
        item("Toggle Group by date", IC_TILES, "", CtxAction::ToggleGroupByDate, true),
        CtxEntry::Sep,
        item("Select all", IC_GRID, "Ctrl+A", CtxAction::SelectAll, has_items),
        item("Select none", IC_LIST, "", CtxAction::SelectNone, has_items),
        item("Invert selection", IC_SORT, "", CtxAction::InvertSelection, has_items),
        CtxEntry::Sep,
        item("Properties", IC_INFO, "Alt+Enter", CtxAction::Properties, true),
        item("Options", IC_SETTINGS, "", CtxAction::FolderOptions, true),
    ]
}

#[allow(clippy::too_many_arguments)]
pub fn build_context_menu(
    x: f32,
    y: f32,
    win_w: f32,
    win_h: f32,
    target_paths: Vec<String>,
    target_is_dir: bool,
    is_empty_space: bool,
    has_clip: bool,
    view_mode: ViewMode,
    sort_by: SortBy,
    sort_asc: bool,
    new_items: &[NewShellItem],
) -> ContextMenu {
    let primary_path = target_paths.first().cloned().unwrap_or_default();

    if !is_empty_space && primary_path != THIS_PC_PATH {
        if let Some((session, raw_items)) = ShellMenuSession::open(&target_paths, target_is_dir) {
            let mut next_id = 1u64;
            let single_dir = target_is_dir && target_paths.len() == 1;
            let items = convert_shell_items(raw_items, target_is_dir, true, &mut next_id, single_dir);
            if !items.is_empty() {
                let h = ctx_menu_height(&items);
                let now = Instant::now();
                return ContextMenu {
                    x: x.min((win_w - CTX_W - 8.0).max(8.0)),
                    y: y.min((win_h - h - 8.0).max(8.0)).max(8.0),
                    target_path: primary_path,
                    target_is_dir,
                    items,
                    open_sub: None,
                    open_time: now,
                    sub_open_time: now,
                    shell_session: Some(session),
                    shell_bmps: RefCell::new(HashMap::new()),
                    next_icon_id: next_id,
                };
            }
        }
    }

    let is_pc = primary_path == THIS_PC_PATH;
    let item = |label: &str, icon, hint, action, enabled| CtxEntry::Item {
        label: label.to_string(),
        icon,
        hint,
        action,
        dot: false,
        enabled,
        bold: false,
        file_ext: None,
        shell_icon: None,
        icon_id: 0,
    };
    let sitem = |label: &str, action, active| CtxEntry::Item {
        label: label.to_string(),
        icon: if active { IC_CHECK } else { "" },
        hint: "",
        action,
        dot: false,
        enabled: true,
        bold: false,
        file_ext: None,
        shell_icon: None,
        icon_id: 0,
    };

    let view_sub = build_view_entries(view_mode);
    let sort_sub = build_sort_entries(sort_by, sort_asc);
    let group_sub = vec![
        sitem("Name", CtxAction::SetSort(SortBy::Name), sort_by == SortBy::Name),
        sitem("Type", CtxAction::SetSort(SortBy::Type), sort_by == SortBy::Type),
        sitem("Size", CtxAction::SetSort(SortBy::Size), sort_by == SortBy::Size),
        sitem("Date modified", CtxAction::SetSort(SortBy::Date), sort_by == SortBy::Date),
    ];
    let folder_group_sub = vec![
        item("Toggle Group by date", IC_TILES, "", CtxAction::ToggleGroupByDate, true),
    ];
    let new_sub = build_new_entries(new_items, !is_pc);

    let items = if is_empty_space && is_pc {
        vec![
            CtxEntry::Submenu { label: "View".to_string(), icon: IC_GRID, lazy_hmenu: None, shell_icon: None, icon_id: 0, items: view_sub },
            CtxEntry::Submenu { label: "Sort by".to_string(), icon: IC_SORT, lazy_hmenu: None, shell_icon: None, icon_id: 0, items: sort_sub },
            CtxEntry::Submenu { label: "Group by".to_string(), icon: IC_TILES, lazy_hmenu: None, shell_icon: None, icon_id: 0, items: group_sub },
            item("Refresh", IC_REFRESH, "F5", CtxAction::Refresh, true),
            CtxEntry::Sep,
            item("Paste", IC_PASTE, "", CtxAction::Paste, false),
            CtxEntry::Sep,
            item("Add a network location", IC_LINK, "", CtxAction::AddNetworkLocation, true),
            CtxEntry::Sep,
            item("Properties", IC_INFO, "", CtxAction::Properties, true),
        ]
    } else if is_empty_space {
        vec![
            CtxEntry::Submenu { label: "View".to_string(), icon: IC_GRID, lazy_hmenu: None, shell_icon: None, icon_id: 0, items: view_sub },
            CtxEntry::Submenu { label: "Sort by".to_string(), icon: IC_SORT, lazy_hmenu: None, shell_icon: None, icon_id: 0, items: sort_sub },
            CtxEntry::Submenu { label: "Group by".to_string(), icon: IC_TILES, lazy_hmenu: None, shell_icon: None, icon_id: 0, items: folder_group_sub },
            item("Refresh", IC_REFRESH, "F5", CtxAction::Refresh, true),
            CtxEntry::Sep,
            item("Paste", IC_PASTE, "Ctrl+V", CtxAction::Paste, has_clip),
            item("Open in Terminal", IC_TERMINAL, "", CtxAction::OpenTerminal, true),
            item("Copy folder path", IC_LINK, "", CtxAction::CopyPath, true),
            CtxEntry::Sep,
            CtxEntry::Submenu { label: "New".to_string(), icon: IC_ADD, lazy_hmenu: None, shell_icon: None, icon_id: 0, items: new_sub },
            CtxEntry::Sep,
            item("Properties", IC_INFO, "Alt+Enter", CtxAction::Properties, true),
        ]
    } else {
        vec![
            item("Open", IC_ADD, "Enter", CtxAction::Open, true),
            item("Properties", IC_INFO, "Alt+Enter", CtxAction::Properties, true),
        ]
    };

    let h = ctx_menu_height(&items);
    ContextMenu::from_items(
        x.min((win_w - CTX_W - 8.0).max(8.0)),
        y.min((win_h - h - 8.0).max(8.0)).max(8.0),
        primary_path,
        target_is_dir,
        items,
    )
}

pub fn submenu_rect<'a>(
    cm: &'a ContextMenu,
    fonts: &UiFonts,
    win_w: f32,
    win_h: f32,
) -> Option<(D2D_RECT_F, &'a [CtxEntry])> {
    let sub_idx = cm.open_sub?;
    let CtxEntry::Submenu { items, .. } = cm.items.get(sub_idx)? else {
        return None;
    };
    if items.is_empty() {
        return None;
    }
    let (item_h, sep_h) = row_metrics(&cm.items);
    let max_lbl_w = items
        .iter()
        .filter_map(|e| match e {
            CtxEntry::Item { label, hint, .. } => {
                Some(fonts.measure_width(&fonts.body, label) + if hint.is_empty() { 0.0 } else { 76.0 })
            }
            CtxEntry::Submenu { label, .. } => Some(fonts.measure_width(&fonts.body, label) + 28.0),
            CtxEntry::Sep => None,
        })
        .fold(0.0f32, f32::max);
    let sw = (max_lbl_w + 68.0).clamp(SUB_W.min(240.0), 400.0);

    let mut y = cm.y + 4.0;
    for (i, e) in cm.items.iter().enumerate() {
        if i == sub_idx { break; }
        y += if matches!(e, CtxEntry::Sep) { sep_h } else { item_h };
    }
    let sh = ctx_menu_height(items);
    let sx = if cm.x + CTX_W + sw + 6.0 <= win_w {
        cm.x + CTX_W - 2.0
    } else {
        (cm.x - sw + 2.0).max(8.0)
    };
    let sy = y.min((win_h - sh - 8.0).max(8.0)).max(8.0);
    Some((D2D_RECT_F { left: sx, top: sy, right: sx + sw, bottom: sy + sh }, items))
}

fn get_or_upload_shell_bmp(
    ctx: &ID2D1RenderTarget,
    cache: &RefCell<HashMap<u64, ID2D1Bitmap>>,
    icon_id: u64,
    raw_opt: Option<&RawThumb>,
) -> Option<ID2D1Bitmap> {
    if icon_id == 0 {
        return None;
    }
    if let Some(b) = cache.borrow().get(&icon_id) {
        return Some(b.clone());
    }
    let raw = raw_opt?;
    let props = D2D1_BITMAP_PROPERTIES {
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        },
        dpiX: 96.0,
        dpiY: 96.0,
    };
    let bmp = unsafe {
        ctx.CreateBitmap(
            D2D_SIZE_U { width: raw.w, height: raw.h },
            Some(raw.bgra.as_ptr() as *const _),
            raw.w * 4,
            &props,
        )
        .ok()?
    };
    cache.borrow_mut().insert(icon_id, bmp.clone());
    Some(bmp)
}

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
    raw_cache: &HashMap<ThumbKey, Option<RawThumb>>,
    gpu_cache: &mut GpuThumbCache,
    shell_bmps: &RefCell<HashMap<u64, ID2D1Bitmap>>,
) {
    let (item_h, sep_h) = row_metrics(entries);
    let mut cy = top_y + 4.0;
    for (i, entry) in entries.iter().enumerate() {
        let is_sep = matches!(entry, CtxEntry::Sep);
        let row_h = if is_sep { sep_h } else { item_h };

        let (dy, alpha, morph) = if closing_shift > 0.0 {
            (closing_shift, base_alpha, 1.0)
        } else {
            let delay = (i as f32 * CTX_STAGGER).min(0.14);
            let raw = ((elapsed - delay) / CTX_ITEM_SECS).clamp(0.0, 1.0);
            if raw <= 0.001 {
                cy += row_h;
                continue;
            }
            let b = ease_out_back_amt(raw, 1.55);
            let a = ease_out_cubic(raw) * base_alpha;
            let rise = (1.0 - b) * (24.0 + (i as f32 * 2.0).min(18.0));
            let sc = (0.92 + 0.08 * b).clamp(0.88, 1.04);
            (rise, a, sc)
        };

        let text_hi = with_alpha(rgba(0.98, 0.98, 0.99, 1.0), alpha);
        let text_mid = with_alpha(rgba(0.88, 0.90, 0.94, 0.96), alpha);
        let text_dim = with_alpha(rgba(0.74, 0.77, 0.84, 0.76), alpha);
        let divider = with_alpha(rgba(1.0, 1.0, 1.0, 0.12), alpha);

        match entry {
            CtxEntry::Sep => {
                let inset = 12.0 + (1.0 - morph.min(1.0)) * 28.0;
                let sy = cy + dy + sep_h * 0.5;
                p.fill_rect(x + inset, sy, x + w - inset, sy + 1.0, divider);
            }
            CtxEntry::Item { label, icon, hint, dot, enabled, bold, file_ext, shell_icon, icon_id, .. } => {
                let base_ir = D2D_RECT_F {
                    left: x + 5.0,
                    top: cy + dy + 1.0,
                    right: x + w - 5.0,
                    bottom: cy + dy + item_h - 1.0,
                };
                let (icx, icy) = ((base_ir.left + base_ir.right) * 0.5, (base_ir.top + base_ir.bottom) * 0.5);
                let hw = (base_ir.right - base_ir.left) * 0.5 * morph;
                let hh = (base_ir.bottom - base_ir.top) * 0.5 * morph.min(1.02);
                let ir = D2D_RECT_F { left: icx - hw, top: icy - hh, right: icx + hw, bottom: icy + hh };

                if *enabled && hover_match(i) {
                    p.fill_rr(ir, 6.0, with_alpha(rgba(accent.r, accent.g, accent.b, 0.28), alpha));
                }
                let fg = if !*enabled { with_alpha(rgba(1.0, 1.0, 1.0, 0.36), alpha) } else { text_hi };
                if *dot {
                    p.fill_rr(
                        D2D_RECT_F { left: base_ir.left + 6.0, top: icy - 2.5, right: base_ir.left + 11.0, bottom: icy + 2.5 },
                        2.5,
                        with_alpha(accent, alpha),
                    );
                }
                let (ic_left, txt_left, hint_w) = (base_ir.left + 6.0, base_ir.left + 32.0, if hint.is_empty() { 10.0 } else { 78.0 });
                let ic_sz = 16.0;
                let ic_y = (base_ir.top + base_ir.bottom - ic_sz) * 0.5;
                let ia = if *enabled { alpha } else { alpha * 0.38 };

                if let Some(bmp) = get_or_upload_shell_bmp(p.ctx, shell_bmps, *icon_id, shell_icon.as_ref()) {
                    p.draw_bitmap_contain(&bmp, D2D_RECT_F { left: ic_left + 1.0, top: ic_y, right: ic_left + 1.0 + ic_sz, bottom: ic_y + ic_sz }, ia);
                } else if let Some(ext) = file_ext {
                    if ext == "__DIR__" {
                        p.folder_icon(ic_left + 1.0, ic_y, ic_sz, ia);
                    } else if !p.new_item_shell_icon(hwnd, raw_cache, gpu_cache, ic_left + 1.0, ic_y, ic_sz, ext, ia) {
                        p.new_item_icon(fonts, ic_left + 1.0, ic_y, ic_sz, ext, ia);
                    }
                } else if !icon.is_empty() {
                    p.text(
                        icon,
                        &fonts.icon_sm,
                        D2D_RECT_F { left: ic_left - 1.0, top: base_ir.top, right: ic_left + 20.0, bottom: base_ir.bottom },
                        if *dot { with_alpha(accent, alpha) } else if *enabled { text_mid } else { with_alpha(rgba(1.0, 1.0, 1.0, 0.25), alpha) },
                    );
                }

                let fmt = if *bold { &fonts.bold } else { &fonts.body };
                p.text(label, fmt, D2D_RECT_F { left: txt_left, top: base_ir.top, right: base_ir.right - hint_w, bottom: base_ir.bottom }, fg);
                if !hint.is_empty() {
                    p.text(hint, &fonts.small, D2D_RECT_F { left: base_ir.right - hint_w, top: base_ir.top, right: base_ir.right - 8.0, bottom: base_ir.bottom }, text_dim);
                }
            }
            CtxEntry::Submenu { label, icon, shell_icon, icon_id, .. } => {
                let base_ir = D2D_RECT_F {
                    left: x + 5.0,
                    top: cy + dy + 1.0,
                    right: x + w - 5.0,
                    bottom: cy + dy + item_h - 1.0,
                };
                let (icx, icy) = ((base_ir.left + base_ir.right) * 0.5, (base_ir.top + base_ir.bottom) * 0.5);
                let hw = (base_ir.right - base_ir.left) * 0.5 * morph;
                let hh = (base_ir.bottom - base_ir.top) * 0.5 * morph.min(1.02);
                let ir = D2D_RECT_F { left: icx - hw, top: icy - hh, right: icx + hw, bottom: icy + hh };

                if hover_match(i) || open_sub == Some(i) {
                    p.fill_rr(ir, 6.0, with_alpha(rgba(accent.r, accent.g, accent.b, 0.28), alpha));
                }
                let ic_left = base_ir.left + 6.0;
                let ic_sz = 16.0;
                let ic_y = (base_ir.top + base_ir.bottom - ic_sz) * 0.5;
                if let Some(bmp) = get_or_upload_shell_bmp(p.ctx, shell_bmps, *icon_id, shell_icon.as_ref()) {
                    p.draw_bitmap_contain(&bmp, D2D_RECT_F { left: ic_left + 1.0, top: ic_y, right: ic_left + 1.0 + ic_sz, bottom: ic_y + ic_sz }, alpha);
                } else if !icon.is_empty() {
                    p.text(icon, &fonts.icon_sm, D2D_RECT_F { left: ic_left - 1.0, top: base_ir.top, right: ic_left + 20.0, bottom: base_ir.bottom }, text_mid);
                }
                p.text(label, &fonts.body, D2D_RECT_F { left: base_ir.left + 32.0, top: base_ir.top, right: base_ir.right - 26.0, bottom: base_ir.bottom }, text_hi);
                p.text(IC_CHEVRON_RIGHT, &fonts.icon_sm, D2D_RECT_F { left: base_ir.right - 24.0, top: base_ir.top, right: base_ir.right - 4.0, bottom: base_ir.bottom }, text_dim);
            }
        }
        cy += row_h;
    }
}

#[allow(clippy::too_many_arguments)]
pub fn draw_context_menus(
    hwnd: HWND,
    p: &Painter,
    fonts: &UiFonts,
    ctx_menu: Option<&ContextMenu>,
    closing_ctx: Option<&ClosingMenu>,
    hover_ctx_item: Option<usize>,
    hover_sub_item: Option<usize>,
    win_w: f32,
    win_h: f32,
    accent: D2D1_COLOR_F,
    border_hi: D2D1_COLOR_F,
    menu_alpha: f32,
    raw_cache: &HashMap<ThumbKey, Option<RawThumb>>,
    gpu_cache: &mut GpuThumbCache,
) {
    let main_bg = rgba(0.082, 0.086, 0.108, menu_alpha.clamp(0.91, 0.97));
    let sub_bg = rgba(0.088, 0.092, 0.116, (menu_alpha + 0.04).clamp(0.94, 0.98));

    if let Some(cc) = closing_ctx {
        let t = (cc.start.elapsed().as_secs_f32() / CTX_CLOSE_SECS).clamp(0.0, 1.0);
        let e = ease_out_cubic(t);
        let a = 1.0 - e;
        if a > 0.02 {
            let ch = ctx_menu_height(&cc.items);
            let cur_h = (ch * (1.0 - e * 0.82)).max(8.0);
            let rad = (cur_h * 0.5).min(10.0);
            let mr = D2D_RECT_F { left: cc.x, top: cc.y, right: cc.x + CTX_W, bottom: cc.y + cur_h };
            p.draw_rr(mr, rad, with_alpha(main_bg, a), with_alpha(border_hi, a));
            unsafe { p.ctx.PushAxisAlignedClip(&mr, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE); }
            draw_ctx_entries(p, fonts, &cc.items, cc.x, cc.y, CTX_W, |_| false, accent, None, 10.0, a, e * 14.0, hwnd, raw_cache, gpu_cache, &cc.shell_bmps);
            unsafe { p.ctx.PopAxisAlignedClip(); }
        }
    }

    if let Some(cm) = ctx_menu {
        let elapsed = cm.open_time.elapsed().as_secs_f32();
        let p_raw = (elapsed / CTX_PANEL_SECS).clamp(0.0, 1.0);
        let p_b = ease_out_back_amt(p_raw, 1.25);
        let p_a = ease_out_cubic(p_raw);
        let mh = ctx_menu_height(&cm.items);
        let cur_h = (mh * p_b).max(12.0);
        let rad = (cur_h * 0.5).min(10.0);
        let mr = D2D_RECT_F { left: cm.x, top: cm.y, right: cm.x + CTX_W, bottom: cm.y + cur_h };
        let sh_r = D2D_RECT_F { left: mr.left - 2.0, top: mr.top + 3.0, right: mr.right + 2.0, bottom: mr.bottom + 5.0 };

        p.fill_rr(sh_r, rad + 2.0, with_alpha(rgba(0.0, 0.0, 0.0, 0.42), p_a));
        p.draw_rr(mr, rad, with_alpha(main_bg, p_a), with_alpha(border_hi, p_a));
        p.fill_rect(mr.left + 10.0, mr.top + 0.8, mr.right - 10.0, mr.top + 1.6, with_alpha(rgba(1.0, 1.0, 1.0, 0.24), p_a));
        unsafe { p.ctx.PushAxisAlignedClip(&mr, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE); }
        draw_ctx_entries(p, fonts, &cm.items, cm.x, cm.y, CTX_W, |i| hover_ctx_item == Some(i), accent, cm.open_sub, elapsed, p_a, 0.0, hwnd, raw_cache, gpu_cache, &cm.shell_bmps);
        unsafe { p.ctx.PopAxisAlignedClip(); }

        if let Some((sr_base, sitems)) = submenu_rect(cm, fonts, win_w, win_h) {
            let s_elapsed = cm.sub_open_time.elapsed().as_secs_f32();
            let sp_raw = (s_elapsed / CTX_PANEL_SECS).clamp(0.0, 1.0);
            let sp_b = ease_out_back_amt(sp_raw, 1.25);
            let sp_a = ease_out_cubic(sp_raw);
            let sh = sr_base.bottom - sr_base.top;
            let sw = sr_base.right - sr_base.left;
            let s_cur_h = (sh * sp_b).max(12.0);
            let s_rad = (s_cur_h * 0.5).min(10.0);
            let sr = D2D_RECT_F { left: sr_base.left, top: sr_base.top, right: sr_base.right, bottom: sr_base.top + s_cur_h };
            let ss_r = D2D_RECT_F { left: sr.left - 2.0, top: sr.top + 3.0, right: sr.right + 2.0, bottom: sr.bottom + 5.0 };

            p.fill_rr(ss_r, s_rad + 2.0, with_alpha(rgba(0.0, 0.0, 0.0, 0.42), sp_a));
            p.draw_rr(sr, s_rad, with_alpha(sub_bg, sp_a), with_alpha(border_hi, sp_a));
            p.fill_rect(sr.left + 10.0, sr.top + 0.8, sr.right - 10.0, sr.top + 1.6, with_alpha(rgba(1.0, 1.0, 1.0, 0.24), sp_a));
            unsafe { p.ctx.PushAxisAlignedClip(&sr, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE); }
            draw_ctx_entries(p, fonts, sitems, sr_base.left, sr_base.top, sw, |i| hover_sub_item == Some(i), accent, None, s_elapsed, sp_a, 0.0, hwnd, raw_cache, gpu_cache, &cm.shell_bmps);
            unsafe { p.ctx.PopAxisAlignedClip(); }
        }
    }
}