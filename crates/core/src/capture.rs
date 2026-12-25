//! Screen capture with DXGI Desktop Duplication. Frames stay on the graphics
//! card: duplicate, convert to NV12 and scale there, then hand to the encoder.
use crate::cursor;
use crate::proto::DisplayInfo;
use anyhow::{anyhow, bail, Context, Result};
use windows::core::Interface;
use windows::Win32::Foundation::{E_ACCESSDENIED, HMODULE, LUID, RECT};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_11_0};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;

/// NV12 surfaces in rotation, so one is never written while still being encoded.
const POOL: usize = 6;

pub struct Output {
    pub info: DisplayInfo,
    adapter: IDXGIAdapter1,
    output: IDXGIOutput1,
}

pub fn outputs() -> Result<Vec<Output>> {
    let mut found = vec![];
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
        let mut a = 0;
        while let Ok(adapter) = factory.EnumAdapters1(a) {
            a += 1;
            let mut o = 0;
            while let Ok(output) = adapter.EnumOutputs(o) {
                o += 1;
                let d = output.GetDesc()?;
                if !d.AttachedToDesktop.as_bool() {
                    continue;
                }
                let r = d.DesktopCoordinates;
                found.push(Output {
                    info: DisplayInfo {
                        index: 0,
                        name: String::new(),
                        x: r.left,
                        y: r.top,
                        w: (r.right - r.left) as u32,
                        h: (r.bottom - r.top) as u32,
                        primary: r.left == 0 && r.top == 0,
                    },
                    adapter: adapter.clone(),
                    output: output.cast()?,
                });
            }
        }
    }
    // Primary first, then left to right.
    found.sort_by_key(|o| (!o.info.primary, o.info.x, o.info.y));
    for (i, o) in found.iter_mut().enumerate() {
        o.info.index = i as u32;
        o.info.name = format!("Display {}", i + 1);
    }
    Ok(found)
}

pub fn displays() -> Vec<DisplayInfo> {
    outputs().unwrap_or_default().into_iter().map(|o| o.info).collect()
}

#[derive(Debug, PartialEq, Eq)]
pub enum OpenError {
    /// Windows is showing the lock screen or a security prompt.
    Secure,
    NoDisplay,
}
impl std::fmt::Display for OpenError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for OpenError {}

pub enum Step {
    Nothing,
    /// Only the pointer moved or changed.
    Pointer,
    Image,
}

#[derive(Default)]
pub struct Pointer {
    pub x: f64,
    pub y: f64,
    pub visible: bool,
    pub moved: bool,
    pub shape: Option<cursor::Shape>,
}

pub struct Capture {
    pub info: DisplayInfo,
    pub device: ID3D11Device,
    pub luid: LUID,
    pub w: u32,
    pub h: u32,
    pub pointer: Pointer,
    context: ID3D11DeviceContext,
    dup: IDXGIOutputDuplication,
    copy: ID3D11Texture2D,
    video: ID3D11VideoContext,
    processor: ID3D11VideoProcessor,
    input: ID3D11VideoProcessorInputView,
    pool: Vec<(ID3D11Texture2D, ID3D11VideoProcessorOutputView)>,
    next: usize,
    shape_buf: Vec<u8>,
}

/// Fits inside the encoder's limits, keeps proportions, even numbers.
pub fn fit(w: u32, h: u32, max_h: u32) -> (u32, u32) {
    let limit_h = if max_h == 0 { 2304 } else { max_h.min(2304) };
    let s = (4096.0 / w as f64).min(limit_h as f64 / h as f64).min(1.0);
    let even = |v: u32| ((v as f64 * s).round() as u32).max(16) & !1;
    (even(w), even(h))
}

