use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    ffi::c_void,
    fs,
    mem::transmute,
    path::Path,
    ptr::null_mut,
    sync::{Mutex, OnceLock},
};

use windows::{
    core::{s, Interface, GUID, HRESULT, PCSTR, PCWSTR, PSTR, PWSTR},
    Win32::{
        Foundation::{HANDLE, HMODULE, HWND, LPARAM, LRESULT, RECT, WPARAM},
        Graphics::Gdi::{
            CreateCompatibleDC, DeleteDC, DeleteObject, GdiFlush, GetDC, GetDIBits, GetObjectW,
            ReleaseDC, SelectObject, BITMAP, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
            HBITMAP, HDC, HGDIOBJ,
        },
        System::{
            Com::{
                CoCreateInstance, CoInitializeEx, CoTaskMemFree, IClassFactory,
                CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
            },
            LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_WITH_ALTERED_SEARCH_PATH},
            Registry::{
                RegCloseKey, RegEnumKeyExW, RegOpenKeyExW, RegQueryValueExW, HKEY,
                HKEY_CLASSES_ROOT, KEY_READ, REG_EXPAND_SZ, REG_SZ, REG_VALUE_TYPE,
            },
        },
        UI::{
            Shell::{
                Common::ITEMIDLIST, BHID_SFUIObject, ILCreateFromPathW, ILFree,
                SHCreateItemFromParsingName, SHCreateShellItemArrayFromIDLists, CMF_CANRENAME,
                CMF_EXPLORE, CMF_NORMAL, CMINVOKECOMMANDINFO, GCS_VERBW, IContextMenu,
                IContextMenu2, IContextMenu3, IExplorerCommand, IShellItem, IShellItemArray,
            },
            WindowsAndMessaging::{
                CreatePopupMenu, DestroyIcon, DestroyMenu, DrawIconEx, GetMenuItemCount,
                GetMenuItemInfoW, DI_NORMAL, HICON, HMENU, MENUITEMINFOW, MFS_CHECKED,
                MFS_DEFAULT, MFS_DISABLED, MFS_GRAYED, MFT_OWNERDRAW, MFT_SEPARATOR,
                MIIM_BITMAP, MIIM_CHECKMARKS, MIIM_DATA, MIIM_FTYPE, MIIM_ID, MIIM_STATE,
                MIIM_STRING, MIIM_SUBMENU, SW_SHOWNORMAL, WM_INITMENUPOPUP,
            },
        },
    },
};

use crate::thumbs::RawThumb;

pub const SHELL_CMD_FIRST: u32 = 1;
const SHELL_CMD_LAST: u32 = 0x7FFF;
const EXPLORER_CMD_BASE: u32 = 0x8000;
const HBMMENU_CALLBACK_VAL: isize = -1;
const WM_DRAWITEM_MSG: u32 = 0x002B;
const WM_MEASUREITEM_MSG: u32 = 0x002C;
const ODT_MENU_VAL: u32 = 1;
const ODA_DRAWENTIRE_VAL: u32 = 1;
const CALLBACK_ICON_SZ: i32 = 20;

#[inline]
fn is_real_hbmp(raw: isize) -> bool {
    raw != 0 && raw != HBMMENU_CALLBACK_VAL && !(1..=11).contains(&raw)
}

#[link(name = "gdi32")]
unsafe extern "system" {
    fn CreateDIBSection(
        hdc: HDC,
        pbmi: *const BITMAPINFO,
        usage: u32,
        ppvbits: *mut *mut c_void,
        hsection: HANDLE,
        offset: u32,
    ) -> HBITMAP;
}

#[link(name = "shell32")]
unsafe extern "system" {
    fn ExtractIconExW(
        lpsz_file: PCWSTR,
        n_icon_index: i32,
        phicon_large: *mut HICON,
        phicon_small: *mut HICON,
        n_icons: u32,
    ) -> u32;
}

type DllGetClassObjectFn = unsafe extern "system" fn(
    rclsid: *const GUID,
    riid: *const GUID,
    ppv: *mut *mut c_void,
) -> HRESULT;

#[repr(C)]
struct DrawItemStruct {
    ctl_type: u32,
    ctl_id: u32,
    item_id: u32,
    item_action: u32,
    item_state: u32,
    hwnd_item: isize,
    hdc: isize,
    rc_item: RECT,
    item_data: usize,
}

#[repr(C)]
struct MeasureItemStruct {
    ctl_type: u32,
    ctl_id: u32,
    item_id: u32,
    item_width: u32,
    item_height: u32,
    item_data: usize,
}

#[derive(Clone)]
pub enum ShellItemKind {
    Sep,
    Command {
        label: String,
        cmd_id: u32,
        verb: String,
        enabled: bool,
        checked: bool,
        default_bold: bool,
        icon: Option<RawThumb>,
    },
    Submenu {
        label: String,
        hmenu_raw: isize,
        pos: u32,
        icon: Option<RawThumb>,
    },
}

pub struct ShellMenuSession {
    cm: IContextMenu,
    cm2: Option<IContextMenu2>,
    cm3: Option<IContextMenu3>,
    hmenu: HMENU,
    item_array: Option<IShellItemArray>,
    explorer_cmds: RefCell<Vec<IExplorerCommand>>,
    pub target_paths: Vec<String>,
    pub target_is_dir: bool,
}

impl Drop for ShellMenuSession {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyMenu(self.hmenu);
        }
    }
}

#[derive(Clone)]
struct ModernCmdReg {
    pkg: String,
    item_type: String,
    clsid: GUID,
    dll_full_path: Option<String>,
}

static MODERN_CMDS_CACHE: OnceLock<Vec<ModernCmdReg>> = OnceLock::new();
static LOADED_DLLS: OnceLock<Mutex<HashMap<String, isize>>> = OnceLock::new();

