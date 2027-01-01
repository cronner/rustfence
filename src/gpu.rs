//! Optional GPU rasteriser for the fence backdrop (shadow, glass gradient and sheen).
//!
//! The app normally paints its layered windows on the CPU. When the user enables "Use GPU"
//! in the settings, the same per-pixel backdrop math runs in a Direct3D 11 compute shader
//! and the finished pixels are copied back into the DIB. If no hardware Direct3D 11 device
//! is available, or anything fails, the caller falls back to the CPU rasteriser.

use std::cell::{Cell, RefCell};
use std::ffi::c_void;

use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL_11_0};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_CONSTANT_BUFFER, D3D11_BIND_UNORDERED_ACCESS, D3D11_BUFFER_DESC,
    D3D11_CPU_ACCESS_READ, D3D11_CPU_ACCESS_WRITE, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
    D3D11_MAP_READ, D3D11_MAP_WRITE_DISCARD, D3D11_MAPPED_SUBRESOURCE, D3D11_SDK_VERSION,
    D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11_USAGE_DYNAMIC, D3D11_USAGE_STAGING,
    D3D11CreateDevice, ID3D11Buffer, ID3D11ComputeShader, ID3D11Device, ID3D11DeviceContext,
    ID3D11Texture2D, ID3D11UnorderedAccessView,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R32_UINT;
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
use windows::core::PCSTR;

/// Everything the backdrop shader needs, computed by the painter from the look settings.
#[derive(Clone, Copy)]
pub struct BackdropParams {
    pub surf_w: i32,
    pub surf_h: i32,
    /// Shadow margin, also the panel's top-left corner in the surface.
    pub sh: f32,
    pub panel_w: f32,
    pub panel_h: f32,
    pub radius: f32,
    pub blur: f32,
    pub shadow_strength: f32,
    pub shadow_on: bool,
    pub off_y: f32,
    /// Top gradient color as straight `(r, g, b, a)` in 0..=1.
    pub top: [f32; 4],
    /// Bottom gradient color as straight `(r, g, b, a)` in 0..=1.
    pub bottom: [f32; 4],
    pub glass_on: bool,
    pub sheen_on: bool,
    pub sheen_h: f32,
    pub sheen_max: f32,
}

/// The backdrop math from `paint.rs` (`draw_panel_shadow` + `fill_glass_backdrop`), pixel for
/// pixel, in a compute shader. Output is one packed BGRA word per pixel (`R32_UINT`).
const HLSL: &str = r#"
cbuffer Params : register(b0) {
    float4 surf;    // x: surface w, y: surface h, z: shadow margin, w: panel w
    float4 panel;   // x: panel h, y: radius, z: blur, w: shadow strength
    float4 misc;    // x: shadow offset y, y: shadow on, z: glass on, w: sheen max
    float4 top;     // r, g, b, a
    float4 bot;     // r, g, b, a
    float4 sheenp;  // x: sheen on, y: sheen height, z/w unused
};

RWTexture2D<uint> outTex : register(u0);

float round_rect_sd(float px, float py, float x, float y, float w, float h, float r) {
    r = clamp(r, 0.0, min(w * 0.5, h * 0.5));
    float qx = abs(px - (x + w * 0.5)) - (w * 0.5 - r);
    float qy = abs(py - (y + h * 0.5)) - (h * 0.5 - r);
    float ox = max(qx, 0.0);
    float oy = max(qy, 0.0);
    return sqrt(ox * ox + oy * oy) + min(max(qx, qy), 0.0) - r;
}

float shadow_alpha(float px, float py, float x, float y, float w, float h, float r, float blur) {
    if (blur <= 0.0) {
        return 0.0;
    }
    float d = round_rect_sd(px, py, x, y, w, h, r);
    if (d <= 0.0) {
        return 1.0;
    }
    if (d >= blur) {
        return 0.0;
    }
    float t = 1.0 - d / blur;
    return t * t * (3.0 - 2.0 * t);
}

