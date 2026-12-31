use std::{
    ffi::c_void,
    mem::transmute,
    time::{Duration, Instant},
};

use windows::{
    core::*,
    Win32::{
        Foundation::*,
        Graphics::{
            Direct2D::{Common::*, *},
            Direct3D::*,
            Direct3D11::*,
            Dxgi::{Common::*, *},
            Gdi::ClientToScreen,
        },
        System::LibraryLoader::{GetProcAddress, LoadLibraryW},
        UI::WindowsAndMessaging::{SetWindowDisplayAffinity, WDA_EXCLUDEFROMCAPTURE},
    },
};

const SHADER_SRC: &str = include_str!("shader.hlsl");
const PAD_PX: f32 = 64.0;
const D3DCOMPILE_OPTIMIZATION_LEVEL3: u32 = 1 << 15;

type D3DCompileFn = unsafe extern "system" fn(
    p_src_data: *const c_void,
    src_data_size: usize,
    p_source_name: PCSTR,
    p_defines: *const c_void,
    p_include: *mut c_void,
    p_entrypoint: PCSTR,
    p_target: PCSTR,
    flags1: u32,
    flags2: u32,
    pp_code: *mut Option<ID3DBlob>,
    pp_error_msgs: *mut Option<ID3DBlob>,
) -> HRESULT;

#[derive(Clone, Copy, PartialEq)]
pub struct MeGlassParams {
    pub frost: f32,
    pub refraction: f32,
    pub saturation: f32,
    pub tint: f32,
    pub corner_radius: f32,
    pub bevel_width: f32,
}

