use std::{
    env, fs,
    path::{Path, PathBuf},
    time::Instant,
};

use windows::Win32::Graphics::Direct2D::{
    Common::{D2D1_COLOR_F, D2D_RECT_F},
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
};

use crate::{
    config::{
        ease_out_back_amt, ease_out_cubic, rgba, with_alpha, IC_CHECK, IC_CHEVRON_DOWN, IC_CLOSE,
    },
    gfx::{Painter, UiFonts},
};

pub const OPTIONS_W: f32 = 424.0;
pub const OPTIONS_H: f32 = 532.0;
const OPTIONS_TITLE_H: f32 = 36.0;
const OPTIONS_TABS_H: f32 = 32.0;
const OPTIONS_ANIM_SECS: f32 = 0.24;
const OPTIONS_TAB_ANIM_SECS: f32 = 0.20;
const ADV_ROW_H: f32 = 24.0;

#[derive(Clone, Copy, PartialEq)]
pub struct ExplorerOptions {
    // General
    pub open_to_this_pc: bool,
    pub same_window: bool,
    pub single_click_open: bool,
    pub underline_always: bool,
    pub show_recent_paths: bool,
    pub show_frequent_folders: bool,
    pub show_office_files: bool,
    // View -> Advanced settings (Windows 11 complete list)
    pub always_icons_never_thumbs: bool,
    pub compact_view: bool,
    pub thumb_file_icon: bool,
    pub show_sizes: bool,
    pub full_path_title: bool,
    pub show_hidden: bool,
    pub hide_empty_drives: bool,
    pub hide_extensions: bool,
    pub hide_merge_conflicts: bool,
    pub hide_protected_os: bool,
    pub separate_process: bool,
    pub restore_prev_windows: bool,
    pub show_drive_letters: bool,
    pub ntfs_color: bool,
    pub popup_desc: bool,
    pub preview_handlers: bool,
    pub show_status_bar: bool,
    pub sync_notifications: bool,
    pub item_checkboxes: bool,
    pub sharing_wizard: bool,
    pub type_to_search: bool,
    pub nav_avail_status: bool,
    pub nav_expand_open: bool,
    pub nav_show_all: bool,
    pub nav_show_libs: bool,
    // Search
    pub search_no_index: bool,
    pub search_recursive: bool,
    pub search_hidden: bool,
    pub search_system_dirs: bool,
    pub search_compressed: bool,
    pub search_contents: bool,
}

impl Default for ExplorerOptions {
    fn default() -> Self {
        Self {
            open_to_this_pc: true,
            same_window: true,
            single_click_open: false,
            underline_always: false,
            show_recent_paths: true,
            show_frequent_folders: true,
            show_office_files: false,
            always_icons_never_thumbs: false,
            compact_view: false,
            thumb_file_icon: true,
            show_sizes: true,
            full_path_title: false,
            show_hidden: false,
            hide_empty_drives: true,
            hide_extensions: false,
            hide_merge_conflicts: true,
            hide_protected_os: true,
            separate_process: false,
            restore_prev_windows: false,
            show_drive_letters: true,
            ntfs_color: false,
            popup_desc: true,
            preview_handlers: true,
            show_status_bar: true,
            sync_notifications: true,
            item_checkboxes: false,
            sharing_wizard: true,
            type_to_search: false,
            nav_avail_status: false,
            nav_expand_open: false,
            nav_show_all: false,
            nav_show_libs: false,
            search_no_index: false,
            search_recursive: true,
            search_hidden: false,
            search_system_dirs: false,
            search_compressed: false,
            search_contents: false,
        }
    }
}

impl ExplorerOptions {
    fn get_bool(&self, k: AdvBool) -> bool {
        match k {
            AdvBool::AlwaysIcons => self.always_icons_never_thumbs,
            AdvBool::CompactView => self.compact_view,
            AdvBool::ThumbIcon => self.thumb_file_icon,
            AdvBool::FolderTipSize => self.show_sizes,
            AdvBool::FullPathTitle => self.full_path_title,
            AdvBool::HideEmptyDrives => self.hide_empty_drives,
            AdvBool::HideExtensions => self.hide_extensions,
            AdvBool::HideMergeConflicts => self.hide_merge_conflicts,
            AdvBool::HideProtectedOs => self.hide_protected_os,
            AdvBool::SeparateProcess => self.separate_process,
            AdvBool::RestorePrevWindows => self.restore_prev_windows,
            AdvBool::ShowDriveLetters => self.show_drive_letters,
            AdvBool::NtfsColor => self.ntfs_color,
            AdvBool::PopupDesc => self.popup_desc,
            AdvBool::PreviewHandlers => self.preview_handlers,
            AdvBool::ShowStatusBar => self.show_status_bar,
            AdvBool::SyncNotifs => self.sync_notifications,
            AdvBool::ItemCheckboxes => self.item_checkboxes,
            AdvBool::SharingWizard => self.sharing_wizard,
            AdvBool::NavAvailStatus => self.nav_avail_status,
            AdvBool::NavExpandOpen => self.nav_expand_open,
            AdvBool::NavShowAll => self.nav_show_all,
            AdvBool::NavShowLibs => self.nav_show_libs,
        }
    }

    fn toggle_bool(&mut self, k: AdvBool) {
        let slot = match k {
            AdvBool::AlwaysIcons => &mut self.always_icons_never_thumbs,
            AdvBool::CompactView => &mut self.compact_view,
            AdvBool::ThumbIcon => &mut self.thumb_file_icon,
            AdvBool::FolderTipSize => &mut self.show_sizes,
            AdvBool::FullPathTitle => &mut self.full_path_title,
            AdvBool::HideEmptyDrives => &mut self.hide_empty_drives,
            AdvBool::HideExtensions => &mut self.hide_extensions,
            AdvBool::HideMergeConflicts => &mut self.hide_merge_conflicts,
            AdvBool::HideProtectedOs => &mut self.hide_protected_os,
            AdvBool::SeparateProcess => &mut self.separate_process,
            AdvBool::RestorePrevWindows => &mut self.restore_prev_windows,
            AdvBool::ShowDriveLetters => &mut self.show_drive_letters,
            AdvBool::NtfsColor => &mut self.ntfs_color,
            AdvBool::PopupDesc => &mut self.popup_desc,
            AdvBool::PreviewHandlers => &mut self.preview_handlers,
            AdvBool::ShowStatusBar => &mut self.show_status_bar,
            AdvBool::SyncNotifs => &mut self.sync_notifications,
            AdvBool::ItemCheckboxes => &mut self.item_checkboxes,
            AdvBool::SharingWizard => &mut self.sharing_wizard,
            AdvBool::NavAvailStatus => &mut self.nav_avail_status,
            AdvBool::NavExpandOpen => &mut self.nav_expand_open,
            AdvBool::NavShowAll => &mut self.nav_show_all,
            AdvBool::NavShowLibs => &mut self.nav_show_libs,
        };
        *slot = !*slot;
    }
}

#[derive(Clone, Copy)]
enum AdvBool {
    AlwaysIcons,
    CompactView,
    ThumbIcon,
    FolderTipSize,
    FullPathTitle,
    HideEmptyDrives,
    HideExtensions,
    HideMergeConflicts,
    HideProtectedOs,
    SeparateProcess,
    RestorePrevWindows,
    ShowDriveLetters,
    NtfsColor,
    PopupDesc,
    PreviewHandlers,
    ShowStatusBar,
    SyncNotifs,
    ItemCheckboxes,
    SharingWizard,
    NavAvailStatus,
    NavExpandOpen,
    NavShowAll,
    NavShowLibs,
}