[numthreads(8, 8, 1)]
void CSMain(uint3 id : SV_DispatchThreadID) {
    uint sw = (uint)surf.x;
    uint shp = (uint)surf.y;
    if (id.x >= sw || id.y >= shp) {
        return;
    }
    float sx = surf.z;
    float sy = surf.z;
    float pw = surf.w;
    float ph = panel.x;
    float radius = panel.y;
    float blur = panel.z;
    float strength = panel.w;
    float px = (float)id.x + 0.5;
    float py = (float)id.y + 0.5;

    float o_r = 0.0;
    float o_g = 0.0;
    float o_b = 0.0;
    float o_a = 0.0;

    if (misc.y > 0.5 && pw > 0.0 && ph > 0.0) {
        float a = shadow_alpha(px, py, sx, sy + misc.x, pw, ph, radius, blur);
        if (a > 0.0) {
            o_a = clamp(floor(a * strength * 255.0 + 0.5), 0.0, 255.0);
        }
    }

    if (misc.z > 0.5 && pw > 0.0 && ph > 0.0) {
        float d = round_rect_sd(px, py, sx, sy, pw, ph, radius);
        if (d < 0.5) {
            float cov = clamp(0.5 - d, 0.0, 1.0);
            float ty = clamp((py - sy) / ph, 0.0, 1.0);
            float cr = top.x + (bot.x - top.x) * ty;
            float cg = top.y + (bot.y - top.y) * ty;
            float cb = top.z + (bot.z - top.z) * ty;
            float ca = top.w + (bot.w - top.w) * ty;
            float a = ca * cov;
            float pr = cr * a;
            float pg = cg * a;
            float pb = cb * a;
            float pa = a;
            if (sheenp.x > 0.5) {
                float sheen = misc.w * (1.0 - clamp((py - sy) / sheenp.y, 0.0, 1.0));
                if (sheen > 0.0) {
                    float k = 1.0 - sheen;
                    pr = sheen + pr * k;
                    pg = sheen + pg * k;
                    pb = sheen + pb * k;
                    pa = sheen + pa * k;
                }
            }
            float under = o_a / 255.0;
            float k2 = 1.0 - pa;
            o_b = clamp(floor(pb * 255.0 + 0.5), 0.0, 255.0);
            o_g = clamp(floor(pg * 255.0 + 0.5), 0.0, 255.0);
            o_r = clamp(floor(pr * 255.0 + 0.5), 0.0, 255.0);
            o_a = clamp(floor((pa + under * k2) * 255.0 + 0.5), 0.0, 255.0);
        }
    }

    uint packed = (uint(o_a) << 24) | (uint(o_r) << 16) | (uint(o_g) << 8) | uint(o_b);
    outTex[id.xy] = packed;
}
"#;

struct GpuBackdrop {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    shader: ID3D11ComputeShader,
    cb: ID3D11Buffer,
    texture: Option<Targets>,
}

struct Targets {
    w: u32,
    h: u32,
    tex: ID3D11Texture2D,
    uav: ID3D11UnorderedAccessView,
    staging: ID3D11Texture2D,
}

thread_local! {
    static STATE: RefCell<GpuState> = const { RefCell::new(GpuState::Uninit) };
    /// True once a backdrop frame was actually rendered on the GPU.
    static USED: Cell<bool> = const { Cell::new(false) };
}

enum GpuState {
    Uninit,
    /// Device setup or rendering failed once; keep using the CPU path for this run.
    Failed,
    /// The GPU device lives for the rest of the process. It is deliberately not released from
    /// the thread-local destructor during process shutdown, where Direct3D teardown can block;
    /// Windows reclaims the device when the process exits.
    Ready(*mut GpuBackdrop),
}

