use std::{collections::HashMap, time::Instant};

use windows::Win32::{
    Foundation::HWND,
    Graphics::Direct2D::{
        Common::{D2D1_COLOR_F, D2D_RECT_F},
        D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, ID2D1Bitmap,
    },
};

use crate::{
    config::{
        ease_out_back_amt, ease_out_cubic, rgba, with_alpha, SortBy, ViewMode, CTX_CLOSE_SECS,
        CTX_ITEM_H, CTX_ITEM_SECS, CTX_PANEL_SECS, CTX_SEP_H, CTX_STAGGER, CTX_W, IC_ADD,
        IC_CHECK, IC_CHEVRON_RIGHT, IC_CONTENT, IC_COPY, IC_CUT, IC_DELETE, IC_DESKTOP, IC_GRID,
        IC_INFO, IC_LINK, IC_LIST, IC_OPEN, IC_PASTE, IC_REFRESH, IC_RENAME, IC_SORT, IC_TERMINAL,
        IC_TILES, SUB_W, THIS_PC_PATH, IC_SETTINGS,
    },
    gfx::{Painter, UiFonts},
    shell_new::NewShellItem,
    thumbs::{self, ThumbKey},
};

#[derive(Clone, Copy, PartialEq)]
pub enum CtxAction {
    Open,
    OpenNewTab,
    OpenTerminal,
    Cut,
    Copy,
    Paste,
    CopyPath,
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
    AddNetworkLocation,
    Cleanup,
    Optimize,
    Format,
    PinQuickAccess,
    SelectAll,
    SelectNone,
    InvertSelection,
    FolderOptions,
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
        file_ext: Option<String>,
    },
    Submenu {
        label: &'static str,
        icon: &'static str,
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
}