fn reg_open_read(parent: HKEY, subkey: &str) -> Option<HKEY> {
    let mut wide: Vec<u16> = subkey.encode_utf16().collect();
    wide.push(0);
    let mut hk = HKEY::default();
    let err = unsafe { RegOpenKeyExW(parent, PCWSTR(wide.as_ptr()), Some(0), KEY_READ, &mut hk) };
    (err == windows::Win32::Foundation::ERROR_SUCCESS).then_some(hk)
}

fn reg_read_string(hkey: HKEY, name: &str) -> Option<String> {
    let mut wide: Vec<u16> = name.encode_utf16().collect();
    wide.push(0);
    let mut ty = REG_VALUE_TYPE::default();
    let mut len = 0u32;
    let err = unsafe { RegQueryValueExW(hkey, PCWSTR(wide.as_ptr()), None, Some(&mut ty), None, Some(&mut len)) };
    if err != windows::Win32::Foundation::ERROR_SUCCESS || (ty != REG_SZ && ty != REG_EXPAND_SZ) || len == 0 {
        return None;
    }
    let mut buf = vec![0u8; len as usize];
    let err2 = unsafe {
        RegQueryValueExW(hkey, PCWSTR(wide.as_ptr()), None, Some(&mut ty), Some(buf.as_mut_ptr()), Some(&mut len))
    };
    if err2 != windows::Win32::Foundation::ERROR_SUCCESS {
        return None;
    }
    let u16s: Vec<u16> = buf.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
    let end = u16s.iter().position(|&c| c == 0).unwrap_or(u16s.len());
    Some(String::from_utf16_lossy(&u16s[..end]).trim().to_string())
}

fn reg_subkeys(parent: HKEY, subkey: &str) -> Vec<String> {
    let Some(hk) = reg_open_read(parent, subkey) else { return Vec::new() };
    let mut out = Vec::new();
    let mut idx = 0u32;
    let mut buf = vec![0u16; 256];
    loop {
        let mut len = buf.len() as u32;
        let err = unsafe { RegEnumKeyExW(hk, idx, Some(PWSTR(buf.as_mut_ptr())), &mut len, None, None, None, None) };
        if err != windows::Win32::Foundation::ERROR_SUCCESS {
            break;
        }
        idx += 1;
        out.push(String::from_utf16_lossy(&buf[..len as usize]));
    }
    unsafe { let _ = RegCloseKey(hk); }
    out
}

