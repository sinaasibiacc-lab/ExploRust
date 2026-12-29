# ExploRust
Custom ultra-light Windows 11 File Explorer (goal: modular shell replacement suite in Rust).
- Repo: https://github.com/sinaasibiacc-lab/ExploRust
- Local: `D:\explorust\liquid-explorer`
- OS: Windows 11 23H2 (Build 22631, 8GB RAM Zenbook Q415MA)
- Stack: Rust Edition 2024, `windows = "0.61"`, Direct2D + DirectWrite, optional D3D11 + DXGI + Dual Kawase HLSL (`MeGlass`).
- Style rules: Minimal clean UI (no filler/tutorial text), complete drop-in files when editing.

## Files
- `Cargo.toml` — deps (`windows 0.61` w/ D2D, DWrite, D3D11, DXGI, Dwm, FileSystem, Com, Registry, Shell, Clipboard, Input)
- `src/main.rs` — main app, custom Win11 frameless tabbar (`WM_NCCALCSIZE`/`NCPAINT`/`NCACTIVATE`/`NCHITTEST`), breadcrumbs + recent dropdown, live debounced parallel search (`FindFirstFileExW`), 8 Windows View Modes (`Ctrl+Shift+1..8`) + bottom-right quick toggles, full right-click glass menu + submenus (`View`, `Sort by`, `New`, `Terminal`, `Cut/Copy/Paste`, `Delete` to Recycle Bin, `Properties`), `This PC` (compact drive bars, dblclick open), sidebar (`Pinned`, divider, `This PC` above `C:`), Morph+Bounce animations (single-brush `Painter`), lazy Classic DWM vs `MeGlass` engine switcher (relaunch on toggle), config saved in `%APPDATA%\Explorust\settings.cfg`.
- `src/thumbs.rs` — async COM worker pool using `IShellItemImageFactory::GetImage` (folder previews, image/video thumbnails + bottom-right app badge, audio cover art w/ default player fallback, real `.txt`/app icons).
- `src/meglass/mod.rs` — D3D11 + DXGI Desktop Duplication + dynamic `d3dcompiler_47.dll` (`FreeLibrary` after compile) + `WDA_EXCLUDEFROMCAPTURE` + `F12` shot mode.
- `src/meglass/shader.hlsl` — Dual Kawase blur pyramid + padded Snell (`n=1.5`) chromatic edge refraction (no inner rounded corners).
- `src/bin/meglass_lab.rs` — standalone `MeGlass` slider test binary.

## Roadmap (next chat)
1. Refactor `src/main.rs` into small modules (`ui/`, `fs/`, `search.rs`, `menu.rs`, `theme.rs`).
2. Remove `"Show in Explorer"` from context menu.
3. Add Rename (`F2`), real Windows `Drag & Drop`, `Group by`, NTFS MFT/USN instant search.
4. Future suite crates: `searchrust`, `rustywidget`, `starustmenuEX`, `rustyshellexhost`.