#[derive(Clone, Copy)]
enum AdvRadioGroup {
    Hidden,
    TypeInList,
}

#[derive(Clone, Copy)]
enum AdvRow {
    Header(&'static str, u8),
    Check(AdvBool, &'static str, u8),
    Radio(AdvRadioGroup, bool, &'static str, u8),
}

const ADV_ROWS: &[AdvRow] = &[
    AdvRow::Header("Files and Folders", 0),
    AdvRow::Check(AdvBool::AlwaysIcons, "Always show icons, never thumbnails", 1),
    AdvRow::Check(AdvBool::CompactView, "Decrease space between items (compact view)", 1),
    AdvRow::Check(AdvBool::ThumbIcon, "Display file icon on thumbnails", 1),
    AdvRow::Check(AdvBool::FolderTipSize, "Display file size information in folder tips", 1),
    AdvRow::Check(AdvBool::FullPathTitle, "Display the full path in the title bar", 1),
    AdvRow::Header("Hidden files and folders", 1),
    AdvRow::Radio(AdvRadioGroup::Hidden, false, "Don't show hidden files, folders, or drives", 2),
    AdvRow::Radio(AdvRadioGroup::Hidden, true, "Show hidden files, folders, and drives", 2),
    AdvRow::Check(AdvBool::HideEmptyDrives, "Hide empty drives", 1),
    AdvRow::Check(AdvBool::HideExtensions, "Hide extensions for known file types", 1),
    AdvRow::Check(AdvBool::HideMergeConflicts, "Hide folder merge conflicts", 1),
    AdvRow::Check(AdvBool::HideProtectedOs, "Hide protected operating system files (Recommended)", 1),
    AdvRow::Check(AdvBool::SeparateProcess, "Launch folder windows in a separate process", 1),
    AdvRow::Check(AdvBool::RestorePrevWindows, "Restore previous folder windows at logon", 1),
    AdvRow::Check(AdvBool::ShowDriveLetters, "Show drive letters", 1),
    AdvRow::Check(AdvBool::NtfsColor, "Show encrypted or compressed NTFS files in color", 1),
    AdvRow::Check(AdvBool::PopupDesc, "Show pop-up description for folder and desktop items", 1),
    AdvRow::Check(AdvBool::PreviewHandlers, "Show preview handlers in preview pane", 1),
    AdvRow::Check(AdvBool::ShowStatusBar, "Show status bar", 1),
    AdvRow::Check(AdvBool::SyncNotifs, "Show sync provider notifications", 1),
    AdvRow::Check(AdvBool::ItemCheckboxes, "Use check boxes to select items", 1),
    AdvRow::Check(AdvBool::SharingWizard, "Use Sharing Wizard (Recommended)", 1),
    AdvRow::Header("When typing into list view", 1),
    AdvRow::Radio(AdvRadioGroup::TypeInList, true, "Automatically type into the Search Box", 2),
    AdvRow::Radio(AdvRadioGroup::TypeInList, false, "Select the typed item in the view", 2),
    AdvRow::Header("Navigation pane", 0),
    AdvRow::Check(AdvBool::NavAvailStatus, "Always show availability status", 1),
    AdvRow::Check(AdvBool::NavExpandOpen, "Expand to open folder", 1),
    AdvRow::Check(AdvBool::NavShowAll, "Show all folders", 1),
    AdvRow::Check(AdvBool::NavShowLibs, "Show libraries", 1),
];

fn options_path() -> Option<PathBuf> {
    let dir = Path::new(&env::var("APPDATA").ok()?).join("Explorust");
    let _ = fs::create_dir_all(&dir);
    Some(dir.join("options.cfg"))
}

pub fn load_options() -> ExplorerOptions {
    let mut o = ExplorerOptions::default();
    if let Some(p) = options_path() {
        if let Ok(txt) = fs::read_to_string(p) {
            for line in txt.lines() {
                let Some((k, v)) = line.split_once('=') else { continue };
                let b = v.trim() == "1" || v.trim().eq_ignore_ascii_case("true");
                match k.trim() {
                    "open_to_this_pc" => o.open_to_this_pc = b,
                    "same_window" => o.same_window = b,
                    "single_click_open" => o.single_click_open = b,
                    "underline_always" => o.underline_always = b,
                    "show_recent_paths" => o.show_recent_paths = b,
                    "show_frequent_folders" => o.show_frequent_folders = b,
                    "show_office_files" => o.show_office_files = b,
                    "always_icons_never_thumbs" => o.always_icons_never_thumbs = b,
                    "compact_view" => o.compact_view = b,
                    "thumb_file_icon" => o.thumb_file_icon = b,
                    "show_sizes" => o.show_sizes = b,
                    "full_path_title" => o.full_path_title = b,
                    "show_hidden" => o.show_hidden = b,
                    "hide_empty_drives" => o.hide_empty_drives = b,
                    "hide_extensions" => o.hide_extensions = b,
                    "hide_merge_conflicts" => o.hide_merge_conflicts = b,
                    "hide_protected_os" => o.hide_protected_os = b,
                    "separate_process" => o.separate_process = b,
                    "restore_prev_windows" => o.restore_prev_windows = b,
                    "show_drive_letters" => o.show_drive_letters = b,
                    "ntfs_color" => o.ntfs_color = b,
                    "popup_desc" => o.popup_desc = b,
                    "preview_handlers" => o.preview_handlers = b,
                    "show_status_bar" => o.show_status_bar = b,
                    "sync_notifications" => o.sync_notifications = b,
                    "item_checkboxes" => o.item_checkboxes = b,
                    "sharing_wizard" => o.sharing_wizard = b,
                    "type_to_search" => o.type_to_search = b,
                    "nav_avail_status" => o.nav_avail_status = b,
                    "nav_expand_open" => o.nav_expand_open = b,
                    "nav_show_all" => o.nav_show_all = b,
                    "nav_show_libs" => o.nav_show_libs = b,
                    "search_no_index" => o.search_no_index = b,
                    "search_recursive" => o.search_recursive = b,
                    "search_hidden" => o.search_hidden = b,
                    "search_system_dirs" => o.search_system_dirs = b,
                    "search_compressed" => o.search_compressed = b,
                    "search_contents" => o.search_contents = b,
                    _ => {}
                }
            }
        }
    }
    o
}

pub fn save_options(o: &ExplorerOptions) {
    let Some(p) = options_path() else { return };
    let b = |v: bool| if v { 1 } else { 0 };
    let content = format!(
        "open_to_this_pc={}\nsame_window={}\nsingle_click_open={}\nunderline_always={}\n\
         show_recent_paths={}\nshow_frequent_folders={}\nshow_office_files={}\n\
         always_icons_never_thumbs={}\ncompact_view={}\nthumb_file_icon={}\n\
         show_sizes={}\nfull_path_title={}\nshow_hidden={}\nhide_empty_drives={}\n\
         hide_extensions={}\nhide_merge_conflicts={}\nhide_protected_os={}\n\
         separate_process={}\nrestore_prev_windows={}\nshow_drive_letters={}\n\
         ntfs_color={}\npopup_desc={}\npreview_handlers={}\nshow_status_bar={}\n\
         sync_notifications={}\nitem_checkboxes={}\nsharing_wizard={}\ntype_to_search={}\n\
         nav_avail_status={}\nnav_expand_open={}\nnav_show_all={}\nnav_show_libs={}\n\
         search_no_index={}\nsearch_recursive={}\nsearch_hidden={}\nsearch_system_dirs={}\n\
         search_compressed={}\nsearch_contents={}\n",
        b(o.open_to_this_pc), b(o.same_window), b(o.single_click_open), b(o.underline_always),
        b(o.show_recent_paths), b(o.show_frequent_folders), b(o.show_office_files),
        b(o.always_icons_never_thumbs), b(o.compact_view), b(o.thumb_file_icon),
        b(o.show_sizes), b(o.full_path_title), b(o.show_hidden), b(o.hide_empty_drives),
        b(o.hide_extensions), b(o.hide_merge_conflicts), b(o.hide_protected_os),
        b(o.separate_process), b(o.restore_prev_windows), b(o.show_drive_letters),
        b(o.ntfs_color), b(o.popup_desc), b(o.preview_handlers), b(o.show_status_bar),
        b(o.sync_notifications), b(o.item_checkboxes), b(o.sharing_wizard), b(o.type_to_search),
        b(o.nav_avail_status), b(o.nav_expand_open), b(o.nav_show_all), b(o.nav_show_libs),
        b(o.search_no_index), b(o.search_recursive), b(o.search_hidden), b(o.search_system_dirs),
        b(o.search_compressed), b(o.search_contents),
    );
    let _ = fs::write(p, content);
}

#[derive(Clone, Copy, PartialEq)]
pub enum OptionsTab {
    General,
    View,
    Search,
}

#[derive(Clone, Copy, PartialEq)]
pub enum OptionsHit {
    None,
    TitleBar,
    Close,
    Tab(usize),
    // General
    OpenToBox,
    OpenToItem(usize), // 0 = Home, 1 = This PC
    SameWindow,
    OwnWindow,
    SingleClick,
    UnderlineAlways,
    UnderlineHover,
    DoubleClick,
    ShowRecent,
    ShowFrequent,
    ShowOffice,
    ClearHistory,
    // View
    ApplyToFolders,
    ResetFolders,
    AdvItem(usize),
    // Search
    SearchNoIndex,
    SearchSysDirs,
    SearchCompressed,
    SearchContents,
    // Common
    RestoreDefaults,
    Ok,
    Cancel,
    Apply,
}

pub enum OptionsAction {
    None,
    Close,
    Apply,
    OkApply,
    ClearHistory,
    ApplyToFolders,
    ResetFolders,
    StartDrag,
}

pub struct OptionsLayout {
    pub win: D2D_RECT_F,
    pub title: D2D_RECT_F,
    pub close: D2D_RECT_F,
    pub tabs: [(OptionsTab, &'static str, D2D_RECT_F); 3],
    pub body: D2D_RECT_F,
    // General
    pub open_to_box: D2D_RECT_F,
    pub open_to_dd: D2D_RECT_F,
    pub same_win: D2D_RECT_F,
    pub own_win: D2D_RECT_F,
    pub single_click: D2D_RECT_F,
    pub underline_always: D2D_RECT_F,
    pub underline_hover: D2D_RECT_F,
    pub double_click: D2D_RECT_F,
    pub show_recent: D2D_RECT_F,
    pub show_frequent: D2D_RECT_F,
    pub show_office: D2D_RECT_F,
    pub clear_btn: D2D_RECT_F,
    // View
    pub apply_folders_btn: D2D_RECT_F,
    pub reset_folders_btn: D2D_RECT_F,
    pub adv_box: D2D_RECT_F,
    // Search
    pub search_no_index: D2D_RECT_F,
    pub search_sys_dirs: D2D_RECT_F,
    pub search_compressed: D2D_RECT_F,
    pub search_contents: D2D_RECT_F,
    // Common
    pub restore_btn: D2D_RECT_F,
    pub ok: D2D_RECT_F,
    pub cancel: D2D_RECT_F,
    pub apply: D2D_RECT_F,
}

impl OptionsLayout {
    pub fn compute(win: D2D_RECT_F) -> Self {
        let title = D2D_RECT_F { left: win.left, top: win.top, right: win.right - 40.0, bottom: win.top + OPTIONS_TITLE_H };
        let close = D2D_RECT_F { left: win.right - 38.0, top: win.top + 5.0, right: win.right - 8.0, bottom: win.top + OPTIONS_TITLE_H - 4.0 };
        let body = D2D_RECT_F { left: win.left + 12.0, top: win.top + OPTIONS_TITLE_H + OPTIONS_TABS_H, right: win.right - 12.0, bottom: win.bottom - 52.0 };
        let tab_top = body.top - OPTIONS_TABS_H + 4.0;
        let x0 = body.left;
        let tabs = [
            (OptionsTab::General, "General", D2D_RECT_F { left: x0, top: tab_top, right: x0 + 74.0, bottom: body.top + 1.0 }),
            (OptionsTab::View, "View", D2D_RECT_F { left: x0 + 74.0, top: tab_top, right: x0 + 138.0, bottom: body.top + 1.0 }),
            (OptionsTab::Search, "Search", D2D_RECT_F { left: x0 + 138.0, top: tab_top, right: x0 + 206.0, bottom: body.top + 1.0 }),
        ];
        let (bx, by, bw) = (body.left, body.top, body.right - body.left);
        let open_to_box = D2D_RECT_F { left: bx + 162.0, top: by + 16.0, right: bx + bw - 14.0, bottom: by + 42.0 };
        let open_to_dd = D2D_RECT_F { left: open_to_box.left, top: open_to_box.bottom + 2.0, right: open_to_box.right, bottom: open_to_box.bottom + 2.0 + 56.0 };

        let same_win = D2D_RECT_F { left: bx + 26.0, top: by + 72.0, right: bx + bw - 22.0, bottom: by + 95.0 };
        let own_win = D2D_RECT_F { left: bx + 26.0, top: by + 97.0, right: bx + bw - 22.0, bottom: by + 120.0 };

        let single_click = D2D_RECT_F { left: bx + 26.0, top: by + 154.0, right: bx + bw - 22.0, bottom: by + 177.0 };
        let underline_always = D2D_RECT_F { left: bx + 48.0, top: by + 179.0, right: bx + bw - 22.0, bottom: by + 200.0 };
        let underline_hover = D2D_RECT_F { left: bx + 48.0, top: by + 201.0, right: bx + bw - 22.0, bottom: by + 222.0 };
        let double_click = D2D_RECT_F { left: bx + 26.0, top: by + 224.0, right: bx + bw - 22.0, bottom: by + 247.0 };

        let show_recent = D2D_RECT_F { left: bx + 26.0, top: by + 280.0, right: bx + bw - 22.0, bottom: by + 301.0 };
        let show_frequent = D2D_RECT_F { left: bx + 26.0, top: by + 303.0, right: bx + bw - 22.0, bottom: by + 324.0 };
        let show_office = D2D_RECT_F { left: bx + 26.0, top: by + 326.0, right: bx + bw - 22.0, bottom: by + 347.0 };
        let clear_btn = D2D_RECT_F { left: bx + bw - 96.0, top: by + 349.0, right: bx + bw - 24.0, bottom: by + 373.0 };

        let apply_folders_btn = D2D_RECT_F { left: bx + 84.0, top: by + 68.0, right: bx + 218.0, bottom: by + 94.0 };
        let reset_folders_btn = D2D_RECT_F { left: bx + 230.0, top: by + 68.0, right: bx + bw - 26.0, bottom: by + 94.0 };
        let adv_box = D2D_RECT_F { left: bx + 14.0, top: by + 132.0, right: bx + bw - 14.0, bottom: by + 368.0 };

        let search_no_index = D2D_RECT_F { left: bx + 24.0, top: by + 40.0, right: bx + bw - 22.0, bottom: by + 76.0 };
        let search_sys_dirs = D2D_RECT_F { left: bx + 24.0, top: by + 128.0, right: bx + bw - 22.0, bottom: by + 152.0 };
        let search_compressed = D2D_RECT_F { left: bx + 24.0, top: by + 156.0, right: bx + bw - 22.0, bottom: by + 180.0 };
        let search_contents = D2D_RECT_F { left: bx + 24.0, top: by + 184.0, right: bx + bw - 22.0, bottom: by + 220.0 };

        let restore_btn = D2D_RECT_F { left: bx + bw - 134.0, top: by + 380.0, right: bx + bw - 14.0, bottom: by + 404.0 };
        let (btn_y, btn_h, btn_w) = (win.bottom - 40.0, 28.0, 80.0);
        let apply = D2D_RECT_F { left: win.right - 12.0 - btn_w, top: btn_y, right: win.right - 12.0, bottom: btn_y + btn_h };
        let cancel = D2D_RECT_F { left: apply.left - 8.0 - btn_w, top: btn_y, right: apply.left - 8.0, bottom: btn_y + btn_h };
        let ok = D2D_RECT_F { left: cancel.left - 8.0 - btn_w, top: btn_y, right: cancel.left - 8.0, bottom: btn_y + btn_h };

        Self {
            win, title, close, tabs, body,
            open_to_box, open_to_dd, same_win, own_win,
            single_click, underline_always, underline_hover, double_click,
            show_recent, show_frequent, show_office, clear_btn,
            apply_folders_btn, reset_folders_btn, adv_box,
            search_no_index, search_sys_dirs, search_compressed, search_contents,
            restore_btn, ok, cancel, apply,
        }
    }
}

pub struct OptionsDialog {
    pub orig: ExplorerOptions,
    pub pending: ExplorerOptions,
    pub tab: OptionsTab,
    pub open_to_dropdown: bool,
    pub adv_scroll: f32,
    pub tab_anim_start: Instant,
    pub tab_anim_dir: f32,
    pub tab_from_x: f32,
    pub tab_from_w: f32,
    pub pos: Option<(f32, f32)>,
    pub open_time: Instant,
}

fn in_rect(r: D2D_RECT_F, x: f32, y: f32) -> bool {
    x >= r.left && x <= r.right && y >= r.top && y <= r.bottom
}

fn adv_max_scroll(box_h: f32) -> f32 {
    (ADV_ROWS.len() as f32 * ADV_ROW_H + 8.0 - box_h).max(0.0)
}

impl OptionsDialog {
    pub fn new(current: ExplorerOptions) -> Self {
        let now = Instant::now();
        Self {
            orig: current,
            pending: current,
            tab: OptionsTab::General,
            open_to_dropdown: false,
            adv_scroll: 0.0,
            tab_anim_start: now,
            tab_anim_dir: 1.0,
            tab_from_x: 0.0,
            tab_from_w: 74.0,
            pos: None,
            open_time: now,
        }
    }

    pub fn is_animating(&self) -> bool {
        self.open_time.elapsed().as_secs_f32() < OPTIONS_ANIM_SECS
            || self.tab_anim_start.elapsed().as_secs_f32() < OPTIONS_TAB_ANIM_SECS
    }

    pub fn is_dirty(&self) -> bool {
        self.pending != self.orig
    }

    pub fn scroll_adv(&mut self, delta: f32, win_w: f32, win_h: f32) -> bool {
        if self.tab != OptionsTab::View { return false; }
        let pl = self.layout(win_w, win_h);
        let max_s = adv_max_scroll(pl.adv_box.bottom - pl.adv_box.top);
        let next = (self.adv_scroll - (delta / 120.0) * 48.0).clamp(0.0, max_s);
        if (next - self.adv_scroll).abs() > 0.1 {
            self.adv_scroll = next;
            return true;
        }
        false
    }

    pub fn window_rect(&self, win_w: f32, win_h: f32) -> D2D_RECT_F {
        let (l, t) = if let Some((px, py)) = self.pos {
            (px.clamp(8.0, (win_w - OPTIONS_W - 8.0).max(8.0)), py.clamp(8.0, (win_h - OPTIONS_H - 8.0).max(8.0)))
        } else {
            (((win_w - OPTIONS_W) * 0.5).max(8.0), ((win_h - OPTIONS_H) * 0.5).max(16.0))
        };
        D2D_RECT_F { left: l, top: t, right: l + OPTIONS_W, bottom: t + OPTIONS_H }
    }

    pub fn layout(&self, win_w: f32, win_h: f32) -> OptionsLayout {
        OptionsLayout::compute(self.window_rect(win_w, win_h))
    }

    pub fn switch_tab(&mut self, idx: usize) {
        let tabs = [OptionsTab::General, OptionsTab::View, OptionsTab::Search];
        let Some(&target) = tabs.get(idx) else { return };
        if target == self.tab { return; }
        let offsets = [(0.0f32, 74.0f32), (74.0, 64.0), (138.0, 68.0)];
        let old_idx = match self.tab { OptionsTab::General => 0, OptionsTab::View => 1, OptionsTab::Search => 2 };
        self.tab_from_x = offsets[old_idx].0;
        self.tab_from_w = offsets[old_idx].1;
        self.tab_anim_dir = if idx > old_idx { 1.0 } else { -1.0 };
        self.tab_anim_start = Instant::now();
        self.tab = target;
        self.open_to_dropdown = false;
    }

    pub fn hit_test(&self, win_w: f32, win_h: f32, x: f32, y: f32) -> OptionsHit {
        let pl = self.layout(win_w, win_h);
        if in_rect(pl.close, x, y) { return OptionsHit::Close; }
        if self.open_to_dropdown && in_rect(pl.open_to_dd, x, y) {
            let idx = ((y - pl.open_to_dd.top - 2.0) / 26.0).floor() as isize;
            if idx == 0 || idx == 1 { return OptionsHit::OpenToItem(idx as usize); }
            return OptionsHit::None;
        }
        for (idx, (_, _, tr)) in pl.tabs.iter().enumerate() {
            if in_rect(*tr, x, y) { return OptionsHit::Tab(idx); }
        }
        if in_rect(pl.ok, x, y) { return OptionsHit::Ok; }
        if in_rect(pl.cancel, x, y) { return OptionsHit::Cancel; }
        if in_rect(pl.apply, x, y) { return OptionsHit::Apply; }
        if in_rect(pl.restore_btn, x, y) { return OptionsHit::RestoreDefaults; }
        match self.tab {
            OptionsTab::General => {
                if in_rect(pl.open_to_box, x, y) { return OptionsHit::OpenToBox; }
                if in_rect(pl.same_win, x, y) { return OptionsHit::SameWindow; }
                if in_rect(pl.own_win, x, y) { return OptionsHit::OwnWindow; }
                if in_rect(pl.single_click, x, y) { return OptionsHit::SingleClick; }
                if self.pending.single_click_open {
                    if in_rect(pl.underline_always, x, y) { return OptionsHit::UnderlineAlways; }
                    if in_rect(pl.underline_hover, x, y) { return OptionsHit::UnderlineHover; }
                }
                if in_rect(pl.double_click, x, y) { return OptionsHit::DoubleClick; }
                if in_rect(pl.show_recent, x, y) { return OptionsHit::ShowRecent; }
                if in_rect(pl.show_frequent, x, y) { return OptionsHit::ShowFrequent; }
                if in_rect(pl.show_office, x, y) { return OptionsHit::ShowOffice; }
                if in_rect(pl.clear_btn, x, y) { return OptionsHit::ClearHistory; }
            }
            OptionsTab::View => {
                if in_rect(pl.apply_folders_btn, x, y) { return OptionsHit::ApplyToFolders; }
                if in_rect(pl.reset_folders_btn, x, y) { return OptionsHit::ResetFolders; }
                if in_rect(pl.adv_box, x, y) && x < pl.adv_box.right - 12.0 {
                    let ry = y - (pl.adv_box.top + 4.0) + self.adv_scroll;
                    let idx = (ry / ADV_ROW_H).floor() as isize;
                    if idx >= 0 && (idx as usize) < ADV_ROWS.len() {
                        if !matches!(ADV_ROWS[idx as usize], AdvRow::Header(..)) {
                            return OptionsHit::AdvItem(idx as usize);
                        }
                    }
                }
            }
            OptionsTab::Search => {
                if in_rect(pl.search_no_index, x, y) { return OptionsHit::SearchNoIndex; }
                if in_rect(pl.search_sys_dirs, x, y) { return OptionsHit::SearchSysDirs; }
                if in_rect(pl.search_compressed, x, y) { return OptionsHit::SearchCompressed; }
                if in_rect(pl.search_contents, x, y) { return OptionsHit::SearchContents; }
            }
        }
        if in_rect(pl.title, x, y) { return OptionsHit::TitleBar; }
        OptionsHit::None
    }

    pub fn handle_hit(&mut self, hit: OptionsHit) -> OptionsAction {
        if !matches!(hit, OptionsHit::OpenToBox | OptionsHit::OpenToItem(_)) {
            self.open_to_dropdown = false;
        }
        match hit {
            OptionsHit::Close | OptionsHit::Cancel => OptionsAction::Close,
            OptionsHit::Ok => OptionsAction::OkApply,
            OptionsHit::Apply => OptionsAction::Apply,
            OptionsHit::Tab(i) => { self.switch_tab(i); OptionsAction::None }
            OptionsHit::OpenToBox => { self.open_to_dropdown = !self.open_to_dropdown; OptionsAction::None }
            OptionsHit::OpenToItem(i) => {
                self.pending.open_to_this_pc = i == 1;
                self.open_to_dropdown = false;
                OptionsAction::None
            }
            OptionsHit::SameWindow => { self.pending.same_window = true; OptionsAction::None }
            OptionsHit::OwnWindow => { self.pending.same_window = false; OptionsAction::None }
            OptionsHit::SingleClick => { self.pending.single_click_open = true; OptionsAction::None }
            OptionsHit::DoubleClick => { self.pending.single_click_open = false; OptionsAction::None }
            OptionsHit::UnderlineAlways => { self.pending.underline_always = true; OptionsAction::None }
            OptionsHit::UnderlineHover => { self.pending.underline_always = false; OptionsAction::None }
            OptionsHit::ShowRecent => { self.pending.show_recent_paths = !self.pending.show_recent_paths; OptionsAction::None }
            OptionsHit::ShowFrequent => { self.pending.show_frequent_folders = !self.pending.show_frequent_folders; OptionsAction::None }
            OptionsHit::ShowOffice => { self.pending.show_office_files = !self.pending.show_office_files; OptionsAction::None }
            OptionsHit::ClearHistory => OptionsAction::ClearHistory,
            OptionsHit::ApplyToFolders => OptionsAction::ApplyToFolders,
            OptionsHit::ResetFolders => OptionsAction::ResetFolders,
            OptionsHit::AdvItem(idx) => {
                if let Some(row) = ADV_ROWS.get(idx) {
                    match *row {
                        AdvRow::Check(k, _, _) => self.pending.toggle_bool(k),
                        AdvRow::Radio(AdvRadioGroup::Hidden, val, _, _) => self.pending.show_hidden = val,
                        AdvRow::Radio(AdvRadioGroup::TypeInList, val, _, _) => self.pending.type_to_search = val,
                        AdvRow::Header(..) => {}
                    }
                }
                OptionsAction::None
            }
            OptionsHit::SearchNoIndex => { self.pending.search_no_index = !self.pending.search_no_index; OptionsAction::None }
            OptionsHit::SearchSysDirs => { self.pending.search_system_dirs = !self.pending.search_system_dirs; OptionsAction::None }
            OptionsHit::SearchCompressed => { self.pending.search_compressed = !self.pending.search_compressed; OptionsAction::None }
            OptionsHit::SearchContents => { self.pending.search_contents = !self.pending.search_contents; OptionsAction::None }
            OptionsHit::RestoreDefaults => { self.pending = ExplorerOptions::default(); OptionsAction::None }
            OptionsHit::TitleBar => OptionsAction::StartDrag,
            OptionsHit::None => OptionsAction::None,
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_btn(p: &Painter, fonts: &UiFonts, rect: D2D_RECT_F, label: &str, hovered: bool, enabled: bool, primary: bool, accent: D2D1_COLOR_F, border: D2D1_COLOR_F, a: f32) {
    let fill = if !enabled { rgba(1.0, 1.0, 1.0, 0.03) }
        else if primary { if hovered { rgba(accent.r, accent.g, accent.b, 0.36) } else { rgba(accent.r, accent.g, accent.b, 0.24) } }
        else if hovered { rgba(1.0, 1.0, 1.0, 0.14) }
        else { rgba(1.0, 1.0, 1.0, 0.07) };
    let brd = if !enabled { rgba(1.0, 1.0, 1.0, 0.08) } else if primary { accent } else { border };
    let fg = if enabled { rgba(0.98, 0.98, 0.99, 1.0) } else { rgba(1.0, 1.0, 1.0, 0.32) };
    p.draw_rr(rect, 5.0, with_alpha(fill, a), with_alpha(brd, a));
    p.text(label, &fonts.center_small, rect, with_alpha(fg, a));
}

#[allow(clippy::too_many_arguments)]
fn draw_check(p: &Painter, fonts: &UiFonts, rect: D2D_RECT_F, label: &str, checked: bool, hovered: bool, accent: D2D1_COLOR_F, border_hi: D2D1_COLOR_F, hover_bg: D2D1_COLOR_F, text_hi: D2D1_COLOR_F, a: f32) {
    let cb = D2D_RECT_F { left: rect.left, top: rect.top + 4.0, right: rect.left + 15.0, bottom: rect.top + 19.0 };
    p.draw_rr(cb, 3.5, with_alpha(if checked { accent } else if hovered { hover_bg } else { rgba(1.0, 1.0, 1.0, 0.05) }, a), with_alpha(if checked { accent } else { border_hi }, a));
    if checked { p.text(IC_CHECK, &fonts.icon_win, cb, with_alpha(rgba(0.05, 0.06, 0.09, 1.0), a)); }
    p.text(label, &fonts.small, D2D_RECT_F { left: rect.left + 22.0, top: rect.top, right: rect.right, bottom: rect.bottom }, with_alpha(text_hi, a));
}

#[allow(clippy::too_many_arguments)]
fn draw_check_wrap(p: &Painter, fonts: &UiFonts, rect: D2D_RECT_F, label: &str, checked: bool, hovered: bool, accent: D2D1_COLOR_F, border_hi: D2D1_COLOR_F, hover_bg: D2D1_COLOR_F, text_hi: D2D1_COLOR_F, a: f32) {
    let cb = D2D_RECT_F { left: rect.left, top: rect.top + 4.0, right: rect.left + 15.0, bottom: rect.top + 19.0 };
    p.draw_rr(cb, 3.5, with_alpha(if checked { accent } else if hovered { hover_bg } else { rgba(1.0, 1.0, 1.0, 0.05) }, a), with_alpha(if checked { accent } else { border_hi }, a));
    if checked { p.text(IC_CHECK, &fonts.icon_win, cb, with_alpha(rgba(0.05, 0.06, 0.09, 1.0), a)); }
    p.text(label, &fonts.small, D2D_RECT_F { left: rect.left + 22.0, top: rect.top, right: rect.right, bottom: rect.bottom }, with_alpha(text_hi, a));
}

#[allow(clippy::too_many_arguments)]
fn draw_radio(p: &Painter, fonts: &UiFonts, rect: D2D_RECT_F, label: &str, selected: bool, enabled: bool, hovered: bool, accent: D2D1_COLOR_F, border_hi: D2D1_COLOR_F, text_hi: D2D1_COLOR_F, a: f32) {
    let cy = (rect.top + rect.bottom) * 0.5;
    let outer = D2D_RECT_F { left: rect.left, top: cy - 7.0, right: rect.left + 14.0, bottom: cy + 7.0 };
    let ea = if enabled { a } else { a * 0.35 };
    p.draw_rr(outer, 7.0, with_alpha(if enabled && hovered { rgba(1.0, 1.0, 1.0, 0.10) } else { rgba(1.0, 1.0, 1.0, 0.04) }, ea), with_alpha(if selected { accent } else { border_hi }, ea));
    if selected {
        p.fill_rr(D2D_RECT_F { left: rect.left + 3.5, top: cy - 3.5, right: rect.left + 10.5, bottom: cy + 3.5 }, 3.5, with_alpha(accent, ea));
    }
    p.text(label, &fonts.small, D2D_RECT_F { left: rect.left + 21.0, top: rect.top, right: rect.right, bottom: rect.bottom }, with_alpha(text_hi, ea));
}

fn draw_group(p: &Painter, fonts: &UiFonts, rect: D2D_RECT_F, title: &str, body_bg: D2D1_COLOR_F, border: D2D1_COLOR_F, text_mid: D2D1_COLOR_F, a: f32) {
    p.draw_rr(rect, 6.0, with_alpha(rgba(1.0, 1.0, 1.0, 0.025), a), with_alpha(border, a));
    let tw = fonts.measure_width(&fonts.small, title) + 10.0;
    p.fill_rect(rect.left + 10.0, rect.top - 7.0, rect.left + 10.0 + tw, rect.top + 6.0, with_alpha(body_bg, a));
    p.text(title, &fonts.small, D2D_RECT_F { left: rect.left + 14.0, top: rect.top - 9.0, right: rect.left + 14.0 + tw, bottom: rect.top + 9.0 }, with_alpha(text_mid, a));
}

/// تب فعال با گوشه‌های بالایی گرد و **لبه‌ی پایینی کاملاً صاف (غیر Round)**
fn draw_flat_bottom_active_tab(p: &Painter, tr: D2D_RECT_F, fill: D2D1_COLOR_F, brd: D2D1_COLOR_F, a: f32) {
    let top_r = D2D_RECT_F { left: tr.left, top: tr.top - 2.0, right: tr.right, bottom: tr.bottom + 4.0 };
    unsafe { p.ctx.PushAxisAlignedClip(&D2D_RECT_F { left: tr.left - 1.0, top: tr.top - 3.0, right: tr.right + 1.0, bottom: tr.bottom - 0.5 }, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE); }
    p.draw_rr(top_r, 5.0, with_alpha(fill, a), with_alpha(brd, a));
    unsafe { p.ctx.PopAxisAlignedClip(); }
    // پوشاندن خط پایینی body دقیقاً زیر تب فعال تا کاملاً یکی بشن
    p.fill_rect(tr.left + 1.0, tr.bottom - 2.0, tr.right - 1.0, tr.bottom + 3.0, with_alpha(fill, a));
    // اتصال دقیق خطوط چپ و راست تب به لبه‌ی body
    p.fill_rect(tr.left, tr.bottom - 2.0, tr.left + 1.0, tr.bottom + 1.0, with_alpha(brd, a));
    p.fill_rect(tr.right - 1.0, tr.bottom - 2.0, tr.right, tr.bottom + 1.0, with_alpha(brd, a));
}

#[allow(clippy::too_many_arguments)]
pub fn draw_options_dialog(
    p: &Painter,
    fonts: &UiFonts,
    dlg: &OptionsDialog,
    hover: OptionsHit,
    win_w: f32,
    win_h: f32,
    accent: D2D1_COLOR_F,
    border: D2D1_COLOR_F,
    border_hi: D2D1_COLOR_F,
    _divider: D2D1_COLOR_F,
    hover_bg: D2D1_COLOR_F,
    text_hi: D2D1_COLOR_F,
    text_mid: D2D1_COLOR_F,
    text_dim: D2D1_COLOR_F,
) {
    let pl = dlg.layout(win_w, win_h);
    let raw = (dlg.open_time.elapsed().as_secs_f32() / OPTIONS_ANIM_SECS).clamp(0.0, 1.0);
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

    p.text("Folder Options", &fonts.small, D2D_RECT_F { left: pl.win.left + 16.0, top: pl.win.top, right: pl.close.left - 8.0, bottom: pl.win.top + OPTIONS_TITLE_H }, with_alpha(text_hi, a));
    if hover == OptionsHit::Close { p.fill_rr(pl.close, 5.0, with_alpha(rgba(0.84, 0.18, 0.16, 0.92), a)); }
    p.text(IC_CLOSE, &fonts.icon_win, pl.close, with_alpha(text_mid, a));

    let body_bg = rgba(0.125, 0.13, 0.16, 0.96);
    let body_brd = rgba(1.0, 1.0, 1.0, 0.14);

    // رسم بدنه‌ی اصلی قبل از تب فعال تا تب فعال کاملاً صاف روش بنشینه
    p.draw_rr(pl.body, 6.0, with_alpha(body_bg, a), with_alpha(body_brd, a));
    // صاف کردن گوشه‌ی بالا-چپ body زیر تب General
    if dlg.tab == OptionsTab::General {
        p.fill_rect(pl.body.left, pl.body.top, pl.body.left + 10.0, pl.body.top + 10.0, with_alpha(body_bg, a));
        p.fill_rect(pl.body.left, pl.body.top, pl.body.left + 1.0, pl.body.top + 10.0, with_alpha(body_brd, a));
    }

    // رسم تب‌های غیرفعال
    for (idx, &(tid, lbl, tr)) in pl.tabs.iter().enumerate() {
        if dlg.tab == tid { continue; }
        let hov = hover == OptionsHit::Tab(idx);
        let ir = D2D_RECT_F { left: tr.left, top: tr.top + 2.0, right: tr.right, bottom: tr.bottom - 1.0 };
        unsafe { p.ctx.PushAxisAlignedClip(&D2D_RECT_F { left: ir.left, top: ir.top, right: ir.right, bottom: pl.body.top }, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE); }
        p.draw_rr(D2D_RECT_F { left: ir.left, top: ir.top, right: ir.right, bottom: ir.bottom + 6.0 }, 4.0, with_alpha(if hov { rgba(1.0, 1.0, 1.0, 0.09) } else { rgba(1.0, 1.0, 1.0, 0.04) }, a), with_alpha(rgba(1.0, 1.0, 1.0, 0.08), a));
        unsafe { p.ctx.PopAxisAlignedClip(); }
        p.text(lbl, &fonts.center_small, D2D_RECT_F { left: tr.left, top: tr.top + 1.0, right: tr.right, bottom: tr.bottom - 1.0 }, with_alpha(text_mid, a));
    }

    // رسم تب فعال با لبه‌ی پایین کاملاً صاف + خط لغزان بالای تب
    let active_idx = match dlg.tab { OptionsTab::General => 0, OptionsTab::View => 1, OptionsTab::Search => 2 };
    let (_, active_lbl, active_tr) = pl.tabs[active_idx];
    draw_flat_bottom_active_tab(p, active_tr, body_bg, body_brd, a);
    p.text(active_lbl, &fonts.center_small, D2D_RECT_F { left: active_tr.left, top: active_tr.top - 1.0, right: active_tr.right, bottom: active_tr.bottom - 1.0 }, with_alpha(text_hi, a));

    let t_tab = (dlg.tab_anim_start.elapsed().as_secs_f32() / OPTIONS_TAB_ANIM_SECS).clamp(0.0, 1.0);
    let te = ease_out_cubic(t_tab);
    let tb = ease_out_back_amt(t_tab, 1.25);
    let target_x = active_tr.left - pl.body.left;
    let target_w = active_tr.right - active_tr.left;
    let ind_x = pl.body.left + dlg.tab_from_x + (target_x - dlg.tab_from_x) * tb;
    let ind_w = dlg.tab_from_w + (target_w - dlg.tab_from_w) * tb;
    p.fill_rect(ind_x + 8.0, active_tr.top - 1.0, ind_x + ind_w - 8.0, active_tr.top + 1.2, with_alpha(accent, a));

    // انیمیشن Slide + Fade محتوای تب
    let slide_x = (1.0 - te) * 18.0 * dlg.tab_anim_dir;
    let ca = a * (0.25 + 0.75 * te);
    let (bx, by, bw) = (pl.body.left + slide_x, pl.body.top, pl.body.right - pl.body.left);
    let o = &dlg.pending;
    let shift_r = |r: D2D_RECT_F| D2D_RECT_F { left: r.left + slide_x, top: r.top, right: r.right + slide_x, bottom: r.bottom };

    unsafe { p.ctx.PushAxisAlignedClip(&D2D_RECT_F { left: pl.body.left + 1.0, top: pl.body.top + 1.0, right: pl.body.right - 1.0, bottom: pl.body.bottom - 1.0 }, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE); }

    match dlg.tab {
        OptionsTab::General => {
            p.text("Open File Explorer to:", &fonts.small, D2D_RECT_F { left: bx + 14.0, top: pl.open_to_box.top, right: pl.open_to_box.left - 8.0 + slide_x, bottom: pl.open_to_box.bottom }, with_alpha(text_hi, ca));
            let otb = shift_r(pl.open_to_box);
            p.draw_rr(otb, 4.0, with_alpha(if hover == OptionsHit::OpenToBox || dlg.open_to_dropdown { hover_bg } else { rgba(1.0, 1.0, 1.0, 0.06) }, ca), with_alpha(if dlg.open_to_dropdown { accent } else { border_hi }, ca));
            p.text(if o.open_to_this_pc { "This PC" } else { "Home" }, &fonts.small, D2D_RECT_F { left: otb.left + 10.0, top: otb.top, right: otb.right - 26.0, bottom: otb.bottom }, with_alpha(text_hi, ca));
            p.text(IC_CHEVRON_DOWN, &fonts.icon_win, D2D_RECT_F { left: otb.right - 24.0, top: otb.top, right: otb.right - 4.0, bottom: otb.bottom }, with_alpha(text_mid, ca));

            draw_group(p, fonts, D2D_RECT_F { left: bx + 14.0, top: by + 56.0, right: bx + bw - 14.0, bottom: by + 128.0 }, "Browse folders", body_bg, border, text_mid, ca);
            draw_radio(p, fonts, shift_r(pl.same_win), "Open each folder in the same window", o.same_window, true, hover == OptionsHit::SameWindow, accent, border_hi, text_hi, ca);
            draw_radio(p, fonts, shift_r(pl.own_win), "Open each folder in its own window", !o.same_window, true, hover == OptionsHit::OwnWindow, accent, border_hi, text_hi, ca);

            draw_group(p, fonts, D2D_RECT_F { left: bx + 14.0, top: by + 140.0, right: bx + bw - 14.0, bottom: by + 254.0 }, "Click items as follows", body_bg, border, text_mid, ca);
            draw_radio(p, fonts, shift_r(pl.single_click), "Single-click to open an item (point to select)", o.single_click_open, true, hover == OptionsHit::SingleClick, accent, border_hi, text_hi, ca);
            draw_radio(p, fonts, shift_r(pl.underline_always), "Underline icon titles consistent with my browser", o.underline_always, o.single_click_open, hover == OptionsHit::UnderlineAlways, accent, border_hi, text_hi, ca);
            draw_radio(p, fonts, shift_r(pl.underline_hover), "Underline icon titles only when I point at them", !o.underline_always, o.single_click_open, hover == OptionsHit::UnderlineHover, accent, border_hi, text_hi, ca);
            draw_radio(p, fonts, shift_r(pl.double_click), "Double-click to open an item (single-click to select)", !o.single_click_open, true, hover == OptionsHit::DoubleClick, accent, border_hi, text_hi, ca);

            draw_group(p, fonts, D2D_RECT_F { left: bx + 14.0, top: by + 266.0, right: bx + bw - 14.0, bottom: by + 376.0 }, "Privacy", body_bg, border, text_mid, ca);
            draw_check(p, fonts, shift_r(pl.show_recent), "Show recently used files", o.show_recent_paths, hover == OptionsHit::ShowRecent, accent, border_hi, hover_bg, text_hi, ca);
            draw_check(p, fonts, shift_r(pl.show_frequent), "Show frequently used folders", o.show_frequent_folders, hover == OptionsHit::ShowFrequent, accent, border_hi, hover_bg, text_hi, ca);
            draw_check(p, fonts, shift_r(pl.show_office), "Show files from Office.com", o.show_office_files, hover == OptionsHit::ShowOffice, accent, border_hi, hover_bg, text_hi, ca);
            let cb = shift_r(pl.clear_btn);
            p.text("Clear File Explorer history", &fonts.small, D2D_RECT_F { left: bx + 26.0, top: cb.top, right: cb.left - 10.0, bottom: cb.bottom }, with_alpha(text_hi, ca));
            draw_btn(p, fonts, cb, "Clear", hover == OptionsHit::ClearHistory, true, false, accent, border_hi, ca);

            // Dropdown واقعی Home / This PC روی همه‌چیز
            if dlg.open_to_dropdown {
                let dd = shift_r(pl.open_to_dd);
                p.draw_rr(dd, 5.0, with_alpha(rgba(0.08, 0.085, 0.11, 0.99), a), with_alpha(border_hi, a));
                for (i, (lbl, active)) in [("Home", !o.open_to_this_pc), ("This PC", o.open_to_this_pc)].iter().enumerate() {
                    let ir = D2D_RECT_F { left: dd.left + 3.0, top: dd.top + 2.0 + i as f32 * 26.0, right: dd.right - 3.0, bottom: dd.top + 28.0 + i as f32 * 26.0 };
                    let hov = hover == OptionsHit::OpenToItem(i);
                    if hov || *active {
                        p.fill_rr(ir, 4.0, with_alpha(if hov { rgba(accent.r, accent.g, accent.b, 0.30) } else { rgba(accent.r, accent.g, accent.b, 0.14) }, a));
                    }
                    p.text(lbl, &fonts.small, D2D_RECT_F { left: ir.left + 8.0, top: ir.top, right: ir.right - 8.0, bottom: ir.bottom }, with_alpha(text_hi, a));
                }
            }
        }
        OptionsTab::View => {
            draw_group(p, fonts, D2D_RECT_F { left: bx + 14.0, top: by + 18.0, right: bx + bw - 14.0, bottom: by + 104.0 }, "Folder views", body_bg, border, text_mid, ca);
            p.folder_icon(bx + 28.0, by + 36.0, 32.0, ca);
            p.text("You can apply this view (such as Details or Icons) to all folders of this type.", &fonts.small, D2D_RECT_F { left: bx + 76.0, top: by + 28.0, right: bx + bw - 22.0, bottom: by + 64.0 }, with_alpha(text_hi, ca));
            draw_btn(p, fonts, shift_r(pl.apply_folders_btn), "Apply to Folders", hover == OptionsHit::ApplyToFolders, true, false, accent, border_hi, ca);
            draw_btn(p, fonts, shift_r(pl.reset_folders_btn), "Reset Folders", hover == OptionsHit::ResetFolders, true, false, accent, border_hi, ca);

            p.text("Advanced settings:", &fonts.small, D2D_RECT_F { left: bx + 14.0, top: by + 111.0, right: bx + bw - 14.0, bottom: by + 131.0 }, with_alpha(text_hi, ca));

            let ab = shift_r(pl.adv_box);
            p.draw_rr(ab, 5.0, with_alpha(rgba(0.06, 0.065, 0.085, 0.85), ca), with_alpha(border, ca));
            unsafe { p.ctx.PushAxisAlignedClip(&D2D_RECT_F { left: ab.left + 1.0, top: ab.top + 1.0, right: ab.right - 1.0, bottom: ab.bottom - 1.0 }, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE); }

            for (i, row) in ADV_ROWS.iter().enumerate() {
                let ry = ab.top + 4.0 + i as f32 * ADV_ROW_H - dlg.adv_scroll;
                if ry + ADV_ROW_H < ab.top || ry > ab.bottom { continue; }
                let hov = hover == OptionsHit::AdvItem(i);
                match *row {
                    AdvRow::Header(lbl, indent) => {
                        let ix = ab.left + 8.0 + indent as f32 * 18.0;
                        p.folder_icon(ix, ry + 4.0, 15.0, ca);
                        p.text(lbl, &fonts.small, D2D_RECT_F { left: ix + 21.0, top: ry, right: ab.right - 14.0, bottom: ry + ADV_ROW_H }, with_alpha(text_hi, ca));
                    }
                    AdvRow::Check(k, lbl, indent) => {
                        let ix = ab.left + 8.0 + indent as f32 * 18.0;
                        let rr = D2D_RECT_F { left: ix, top: ry, right: ab.right - 14.0, bottom: ry + ADV_ROW_H };
                        if hov { p.fill_rr(D2D_RECT_F { left: ab.left + 3.0, top: ry + 1.0, right: ab.right - 12.0, bottom: ry + ADV_ROW_H - 1.0 }, 3.0, with_alpha(hover_bg, ca)); }
                        draw_check(p, fonts, rr, lbl, o.get_bool(k), hov, accent, border_hi, hover_bg, text_hi, ca);
                    }
                    AdvRow::Radio(grp, val, lbl, indent) => {
                        let ix = ab.left + 8.0 + indent as f32 * 18.0;
                        let rr = D2D_RECT_F { left: ix, top: ry, right: ab.right - 14.0, bottom: ry + ADV_ROW_H };
                        if hov { p.fill_rr(D2D_RECT_F { left: ab.left + 3.0, top: ry + 1.0, right: ab.right - 12.0, bottom: ry + ADV_ROW_H - 1.0 }, 3.0, with_alpha(hover_bg, ca)); }
                        let sel = match grp {
                            AdvRadioGroup::Hidden => o.show_hidden == val,
                            AdvRadioGroup::TypeInList => o.type_to_search == val,
                        };
                        draw_radio(p, fonts, rr, lbl, sel, true, hov, accent, border_hi, text_hi, ca);
                    }
                }
            }

            // Scrollbar واقعی سمت راست لیست
            let box_h = ab.bottom - ab.top;
            let content_h = ADV_ROWS.len() as f32 * ADV_ROW_H + 8.0;
            if content_h > box_h {
                let track = D2D_RECT_F { left: ab.right - 8.0, top: ab.top + 3.0, right: ab.right - 3.0, bottom: ab.bottom - 3.0 };
                p.fill_rr(track, 2.5, with_alpha(rgba(1.0, 1.0, 1.0, 0.06), ca));
                let th = ((box_h / content_h) * (track.bottom - track.top)).max(24.0);
                let max_s = content_h - box_h;
                let ty = track.top + (dlg.adv_scroll / max_s).clamp(0.0, 1.0) * (track.bottom - track.top - th);
                p.fill_rr(D2D_RECT_F { left: track.left, top: ty, right: track.right, bottom: ty + th }, 2.5, with_alpha(rgba(1.0, 1.0, 1.0, 0.28), ca));
            }
            unsafe { p.ctx.PopAxisAlignedClip(); }
        }
        OptionsTab::Search => {
            draw_group(p, fonts, D2D_RECT_F { left: bx + 14.0, top: by + 22.0, right: bx + bw - 14.0, bottom: by + 92.0 }, "How to search", body_bg, border, text_mid, ca);
            draw_check_wrap(p, fonts, shift_r(pl.search_no_index), "Don't use the index when searching in file folders for system files (searches might take longer)", o.search_no_index, hover == OptionsHit::SearchNoIndex, accent, border_hi, hover_bg, text_hi, ca);

            draw_group(p, fonts, D2D_RECT_F { left: bx + 14.0, top: by + 110.0, right: bx + bw - 14.0, bottom: by + 236.0 }, "When searching non-indexed locations", body_bg, border, text_mid, ca);
            draw_check(p, fonts, shift_r(pl.search_sys_dirs), "Include system directories", o.search_system_dirs, hover == OptionsHit::SearchSysDirs, accent, border_hi, hover_bg, text_hi, ca);
            draw_check(p, fonts, shift_r(pl.search_compressed), "Include compressed files (ZIP, CAB...)", o.search_compressed, hover == OptionsHit::SearchCompressed, accent, border_hi, hover_bg, text_hi, ca);
            draw_check_wrap(p, fonts, shift_r(pl.search_contents), "Always search file names and contents (this might take several minutes)", o.search_contents, hover == OptionsHit::SearchContents, accent, border_hi, hover_bg, text_hi, ca);
        }
    }

    draw_btn(p, fonts, shift_r(pl.restore_btn), "Restore Defaults", hover == OptionsHit::RestoreDefaults, true, false, accent, border_hi, ca);
    unsafe { p.ctx.PopAxisAlignedClip(); }

    draw_btn(p, fonts, pl.ok, "OK", hover == OptionsHit::Ok, true, true, accent, border_hi, a);
    draw_btn(p, fonts, pl.cancel, "Cancel", hover == OptionsHit::Cancel, true, false, accent, border_hi, a);
    draw_btn(p, fonts, pl.apply, "Apply", hover == OptionsHit::Apply, dlg.is_dirty(), false, accent, border_hi, a);

    unsafe { p.ctx.PopAxisAlignedClip(); }
}