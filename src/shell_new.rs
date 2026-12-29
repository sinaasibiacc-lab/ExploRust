use std::{
    collections::HashSet,
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

use windows::{
    core::{PCWSTR, PWSTR},
    Win32::{
        Foundation::ERROR_SUCCESS,
        System::Registry::{
            RegCloseKey, RegEnumKeyExW, RegOpenKeyExW, RegQueryValueExW, HKEY,
            HKEY_CLASSES_ROOT, KEY_READ, REG_BINARY, REG_EXPAND_SZ, REG_SZ, REG_VALUE_TYPE,
        },
    },
};

use crate::config::THIS_PC_PATH;

#[derive(Clone)]
pub enum NewPayload {
    TemplateFile(PathBuf),
    BinaryData(Vec<u8>),
    EmptyFile,
}

#[derive(Clone)]
pub struct NewShellItem {
    pub label: String,
    pub ext: String,
    pub payload: NewPayload,
    pub icon_path: String,
    pub shell_handler: bool,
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
    let err = unsafe {
        RegQueryValueExW(hkey, PCWSTR(wide.as_ptr()), None, Some(&mut ty), None, Some(&mut len))
    };
    if err != ERROR_SUCCESS {
        return None;
    }
    let mut buf = vec![0u8; len as usize];
    if len > 0 {
        let err2 = unsafe {
            RegQueryValueExW(
                hkey,
                PCWSTR(wide.as_ptr()),
                None,
                Some(&mut ty),
                Some(buf.as_mut_ptr()),
                Some(&mut len),
            )
        };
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
    let u16s: Vec<u16> = data
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .collect();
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
    let Some(hk) = reg_open_read(parent, subkey) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut idx = 0u32;
    let mut buf = vec![0u16; 256];
    loop {
        let mut len = buf.len() as u32;
        let err = unsafe {
            RegEnumKeyExW(hk, idx, Some(PWSTR(buf.as_mut_ptr())), &mut len, None, None, None, None)
        };
        if err != ERROR_SUCCESS {
            break;
        }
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

fn friendly_label_for(ext: &str, prog_id: &str) -> String {
    if let Some(t) = fallback_new_label(ext) {
        return t.to_string();
    }
    if !prog_id.is_empty() {
        if let Some(name) = reg_get_string(HKEY_CLASSES_ROOT, prog_id, "") {
            if !name.is_empty() && !name.starts_with('@') && !name.contains('\\') {
                return name;
            }
        }
    }
    if let Some(rest) = prog_id.rsplit('.').next() {
        let r = rest.trim();
        if !r.is_empty() && r.chars().next().map(|c| c.is_uppercase()).unwrap_or(false) {
            return format!("{r} File");
        }
    }
    format!("{} File", ext.trim_start_matches('.').to_uppercase())
}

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
            let prog = if v.starts_with('"') {
                v.trim_start_matches('"').split('"').next().unwrap_or("").to_string()
            } else {
                v.split_whitespace().next().unwrap_or("").to_string()
            };
            let prog = prog.split(',').next().unwrap_or("").trim().to_string();
            let expanded = expand_env_str(&prog);
            if expanded.len() > 3 && Path::new(&expanded).exists() {
                return expanded;
            }
        }
    }
    String::new()
}

fn builtin_new_items() -> Vec<NewShellItem> {
    vec![
        NewShellItem {
            label: "Text Document".to_string(),
            ext: ".txt".to_string(),
            payload: NewPayload::EmptyFile,
            icon_path: String::new(),
            shell_handler: false,
        },
        NewShellItem {
            label: "Bitmap image".to_string(),
            ext: ".bmp".to_string(),
            payload: NewPayload::EmptyFile,
            icon_path: String::new(),
            shell_handler: false,
        },
    ]
}

pub fn load_shell_new_items() -> Vec<NewShellItem> {
    let mut out = Vec::new();
    let mut seen_labels = HashSet::new();
    let mut seen_exts = HashSet::new();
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

        let mut sn_key = reg_open_read(ext_key, "ShellNew");
        if sn_key.is_none() && !prog_id.is_empty() {
            sn_key = reg_open_read(HKEY_CLASSES_ROOT, &format!("{prog_id}\\ShellNew"));
        }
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
            if ty == REG_BINARY && !bytes.is_empty() {
                Some(NewPayload::BinaryData(bytes))
            } else {
                None
            }
        } else if reg_read_value(sn_key, "NullFile").is_some() {
            Some(NewPayload::EmptyFile)
        } else {
            None
        };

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
        let key_l = label.to_ascii_lowercase();
        if seen_labels.contains(&key_l) {
            continue;
        }
        seen_labels.insert(key_l);
        seen_exts.insert(lower_ext.clone());

        let icon_path = icon_source_for(&lower_ext, &prog_id);
        out.push(NewShellItem {
            label,
            ext: lower_ext,
            payload,
            icon_path,
            shell_handler: has_handler,
        });
    }

    for b in builtin_new_items() {
        let kl = b.label.to_ascii_lowercase();
        if seen_labels.contains(&kl) || seen_exts.contains(&b.ext) {
            continue;
        }
        seen_labels.insert(kl);
        seen_exts.insert(b.ext.clone());
        out.push(b);
    }

    out
}

pub fn create_new_shortcut(dir: &str) {
    if dir == THIS_PC_PATH || !Path::new(dir).exists() {
        return;
    }
    let _ = Command::new("rundll32.exe").arg("appwiz.cpl,NewLinkHere").arg(dir).spawn();
}

pub fn create_from_shell_new(dir: &str, item: &NewShellItem) -> Option<String> {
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
            NewPayload::EmptyFile => match item.ext.as_str() {
                ".zip" => {
                    let mut eocd = [0u8; 22];
                    eocd[..4].copy_from_slice(&[0x50, 0x4B, 0x05, 0x06]);
                    fs::write(&target, eocd).is_ok()
                }
                _ => fs::write(&target, b"").is_ok(),
            },
        };
        if ok {
            return Some(filename);
        }
    }
    None
}