impl Default for MeGlassParams {
    fn default() -> Self {
        Self {
            frost: 0.34,
            refraction: 0.72,
            saturation: 1.50,
            tint: 0.24,
            corner_radius: 0.0,
            bevel_width: 56.0,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct MeGlassConstants {
    win_rect: [f32; 4],
    desk_size: [f32; 2],
    src_size: [f32; 2],
    frost: f32,
    refraction: f32,
    saturation: f32,
    tint: f32,
    corner_radius: f32,
    bevel_width: f32,
    pad_px: f32,
    blur_offset: f32,
}

struct BlurTarget {
    _tex: ID3D11Texture2D,
    rtv: ID3D11RenderTargetView,
    srv: ID3D11ShaderResourceView,
    w: u32,
    h: u32,
}

// بدون up1/up2/up3 اضافی: upsample مستقیماً روی lvl3/lvl2/lvl1 انجام می‌شود
struct Pyramid {
    lvl0: BlurTarget,
    lvl1: BlurTarget,
    lvl2: BlurTarget,
    lvl3: BlurTarget,
    lvl4: BlurTarget,
}

struct CompiledShaders {
    vs: Vec<u8>,
    crop: Vec<u8>,
    down: Vec<u8>,
    up: Vec<u8>,
    main: Vec<u8>,
}

// لود داینامیک d3dcompiler_47.dll و آزادسازی فوری بعد از کامپایل شیدر (صرفه‌جویی ~۱۰ مگابایت رم!)
fn compile_all_shaders() -> Result<CompiledShaders> {
    unsafe {
        let lib = LoadLibraryW(w!("d3dcompiler_47.dll"))?;
        let proc = GetProcAddress(lib, s!("D3DCompile")).ok_or_else(Error::from_win32)?;
        let d3d_compile: D3DCompileFn = transmute(proc);

        let compile_one = |entry: PCSTR, target: PCSTR| -> Result<Vec<u8>> {
            let mut blob: Option<ID3DBlob> = None;
            let mut err: Option<ID3DBlob> = None;
            let hr = d3d_compile(
                SHADER_SRC.as_ptr() as *const c_void,
                SHADER_SRC.len(),
                PCSTR::null(),
                std::ptr::null(),
                std::ptr::null_mut(),
                entry,
                target,
                D3DCOMPILE_OPTIMIZATION_LEVEL3,
                0,
                &mut blob,
                &mut err,
            );
            if hr.is_err() {
                if let Some(e) = err {
                    let msg = std::slice::from_raw_parts(e.GetBufferPointer() as *const u8, e.GetBufferSize());
                    let text = String::from_utf8_lossy(msg).into_owned();
                    drop(e);
                    let _ = FreeLibrary(lib);
                    panic!("MeGlass HLSL compile error: {text}");
                }
                let _ = FreeLibrary(lib);
                return Err(Error::from(hr));
            }
            let b = blob.unwrap();
            let bytes = std::slice::from_raw_parts(b.GetBufferPointer() as *const u8, b.GetBufferSize()).to_vec();
            drop(b);
            Ok(bytes)
        };

        let result = (|| -> Result<CompiledShaders> {
            Ok(CompiledShaders {
                vs: compile_one(s!("vs_main"), s!("vs_5_0"))?,
                crop: compile_one(s!("ps_crop"), s!("ps_5_0"))?,
                down: compile_one(s!("ps_down"), s!("ps_5_0"))?,
                up: compile_one(s!("ps_up"), s!("ps_5_0"))?,
                main: compile_one(s!("ps_main"), s!("ps_5_0"))?,
            })
        })();

        let _ = FreeLibrary(lib);
        result
    }
}

pub struct MeGlassEngine {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    swap_chain: IDXGISwapChain1,
    rtv: Option<ID3D11RenderTargetView>,
    vs: ID3D11VertexShader,
    ps_crop: ID3D11PixelShader,
    ps_down: ID3D11PixelShader,
    ps_up: ID3D11PixelShader,
    ps_main: ID3D11PixelShader,
    sampler: ID3D11SamplerState,
    cbuffer: ID3D11Buffer,
    pyramid: Option<Pyramid>,
    duplication: Option<IDXGIOutputDuplication>,
    dupl_retry_at: Option<Instant>,
    bg_tex: Option<ID3D11Texture2D>,
    bg_srv: Option<ID3D11ShaderResourceView>,
    capture_enabled: bool,
    blur_dirty: bool,
    last_win_rect: [f32; 4],
    last_params: MeGlassParams,
    desk_w: u32,
    desk_h: u32,
    out_origin_x: i32,
    out_origin_y: i32,
    pub d2d_ctx: ID2D1DeviceContext,
    d2d_target: Option<ID2D1Bitmap1>,
    width: u32,
    height: u32,
}

fn make_blur_target(device: &ID3D11Device, w: u32, h: u32) -> Result<BlurTarget> {
    let w = w.max(4);
    let h = h.max(4);
    let desc = D3D11_TEXTURE2D_DESC {
        Width: w,
        Height: h,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
        ..Default::default()
    };
    unsafe {
        let mut tex: Option<ID3D11Texture2D> = None;
        device.CreateTexture2D(&desc, None, Some(&mut tex))?;
        let tex = tex.unwrap();
        let mut rtv: Option<ID3D11RenderTargetView> = None;
        device.CreateRenderTargetView(&tex, None, Some(&mut rtv))?;
        let mut srv: Option<ID3D11ShaderResourceView> = None;
        device.CreateShaderResourceView(&tex, None, Some(&mut srv))?;
        Ok(BlurTarget { _tex: tex, rtv: rtv.unwrap(), srv: srv.unwrap(), w, h })
    }
}

fn build_pyramid(device: &ID3D11Device, win_w: u32, win_h: u32) -> Result<Pyramid> {
    let pw = win_w + (PAD_PX as u32) * 2;
    let ph = win_h + (PAD_PX as u32) * 2;
    Ok(Pyramid {
        lvl0: make_blur_target(device, pw, ph)?,
        lvl1: make_blur_target(device, pw / 2, ph / 2)?,
        lvl2: make_blur_target(device, pw / 4, ph / 4)?,
        lvl3: make_blur_target(device, pw / 8, ph / 8)?,
        lvl4: make_blur_target(device, pw / 16, ph / 16)?,
    })
}

impl MeGlassEngine {
    pub fn new(hwnd: HWND, width: u32, height: u32) -> Result<Self> {
        unsafe {
            let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);

            let mut device: Option<ID3D11Device> = None;
            let mut context: Option<ID3D11DeviceContext> = None;
            let levels = [D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_10_1];
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&levels),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )?;
            let device = device.unwrap();
            let context = context.unwrap();

            let dxgi_device: IDXGIDevice = device.cast()?;
            let adapter: IDXGIAdapter = dxgi_device.GetAdapter()?;
            let factory: IDXGIFactory2 = adapter.GetParent()?;

            let w = width.max(1);
            let h = height.max(1);
            let sc_desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: w,
                Height: h,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                Stereo: false.into(),
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                Scaling: DXGI_SCALING_STRETCH,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
                AlphaMode: DXGI_ALPHA_MODE_IGNORE,
                Flags: 0,
            };
            let swap_chain = factory.CreateSwapChainForHwnd(&device, hwnd, &sc_desc, None, None)?;

            let compiled = compile_all_shaders()?;
            let make_ps = |bytes: &[u8]| -> Result<ID3D11PixelShader> {
                let mut ps: Option<ID3D11PixelShader> = None;
                device.CreatePixelShader(bytes, None, Some(&mut ps))?;
                Ok(ps.unwrap())
            };
            let mut vs: Option<ID3D11VertexShader> = None;
            device.CreateVertexShader(&compiled.vs, None, Some(&mut vs))?;
            let ps_crop = make_ps(&compiled.crop)?;
            let ps_down = make_ps(&compiled.down)?;
            let ps_up = make_ps(&compiled.up)?;
            let ps_main = make_ps(&compiled.main)?;

            let samp_desc = D3D11_SAMPLER_DESC {
                Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
                AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
                AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
                AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
                MaxLOD: f32::MAX,
                ..Default::default()
            };
            let mut sampler: Option<ID3D11SamplerState> = None;
            device.CreateSamplerState(&samp_desc, Some(&mut sampler))?;

            let cb_desc = D3D11_BUFFER_DESC {
                ByteWidth: size_of::<MeGlassConstants>() as u32,
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                ..Default::default()
            };
            let mut cbuffer: Option<ID3D11Buffer> = None;
            device.CreateBuffer(&cb_desc, None, Some(&mut cbuffer))?;

            let d2d_factory: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let d2d_device = d2d_factory.CreateDevice(&dxgi_device)?;
            let d2d_ctx = d2d_device.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
            d2d_ctx.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);