impl Capture {
    pub fn open(index: u32, max_h: u32) -> Result<Self> {
        let mut outs = outputs()?;
        if outs.is_empty() {
            return Err(OpenError::NoDisplay.into());
        }
        let i = if (index as usize) < outs.len() { index as usize } else { 0 };
        let Output { info, adapter, output } = outs.swap_remove(i);
        unsafe {
            let mut device = None;
            let mut context = None;
            D3D11CreateDevice(
                &adapter,
                D3D_DRIVER_TYPE_UNKNOWN,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                Some(&[D3D_FEATURE_LEVEL_11_0]),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
            .context("create graphics device")?;
            let device = device.unwrap();
            let context = context.unwrap();
            let _ = device.cast::<ID3D11Multithread>()?.SetMultithreadProtected(true);
            // Keep streaming smooth while a game or render loads the card.
            let _ = device.cast::<IDXGIDevice>()?.SetGPUThreadPriority(7);

            let dup = match output.DuplicateOutput(&device) {
                Ok(d) => d,
                Err(e) if e.code() == E_ACCESSDENIED => return Err(OpenError::Secure.into()),
                Err(e) => return Err(anyhow!(e).context("start screen capture")),
            };
            let desc = dup.GetDesc();
            // The captured image is unrotated; info.w/h are what the user sees.
            let (sw, sh) = (desc.ModeDesc.Width, desc.ModeDesc.Height);
            let (raw_w, raw_h) = match desc.Rotation {
                DXGI_MODE_ROTATION_ROTATE90 | DXGI_MODE_ROTATION_ROTATE270 => (info.h, info.w),
                _ => (info.w, info.h),
            };
            tracing::debug!("capture {sw}x{sh}, desktop {}x{}, rotation {:?}", info.w, info.h, desc.Rotation);
            let (w, h) = fit(info.w, info.h, max_h);

            let copy = texture(&device, raw_w, raw_h, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0)?;
            let vdev: ID3D11VideoDevice = device.cast()?;
            let video: ID3D11VideoContext = context.cast()?;
            let rate = DXGI_RATIONAL { Numerator: 60, Denominator: 1 };
            let content = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
                InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                InputFrameRate: rate,
                InputWidth: raw_w,
                InputHeight: raw_h,
                OutputFrameRate: rate,
                OutputWidth: w,
                OutputHeight: h,
                Usage: D3D11_VIDEO_USAGE_OPTIMAL_SPEED,
            };
            let en = vdev.CreateVideoProcessorEnumerator(&content)?;
            let processor = vdev.CreateVideoProcessor(&en, 0)?;
            let mut input = None;
            let in_desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
                FourCC: 0,
                ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
                Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 { Texture2D: D3D11_TEX2D_VPIV { MipSlice: 0, ArraySlice: 0 } },
            };
            vdev.CreateVideoProcessorInputView(&copy, &en, &in_desc, Some(&mut input))?;
            let mut pool = vec![];
            for _ in 0..POOL {
                let t = texture(&device, w, h, DXGI_FORMAT_NV12, D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_VIDEO_ENCODER.0)
                    .or_else(|_| texture(&device, w, h, DXGI_FORMAT_NV12, D3D11_BIND_RENDER_TARGET.0))?;
                let mut view = None;
                let out_desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
                    ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
                    Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 { Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 } },
                };
                vdev.CreateVideoProcessorOutputView(&t, &en, &out_desc, Some(&mut view))?;
                pool.push((t, view.unwrap()));
            }
            let full = |w: u32, h: u32| RECT { left: 0, top: 0, right: w as i32, bottom: h as i32 };
            video.VideoProcessorSetStreamSourceRect(&processor, 0, true, Some(&full(raw_w, raw_h)));
            video.VideoProcessorSetStreamDestRect(&processor, 0, true, Some(&full(w, h)));
            video.VideoProcessorSetOutputTargetRect(&processor, true, Some(&full(w, h)));
            video.VideoProcessorSetStreamAutoProcessingMode(&processor, 0, false);
            let rot = match desc.Rotation {
                DXGI_MODE_ROTATION_ROTATE90 => D3D11_VIDEO_PROCESSOR_ROTATION_90,
                DXGI_MODE_ROTATION_ROTATE180 => D3D11_VIDEO_PROCESSOR_ROTATION_180,
                DXGI_MODE_ROTATION_ROTATE270 => D3D11_VIDEO_PROCESSOR_ROTATION_270,
                _ => D3D11_VIDEO_PROCESSOR_ROTATION_IDENTITY,
            };
            video.VideoProcessorSetStreamRotation(&processor, 0, rot != D3D11_VIDEO_PROCESSOR_ROTATION_IDENTITY, rot);
            if let Ok(v1) = video.cast::<ID3D11VideoContext1>() {
                v1.VideoProcessorSetStreamColorSpace1(&processor, 0, DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709);
                v1.VideoProcessorSetOutputColorSpace1(&processor, DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709);
            }
            let luid = adapter.GetDesc1()?.AdapterLuid;
            Ok(Self {
                info,
                device,
                luid,
                w,
                h,
                pointer: Pointer::default(),
                context,
                dup,
                copy,
                video,
                processor,
                input: input.unwrap(),
                pool,
                next: 0,
                shape_buf: vec![],
            })
        }
    }

    /// Waits up to `timeout_ms` for something to change. An error means the
    /// capture must be reopened (resolution change, lock screen, ...).
    pub fn poll(&mut self, timeout_ms: u32) -> Result<Step> {
        unsafe {
            let mut fi = DXGI_OUTDUPL_FRAME_INFO::default();
            let mut res = None;
            if let Err(e) = self.dup.AcquireNextFrame(timeout_ms, &mut fi, &mut res) {
                if e.code() == DXGI_ERROR_WAIT_TIMEOUT {
                    return Ok(Step::Nothing);
                }
                bail!(e);
            }
            let r = self.take(&fi, res);
            let _ = self.dup.ReleaseFrame();
            r
        }
    }

    unsafe fn take(&mut self, fi: &DXGI_OUTDUPL_FRAME_INFO, res: Option<IDXGIResource>) -> Result<Step> {
        let mut step = Step::Nothing;
        if fi.LastMouseUpdateTime != 0 {
            step = Step::Pointer;
            let p = fi.PointerPosition;
            self.pointer.visible = p.Visible.as_bool();
            self.pointer.moved = true;
            if self.pointer.visible {
                self.pointer.x = p.Position.x as f64 / self.info.w as f64;
                self.pointer.y = p.Position.y as f64 / self.info.h as f64;
            }
        }
        if fi.PointerShapeBufferSize != 0 {
            self.shape_buf.resize(fi.PointerShapeBufferSize as usize, 0);
            let mut need = 0;
            let mut si = DXGI_OUTDUPL_POINTER_SHAPE_INFO::default();
            self.dup.GetFramePointerShape(self.shape_buf.len() as u32, self.shape_buf.as_mut_ptr().cast(), &mut need, &mut si)?;
            self.pointer.shape = cursor::convert(&si, &self.shape_buf);
            step = Step::Pointer;
        }
        if fi.LastPresentTime != 0 {
            if let Some(res) = res {
                let tex: ID3D11Texture2D = res.cast()?;
                self.context.CopyResource(&self.copy, &tex);
                step = Step::Image;
            }
        }
        Ok(step)
    }

    /// Converts the latest image and returns the surface to encode.
    pub fn convert(&mut self) -> Result<ID3D11Texture2D> {
        let (tex, view) = &self.pool[self.next];
        self.next = (self.next + 1) % POOL;
        unsafe {
            let mut s = D3D11_VIDEO_PROCESSOR_STREAM {
                Enable: true.into(),
                pInputSurface: std::mem::ManuallyDrop::new(Some(self.input.clone())),
                ..Default::default()
            };
            let r = self.video.VideoProcessorBlt(&self.processor, view, 0, std::slice::from_ref(&s));
            std::mem::ManuallyDrop::drop(&mut s.pInputSurface);
            r?;
        }
        Ok(tex.clone())
    }
}

pub fn texture(device: &ID3D11Device, w: u32, h: u32, format: DXGI_FORMAT, bind: i32) -> Result<ID3D11Texture2D> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: w,
        Height: h,
        MipLevels: 1,
        ArraySize: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: bind as u32,
        CPUAccessFlags: 0,
        MiscFlags: 0,
    };
    let mut t = None;
    unsafe { device.CreateTexture2D(&desc, None, Some(&mut t))? };
    Ok(t.unwrap())
}

#[cfg(test)]
mod tests {
    use super::fit;
    #[test]
    fn sizes() {
        assert_eq!(fit(1920, 1080, 0), (1920, 1080));
        assert_eq!(fit(3840, 2160, 1080), (1920, 1080));
        assert_eq!(fit(5120, 1440, 0), (4096, 1152));
        assert_eq!(fit(1366, 768, 1080), (1366, 768));
        assert_eq!(fit(1080, 1920, 1080), (608, 1080));
    }
}