impl GpuBackdrop {
    fn new() -> Option<GpuBackdrop> {
        // SAFETY: Direct3D 11 and the shader compiler are called with plain descriptors and
        // slices that outlive the calls; COM references are released by the wrappers.
        unsafe {
            let mut device: Option<ID3D11Device> = None;
            let mut context: Option<ID3D11DeviceContext> = None;
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&[D3D_FEATURE_LEVEL_11_0]),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
            .ok()?;
            let device = device?;
            let context = context?;

            let source = HLSL.as_bytes();
            let entry = PCSTR(c"CSMain".as_ptr().cast());
            let target = PCSTR(c"cs_5_0".as_ptr().cast());
            let mut code: Option<windows::Win32::Graphics::Direct3D::ID3DBlob> = None;
            let mut errors: Option<windows::Win32::Graphics::Direct3D::ID3DBlob> = None;
            D3DCompile(
                source.as_ptr() as *const c_void,
                source.len(),
                PCSTR::null(),
                None,
                None,
                entry,
                target,
                0,
                0,
                &mut code,
                Some(&mut errors),
            )
            .ok()?;
            let code = code?;
            let bytes = std::slice::from_raw_parts(
                code.GetBufferPointer() as *const u8,
                code.GetBufferSize(),
            );
            let mut shader: Option<ID3D11ComputeShader> = None;
            device
                .CreateComputeShader(bytes, None, Some(&mut shader))
                .ok()?;
            let shader = shader?;

            let cb_desc = D3D11_BUFFER_DESC {
                ByteWidth: 96,
                Usage: D3D11_USAGE_DYNAMIC,
                BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
                MiscFlags: 0,
                StructureByteStride: 0,
            };
            let mut cb: Option<ID3D11Buffer> = None;
            device.CreateBuffer(&cb_desc, None, Some(&mut cb)).ok()?;

            Some(GpuBackdrop {
                device,
                context,
                shader,
                cb: cb?,
                texture: None,
            })
        }
    }

    fn ensure_targets(&mut self, w: u32, h: u32) -> bool {
        if self.texture.as_ref().is_some_and(|t| t.w == w && t.h == h) {
            return true;
        }
        // SAFETY: descriptors are local plain data; the created COM objects are owned by self.
        unsafe {
            let tex_desc = D3D11_TEXTURE2D_DESC {
                Width: w,
                Height: h,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_R32_UINT,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_UNORDERED_ACCESS.0 as u32,
                CPUAccessFlags: 0,
                MiscFlags: 0,
            };
            let mut tex: Option<ID3D11Texture2D> = None;
            if self
                .device
                .CreateTexture2D(&tex_desc, None, Some(&mut tex))
                .is_err()
            {
                return false;
            }
            let Some(tex) = tex else { return false };
            let mut uav: Option<ID3D11UnorderedAccessView> = None;
            if self
                .device
                .CreateUnorderedAccessView(&tex, None, Some(&mut uav))
                .is_err()
            {
                return false;
            }
            let Some(uav) = uav else { return false };
            let staging_desc = D3D11_TEXTURE2D_DESC {
                Usage: D3D11_USAGE_STAGING,
                BindFlags: 0,
                CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                ..tex_desc
            };
            let mut staging: Option<ID3D11Texture2D> = None;
            if self
                .device
                .CreateTexture2D(&staging_desc, None, Some(&mut staging))
                .is_err()
            {
                return false;
            }
            let Some(staging) = staging else {
                return false;
            };
            self.texture = Some(Targets {
                w,
                h,
                tex,
                uav,
                staging,
            });
            true
        }
    }

    fn render(&mut self, pixels: &mut [u8], p: &BackdropParams) -> bool {
        let (w, h) = (p.surf_w.max(1) as u32, p.surf_h.max(1) as u32);
        if pixels.len() != (w as usize) * (h as usize) * 4 {
            return false;
        }
        if !self.ensure_targets(w, h) {
            return false;
        }
        let mut data = [0f32; 24];
        data[0..4].copy_from_slice(&[p.surf_w as f32, p.surf_h as f32, p.sh, p.panel_w]);
        data[4..8].copy_from_slice(&[p.panel_h, p.radius, p.blur, p.shadow_strength]);
        data[8..12].copy_from_slice(&[
            p.off_y,
            if p.shadow_on { 1.0 } else { 0.0 },
            if p.glass_on { 1.0 } else { 0.0 },
            p.sheen_max,
        ]);
        data[12..16].copy_from_slice(&p.top);
        data[16..20].copy_from_slice(&p.bottom);
        data[20..24].copy_from_slice(&[
            if p.sheen_on { 1.0 } else { 0.0 },
            p.sheen_h.max(1.0),
            0.0,
            0.0,
        ]);

        // SAFETY: all COM calls use objects owned by self and a slice of `w * h * 4` bytes;
        // the staging texture is unmapped before returning.
        unsafe {
            let Some(targets) = self.texture.as_ref() else {
                return false;
            };
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            if self
                .context
                .Map(&self.cb, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut mapped))
                .is_err()
            {
                return false;
            }
            std::ptr::copy_nonoverlapping(
                data.as_ptr() as *const u8,
                mapped.pData as *mut u8,
                std::mem::size_of_val(&data),
            );
            self.context.Unmap(&self.cb, 0);

            let cbs = [Some(self.cb.clone())];
            self.context.CSSetConstantBuffers(0, Some(&cbs[..]));
            let uavs = [Some(targets.uav.clone())];
            self.context
                .CSSetUnorderedAccessViews(0, 1, Some(uavs.as_ptr()), None);
            self.context.CSSetShader(&self.shader, None);
            let gx = w.div_ceil(8);
            let gy = h.div_ceil(8);
            self.context.Dispatch(gx, gy, 1);
            self.context.CopyResource(&targets.staging, &targets.tex);
            let mut map = D3D11_MAPPED_SUBRESOURCE::default();
            if self
                .context
                .Map(&targets.staging, 0, D3D11_MAP_READ, 0, Some(&mut map))
                .is_err()
            {
                return false;
            }
            let src = map.pData as *const u8;
            let pitch = map.RowPitch as usize;
            for y in 0..h as usize {
                let dst_row = &mut pixels[y * w as usize * 4..(y + 1) * w as usize * 4];
                std::ptr::copy_nonoverlapping(
                    src.add(y * pitch),
                    dst_row.as_mut_ptr(),
                    w as usize * 4,
                );
            }
            self.context.Unmap(&targets.staging, 0);
            // Clear the bound views so nothing references the UAV between frames.
            let none: [Option<ID3D11UnorderedAccessView>; 1] = [None];
            self.context
                .CSSetUnorderedAccessViews(0, 1, Some(none.as_ptr()), None);
        }
        USED.with(|u| u.set(true));
        true
    }
}