            let pyramid = build_pyramid(&device, w, h)?;

            let mut engine = Self {
                device,
                context,
                swap_chain,
                rtv: None,
                vs: vs.unwrap(),
                ps_crop,
                ps_down,
                ps_up,
                ps_main,
                sampler: sampler.unwrap(),
                cbuffer: cbuffer.unwrap(),
                pyramid: Some(pyramid),
                duplication: None,
                dupl_retry_at: None,
                bg_tex: None,
                bg_srv: None,
                capture_enabled: true,
                blur_dirty: true,
                last_win_rect: [0.0; 4],
                last_params: MeGlassParams::default(),
                desk_w: 1920,
                desk_h: 1080,
                out_origin_x: 0,
                out_origin_y: 0,
                d2d_ctx,
                d2d_target: None,
                width: w,
                height: h,
            };

            engine.create_targets()?;
            let _ = engine.init_duplication(&adapter);
            Ok(engine)
        }
    }

    pub fn set_capture_enabled(&mut self, enabled: bool) {
        self.capture_enabled = enabled;
        self.blur_dirty = true;
    }

    /// آزادسازی حافظه هرم بلور و staging buffers درایور هنگام Minimize
    pub fn trim(&mut self) {
        self.pyramid = None;
        self.blur_dirty = true;
        if let Ok(dxgi3) = self.device.cast::<IDXGIDevice3>() {
            unsafe { dxgi3.Trim(); }
        }
    }

    fn init_duplication(&mut self, adapter: &IDXGIAdapter) -> Result<()> {
        unsafe {
            let output: IDXGIOutput = adapter.EnumOutputs(0)?;
            let out_desc = output.GetDesc()?;
            self.out_origin_x = out_desc.DesktopCoordinates.left;
            self.out_origin_y = out_desc.DesktopCoordinates.top;

            let output1: IDXGIOutput1 = output.cast()?;
            let dupl = output1.DuplicateOutput(&self.device)?;
            let ddesc = dupl.GetDesc();
            self.desk_w = ddesc.ModeDesc.Width.max(1);
            self.desk_h = ddesc.ModeDesc.Height.max(1);

            let tex_desc = D3D11_TEXTURE2D_DESC {
                Width: self.desk_w,
                Height: self.desk_h,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                ..Default::default()
            };
            let mut bg_tex: Option<ID3D11Texture2D> = None;
            self.device.CreateTexture2D(&tex_desc, None, Some(&mut bg_tex))?;
            let bg_tex = bg_tex.unwrap();
            let mut srv: Option<ID3D11ShaderResourceView> = None;
            self.device.CreateShaderResourceView(&bg_tex, None, Some(&mut srv))?;

            self.bg_tex = Some(bg_tex);
            self.bg_srv = srv;
            self.duplication = Some(dupl);
            self.dupl_retry_at = None;
            self.blur_dirty = true;
        }
        Ok(())
    }

    fn create_targets(&mut self) -> Result<()> {
        unsafe {
            let back_buf: ID3D11Texture2D = self.swap_chain.GetBuffer(0)?;
            let mut rtv: Option<ID3D11RenderTargetView> = None;
            self.device.CreateRenderTargetView(&back_buf, None, Some(&mut rtv))?;
            self.rtv = rtv;

            let surface: IDXGISurface = self.swap_chain.GetBuffer(0)?;
            let props = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
                bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
                ..Default::default()
            };
            let bmp = self.d2d_ctx.CreateBitmapFromDxgiSurface(&surface, Some(&props))?;
            self.d2d_ctx.SetTarget(&bmp);
            self.d2d_target = Some(bmp);
        }
        Ok(())
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        let w = width.max(1);
        let h = height.max(1);
        if w == self.width && h == self.height && self.pyramid.is_some() {
            return;
        }
        unsafe {
            self.d2d_ctx.SetTarget(None);
            self.d2d_target = None;
            self.rtv = None;
            let _ = self.swap_chain.ResizeBuffers(2, w, h, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SWAP_CHAIN_FLAG(0));
        }
        self.width = w;
        self.height = h;
        let _ = self.create_targets();
        self.pyramid = build_pyramid(&self.device, w, h).ok();
        self.blur_dirty = true;
    }

    fn capture_frame(&mut self) -> bool {
        if !self.capture_enabled { return false; }
        if self.duplication.is_none() {
            let allow = self.dupl_retry_at.map(|t| Instant::now() >= t).unwrap_or(true);
            if allow {
                self.dupl_retry_at = Some(Instant::now() + Duration::from_millis(500));
                if let Ok(dxgi_dev) = self.device.cast::<IDXGIDevice>() {
                    if let Ok(adapter) = unsafe { dxgi_dev.GetAdapter() } {
                        let _ = self.init_duplication(&adapter);
                    }
                }
            }
        }
        let Some(dupl) = self.duplication.clone() else { return false };
        let Some(bg_tex) = self.bg_tex.clone() else { return false };

        unsafe {
            let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
            let mut res: Option<IDXGIResource> = None;
            match dupl.AcquireNextFrame(0, &mut info, &mut res) {
                Ok(()) => {
                    let mut got_new = false;
                    if let Some(r) = res {
                        if let Ok(frame_tex) = r.cast::<ID3D11Texture2D>() {
                            self.context.CopyResource(&bg_tex, &frame_tex);
                            got_new = true;
                        }
                    }
                    let _ = dupl.ReleaseFrame();
                    got_new
                }
                Err(e) => {
                    if e.code() == DXGI_ERROR_ACCESS_LOST {
                        self.duplication = None;
                        self.dupl_retry_at = Some(Instant::now() + Duration::from_millis(250));
                    }
                    false
                }
            }
        }
    }

    fn run_blur_pass(&self, ps: &ID3D11PixelShader, src: &ID3D11ShaderResourceView, dst: &BlurTarget, cb: &mut MeGlassConstants, src_w: u32, src_h: u32) {
        cb.src_size = [src_w as f32, src_h as f32];
        unsafe {
            self.context.UpdateSubresource(&self.cbuffer, 0, None, cb as *const _ as _, 0, 0);
            let vp = D3D11_VIEWPORT { Width: dst.w as f32, Height: dst.h as f32, MaxDepth: 1.0, ..Default::default() };
            self.context.RSSetViewports(Some(&[vp]));
            self.context.OMSetRenderTargets(Some(&[Some(dst.rtv.clone())]), None);
            self.context.PSSetShader(ps, None);
            self.context.PSSetShaderResources(0, Some(&[Some(src.clone())]));
            self.context.Draw(3, 0);
            self.context.PSSetShaderResources(0, Some(&[None]));
        }
    }

    pub fn render(&mut self, hwnd: HWND, params: MeGlassParams, draw_ui: impl FnOnce(&ID2D1DeviceContext, f32, f32)) {
        if self.pyramid.is_none() {
            self.pyramid = build_pyramid(&self.device, self.width, self.height).ok();
            self.blur_dirty = true;
        }
        let captured_new = self.capture_frame();

        let mut pt = POINT::default();
        unsafe { let _ = ClientToScreen(hwnd, &mut pt); }

        let frost = params.frost.clamp(0.0, 1.0);
        let win_rect = [
            (pt.x - self.out_origin_x) as f32,
            (pt.y - self.out_origin_y) as f32,
            self.width as f32,
            self.height as f32,
        ];
        let need_blur = self.blur_dirty
            || captured_new
            || win_rect != self.last_win_rect
            || params != self.last_params;

        let mut cb = MeGlassConstants {
            win_rect,
            desk_size: [self.desk_w as f32, self.desk_h as f32],
            src_size: [self.desk_w as f32, self.desk_h as f32],
            frost,
            refraction: params.refraction.clamp(0.0, 1.0),
            saturation: params.saturation.clamp(0.0, 2.5),
            tint: params.tint.clamp(0.0, 1.0),
            corner_radius: params.corner_radius.max(0.0),
            bevel_width: params.bevel_width.max(8.0),
            pad_px: PAD_PX,
            blur_offset: 1.0 + frost * 0.85,
        };

        unsafe {
            self.context.IASetInputLayout(None);
            self.context.IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            self.context.VSSetShader(&self.vs, None);
            self.context.PSSetConstantBuffers(0, Some(&[Some(self.cbuffer.clone())]));
            self.context.PSSetSamplers(0, Some(&[Some(self.sampler.clone())]));

            if let (Some(rtv), Some(bg_srv), Some(pyr)) = (&self.rtv, &self.bg_srv, &self.pyramid) {
                if need_blur {
                    self.run_blur_pass(&self.ps_crop, bg_srv, &pyr.lvl0, &mut cb, self.desk_w, self.desk_h);

                    if frost > 0.005 {
                        self.run_blur_pass(&self.ps_down, &pyr.lvl0.srv, &pyr.lvl1, &mut cb, pyr.lvl0.w, pyr.lvl0.h);
                        self.run_blur_pass(&self.ps_down, &pyr.lvl1.srv, &pyr.lvl2, &mut cb, pyr.lvl1.w, pyr.lvl1.h);
                        self.run_blur_pass(&self.ps_down, &pyr.lvl2.srv, &pyr.lvl3, &mut cb, pyr.lvl2.w, pyr.lvl2.h);
                        self.run_blur_pass(&self.ps_down, &pyr.lvl3.srv, &pyr.lvl4, &mut cb, pyr.lvl3.w, pyr.lvl3.h);

                        // upsample درجا بدون نیاز به تکسچرهای اضافه
                        self.run_blur_pass(&self.ps_up, &pyr.lvl4.srv, &pyr.lvl3, &mut cb, pyr.lvl4.w, pyr.lvl4.h);
                        self.run_blur_pass(&self.ps_up, &pyr.lvl3.srv, &pyr.lvl2, &mut cb, pyr.lvl3.w, pyr.lvl3.h);
                        self.run_blur_pass(&self.ps_up, &pyr.lvl2.srv, &pyr.lvl1, &mut cb, pyr.lvl2.w, pyr.lvl2.h);
                    }

                    self.last_win_rect = win_rect;
                    self.last_params = params;
                    self.blur_dirty = false;
                }

                self.context.UpdateSubresource(&self.cbuffer, 0, None, &cb as *const _ as _, 0, 0);
                let vp = D3D11_VIEWPORT { Width: self.width as f32, Height: self.height as f32, MaxDepth: 1.0, ..Default::default() };
                self.context.RSSetViewports(Some(&[vp]));
                self.context.OMSetRenderTargets(Some(&[Some(rtv.clone())]), None);
                self.context.PSSetShader(&self.ps_main, None);
                self.context.PSSetShaderResources(
                    0,
                    Some(&[
                        Some(pyr.lvl0.srv.clone()),
                        Some(pyr.lvl1.srv.clone()),
                        Some(pyr.lvl2.srv.clone()),
                        Some(pyr.lvl3.srv.clone()),
                        Some(pyr.lvl4.srv.clone()),
                    ]),
                );
                self.context.Draw(3, 0);
                self.context.PSSetShaderResources(0, Some(&[None, None, None, None, None]));
            }

            self.d2d_ctx.BeginDraw();
            draw_ui(&self.d2d_ctx, self.width as f32, self.height as f32);
            let _ = self.d2d_ctx.EndDraw(None, None);

            let _ = self.swap_chain.Present(1, DXGI_PRESENT(0));
        }
    }
}