impl ContextMenu {
    pub fn open_duration(count: usize) -> f32 {
        (CTX_ITEM_SECS + count as f32 * CTX_STAGGER + 0.02).max(CTX_PANEL_SECS)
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
}

pub struct ClosingMenu {
    pub x: f32,
    pub y: f32,
    pub items: Vec<CtxEntry>,
    pub start: Instant,
}

impl ClosingMenu {
    pub fn is_animating(&self) -> bool {
        self.start.elapsed().as_secs_f32() < CTX_CLOSE_SECS
    }
}

pub fn ctx_menu_height(items: &[CtxEntry]) -> f32 {
    8.0 + items
        .iter()
        .map(|e| if matches!(e, CtxEntry::Sep) { CTX_SEP_H } else { CTX_ITEM_H })
        .sum::<f32>()
}

pub fn hit_list(entries: &[CtxEntry], top_y: f32, y: f32) -> Option<usize> {
    let mut cy = top_y + 4.0;
    for (i, e) in entries.iter().enumerate() {
        let h = if matches!(e, CtxEntry::Sep) { CTX_SEP_H } else { CTX_ITEM_H };
        if y >= cy && y < cy + h && !matches!(e, CtxEntry::Sep) {
            return Some(i);
        }
        cy += h;
    }
    None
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
            file_ext: Some("__DIR__".to_string()),
        },
        CtxEntry::Item {
            label: "Shortcut".to_string(),
            icon: "",
            hint: "",
            action: CtxAction::NewShortcut,
            dot: false,
            enabled,
            file_ext: Some(".lnk".to_string()),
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
            file_ext: Some(ni.ext.clone()),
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
        file_ext: None,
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
        file_ext: None,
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
        file_ext: None,
    };
    vec![
        item("Cleanup", IC_DELETE, "", CtxAction::Cleanup, can_drive_tools),
        item("Optimize", IC_SETTINGS, "", CtxAction::Optimize, can_drive_tools),
        item("Format", IC_REFRESH, "", CtxAction::Format, can_format),
        CtxEntry::Sep,
        item("Pin to Quick access", IC_LINK, "", CtxAction::PinQuickAccess, can_pin),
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
    target_path: String,
    target_is_dir: bool,
    is_empty_space: bool,
    has_clip: bool,
    view_mode: ViewMode,
    sort_by: SortBy,
    sort_asc: bool,
    new_items: &[NewShellItem],
) -> ContextMenu {
    let is_pc = target_path == THIS_PC_PATH;
    let item = |label: &str, icon, hint, action, enabled| CtxEntry::Item {
        label: label.to_string(),
        icon,
        hint,
        action,
        dot: false,
        enabled,
        file_ext: None,
    };
    let vitem = |label: &str, icon, hint, vm: ViewMode, cur: ViewMode| CtxEntry::Item {
        label: label.to_string(),
        icon,
        hint,
        action: CtxAction::SetView(vm),
        dot: vm == cur,
        enabled: true,
        file_ext: None,
    };
    let sitem = |label: &str, action, active| CtxEntry::Item {
        label: label.to_string(),
        icon: if active { IC_CHECK } else { "" },
        hint: "",
        action,
        dot: false,
        enabled: true,
        file_ext: None,
    };

let view_sub = build_view_entries(view_mode);
    let sort_sub = build_sort_entries(sort_by, sort_asc);
    let group_sub = vec![
        sitem("Name", CtxAction::SetSort(SortBy::Name), sort_by == SortBy::Name),
        sitem("Type", CtxAction::SetSort(SortBy::Type), sort_by == SortBy::Type),
        sitem("Size", CtxAction::SetSort(SortBy::Size), sort_by == SortBy::Size),
        sitem("Date modified", CtxAction::SetSort(SortBy::Date), sort_by == SortBy::Date),
    ];
    let new_sub = build_new_entries(new_items, !is_pc);

    let items = if is_empty_space && is_pc {
        vec![
            CtxEntry::Submenu { label: "View", icon: IC_GRID, items: view_sub },
            CtxEntry::Submenu { label: "Sort by", icon: IC_SORT, items: sort_sub },
            CtxEntry::Submenu { label: "Group by", icon: IC_TILES, items: group_sub },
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
            CtxEntry::Submenu { label: "View", icon: IC_GRID, items: view_sub },
            CtxEntry::Submenu { label: "Sort by", icon: IC_SORT, items: sort_sub },
            item("Refresh", IC_REFRESH, "F5", CtxAction::Refresh, true),
            CtxEntry::Sep,
            item("Paste", IC_PASTE, "Ctrl+V", CtxAction::Paste, has_clip),
            item("Open in Terminal", IC_TERMINAL, "", CtxAction::OpenTerminal, true),
            item("Copy folder path", IC_LINK, "", CtxAction::CopyPath, true),
            CtxEntry::Sep,
            CtxEntry::Submenu { label: "New", icon: IC_ADD, items: new_sub },
            CtxEntry::Sep,
            item("Properties", IC_INFO, "Alt+Enter", CtxAction::Properties, true),
        ]
    } else {
        let mut v = vec![item("Open", IC_OPEN, "Enter", CtxAction::Open, true)];
        if target_is_dir {
            v.push(item("Open in new tab", IC_ADD, "", CtxAction::OpenNewTab, true));
            v.push(item("Open in Terminal", IC_TERMINAL, "", CtxAction::OpenTerminal, true));
        }
        v.push(CtxEntry::Sep);
        v.push(item("Cut", IC_CUT, "Ctrl+X", CtxAction::Cut, target_path.len() > 3));
        v.push(item("Copy", IC_COPY, "Ctrl+C", CtxAction::Copy, target_path.len() > 3));
        v.push(item("Copy path", IC_LINK, "", CtxAction::CopyPath, true));
        if target_path.len() > 3 {
            v.push(item("Rename", IC_RENAME, "F2", CtxAction::Rename, true));
            v.push(item("Delete", IC_DELETE, "Del", CtxAction::Delete, true));
        }
        v.push(CtxEntry::Sep);
        v.push(item("Properties", IC_INFO, "Alt+Enter", CtxAction::Properties, true));
        v
    };

    let h = ctx_menu_height(&items);
    let now = Instant::now();
    ContextMenu {
        x: x.min((win_w - CTX_W - 8.0).max(8.0)),
        y: y.min((win_h - h - 8.0).max(8.0)),
        target_path,
        target_is_dir,
        items,
        open_sub: None,
        open_time: now,
        sub_open_time: now,
    }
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
    let max_lbl_w = items
        .iter()
        .filter_map(|e| match e {
            CtxEntry::Item { label, hint, .. } => {
                Some(fonts.measure_width(&fonts.body, label) + if hint.is_empty() { 0.0 } else { 76.0 })
            }
            _ => None,
        })
        .fold(0.0f32, f32::max);
    let sw = (max_lbl_w + 68.0).clamp(SUB_W, 380.0);

    let mut y = cm.y + 4.0;
    for (i, e) in cm.items.iter().enumerate() {
        if i == sub_idx { break; }
        y += if matches!(e, CtxEntry::Sep) { CTX_SEP_H } else { CTX_ITEM_H };
    }
    let sh = ctx_menu_height(items);
    let sx = if cm.x + CTX_W + sw + 6.0 <= win_w {
        cm.x + CTX_W - 2.0
    } else {
        (cm.x - sw + 2.0).max(8.0)
    };
    let sy = y.min((win_h - sh - 8.0).max(8.0));
    Some((D2D_RECT_F { left: sx, top: sy, right: sx + sw, bottom: sy + sh }, items))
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
    raw_cache: &HashMap<ThumbKey, Option<thumbs::RawThumb>>,
    gpu_cache: &mut HashMap<ThumbKey, Option<ID2D1Bitmap>>,
) {
    let mut cy = top_y + 4.0;
    for (i, entry) in entries.iter().enumerate() {
        let is_sep = matches!(entry, CtxEntry::Sep);
        let row_h = if is_sep { CTX_SEP_H } else { CTX_ITEM_H };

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
                let base_ir = D2D_RECT_F {
                    left: x + 5.0,
                    top: cy + dy + 1.0,
                    right: x + w - 5.0,
                    bottom: cy + dy + CTX_ITEM_H - 1.0,
                };
                let (icx, icy) = ((base_ir.left + base_ir.right) * 0.5, (base_ir.top + base_ir.bottom) * 0.5);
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
                let (ic_left, txt_left, hint_w) = if w > 250.0 {
                    (base_ir.left + 16.0, base_ir.left + 42.0, if hint.is_empty() { 10.0 } else { 88.0 })
                } else {
                    (base_ir.left + 4.0, base_ir.left + 32.0, if hint.is_empty() { 10.0 } else { 62.0 })
                };
                if let Some(ext) = file_ext {
                    let ic_y = (base_ir.top + base_ir.bottom - 17.0) * 0.5;
                    let ia = if *enabled { alpha } else { alpha * 0.35 };
                    if ext == "__DIR__" {
                        p.folder_icon(ic_left + 1.0, ic_y, 17.0, ia);
                    } else if !p.new_item_shell_icon(hwnd, raw_cache, gpu_cache, ic_left + 1.0, ic_y, 17.0, ext, ia) {
                        p.new_item_icon(fonts, ic_left + 1.0, ic_y, 17.0, ext, ia);
                    }
                } else if !icon.is_empty() {
                    p.text(
                        icon,
                        &fonts.icon_sm,
                        D2D_RECT_F { left: ic_left, top: base_ir.top, right: ic_left + 22.0, bottom: base_ir.bottom },
                        if *dot { with_alpha(accent, alpha) } else if *enabled { text_mid } else { with_alpha(rgba(1.0, 1.0, 1.0, 0.25), alpha) },
                    );
                }
                p.text(label, &fonts.body, D2D_RECT_F { left: txt_left, top: base_ir.top, right: base_ir.right - hint_w, bottom: base_ir.bottom }, fg);
                if !hint.is_empty() {
                    p.text(hint, &fonts.small, D2D_RECT_F { left: base_ir.right - hint_w, top: base_ir.top, right: base_ir.right - 8.0, bottom: base_ir.bottom }, text_dim);
                }
            }
            CtxEntry::Submenu { label, icon, .. } => {
                let base_ir = D2D_RECT_F {
                    left: x + 5.0,
                    top: cy + dy + 1.0,
                    right: x + w - 5.0,
                    bottom: cy + dy + CTX_ITEM_H - 1.0,
                };
                let (icx, icy) = ((base_ir.left + base_ir.right) * 0.5, (base_ir.top + base_ir.bottom) * 0.5);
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
    raw_cache: &HashMap<ThumbKey, Option<thumbs::RawThumb>>,
    gpu_cache: &mut HashMap<ThumbKey, Option<ID2D1Bitmap>>,
) {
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
            unsafe { p.ctx.PushAxisAlignedClip(&mr, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE); }
            draw_ctx_entries(p, fonts, &cc.items, cc.x, cc.y, CTX_W, |_| false, accent, None, 10.0, a, e * 14.0, hwnd, raw_cache, gpu_cache);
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

        p.draw_rr(mr, rad, with_alpha(rgba(0.075, 0.08, 0.105, 0.97), p_a), with_alpha(border_hi, p_a));
        p.fill_rect(mr.left + 10.0, mr.top + 0.8, mr.right - 10.0, mr.top + 1.6, with_alpha(rgba(1.0, 1.0, 1.0, 0.24), p_a));
        unsafe { p.ctx.PushAxisAlignedClip(&mr, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE); }
        draw_ctx_entries(p, fonts, &cm.items, cm.x, cm.y, CTX_W, |i| hover_ctx_item == Some(i), accent, cm.open_sub, elapsed, p_a, 0.0, hwnd, raw_cache, gpu_cache);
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
            p.draw_rr(sr, s_rad, with_alpha(rgba(0.075, 0.08, 0.105, 0.98), sp_a), with_alpha(border_hi, sp_a));
            p.fill_rect(sr.left + 10.0, sr.top + 0.8, sr.right - 10.0, sr.top + 1.6, with_alpha(rgba(1.0, 1.0, 1.0, 0.24), sp_a));
            unsafe { p.ctx.PushAxisAlignedClip(&sr, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE); }
            draw_ctx_entries(p, fonts, sitems, sr_base.left, sr_base.top, sw, |i| hover_sub_item == Some(i), accent, None, s_elapsed, sp_a, 0.0, hwnd, raw_cache, gpu_cache);
            unsafe { p.ctx.PopAxisAlignedClip(); }
        }
    }
}