fn parse_guid(s: &str) -> Option<GUID> {
    let clean = s.trim().trim_start_matches('{').trim_end_matches('}');
    let parts: Vec<&str> = clean.split('-').collect();
    if parts.len() != 5 {
        return None;
    }
    let d1 = u32::from_str_radix(parts[0], 16).ok()?;
    let d2 = u16::from_str_radix(parts[1], 16).ok()?;
    let d3 = u16::from_str_radix(parts[2], 16).ok()?;
    let b0 = u8::from_str_radix(&parts[3][0..2], 16).ok()?;
    let b1 = u8::from_str_radix(&parts[3][2..4], 16).ok()?;
    if parts[4].len() != 12 {
        return None;
    }
    let mut d4 = [b0, b1, 0, 0, 0, 0, 0, 0];
    for i in 0..6 {
        d4[i + 2] = u8::from_str_radix(&parts[4][i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(GUID::from_values(d1, d2, d3, d4))
}

fn resolve_packaged_dll(pkg_name: &str, pkg_root: &str, clsid_str: &str) -> Option<String> {
    let clean = clsid_str.trim().trim_matches(|c| c == '{' || c == '}');
    let class_root = format!(r"PackagedCom\Package\{pkg_name}\Class");
    for sub in reg_subkeys(HKEY_CLASSES_ROOT, &class_root) {
        if sub.trim_matches(|c| c == '{' || c == '}').eq_ignore_ascii_case(clean) {
            if let Some(hk) = reg_open_read(HKEY_CLASSES_ROOT, &format!(r"{class_root}\{sub}")) {
                let dll = reg_read_string(hk, "DllPath");
                unsafe { let _ = RegCloseKey(hk); }
                if let Some(rel) = dll {
                    let p_rel = Path::new(&rel);
                    let full = if p_rel.is_absolute() { p_rel.to_path_buf() } else { Path::new(pkg_root).join(p_rel) };
                    if full.exists() {
                        return Some(full.to_string_lossy().into_owned());
                    }
                }
            }
        }
    }
    None
}

fn parse_manifest_explorer_cmds(
    pkg_name: &str,
    pkg_root: &str,
    xml: &str,
    out: &mut Vec<ModernCmdReg>,
    seen: &mut HashSet<String>,
) {
    let mut rest = xml;
    while let Some(pos) = rest.find("fileExplorerContextMenus") {
        let block = &rest[pos..];
        let end = block.find("</desktop4:Extension>").or_else(|| block.find("</Extension>")).unwrap_or(block.len());
        let chunk = &block[..end];
        let mut item_rest = chunk;
        while let Some(ip) = item_rest.find("ItemType") {
            let sub = &item_rest[ip..];
            let it_val = sub.split("Type=\"").nth(1).and_then(|s| s.split('"').next()).unwrap_or("");
            let sub_end = sub.find("</desktop4:ItemType>").or_else(|| sub.find("</ItemType>")).unwrap_or(sub.len());
            let it_chunk = &sub[..sub_end];
            let mut verb_rest = it_chunk;
            while let Some(cp) = verb_rest.find("Clsid=\"") {
                let after = &verb_rest[cp + 7..];
                if let Some(clsid_str) = after.split('"').next() {
                    let key = format!("{}|{}", it_val.to_ascii_lowercase(), clsid_str.to_ascii_lowercase());
                    if seen.insert(key) {
                        if let Some(guid) = parse_guid(clsid_str) {
                            let dll_full_path = resolve_packaged_dll(pkg_name, pkg_root, clsid_str);
                            out.push(ModernCmdReg {
                                pkg: pkg_name.to_string(),
                                item_type: it_val.to_string(),
                                clsid: guid,
                                dll_full_path,
                            });
                        }
                    }
                }
                verb_rest = &verb_rest[cp + 7..];
            }
            item_rest = &item_rest[ip + 8..];
        }
        rest = &block[end..];
    }
}

fn find_pkg_root_folder(pkg: &str) -> Option<String> {
    let repo_key = format!(r"Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel\Repository\Packages\{pkg}");
    if let Some(hk) = reg_open_read(HKEY_CLASSES_ROOT, &repo_key) {
        let root_folder = reg_read_string(hk, "PackageRootFolder");
        unsafe { let _ = RegCloseKey(hk); }
        if root_folder.as_ref().map(|p| Path::new(p).exists()).unwrap_or(false) {
            return root_folder;
        }
    }
    let wa = Path::new(r"C:\Program Files\WindowsApps").join(pkg);
    if wa.exists() {
        return Some(wa.to_string_lossy().into_owned());
    }
    None
}

fn discover_modern_explorer_commands() -> &'static Vec<ModernCmdReg> {
    MODERN_CMDS_CACHE.get_or_init(|| {
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        let mut scanned_pkgs = HashSet::new();

        for root_list in [
            r"PackagedCom\Package",
            r"Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel\Repository\Packages",
        ] {
            for pkg in reg_subkeys(HKEY_CLASSES_ROOT, root_list) {
                if !scanned_pkgs.insert(pkg.to_ascii_lowercase()) {
                    continue;
                }
                if let Some(folder) = find_pkg_root_folder(&pkg) {
                    let manifest = Path::new(&folder).join("AppxManifest.xml");
                    if let Ok(xml) = fs::read_to_string(manifest) {
                        if xml.contains("fileExplorerContextMenus") {
                            parse_manifest_explorer_cmds(&pkg, &folder, &xml, &mut out, &mut seen);
                        }
                    }
                }
            }
        }

        for (item_type, reg_path) in [
            ("Directory", r"Directory\shell"),
            ("*", r"*\shell"),
            ("*", r"AllFilesystemObjects\shell"),
        ] {
            for verb in reg_subkeys(HKEY_CLASSES_ROOT, reg_path) {
                if let Some(hk) = reg_open_read(HKEY_CLASSES_ROOT, &format!(r"{reg_path}\{verb}")) {
                    let has_ext = reg_read_string(hk, "Extended").is_some()
                        || reg_read_string(hk, "LegacyDisable").is_some()
                        || reg_read_string(hk, "ProgrammaticAccessOnly").is_some();
                    let handler = reg_read_string(hk, "ExplorerCommandHandler");
                    unsafe { let _ = RegCloseKey(hk); }
                    if !has_ext {
                        if let Some(clsid_str) = handler {
                            let key = format!("{}|{}", item_type.to_ascii_lowercase(), clsid_str.to_ascii_lowercase());
                            if seen.insert(key) {
                                if let Some(guid) = parse_guid(&clsid_str) {
                                    out.push(ModernCmdReg {
                                        pkg: format!("reg:{reg_path}\\{verb}"),
                                        item_type: item_type.to_string(),
                                        clsid: guid,
                                        dll_full_path: None,
                                    });
                                }
                            }
                        }
                    }
                }
            }
        }

        out
    })
}

unsafe fn activate_explorer_command(reg: &ModernCmdReg, dbg: &mut Vec<String>) -> Option<IExplorerCommand> {
    match unsafe { CoCreateInstance::<_, IExplorerCommand>(&reg.clsid, None, CLSCTX_INPROC_SERVER) } {
        Ok(ec) => {
            dbg.push(format!("  CoCreateInstance OK: {}", reg.pkg));
            return Some(ec);
        }
        Err(e) => {
            dbg.push(format!("  CoCreateInstance ERR ({:?}): {}", e.code(), reg.pkg));
        }
    }
    let Some(dll_path) = reg.dll_full_path.as_ref() else {
        dbg.push(format!("  no dll_path for {}", reg.pkg));
        return None;
    };
    let cache = LOADED_DLLS.get_or_init(|| Mutex::new(HashMap::new()));
    let hmod_raw = {
        let Ok(mut map) = cache.lock() else { return None };
        if let Some(&h) = map.get(dll_path) {
            h
        } else {
            let mut wide: Vec<u16> = dll_path.encode_utf16().collect();
            wide.push(0);
            match unsafe { LoadLibraryExW(PCWSTR(wide.as_ptr()), None, LOAD_WITH_ALTERED_SEARCH_PATH) } {
                Ok(hmod) => {
                    let raw = hmod.0 as isize;
                    map.insert(dll_path.clone(), raw);
                    raw
                }
                Err(e) => {
                    dbg.push(format!("  LoadLibraryExW ERR ({:?}): {dll_path}", e.code()));
                    return None;
                }
            }
        }
    };
    unsafe {
        let hmod = HMODULE(hmod_raw as *mut c_void);
        let Some(proc) = GetProcAddress(hmod, s!("DllGetClassObject")) else {
            dbg.push(format!("  no DllGetClassObject in {dll_path}"));
            return None;
        };
        let get_obj: DllGetClassObjectFn = transmute(proc);
        let mut factory_ptr: *mut c_void = null_mut();
        let hr = get_obj(&reg.clsid, &IClassFactory::IID, &mut factory_ptr);
        if hr.is_err() || factory_ptr.is_null() {
            dbg.push(format!("  DllGetClassObject ERR (0x{:X}) in {dll_path}", hr.0));
            return None;
        }
        let factory = IClassFactory::from_raw(factory_ptr);
        match factory.CreateInstance::<Option<&windows::core::IUnknown>, IExplorerCommand>(None) {
            Ok(ec) => {
                dbg.push(format!("  Factory CreateInstance OK: {}", reg.pkg));
                Some(ec)
            }
            Err(e) => {
                dbg.push(format!("  Factory CreateInstance ERR ({:?}): {}", e.code(), reg.pkg));
                None
            }
        }
    }
}

unsafe fn pwstr_to_string_free(p: PWSTR) -> String {
    if p.0.is_null() {
        return String::new();
    }
    let mut len = 0usize;
    unsafe {
        while *p.0.add(len) != 0 {
            len += 1;
        }
        let s = String::from_utf16_lossy(std::slice::from_raw_parts(p.0, len));
        CoTaskMemFree(Some(p.0 as *const c_void));
        s
    }
}

unsafe fn extract_icon_from_spec(spec: &str) -> Option<RawThumb> {
    if spec.is_empty() {
        return None;
    }
    let (file_part, idx) = match spec.rsplit_once(',') {
        Some((f, i)) => (f.trim().trim_matches('"'), i.trim().parse::<i32>().unwrap_or(0)),
        None => (spec.trim().trim_matches('"'), 0),
    };
    if file_part.is_empty() {
        return None;
    }
    let mut wide: Vec<u16> = file_part.encode_utf16().collect();
    wide.push(0);
    let mut hicon_small = HICON::default();
    let mut hicon_large = HICON::default();
    let _ = unsafe {
        ExtractIconExW(
            PCWSTR(wide.as_ptr()),
            idx,
            &mut hicon_large,
            &mut hicon_small,
            1,
        )
    };
    let icon = if !hicon_small.is_invalid() && !hicon_small.0.is_null() {
        if !hicon_large.is_invalid() && !hicon_large.0.is_null() {
            unsafe { let _ = DestroyIcon(hicon_large); }
        }
        hicon_small
    } else if !hicon_large.is_invalid() && !hicon_large.0.is_null() {
        hicon_large
    } else {
        return None;
    };

    let sz = 16i32;
    let byte_len = (sz * sz * 4) as usize;
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: sz,
            biHeight: -sz,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };

    unsafe {
        let hdc = CreateCompatibleDC(None);
        if hdc.is_invalid() {
            let _ = DestroyIcon(icon);
            return None;
        }
        let mut bits: *mut c_void = null_mut();
        let hbmp = CreateDIBSection(hdc, &bmi, DIB_RGB_COLORS.0, &mut bits, HANDLE::default(), 0);
        if hbmp.is_invalid() || bits.is_null() {
            let _ = DeleteDC(hdc);
            let _ = DestroyIcon(icon);
            return None;
        }
        let old_obj: HGDIOBJ = SelectObject(hdc, hbmp.into());
        let px_slice = std::slice::from_raw_parts_mut(bits as *mut u8, byte_len);

        px_slice.fill(0);
        let _ = GdiFlush();
        let _ = DrawIconEx(hdc, 0, 0, icon, sz, sz, 0, None, DI_NORMAL);
        let _ = GdiFlush();
        let blk = px_slice.to_vec();

        px_slice.fill(255);
        let _ = GdiFlush();
        let _ = DrawIconEx(hdc, 0, 0, icon, sz, sz, 0, None, DI_NORMAL);
        let _ = GdiFlush();
        let wht = px_slice.to_vec();

        SelectObject(hdc, old_obj);
        let _ = DeleteObject(hbmp.into());
        let _ = DeleteDC(hdc);
        let _ = DestroyIcon(icon);

        let mut out = vec![0u8; byte_len];
        for i in (0..byte_len).step_by(4) {
            let db = wht[i].saturating_sub(blk[i]);
            let dg = wht[i + 1].saturating_sub(blk[i + 1]);
            let dr = wht[i + 2].saturating_sub(blk[i + 2]);
            let a = 255u8.saturating_sub(db.max(dg).max(dr));
            out[i] = blk[i].min(a);
            out[i + 1] = blk[i + 1].min(a);
            out[i + 2] = blk[i + 2].min(a);
            out[i + 3] = a;
        }
        Some(RawThumb { w: sz as u32, h: sz as u32, bgra: out })
    }
}

unsafe fn build_modern_item(
    ec: IExplorerCommand,
    arr: Option<&IShellItemArray>,
    explorer_cmds: &RefCell<Vec<IExplorerCommand>>,
    existing_labels: &HashSet<String>,
    dbg: &mut Vec<String>,
) -> Option<ShellItemKind> {
    let state = unsafe { ec.GetState(arr, false) };
    let st_val = state.unwrap_or(0);
    let title_res = unsafe { ec.GetTitle(arr) };
    let title = title_res.as_ref().ok().map(|p| unsafe { pwstr_to_string_free(*p) }).unwrap_or_default();
    let label = strip_accelerators(&title);
    dbg.push(format!("    GetState={:?} GetTitle='{}' ({:?})", state, label, title_res.as_ref().err().map(|e| e.code())));
    if (st_val & 2) != 0 {
        return None;
    }
    if label.is_empty() || existing_labels.contains(&label.to_ascii_lowercase()) {
        return None;
    }
    let icon_spec = unsafe { ec.GetIcon(arr).ok().map(|p| pwstr_to_string_free(p)).unwrap_or_default() };
    let icon = unsafe { extract_icon_from_spec(&icon_spec) };
    let flags = unsafe { ec.GetFlags().unwrap_or(0) };
    let enabled = (st_val & 1) == 0;
    let checked = (st_val & 8) != 0;

    let cmd_id = {
        let mut list = explorer_cmds.borrow_mut();
        let idx = list.len();
        list.push(ec);
        EXPLORER_CMD_BASE + idx as u32
    };

    if (flags & 1) != 0 {
        Some(ShellItemKind::Submenu {
            label,
            hmenu_raw: -(cmd_id as isize),
            pos: cmd_id,
            icon,
        })
    } else {
        Some(ShellItemKind::Command {
            label,
            cmd_id,
            verb: String::new(),
            enabled,
            checked,
            default_bold: false,
            icon,
        })
    }
}

impl ShellMenuSession {
    pub fn open(paths: &[String], target_is_dir: bool) -> Option<(Self, Vec<ShellItemKind>)> {
        if paths.is_empty() {
            return None;
        }
        for p in paths {
            if p.is_empty() || !Path::new(p).exists() {
                return None;
            }
        }

        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);

            let mut pidls: Vec<*const ITEMIDLIST> = Vec::with_capacity(paths.len());
            for p in paths {
                let mut wide: Vec<u16> = p.encode_utf16().collect();
                wide.push(0);
                let pidl = ILCreateFromPathW(PCWSTR(wide.as_ptr()));
                if !pidl.is_null() {
                    pidls.push(pidl as *const ITEMIDLIST);
                }
            }
            let item_array: Option<IShellItemArray> = if !pidls.is_empty() {
                let arr_res = SHCreateShellItemArrayFromIDLists(&pidls);
                for pidl in pidls {
                    ILFree(Some(pidl));
                }
                arr_res.ok()
            } else {
                None
            };

            let cm: IContextMenu = if paths.len() == 1 {
                let mut wide: Vec<u16> = paths[0].encode_utf16().collect();
                wide.push(0);
                let item: IShellItem =
                    SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None).ok()?;
                item.BindToHandler(None, &BHID_SFUIObject).ok()?
            } else {
                item_array.as_ref()?.BindToHandler(None, &BHID_SFUIObject).ok()?
            };

            let cm2: Option<IContextMenu2> = cm.cast().ok();
            let cm3: Option<IContextMenu3> = cm.cast().ok();

            let hmenu = CreatePopupMenu().ok()?;
            let hr = cm.QueryContextMenu(
                hmenu,
                0,
                SHELL_CMD_FIRST,
                SHELL_CMD_LAST,
                CMF_NORMAL | CMF_EXPLORE | CMF_CANRENAME,
            );
            if hr.is_err() {
                let _ = DestroyMenu(hmenu);
                return None;
            }

            if let Some(c3) = &cm3 {
                let mut lres = LRESULT(0);
                let _ = c3.HandleMenuMsg2(WM_INITMENUPOPUP, WPARAM(hmenu.0 as usize), LPARAM(0), Some(&mut lres));
            } else if let Some(c2) = &cm2 {
                let _ = c2.HandleMenuMsg(WM_INITMENUPOPUP, WPARAM(hmenu.0 as usize), LPARAM(0));
            }

            let mut items = read_hmenu_items(hmenu, &cm, cm2.as_ref(), cm3.as_ref());

            let mut existing_labels: HashSet<String> = items
                .iter()
                .filter_map(|it| match it {
                    ShellItemKind::Command { label, .. } | ShellItemKind::Submenu { label, .. } => {
                        Some(label.to_ascii_lowercase())
                    }
                    ShellItemKind::Sep => None,
                })
                .collect();

            let explorer_cmds = RefCell::new(Vec::new());
            let mut modern_items: Vec<ShellItemKind> = Vec::new();
            let primary_ext = Path::new(&paths[0])
                .extension()
                .and_then(|e| e.to_str())
                .map(|s| format!(".{}", s.to_ascii_lowercase()))
                .unwrap_or_default();

            let mut dbg = Vec::new();
            dbg.push(format!("=== OPEN is_dir={target_is_dir} ext={primary_ext} ==="));
            dbg.push(format!("Folder handlers: {:?}", reg_subkeys(HKEY_CLASSES_ROOT, r"Folder\shellex\ContextMenuHandlers")));
            dbg.push(format!("Dir handlers: {:?}", reg_subkeys(HKEY_CLASSES_ROOT, r"Directory\shellex\ContextMenuHandlers")));
            dbg.push(format!("Dir shell: {:?}", reg_subkeys(HKEY_CLASSES_ROOT, r"Directory\shell")));
            dbg.push(format!("Star handlers: {:?}", reg_subkeys(HKEY_CLASSES_ROOT, r"*\shellex\ContextMenuHandlers")));

            for reg in discover_modern_explorer_commands() {
                let matches = if target_is_dir {
                    reg.item_type.eq_ignore_ascii_case("Directory")
                        || reg.item_type == "*"
                        || reg.item_type.eq_ignore_ascii_case("Folder")
                } else {
                    reg.item_type == "*"
                        || (!primary_ext.is_empty() && reg.item_type.eq_ignore_ascii_case(&primary_ext))
                };
                if !matches {
                    continue;
                }
                if let Some(ec) = activate_explorer_command(reg, &mut dbg) {
                    if let Some(kind) = build_modern_item(ec, item_array.as_ref(), &explorer_cmds, &existing_labels, &mut dbg) {
                        match &kind {
                            ShellItemKind::Command { label, .. } | ShellItemKind::Submenu { label, .. } => {
                                existing_labels.insert(label.to_ascii_lowercase());
                            }
                            ShellItemKind::Sep => {}
                        }
                        modern_items.push(kind);
                    }
                }
            }
            let _ = fs::write(r"D:\explorust\modern_debug.txt", dbg.join("\n"));

            if !modern_items.is_empty() {
                let insert_at = items
                    .iter()
                    .position(|x| matches!(x, ShellItemKind::Sep))
                    .unwrap_or(items.len().min(2));
                items.splice(insert_at..insert_at, modern_items);
            }

            Some((
                Self {
                    cm,
                    cm2,
                    cm3,
                    hmenu,
                    item_array,
                    explorer_cmds,
                    target_paths: paths.to_vec(),
                    target_is_dir,
                },
                items,
            ))
        }
    }

    pub fn populate_submenu(&self, hmenu_raw: isize, pos: u32) -> Vec<ShellItemKind> {
        if hmenu_raw < 0 && pos >= EXPLORER_CMD_BASE {
            let parent_ec = {
                let list = self.explorer_cmds.borrow();
                list.get((pos - EXPLORER_CMD_BASE) as usize).cloned()
            };
            let Some(ec) = parent_ec else { return Vec::new() };
            let Ok(enum_cmds) = (unsafe { ec.EnumSubCommands() }) else { return Vec::new() };
            let mut out = Vec::new();
            let mut fetched = 0u32;
            let mut sub_arr: [Option<IExplorerCommand>; 1] = [None];
            let empty_set = HashSet::new();
            let mut dummy_dbg = Vec::new();
            while unsafe { enum_cmds.Next(&mut sub_arr, Some(&mut fetched)).is_ok() } && fetched > 0 {
                if let Some(sub_ec) = sub_arr[0].take() {
                    if let Some(kind) = unsafe { build_modern_item(sub_ec, self.item_array.as_ref(), &self.explorer_cmds, &empty_set, &mut dummy_dbg) } {
                        out.push(kind);
                    }
                }
            }
            return out;
        }

        let hsub = HMENU(hmenu_raw as *mut c_void);
        unsafe {
            if let Some(c3) = &self.cm3 {
                let mut lres = LRESULT(0);
                let _ = c3.HandleMenuMsg2(
                    WM_INITMENUPOPUP,
                    WPARAM(hsub.0 as usize),
                    LPARAM(pos as isize),
                    Some(&mut lres),
                );
            } else if let Some(c2) = &self.cm2 {
                let _ = c2.HandleMenuMsg(
                    WM_INITMENUPOPUP,
                    WPARAM(hsub.0 as usize),
                    LPARAM(pos as isize),
                );
            }
            read_hmenu_items(hsub, &self.cm, self.cm2.as_ref(), self.cm3.as_ref())
        }
    }

    pub fn invoke(&self, hwnd: HWND, cmd_id: u32) -> bool {
        if cmd_id >= EXPLORER_CMD_BASE {
            let ec_opt = self.explorer_cmds.borrow().get((cmd_id - EXPLORER_CMD_BASE) as usize).cloned();
            if let Some(ec) = ec_opt {
                return unsafe { ec.Invoke(self.item_array.as_ref(), None).is_ok() };
            }
            return false;
        }
        if cmd_id < SHELL_CMD_FIRST || cmd_id > SHELL_CMD_LAST {
            return false;
        }
        let offset = (cmd_id - SHELL_CMD_FIRST) as usize;
        let info = CMINVOKECOMMANDINFO {
            cbSize: size_of::<CMINVOKECOMMANDINFO>() as u32,
            fMask: 0,
            hwnd,
            lpVerb: PCSTR(offset as *const u8),
            nShow: SW_SHOWNORMAL.0,
            ..Default::default()
        };
        unsafe { self.cm.InvokeCommand(&info).is_ok() }
    }
}