/// True when a backdrop frame has been rendered on the GPU in this process.
pub fn was_used() -> bool {
    USED.with(|u| u.get())
}

/// Forget whether the GPU path was used (for diagnostics that run several renders).
pub fn reset_used() {
    USED.with(|u| u.set(false));
}

/// Create the Direct3D 11 device and shader now and report whether the GPU path is ready.
pub fn probe() -> bool {
    STATE
        .try_with(|cell| {
            let Ok(mut state) = cell.try_borrow_mut() else {
                return false;
            };
            if matches!(*state, GpuState::Uninit) {
                *state = match GpuBackdrop::new() {
                    Some(gpu) => GpuState::Ready(Box::into_raw(Box::new(gpu))),
                    None => GpuState::Failed,
                };
            }
            matches!(*state, GpuState::Ready(_))
        })
        .unwrap_or(false)
}

/// Rasterise the backdrop into `pixels` on the GPU. Returns false when the GPU path is not
/// available; `pixels` may then hold partial output, so the caller redraws it on the CPU.
pub fn render_backdrop(pixels: &mut [u8], p: &BackdropParams) -> bool {
    STATE
        .try_with(|cell| {
            let Ok(mut state) = cell.try_borrow_mut() else {
                return false;
            };
            if matches!(*state, GpuState::Uninit) {
                *state = match GpuBackdrop::new() {
                    Some(gpu) => GpuState::Ready(Box::into_raw(Box::new(gpu))),
                    None => GpuState::Failed,
                };
            }
            let GpuState::Ready(ptr) = *state else {
                return false;
            };
            // SAFETY: the pointer came from `Box::into_raw` above and stays valid until exit.
            let gpu = unsafe { &mut *ptr };
            if gpu.render(pixels, p) {
                true
            } else {
                *state = GpuState::Failed;
                false
            }
        })
        .unwrap_or(false)
}
