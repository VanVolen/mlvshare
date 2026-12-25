//! H.264 through Media Foundation: the graphics card's encoder when there is
//! one (NVIDIA, Intel, AMD), otherwise Microsoft's software encoder.
use anyhow::{anyhow, bail, Context, Result};
use std::mem::ManuallyDrop;
use std::sync::mpsc;
use std::time::Duration;
use windows::core::{Interface, GUID};
use windows::Win32::Foundation::LUID;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Variant::VARIANT;

pub struct Encoded {
    pub key: bool,
    pub data: Vec<u8>,
}

struct SendGen(IMFMediaEventGenerator);
// Media Foundation objects are free-threaded.
unsafe impl Send for SendGen {}

pub struct Encoder {
    pub name: String,
    mft: IMFTransform,
    codec: ICodecAPI,
    /// Present for hardware encoders, which work through events.
    events: Option<mpsc::Receiver<i32>>,
    can_feed: u32,
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    staging: Option<ID3D11Texture2D>,
    _manager: Option<IMFDXGIDeviceManager>,
    w: u32,
    h: u32,
    frame_100ns: i64,
    time: i64,
    header: Vec<u8>,
}

fn pack(hi: u32, lo: u32) -> u64 {
    (hi as u64) << 32 | lo as u64
}

impl Encoder {
    pub fn new(device: &ID3D11Device, luid: LUID, w: u32, h: u32, fps: u32, bitrate: u32) -> Result<Self> {
        if std::env::var_os("MLVSHARE_SOFTWARE").is_none() {
            match unsafe { Self::hardware(device, luid, w, h, fps, bitrate) } {
                Ok(e) => return Ok(e),
                Err(e) => tracing::warn!("no hardware encoder, using software: {e:#}"),
            }
        }
        unsafe { Self::software(device, w, h, fps, bitrate) }
    }