fn strip_accelerators(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '&' {
            if chars.peek() == Some(&'&') {
                out.push('&');
                chars.next();
            }
            continue;
        }
        if ch == '\t' {
            break;
        }
        out.push(ch);
    }
    out.trim().to_string()
}

unsafe fn query_verb(cm: &IContextMenu, cmd_id: u32) -> String {
    if cmd_id < SHELL_CMD_FIRST || cmd_id > SHELL_CMD_LAST {
        return String::new();
    }
    let mut buf = [0u16; 128];
    let ok = unsafe {
        cm.GetCommandString(
            (cmd_id - SHELL_CMD_FIRST) as usize,
            GCS_VERBW,
            None,
            PSTR(buf.as_mut_ptr() as *mut u8),
            buf.len() as u32,
        )
        .is_ok()
    };
    if !ok {
        return String::new();
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len]).trim().to_ascii_lowercase()
}

unsafe fn read_hmenu_items(
    hmenu: HMENU,
    cm: &IContextMenu,
    cm2: Option<&IContextMenu2>,
    cm3: Option<&IContextMenu3>,
) -> Vec<ShellItemKind> {
    let count = unsafe { GetMenuItemCount(Some(hmenu)) };
    if count <= 0 {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(count as usize);
    let mut last_was_sep = true;

    for idx in 0..count as u32 {
        let mut text_buf = [0u16; 260];
        let mut mii = MENUITEMINFOW {
            cbSize: size_of::<MENUITEMINFOW>() as u32,
            fMask: MIIM_FTYPE
                | MIIM_STATE
                | MIIM_ID
                | MIIM_SUBMENU
                | MIIM_STRING
                | MIIM_BITMAP
                | MIIM_CHECKMARKS
                | MIIM_DATA,
            dwTypeData: PWSTR(text_buf.as_mut_ptr()),
            cch: text_buf.len() as u32,
            ..Default::default()
        };
        if unsafe { GetMenuItemInfoW(hmenu, idx, true, &mut mii).is_err() } {
            continue;
        }

        if (mii.fType & MFT_SEPARATOR) != Default::default() {
            if !last_was_sep {
                out.push(ShellItemKind::Sep);
                last_was_sep = true;
            }
            continue;
        }

        let is_owner_draw = (mii.fType & MFT_OWNERDRAW) != Default::default();
        let len = text_buf.iter().position(|&c| c == 0).unwrap_or(text_buf.len());
        let mut label = strip_accelerators(&String::from_utf16_lossy(&text_buf[..len]));
        let verb = if mii.wID >= SHELL_CMD_FIRST && mii.wID <= SHELL_CMD_LAST {
            unsafe { query_verb(cm, mii.wID) }
        } else {
            String::new()
        };
        if label.is_empty() && is_owner_draw && !verb.is_empty() {
            label = verb.clone();
        }
        if label.is_empty() {
            continue;
        }

        let hbmp_raw = mii.hbmpItem.0 as isize;
        let icon = if is_real_hbmp(hbmp_raw) {
            unsafe { hbmp_item_to_raw(mii.hbmpItem) }
        } else if (hbmp_raw == HBMMENU_CALLBACK_VAL || (hbmp_raw == 0 && is_owner_draw))
            && (cm2.is_some() || cm3.is_some())
        {
            unsafe { render_callback_icon(hmenu, mii.wID, mii.dwItemData, cm2, cm3) }
        } else if is_real_hbmp(mii.hbmpChecked.0 as isize) {
            unsafe { hbmp_item_to_raw(mii.hbmpChecked) }
        } else if is_real_hbmp(mii.hbmpUnchecked.0 as isize) {
            unsafe { hbmp_item_to_raw(mii.hbmpUnchecked) }
        } else {
            None
        };

        let is_sub = !mii.hSubMenu.is_invalid() && !mii.hSubMenu.0.is_null();
        if is_sub {
            out.push(ShellItemKind::Submenu {
                label,
                hmenu_raw: mii.hSubMenu.0 as isize,
                pos: idx,
                icon,
            });
            last_was_sep = false;
        } else {
            let enabled = (mii.fState & (MFS_DISABLED | MFS_GRAYED)) == Default::default();
            let checked = (mii.fState & MFS_CHECKED) != Default::default();
            let default_bold = (mii.fState & MFS_DEFAULT) != Default::default();
            out.push(ShellItemKind::Command {
                label,
                cmd_id: mii.wID,
                verb,
                enabled,
                checked,
                default_bold,
                icon,
            });
            last_was_sep = false;
        }
    }

    while matches!(out.last(), Some(ShellItemKind::Sep)) {
        out.pop();
    }
    out
}

unsafe fn render_callback_icon(
    hmenu: HMENU,
    item_id: u32,
    item_data: usize,
    cm2: Option<&IContextMenu2>,
    cm3: Option<&IContextMenu3>,
) -> Option<RawThumb> {
    let mut mis = MeasureItemStruct {
        ctl_type: ODT_MENU_VAL,
        ctl_id: 0,
        item_id,
        item_width: CALLBACK_ICON_SZ as u32,
        item_height: CALLBACK_ICON_SZ as u32,
        item_data,
    };
    unsafe {
        let lp_mis = LPARAM(&mut mis as *mut _ as isize);
        let mut lres = LRESULT(0);
        let ok_mis = cm3
            .map(|c3| c3.HandleMenuMsg2(WM_MEASUREITEM_MSG, WPARAM(0), lp_mis, Some(&mut lres)).is_ok())
            .unwrap_or(false);
        if !ok_mis {
            if let Some(c2) = cm2 {
                let _ = c2.HandleMenuMsg(WM_MEASUREITEM_MSG, WPARAM(0), lp_mis);
            }
        }
    }

    let sz = (mis.item_height as i32).clamp(16, 28);
    let dib_w = sz.max(mis.item_width as i32).clamp(sz, 240);
    let byte_len = (dib_w * sz * 4) as usize;
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: dib_w,
            biHeight: -sz,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };

    unsafe {
        let hdc = CreateCompatibleDC(None);
        if hdc.is_invalid() {
            return None;
        }
        let mut bits: *mut c_void = null_mut();
        let hbmp = CreateDIBSection(hdc, &bmi, DIB_RGB_COLORS.0, &mut bits, HANDLE::default(), 0);
        if hbmp.is_invalid() || bits.is_null() {
            let _ = DeleteDC(hdc);
            return None;
        }
        let old_obj: HGDIOBJ = SelectObject(hdc, hbmp.into());
        let px_slice = std::slice::from_raw_parts_mut(bits as *mut u8, byte_len);

        let mut dis = DrawItemStruct {
            ctl_type: ODT_MENU_VAL,
            ctl_id: 0,
            item_id,
            item_action: ODA_DRAWENTIRE_VAL,
            item_state: 0,
            hwnd_item: hmenu.0 as isize,
            hdc: hdc.0 as isize,
            rc_item: RECT { left: 0, top: 0, right: dib_w, bottom: sz },
            item_data,
        };

        let dispatch = |d: &mut DrawItemStruct| -> bool {
            let lp = LPARAM(d as *mut _ as isize);
            let mut lres = LRESULT(0);
            if let Some(c3) = cm3 {
                if c3.HandleMenuMsg2(WM_DRAWITEM_MSG, WPARAM(0), lp, Some(&mut lres)).is_ok() {
                    return true;
                }
            }
            if let Some(c2) = cm2 {
                return c2.HandleMenuMsg(WM_DRAWITEM_MSG, WPARAM(0), lp).is_ok();
            }
            false
        };

        px_slice.fill(0);
        let _ = GdiFlush();
        let ok1 = dispatch(&mut dis);
        let _ = GdiFlush();
        let blk = px_slice.to_vec();

        px_slice.fill(255);
        let _ = GdiFlush();
        let ok2 = dispatch(&mut dis);
        let _ = GdiFlush();
        let wht = px_slice.to_vec();

        SelectObject(hdc, old_obj);
        let _ = DeleteObject(hbmp.into());
        let _ = DeleteDC(hdc);

        if !ok1 || !ok2 {
            return None;
        }

        let icon_w = sz;
        let icon_bytes = (icon_w * sz * 4) as usize;
        let crop_row = |src: &[u8]| -> Vec<u8> {
            if dib_w == icon_w {
                return src.to_vec();
            }
            let mut out = Vec::with_capacity(icon_bytes);
            for row in 0..sz as usize {
                let start = row * (dib_w as usize) * 4;
                out.extend_from_slice(&src[start..start + (icon_w as usize) * 4]);
            }
            out
        };
        let blk = crop_row(&blk);
        let wht = crop_row(&wht);

        let drew_something = blk
            .chunks_exact(4)
            .zip(wht.chunks_exact(4))
            .any(|(b, w)| b[0] != 0 || b[1] != 0 || b[2] != 0 || w[0] != 255 || w[1] != 255 || w[2] != 255);
        if !drew_something {
            return None;
        }

        let has_real_alpha = blk.chunks_exact(4).any(|p| p[3] != 0)
            && wht.chunks_exact(4).any(|p| p[3] != 255);
        if has_real_alpha {
            let mut out = blk;
            for px in out.chunks_exact_mut(4) {
                let a = px[3] as u32;
                if a < 255 && (px[0] > px[3] || px[1] > px[3] || px[2] > px[3]) {
                    px[0] = ((px[0] as u32 * a + 127) / 255) as u8;
                    px[1] = ((px[1] as u32 * a + 127) / 255) as u8;
                    px[2] = ((px[2] as u32 * a + 127) / 255) as u8;
                }
            }
            return Some(if icon_w > 24 {
                downscale_icon_bgra(&out, icon_w as u32, sz as u32, 24)
            } else {
                RawThumb { w: icon_w as u32, h: sz as u32, bgra: out }
            });
        }

        let mut out = vec![0u8; icon_bytes];
        for i in (0..icon_bytes).step_by(4) {
            let db = wht[i].saturating_sub(blk[i]);
            let dg = wht[i + 1].saturating_sub(blk[i + 1]);
            let dr = wht[i + 2].saturating_sub(blk[i + 2]);
            let a = 255u8.saturating_sub(db.max(dg).max(dr));
            out[i] = blk[i].min(a);
            out[i + 1] = blk[i + 1].min(a);
            out[i + 2] = blk[i + 2].min(a);
            out[i + 3] = a;
        }
        Some(if icon_w > 24 {
            downscale_icon_bgra(&out, icon_w as u32, sz as u32, 24)
        } else {
            RawThumb { w: icon_w as u32, h: sz as u32, bgra: out }
        })
    }
}

fn downscale_icon_bgra(src: &[u8], sw: u32, sh: u32, max_dim: u32) -> RawThumb {
    let scale = (max_dim as f32 / sw.max(sh) as f32).min(1.0);
    let dw = ((sw as f32 * scale).round() as u32).max(1);
    let dh = ((sh as f32 * scale).round() as u32).max(1);
    let mut dst = vec![0u8; (dw * dh * 4) as usize];
    let (xr, yr) = (sw as f32 / dw as f32, sh as f32 / dh as f32);
    for y in 0..dh {
        let sy0 = (y as f32 * yr).floor() as u32;
        let sy1 = (((y + 1) as f32 * yr).ceil() as u32).clamp(sy0 + 1, sh);
        for x in 0..dw {
            let sx0 = (x as f32 * xr).floor() as u32;
            let sx1 = (((x + 1) as f32 * xr).ceil() as u32).clamp(sx0 + 1, sw);
            let (mut bs, mut gs, mut rs, mut as_, mut cnt) = (0u32, 0u32, 0u32, 0u32, 0u32);
            for sy in sy0..sy1 {
                let row = (sy * sw) as usize;
                for sx in sx0..sx1 {
                    let i = (row + sx as usize) * 4;
                    bs += src[i] as u32;
                    gs += src[i + 1] as u32;
                    rs += src[i + 2] as u32;
                    as_ += src[i + 3] as u32;
                    cnt += 1;
                }
            }
            let di = ((y * dw + x) * 4) as usize;
            let h = cnt / 2;
            dst[di] = ((bs + h) / cnt) as u8;
            dst[di + 1] = ((gs + h) / cnt) as u8;
            dst[di + 2] = ((rs + h) / cnt) as u8;
            dst[di + 3] = ((as_ + h) / cnt) as u8;
        }
    }
    RawThumb { w: dw, h: dh, bgra: dst }
}