    unsafe fn activate(flags: MFT_ENUM_FLAG, luid: Option<LUID>) -> Result<Vec<IMFActivate>> {
        let input = MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: MFVideoFormat_NV12 };
        let output = MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: MFVideoFormat_H264 };
        let mut list = std::ptr::null_mut();
        let mut count = 0;
        let mut attrs = None;
        if let Some(l) = luid {
            MFCreateAttributes(&mut attrs, 1)?;
            let mut b = [0u8; 8];
            b[..4].copy_from_slice(&l.LowPart.to_le_bytes());
            b[4..].copy_from_slice(&l.HighPart.to_le_bytes());
            attrs.as_ref().unwrap().SetBlob(&MFT_ENUM_ADAPTER_LUID, &b)?;
        }
        MFTEnum2(MFT_CATEGORY_VIDEO_ENCODER, flags, Some(&input), Some(&output), attrs.as_ref(), &mut list, &mut count)?;
        let v = (0..count as usize).filter_map(|i| std::ptr::read(list.add(i))).collect();
        CoTaskMemFree(Some(list as *const _));
        Ok(v)
    }

    unsafe fn hardware(device: &ID3D11Device, luid: LUID, w: u32, h: u32, fps: u32, bitrate: u32) -> Result<Self> {
        let mut token = 0;
        let mut manager = None;
        MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
        let manager = manager.unwrap();
        manager.ResetDevice(device, token)?;
        let mut last = anyhow!("none found on this graphics card");
        for act in Self::activate(MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER, Some(luid))? {
            let name = friendly(&act);
            let made = (|| -> Result<Self> {
                let mft: IMFTransform = act.ActivateObject()?;
                let attrs = mft.GetAttributes()?;
                attrs.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1)?;
                let _ = attrs.SetUINT32(&MF_LOW_LATENCY, 1);
                mft.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, manager.as_raw() as usize)?;
                let gen = SendGen(mft.cast()?);
                let mut e = Self::finish(name.clone(), mft, device, w, h, fps, bitrate)?;
                let (tx, rx) = mpsc::channel();
                std::thread::Builder::new().name("encoder-events".into()).spawn(move || {
                    let gen = gen;
                    while let Ok(ev) = gen.0.GetEvent(MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS(0)) {
                        if ev.GetType().map(|t| tx.send(t as i32)).is_ok_and(|r| r.is_err()) {
                            break;
                        }
                    }
                })?;
                e.events = Some(rx);
                e._manager = Some(manager.clone());
                e.start()?;
                Ok(e)
            })();
            match made {
                Ok(e) => return Ok(e),
                Err(e) => {
                    let _ = act.ShutdownObject();
                    last = e.context(name);
                }
            }
        }
        Err(last)
    }

    unsafe fn software(device: &ID3D11Device, w: u32, h: u32, fps: u32, bitrate: u32) -> Result<Self> {
        let act = Self::activate(MFT_ENUM_FLAG_SYNCMFT | MFT_ENUM_FLAG_SORTANDFILTER, None)?
            .into_iter()
            .next()
            .context("Windows has no H.264 encoder (on Windows N, install the Media Feature Pack)")?;
        let mft: IMFTransform = act.ActivateObject()?;
        let e = Self::finish(format!("{} (software)", friendly(&act)), mft, device, w, h, fps, bitrate)?;
        e.start()?;
        Ok(e)
    }

    unsafe fn finish(name: String, mft: IMFTransform, device: &ID3D11Device, w: u32, h: u32, fps: u32, bitrate: u32) -> Result<Self> {
        let codec: ICodecAPI = mft.cast()?;
        let set = |id: &GUID, v: VARIANT| {
            if let Err(e) = codec.SetValue(id, &v) {
                tracing::debug!("{name}: option {id:?} not accepted: {e}");
            }
        };
        set(&CODECAPI_AVEncCommonRateControlMode, VARIANT::from(eAVEncCommonRateControlMode_CBR.0 as u32));
        set(&CODECAPI_AVLowLatencyMode, VARIANT::from(true));
        set(&CODECAPI_AVEncCommonMeanBitRate, VARIANT::from(bitrate));
        set(&CODECAPI_AVEncCommonBufferSize, VARIANT::from(bitrate / 8));
        set(&CODECAPI_AVEncMPVDefaultBPictureCount, VARIANT::from(0u32));
        set(&CODECAPI_AVEncMPVGOPSize, VARIANT::from(fps * 3600));
        set(&CODECAPI_AVEncCommonQualityVsSpeed, VARIANT::from(40u32));

        let out = MFCreateMediaType()?;
        out.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        out.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)?;
        out.SetUINT32(&MF_MT_AVG_BITRATE, bitrate)?;
        out.SetUINT64(&MF_MT_FRAME_SIZE, pack(w, h))?;
        out.SetUINT64(&MF_MT_FRAME_RATE, pack(fps, 1))?;
        out.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack(1, 1))?;
        out.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        out.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32)?;
        color(&out)?;
        if mft.SetOutputType(0, &out, 0).is_err() {
            out.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_Main.0 as u32)?;
            mft.SetOutputType(0, &out, 0).context("set output format")?;
        }
        let inp = MFCreateMediaType()?;
        inp.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        inp.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)?;
        inp.SetUINT64(&MF_MT_FRAME_SIZE, pack(w, h))?;
        inp.SetUINT64(&MF_MT_FRAME_RATE, pack(fps, 1))?;
        inp.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack(1, 1))?;
        inp.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        color(&inp)?;
        mft.SetInputType(0, &inp, 0).context("set input format")?;

        let mut e = Self {
            name,
            mft,
            codec,
            events: None,
            can_feed: 0,
            device: device.clone(),
            context: device.GetImmediateContext()?,
            staging: None,
            _manager: None,
            w,
            h,
            frame_100ns: 10_000_000 / fps as i64,
            time: 0,
            header: vec![],
        };
        e.read_header();
        Ok(e)
    }

    unsafe fn start(&self) -> Result<()> {
        self.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
        self.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
        Ok(())
    }

    unsafe fn read_header(&mut self) {
        if let Ok(t) = self.mft.GetOutputCurrentType(0) {
            if let Ok(n) = t.GetBlobSize(&MF_MT_MPEG_SEQUENCE_HEADER) {
                self.header = vec![0; n as usize];
                if t.GetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &mut self.header, None).is_err() {
                    self.header.clear();
                }
            }
        }
    }

    pub fn set_bitrate(&self, bps: u32) {
        unsafe {
            let _ = self.codec.SetValue(&CODECAPI_AVEncCommonBufferSize, &VARIANT::from(bps / 8));
            let _ = self.codec.SetValue(&CODECAPI_AVEncCommonMeanBitRate, &VARIANT::from(bps));
        }
    }

    pub fn force_key(&self) {
        unsafe {
            let _ = self.codec.SetValue(&CODECAPI_AVEncVideoForceKeyFrame, &VARIANT::from(1u32));
        }
    }

    /// Encodes one frame. Returns what the encoder has finished, normally
    /// exactly this frame.
    pub fn encode(&mut self, tex: &ID3D11Texture2D) -> Result<Vec<Encoded>> {
        unsafe {
            let sample = if self.events.is_some() { self.gpu_sample(tex)? } else { self.cpu_sample(tex)? };
            sample.SetSampleTime(self.time)?;
            sample.SetSampleDuration(self.frame_100ns)?;
            self.time += self.frame_100ns;
            let mut done = vec![];
            if self.events.is_none() {
                self.mft.ProcessInput(0, &sample, 0)?;
                while let Some(e) = self.output()? {
                    done.push(e);
                }
                return Ok(done);
            }
            while self.can_feed == 0 {
                self.event(Duration::from_millis(500), &mut done)?.then_some(()).context("encoder stopped responding")?;
            }
            self.can_feed -= 1;
            self.mft.ProcessInput(0, &sample, 0)?;
            while done.is_empty() {
                if !self.event(Duration::from_millis(50), &mut done)? {
                    break;
                }
            }
            Ok(done)
        }
    }

    unsafe fn event(&mut self, wait: Duration, done: &mut Vec<Encoded>) -> Result<bool> {
        let ev = match self.events.as_ref().unwrap().recv_timeout(wait) {
            Ok(e) => MF_EVENT_TYPE(e),
            Err(mpsc::RecvTimeoutError::Timeout) => return Ok(false),
            Err(_) => bail!("encoder went away"),
        };
        if ev == METransformNeedInput {
            self.can_feed += 1;
        } else if ev == METransformHaveOutput {
            done.extend(self.output()?);
        }
        Ok(true)
    }

    unsafe fn output(&mut self) -> Result<Option<Encoded>> {
        let info = self.mft.GetOutputStreamInfo(0)?;
        let provides = info.dwFlags & (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0) as u32 != 0;
        let own = if provides {
            None
        } else {
            let s = MFCreateSample()?;
            s.AddBuffer(&MFCreateMemoryBuffer(info.cbSize.max(self.w * self.h * 2))?)?;
            Some(s)
        };
        let mut buf = [MFT_OUTPUT_DATA_BUFFER { dwStreamID: 0, pSample: ManuallyDrop::new(own), dwStatus: 0, pEvents: ManuallyDrop::new(None) }];
        let mut status = 0;
        let r = self.mft.ProcessOutput(0, &mut buf, &mut status);
        let [b] = buf;
        let sample = ManuallyDrop::into_inner(b.pSample);
        drop(ManuallyDrop::into_inner(b.pEvents));
        match r {
            Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(None),
            Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                let t = self.mft.GetOutputAvailableType(0, 0)?;
                self.mft.SetOutputType(0, &t, 0)?;
                self.read_header();
                return Ok(None);
            }
            r => r?,
        }
        let sample = sample.context("encoder returned nothing")?;
        let key = sample.GetUINT32(&MFSampleExtension_CleanPoint).unwrap_or(0) != 0;
        let mem = sample.ConvertToContiguousBuffer()?;
        let mut p = std::ptr::null_mut();
        let mut len = 0;
        mem.Lock(&mut p, None, Some(&mut len))?;
        let mut data = std::slice::from_raw_parts(p, len as usize).to_vec();
        mem.Unlock()?;
        // A key frame has to carry its own decoder settings.
        if key && !has_nal(&data, 7) {
            if self.header.is_empty() {
                self.read_header();
            }
            let mut d = self.header.clone();
            d.append(&mut data);
            data = d;
        }
        Ok(Some(Encoded { key, data }))
    }

    unsafe fn gpu_sample(&self, tex: &ID3D11Texture2D) -> Result<IMFSample> {
        let buf = MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, tex, 0, false)?;
        buf.SetCurrentLength(buf.GetMaxLength()?)?;
        let s = MFCreateSample()?;
        s.AddBuffer(&buf)?;
        Ok(s)
    }

    unsafe fn cpu_sample(&mut self, tex: &ID3D11Texture2D) -> Result<IMFSample> {
        if self.staging.is_none() {
            let desc = D3D11_TEXTURE2D_DESC {
                Width: self.w,
                Height: self.h,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_NV12,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_STAGING,
                BindFlags: 0,
                CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                MiscFlags: 0,
            };
            self.device.CreateTexture2D(&desc, None, Some(&mut self.staging))?;
        }
        let st = self.staging.as_ref().unwrap();
        self.context.CopyResource(st, tex);
        let mut map = D3D11_MAPPED_SUBRESOURCE::default();
        self.context.Map(st, 0, D3D11_MAP_READ, 0, Some(&mut map))?;
        let (w, rows, pitch) = (self.w as usize, self.h as usize * 3 / 2, map.RowPitch as usize);
        let buf = MFCreateMemoryBuffer((w * rows) as u32)?;
        let mut p = std::ptr::null_mut();
        buf.Lock(&mut p, None, None)?;
        for y in 0..rows {
            std::ptr::copy_nonoverlapping((map.pData as *const u8).add(y * pitch), p.add(y * w), w);
        }
        buf.Unlock()?;
        self.context.Unmap(st, 0);
        buf.SetCurrentLength((w * rows) as u32)?;
        let s = MFCreateSample()?;
        s.AddBuffer(&buf)?;
        Ok(s)
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        unsafe {
            let _ = self.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0);
            let _ = self.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_END_STREAMING, 0);
            // Also ends the event thread.
            if let Ok(s) = self.mft.cast::<IMFShutdown>() {
                let _ = s.Shutdown();
            }
        }
    }
}

unsafe fn color(t: &IMFMediaType) -> Result<()> {
    t.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32)?;
    t.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32)?;
    t.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)?;
    t.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)?;
    Ok(())
}

unsafe fn friendly(a: &IMFActivate) -> String {
    let mut p = windows::core::PWSTR::null();
    let mut n = 0;
    if a.GetAllocatedString(&MFT_FRIENDLY_NAME_Attribute, &mut p, &mut n).is_err() {
        return "H.264 encoder".into();
    }
    let s = p.to_string().unwrap_or_default();
    CoTaskMemFree(Some(p.0 as *const _));
    s
}

/// Is there a NAL unit of this type near the start?
pub fn has_nal(d: &[u8], kind: u8) -> bool {
    d[..d.len().min(512)].windows(4).any(|w| w[..3] == [0, 0, 1] && w[3] & 31 == kind)
}