unsafe fn hbmp_item_to_raw(hbmp: HBITMAP) -> Option<RawThumb> {
    let mut bm = BITMAP::default();
    let (w, h, mut pixels) = unsafe {
        if GetObjectW(hbmp.into(), size_of::<BITMAP>() as i32, Some(&mut bm as *mut _ as *mut c_void)) == 0 {
            return None;
        }
        let w = bm.bmWidth.max(0) as u32;
        let h = bm.bmHeight.max(0) as u32;
        if w == 0 || h == 0 || w > 256 || h > 256 {
            return None;
        }

        let mut bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w as i32,
                biHeight: -(h as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };

        let mut pixels = vec![0u8; (w * h * 4) as usize];
        let hdc = GetDC(None);
        let rows = GetDIBits(
            hdc,
            hbmp,
            0,
            h,
            Some(pixels.as_mut_ptr() as *mut c_void),
            &mut bmi,
            DIB_RGB_COLORS,
        );
        ReleaseDC(None, hdc);
        if rows == 0 {
            return None;
        }
        (w, h, pixels)
    };

    let all_zero_alpha = pixels.chunks_exact(4).all(|px| px[3] == 0);
    if all_zero_alpha {
        for px in pixels.chunks_exact_mut(4) {
            px[3] = 255;
        }
    } else {
        let is_straight = pixels
            .chunks_exact(4)
            .any(|px| px[0] > px[3] || px[1] > px[3] || px[2] > px[3]);
        if is_straight {
            for px in pixels.chunks_exact_mut(4) {
                let a = px[3] as u32;
                if a < 255 {
                    px[0] = ((px[0] as u32 * a + 127) / 255) as u8;
                    px[1] = ((px[1] as u32 * a + 127) / 255) as u8;
                    px[2] = ((px[2] as u32 * a + 127) / 255) as u8;
                }
            }
        }
    }

    if w > 24 || h > 24 {
        Some(downscale_icon_bgra(&pixels, w, h, 24))
    } else {
        Some(RawThumb { w, h, bgra: pixels })
    }
}