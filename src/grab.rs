//! Rewind's own screen grabber (Direct3D 11 + Desktop Duplication).
//!
//! FFmpeg's grabber is the cheapest way to record a monitor at its own size, and Rewind
//! still uses it for that. This one covers everything else: rotated monitors, other sizes
//! (480p...1440p), two monitors at once, monitors on a second graphics card, and screenshots.
//!
//! Frames leave as raw NV12 on a steady clock, so the time of every frame is known exactly.

use anyhow::{anyhow, bail, Context, Result};
use std::collections::VecDeque;
use std::io::Write;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use windows::core::{s, Interface, PCSTR};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HMODULE};
use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;

use crate::display::{self, Display};
use crate::trouble::Trouble;
use crate::util;

const SHADERS: &str = include_str!("grab.hlsl");

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Out {
    /// Video: 8 bits, in these colors.
    Nv12(Colors),
    /// Screenshots.
    Bgra,
}

/// How a video's colors are made from the screen's.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Colors {
    Bt709,
    /// As NVIDIA's encoder does it when it gets the screen's own pixels.
    Bt601,
}

/// What happens to a grabber while it works, for whoever started it.
#[derive(Default)]
pub struct News {
    /// When Windows last took the screen away for a moment, and when it last blacked out a
    /// protected video (in 100 ns on the PC's clock; 0 = never).
    pub cut: AtomicU64,
    pub hidden: AtomicU64,
    /// There's nothing to record yet, because the PC is locked for example.
    pub waiting: AtomicBool,
}

impl News {
    pub fn note(at: &AtomicU64) {
        at.store(util::qpc_hns(), Ordering::Relaxed);
    }

    /// How many seconds ago it was, if ever.
    pub fn ago(at: &AtomicU64) -> Option<f64> {
        let t = at.load(Ordering::Relaxed);
        (t > 0).then(|| util::qpc_hns().saturating_sub(t) as f64 / 1e7)
    }
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Params {
    uvm: [f32; 4],
    uvo: [f32; 4],
    taps: [f32; 4],
}

struct Target {
    tex: ID3D11Texture2D,
    rtv: ID3D11RenderTargetView,
    srv: ID3D11ShaderResourceView,
    w: u32,
    h: u32,
}

#[derive(Default)]
struct Cursor {
    visible: bool,
    x: i32,
    y: i32,
    w: u32,
    h: u32,
    normal: Option<ID3D11ShaderResourceView>,
    /// Pixels that invert what's under them (the text cursor, for example).
    invert: Option<ID3D11ShaderResourceView>,
}

pub struct Grabber {
    dev: ID3D11Device,
    ctx: ID3D11DeviceContext,
    device_name: String,
    dup: Option<IDXGIOutputDuplication>,
    rotation: DXGI_MODE_ROTATION,
    /// The last grabbed desktop image.
    desk: Option<(ID3D11Texture2D, ID3D11ShaderResourceView, D3D11_TEXTURE2D_DESC)>,
    disp: Display,
    cursor: Cursor,
    vs: ID3D11VertexShader,
    ps_screen: ID3D11PixelShader,
    ps_cursor: ID3D11PixelShader,
    ps_y: ID3D11PixelShader,
    ps_uv: ID3D11PixelShader,
    linear: ID3D11SamplerState,
    blend: ID3D11BlendState,
    blend_invert: ID3D11BlendState,
    params: ID3D11Buffer,
    out: Out,
    rgb: Target,
    y: Option<Target>,
    uv: Option<Target>,
    staging: Vec<Vec<ID3D11Texture2D>>,
    pending: VecDeque<usize>,
    next_slot: usize,
    retry_at: Option<Instant>,
    /// A real picture of the desktop has arrived.
    presented: bool,
    pub news: Arc<News>,
}

fn compile(entry: PCSTR, target: PCSTR) -> Result<Vec<u8>> {
    unsafe {
        let (mut code, mut err) = (None, None);
        let r = D3DCompile(SHADERS.as_ptr() as _, SHADERS.len(), None, None, None, entry, target, 1 << 15, 0, &mut code, Some(&mut err));
        let bytes = |b: &ID3DBlob| std::slice::from_raw_parts(b.GetBufferPointer() as *const u8, b.GetBufferSize()).to_vec();
        if r.is_err() {
            bail!("shader: {}", err.as_ref().map(|e| String::from_utf8_lossy(&bytes(e)).into_owned()).unwrap_or_default());
        }
        Ok(bytes(&code.unwrap()))
    }
}

fn tex_desc(w: u32, h: u32, format: DXGI_FORMAT, bind: u32) -> D3D11_TEXTURE2D_DESC {
    D3D11_TEXTURE2D_DESC {
        Width: w,
        Height: h,
        MipLevels: 1,
        ArraySize: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: bind,
        ..Default::default()
    }
}

fn make_tex(dev: &ID3D11Device, d: &D3D11_TEXTURE2D_DESC, data: Option<(&[u8], u32)>) -> Result<ID3D11Texture2D> {
    let init = data.map(|(b, pitch)| D3D11_SUBRESOURCE_DATA { pSysMem: b.as_ptr() as _, SysMemPitch: pitch, SysMemSlicePitch: 0 });
    let mut t = None;
    unsafe { dev.CreateTexture2D(d, init.as_ref().map(|i| i as *const _), Some(&mut t))? };
    t.ok_or_else(|| anyhow!("no texture"))
}

fn make_srv(dev: &ID3D11Device, t: &ID3D11Texture2D) -> Result<ID3D11ShaderResourceView> {
    let mut v = None;
    unsafe { dev.CreateShaderResourceView(t, None, Some(&mut v))? };
    v.ok_or_else(|| anyhow!("no texture view"))
}

fn make_target(dev: &ID3D11Device, w: u32, h: u32, format: DXGI_FORMAT) -> Result<Target> {
    let tex = make_tex(dev, &tex_desc(w, h, format, (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32), None)?;
    let mut rtv = None;
    unsafe { dev.CreateRenderTargetView(&tex, None, Some(&mut rtv))? };
    Ok(Target { srv: make_srv(dev, &tex)?, rtv: rtv.ok_or_else(|| anyhow!("no render target"))?, tex, w, h })
}

fn is_lost(e: &windows::core::Error) -> bool {
    [DXGI_ERROR_ACCESS_LOST, DXGI_ERROR_ACCESS_DENIED, DXGI_ERROR_INVALID_CALL, DXGI_ERROR_SESSION_DISCONNECTED].contains(&e.code())
}

fn open_card(adapter: Option<&IDXGIAdapter>) -> Result<(ID3D11Device, ID3D11DeviceContext)> {
    let (mut dev, mut ctx) = (None, None);
    let kind = if adapter.is_some() { D3D_DRIVER_TYPE_UNKNOWN } else { D3D_DRIVER_TYPE_WARP };
    let flags = D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_SINGLETHREADED;
    unsafe { D3D11CreateDevice(adapter, kind, HMODULE::default(), flags, Some(&[D3D_FEATURE_LEVEL_11_0]), D3D11_SDK_VERSION, Some(&mut dev), None, Some(&mut ctx)) }.context("couldn't open the graphics card")?;
    Ok((dev.unwrap(), ctx.unwrap()))
}

fn card_of(d: &Display) -> Result<IDXGIAdapter> {
    let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1()? };
    Ok(unsafe { factory.EnumAdapters1(d.adapter) }.context("graphics card not found")?.cast()?)
}

/// Ask Windows for the pictures of a monitor.
fn duplicate(dev: &ID3D11Device, name: &str) -> Result<IDXGIOutputDuplication> {
    unsafe {
        let adapter = dev.cast::<IDXGIDevice>()?.GetAdapter()?;
        let mut i = 0;
        let output = loop {
            let o = adapter.EnumOutputs(i).context("the monitor was unplugged")?;
            let d = o.GetDesc()?;
            if String::from_utf16_lossy(&d.DeviceName).trim_end_matches('\0') == name {
                break o;
            }
            i += 1;
        };
        match output.cast::<IDXGIOutput5>().and_then(|o5| o5.DuplicateOutput1(dev, 0, &[DXGI_FORMAT_B8G8R8A8_UNORM])) {
            Ok(d) => Ok(d),
            Err(_) => output.cast::<IDXGIOutput1>()?.DuplicateOutput(dev).context("Windows refused to share the screen"),
        }
    }
}

/// Does Windows black out a protected video on this monitor right now? For when FFmpeg
/// records it, which doesn't tell. Takes a tenth of a second at most.
pub fn hides_something(d: &Display) -> bool {
    let look = || -> Result<bool> {
        let (dev, _ctx) = open_card(Some(&card_of(d)?))?;
        let dup = duplicate(&dev, &d.device)?;
        let until = Instant::now() + Duration::from_millis(100);
        while Instant::now() < until {
            let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
            let mut res = None;
            if unsafe { dup.AcquireNextFrame(30, &mut info, &mut res) }.is_ok() {
                let _ = unsafe { dup.ReleaseFrame() };
                if info.ProtectedContentMaskedOut.as_bool() {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    };
    look().unwrap_or(false)
}

/// Where a frame is drawn, and the memory it's read back from.
type Surfaces = (Target, Option<Target>, Option<Target>, Vec<Vec<ID3D11Texture2D>>);

fn surfaces(dev: &ID3D11Device, out: Out, w: u32, h: u32) -> Result<Surfaces> {
    // More than 8 bits between the two steps, so shrunk pictures don't band.
    let rgb_format = if out == Out::Bgra { DXGI_FORMAT_B8G8R8A8_UNORM } else { DXGI_FORMAT_R10G10B10A2_UNORM };
    let rgb = make_target(dev, w, h, rgb_format)?;
    let (y, uv) = match out {
        Out::Bgra => (None, None),
        Out::Nv12(_) => (Some(make_target(dev, w, h, DXGI_FORMAT_R8_UNORM)?), Some(make_target(dev, w / 2, h / 2, DXGI_FORMAT_R8G8_UNORM)?)),
    };
    let mut staging = Vec::new();
    for _ in 0..if out == Out::Bgra { 1 } else { 2 } {
        let mut set = Vec::new();
        for t in [y.as_ref().or(Some(&rgb)), uv.as_ref()].into_iter().flatten() {
            let mut d = D3D11_TEXTURE2D_DESC::default();
            unsafe { t.tex.GetDesc(&mut d) };
            d.Usage = D3D11_USAGE_STAGING;
            d.BindFlags = 0;
            d.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
            set.push(make_tex(dev, &d, None)?);
        }
        staging.push(set);
    }
    Ok((rgb, y, uv, staging))
}

/// The recorders' grabbers at work, by monitor. Windows gives a program only one grabber
/// per monitor, so a screenshot of a monitor that's being recorded comes from these.
type Ask = Arc<Mutex<Option<std::sync::mpsc::Sender<Result<Vec<u8>>>>>>;
static AT_WORK: Mutex<Vec<(String, Ask)>> = Mutex::new(Vec::new());

/// A picture of a whole monitor as BGRA pixels, without the mouse pointer.
pub fn picture(d: &Display) -> Result<Vec<u8>> {
    let ask = AT_WORK.lock().unwrap().iter().find(|(n, _)| *n == d.device).map(|(_, a)| a.clone());
    if let Some(ask) = ask {
        let (tx, rx) = std::sync::mpsc::channel();
        *ask.lock().unwrap() = Some(tx);
        if let Ok(r) = rx.recv_timeout(Duration::from_secs(2)) {
            return r;
        }
    }
    Grabber::open(d, d.w, d.h, Out::Bgra)?.snapshot()
}

/// Keeps a recorder's grabber on the list while it runs.
struct Working(Ask);

impl Working {
    fn new(device: &str) -> Self {
        let ask = Ask::default();
        AT_WORK.lock().unwrap().push((device.into(), ask.clone()));
        Self(ask)
    }
}

impl Drop for Working {
    fn drop(&mut self) {
        AT_WORK.lock().unwrap().retain(|(_, a)| !Arc::ptr_eq(a, &self.0));
    }
}

impl Grabber {
    /// Get ready to grab `d` as `w`x`h` frames.
    pub fn open(d: &Display, w: u32, h: u32, out: Out) -> Result<Self> {
        Self::with_adapter(Some(&card_of(d)?), d.clone(), w, h, out)
    }

    fn with_adapter(adapter: Option<&IDXGIAdapter>, disp: Display, w: u32, h: u32, out: Out) -> Result<Self> {
        unsafe {
            let (dev, ctx) = open_card(adapter)?;
            // Our few tiny draws should not wait behind a game's whole frame.
            if let Ok(x) = dev.cast::<IDXGIDevice>() {
                let _ = x.SetGPUThreadPriority(7);
            }

            let mut vs = None;
            dev.CreateVertexShader(&compile(s!("vs_full"), s!("vs_5_0"))?, None, Some(&mut vs))?;
            let ps = |entry| -> Result<ID3D11PixelShader> {
                let mut p = None;
                dev.CreatePixelShader(&compile(entry, s!("ps_5_0"))?, None, Some(&mut p))?;
                Ok(p.unwrap())
            };
            let mut linear = None;
            dev.CreateSamplerState(
                &D3D11_SAMPLER_DESC {
                    Filter: D3D11_FILTER_MIN_MAG_LINEAR_MIP_POINT,
                    AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
                    AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
                    AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
                    MaxLOD: f32::MAX,
                    ..Default::default()
                },
                Some(&mut linear),
            )?;
            let blend = |src, dst| -> Result<ID3D11BlendState> {
                let mut bd = D3D11_BLEND_DESC::default();
                bd.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
                    BlendEnable: true.into(),
                    SrcBlend: src,
                    DestBlend: dst,
                    BlendOp: D3D11_BLEND_OP_ADD,
                    SrcBlendAlpha: D3D11_BLEND_ZERO,
                    DestBlendAlpha: D3D11_BLEND_ONE,
                    BlendOpAlpha: D3D11_BLEND_OP_ADD,
                    RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
                };
                let mut b = None;
                dev.CreateBlendState(&bd, Some(&mut b))?;
                Ok(b.unwrap())
            };
            let mut params = None;
            dev.CreateBuffer(
                &D3D11_BUFFER_DESC { ByteWidth: size_of::<Params>() as u32, Usage: D3D11_USAGE_DEFAULT, BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32, ..Default::default() },
                None,
                Some(&mut params),
            )?;

            let (rgb, y, uv, staging) = surfaces(&dev, out, w, h)?;
            Ok(Self {
                ps_screen: ps(s!("ps_screen"))?,
                ps_cursor: ps(s!("ps_cursor"))?,
                ps_y: ps(s!("ps_y"))?,
                ps_uv: ps(s!("ps_uv"))?,
                blend: blend(D3D11_BLEND_SRC_ALPHA, D3D11_BLEND_INV_SRC_ALPHA)?,
                blend_invert: blend(D3D11_BLEND_INV_DEST_COLOR, D3D11_BLEND_INV_SRC_COLOR)?,
                vs: vs.unwrap(),
                linear: linear.unwrap(),
                params: params.unwrap(),
                device_name: disp.device.clone(),
                rotation: DXGI_MODE_ROTATION_IDENTITY,
                dev,
                ctx,
                dup: None,
                desk: None,
                disp,
                cursor: Cursor::default(),
                out,
                rgb,
                y,
                uv,
                staging,
                pending: VecDeque::new(),
                next_slot: 0,
                retry_at: None,
                presented: false,
                news: Default::default(),
            })
        }
    }

    /// Start (or restart, after a mode change) duplicating the monitor.
    fn connect(&mut self) -> Result<()> {
        self.dup = None;
        let now = display::list().into_iter().find(|d| d.device == self.device_name).ok_or_else(|| anyhow!("the monitor was unplugged"))?;
        let dup = duplicate(&self.dev, &self.device_name)?;
        self.rotation = unsafe { dup.GetDesc() }.Rotation;
        self.dup = Some(dup);
        self.disp = now;
        Ok(())
    }

    /// Fetch the newest screen image, if anything changed. Returns whether it did.
    /// Losing access (mode change, lock screen, UAC prompt) is handled by reconnecting;
    /// the last image stays until then.
    pub fn poll(&mut self, wait_ms: u32) -> Result<bool> {
        if self.dup.is_none() {
            if self.retry_at.is_some_and(|t| Instant::now() < t) {
                std::thread::sleep(Duration::from_millis(wait_ms.min(50) as u64));
                return Ok(false);
            }
            self.retry_at = Some(Instant::now() + Duration::from_millis(400));
            self.connect()?;
        }
        unsafe {
            let dup = self.dup.clone().unwrap();
            let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
            let mut res: Option<IDXGIResource> = None;
            match dup.AcquireNextFrame(wait_ms, &mut info, &mut res) {
                Ok(()) => {}
                Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => return Ok(false),
                Err(e) if is_lost(&e) => {
                    self.dup = None;
                    self.retry_at = None;
                    News::note(&self.news.cut);
                    return Ok(false);
                }
                Err(e) => return Err(e.into()),
            }
            if info.ProtectedContentMaskedOut.as_bool() {
                News::note(&self.news.hidden);
            }
            let mut changed = false;
            let r = (|| -> Result<()> {
                if info.LastPresentTime != 0 || self.desk.is_none() {
                    if let Some(res) = &res {
                        self.take_image(&res.cast()?)?;
                        // Right after connecting, Windows can hand over an empty picture first.
                        self.presented |= info.LastPresentTime != 0;
                        changed = true;
                    }
                }
                if info.LastMouseUpdateTime != 0 {
                    let p = info.PointerPosition;
                    let c = &mut self.cursor;
                    changed |= c.visible != p.Visible.as_bool() || (c.visible && (c.x, c.y) != (p.Position.x, p.Position.y));
                    c.visible = p.Visible.as_bool();
                    (c.x, c.y) = (p.Position.x, p.Position.y);
                }
                if info.PointerShapeBufferSize > 0 {
                    let mut buf = vec![0u8; info.PointerShapeBufferSize as usize];
                    let (mut need, mut shape) = (0u32, DXGI_OUTDUPL_POINTER_SHAPE_INFO::default());
                    if dup.GetFramePointerShape(buf.len() as u32, buf.as_mut_ptr() as _, &mut need, &mut shape).is_ok() {
                        self.set_cursor_shape(&buf, &shape)?;
                        changed = true;
                    }
                }
                Ok(())
            })();
            let _ = dup.ReleaseFrame();
            r?;
            Ok(changed && self.desk.is_some())
        }
    }

    fn take_image(&mut self, t: &ID3D11Texture2D) -> Result<()> {
        unsafe {
            let mut d = D3D11_TEXTURE2D_DESC::default();
            t.GetDesc(&mut d);
            let same = self.desk.as_ref().is_some_and(|(_, _, k)| (k.Width, k.Height, k.Format) == (d.Width, d.Height, d.Format));
            if !same {
                let copy = make_tex(&self.dev, &tex_desc(d.Width, d.Height, d.Format, D3D11_BIND_SHADER_RESOURCE.0 as u32), None)?;
                let srv = make_srv(&self.dev, &copy)?;
                self.desk = Some((copy, srv, d));
            }
            self.ctx.CopyResource(&self.desk.as_ref().unwrap().0, t);
        }
        Ok(())
    }

    fn set_cursor_shape(&mut self, buf: &[u8], s: &DXGI_OUTDUPL_POINTER_SHAPE_INFO) -> Result<()> {
        let mono = s.Type == DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME.0 as u32;
        let masked = s.Type == DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MASKED_COLOR.0 as u32;
        let (w, h, pitch) = (s.Width as usize, if mono { s.Height / 2 } else { s.Height } as usize, s.Pitch as usize);
        if w == 0 || h == 0 || buf.len() < pitch * s.Height as usize {
            return Ok(());
        }
        let mut normal = vec![0u8; w * h * 4];
        let mut invert = vec![0u8; w * h * 4];
        let mut any_invert = false;
        for y in 0..h {
            for x in 0..w {
                let o = (y * w + x) * 4;
                if mono {
                    let bit = |row: usize| buf[row * pitch + x / 8] >> (7 - x % 8) & 1 == 1;
                    match (bit(y), bit(y + h)) {
                        (false, white) => normal[o..o + 4].copy_from_slice(&if white { [255; 4] } else { [0, 0, 0, 255] }),
                        (true, true) => {
                            invert[o..o + 4].copy_from_slice(&[255; 4]);
                            any_invert = true;
                        }
                        (true, false) => {}
                    }
                } else {
                    let p = &buf[y * pitch + x * 4..y * pitch + x * 4 + 4];
                    if !masked {
                        normal[o..o + 4].copy_from_slice(p);
                    } else if p[3] == 0 {
                        normal[o..o + 4].copy_from_slice(&[p[0], p[1], p[2], 255]);
                    } else if p[0] | p[1] | p[2] != 0 {
                        invert[o..o + 4].copy_from_slice(&[p[0], p[1], p[2], 255]);
                        any_invert = true;
                    }
                }
            }
        }
        let d = tex_desc(w as u32, h as u32, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_BIND_SHADER_RESOURCE.0 as u32);
        let view = |px: &[u8]| make_srv(&self.dev, &make_tex(&self.dev, &d, Some((px, w as u32 * 4)))?);
        self.cursor.normal = Some(view(&normal)?);
        self.cursor.invert = if any_invert { Some(view(&invert)?) } else { None };
        (self.cursor.w, self.cursor.h) = (w as u32, h as u32);
        Ok(())
    }

    fn pass(&self, to: &Target, view: (f32, f32, f32, f32), from: &ID3D11ShaderResourceView, ps: &ID3D11PixelShader, blend: Option<&ID3D11BlendState>) {
        unsafe {
            let c = &self.ctx;
            c.PSSetShaderResources(0, Some(&[None]));
            c.OMSetRenderTargets(Some(&[Some(to.rtv.clone())]), None);
            c.OMSetBlendState(blend, None, u32::MAX);
            c.RSSetViewports(Some(&[D3D11_VIEWPORT { TopLeftX: view.0, TopLeftY: view.1, Width: view.2, Height: view.3, MinDepth: 0.0, MaxDepth: 1.0 }]));
            c.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            c.VSSetShader(&self.vs, None);
            c.PSSetShader(ps, None);
            c.PSSetSamplers(0, Some(&[Some(self.linear.clone())]));
            c.PSSetConstantBuffers(0, Some(&[Some(self.params.clone())]));
            c.PSSetShaderResources(0, Some(&[Some(from.clone())]));
            c.Draw(3, 0);
        }
    }

    /// Turn the last screen image into a finished frame (still on the graphics card).
    fn draw(&mut self, with_cursor: bool) {
        let Some((_, srv, d)) = &self.desk else { return };
        // An upright position (u, v) in the grabbed image, which isn't rotated.
        let (uvm, uvo) = match self.rotation {
            DXGI_MODE_ROTATION_ROTATE90 => ([0.0, 1.0, -1.0, 0.0], [0.0, 1.0]),
            DXGI_MODE_ROTATION_ROTATE180 => ([-1.0, 0.0, 0.0, -1.0], [1.0, 1.0]),
            DXGI_MODE_ROTATION_ROTATE270 => ([0.0, -1.0, 1.0, 0.0], [1.0, 0.0]),
            _ => ([1.0, 0.0, 0.0, 1.0], [0.0, 0.0]),
        };
        let turned = matches!(self.rotation, DXGI_MODE_ROTATION_ROTATE90 | DXGI_MODE_ROTATION_ROTATE270);
        let (sw, sh) = if turned { (d.Height, d.Width) } else { (d.Width, d.Height) };
        // Fit inside the frame (black bars only if a game switched to another shape).
        let f = (self.rgb.w as f32 / sw as f32).min(self.rgb.h as f32 / sh as f32);
        let near = |a: f32, b: u32| if (a - b as f32).abs() < 2.0 { b as f32 } else { a.round() };
        let (vw, vh) = (near(sw as f32 * f, self.rgb.w), near(sh as f32 * f, self.rgb.h));
        let (vx, vy) = (((self.rgb.w as f32 - vw) / 2.0).floor(), ((self.rgb.h as f32 - vh) / 2.0).floor());
        let p = Params {
            uvm,
            uvo: [uvo[0], uvo[1], 0.0, 0.0],
            taps: [(1.0 / f - 0.01).ceil().clamp(1.0, 4.0), 1.0 / vw, 1.0 / vh, if self.out == Out::Nv12(Colors::Bt601) { 1.0 } else { 0.0 }],
        };
        unsafe {
            self.ctx.UpdateSubresource(&self.params, 0, None, &p as *const _ as _, 0, 0);
            if vw < self.rgb.w as f32 || vh < self.rgb.h as f32 {
                self.ctx.ClearRenderTargetView(&self.rgb.rtv, &[0.0, 0.0, 0.0, 1.0]);
            }
        }
        self.pass(&self.rgb, (vx, vy, vw, vh), srv, &self.ps_screen, None);
        let c = &self.cursor;
        if with_cursor && c.visible {
            let view = (vx + c.x as f32 * f, vy + c.y as f32 * f, c.w as f32 * f, c.h as f32 * f);
            if let Some(n) = &c.normal {
                self.pass(&self.rgb, view, n, &self.ps_cursor, Some(&self.blend));
            }
            if let Some(i) = &c.invert {
                self.pass(&self.rgb, view, i, &self.ps_cursor, Some(&self.blend_invert));
            }
        }
        if let (Some(y), Some(uv)) = (&self.y, &self.uv) {
            self.pass(y, (0.0, 0.0, y.w as f32, y.h as f32), &self.rgb.srv, &self.ps_y, None);
            self.pass(uv, (0.0, 0.0, uv.w as f32, uv.h as f32), &self.rgb.srv, &self.ps_uv, None);
        }
        // Start copying it to normal memory; it's collected a frame later so nothing waits.
        let slot = self.next_slot;
        self.next_slot = (slot + 1) % self.staging.len();
        let sources = [self.y.as_ref().unwrap_or(&self.rgb), self.uv.as_ref().unwrap_or(&self.rgb)];
        unsafe {
            for (dst, src) in self.staging[slot].iter().zip(sources) {
                self.ctx.CopyResource(dst, &src.tex);
            }
            self.ctx.Flush();
        }
        self.pending.push_back(slot);
    }

    /// Bytes in one frame.
    pub fn frame_bytes(&self) -> usize {
        let n = self.rgb.w as usize * self.rgb.h as usize;
        match self.out {
            Out::Nv12(_) => n * 3 / 2,
            Out::Bgra => n * 4,
        }
    }

    /// Copy the oldest finished frame into `to`.
    fn collect(&mut self, to: &mut [u8]) -> Result<()> {
        let Some(slot) = self.pending.pop_front() else { return Ok(()) };
        let (w, h) = (self.rgb.w as usize, self.rgb.h as usize);
        let unit = match self.out {
            Out::Nv12(_) => 1,
            Out::Bgra => 4,
        };
        let mut at = 0;
        for (i, t) in self.staging[slot].iter().enumerate() {
            let (row, rows) = if i == 0 { (w * unit, h) } else { (w / 2 * 2 * unit, h / 2) };
            unsafe {
                let mut m = D3D11_MAPPED_SUBRESOURCE::default();
                self.ctx.Map(t, 0, D3D11_MAP_READ, 0, Some(&mut m))?;
                for y in 0..rows {
                    let src = std::slice::from_raw_parts((m.pData as *const u8).add(y * m.RowPitch as usize), row);
                    to[at..at + row].copy_from_slice(src);
                    at += row;
                }
                self.ctx.Unmap(t, 0);
            }
        }
        Ok(())
    }

    /// Wait for the first picture. While the PC is locked that takes as long as it takes.
    /// Returns whether there is one (not if `stop` came first).
    fn first_picture(&mut self, stop: &AtomicBool) -> Result<bool> {
        let mut since = Instant::now();
        // The very first image can be black, see `snapshot`.
        while !self.presented && !(self.desk.is_some() && since.elapsed() > Duration::from_millis(1200)) {
            if stop.load(Ordering::Relaxed) {
                return Ok(false);
            }
            match self.poll(100) {
                Ok(_) if self.dup.is_some() => self.news.waiting.store(false, Ordering::Relaxed),
                Ok(_) => {}
                Err(e) if self.dup.is_none() && matches!(Trouble::of(&format!("{e:#}")), Trouble::Locked | Trouble::CutOff) => {
                    self.news.waiting.store(true, Ordering::Relaxed);
                    since = Instant::now();
                }
                Err(e) => return Err(e),
            }
            if self.desk.is_none() && since.elapsed() > Duration::from_secs(8) {
                bail!("no picture from the monitor");
            }
        }
        Ok(true)
    }

    /// Write frames to `pipe` at exactly `fps` per second until `stop`, repeating the
    /// last image while nothing moves. `started` gets the clock time of the first frame.
    /// `in_step`: the first frame falls on a whole second of the PC's clock, so two monitors'
    /// recordings have their frames (and one-second segments) at the same moments.
    pub fn pump(&mut self, fps: u32, in_step: bool, pipe: &mut std::fs::File, stop: &AtomicBool, started: &mut dyn FnMut(f64)) -> Result<()> {
        let there = self.first_picture(stop);
        self.news.waiting.store(false, Ordering::Relaxed);
        if !there? {
            return Ok(());
        }
        let timer = Timer::new();
        let period = 1.0 / fps as f64;
        let mut frame = vec![0u8; self.frame_bytes()];
        let t0 = util::qpc_secs() + 3.0 * period;
        let t0 = if in_step { t0.ceil() } else { t0 };
        timer.sleep_until(t0 - 2.0 * period);
        self.poll(0)?;
        self.draw(true);
        self.collect(&mut frame)?;
        // A frame shows the screen as it was one tick earlier (see `collect`).
        started(t0 - period);
        let mut n = 0u64;
        let working = Working::new(&self.device_name);
        let mut gone: Option<Instant> = None;
        while !stop.load(Ordering::Relaxed) {
            timer.sleep_until(t0 + n as f64 * period);
            let had = !self.pending.is_empty();
            let changed = match self.poll(0) {
                Ok(c) => {
                    if self.dup.is_some() {
                        gone = None;
                    }
                    c
                }
                // Can't reconnect yet (lock screen, sleeping monitor): keep the last image going.
                // A monitor that stays away was unplugged; perhaps there's another one.
                Err(e) if self.dup.is_none() => {
                    if Trouble::of(&format!("{e:#}")) == Trouble::Unplugged && gone.get_or_insert_with(Instant::now).elapsed() > Duration::from_secs(10) {
                        return Err(e);
                    }
                    false
                }
                Err(e) => return Err(e),
            };
            if changed {
                self.draw(true);
            }
            if had {
                self.collect(&mut frame)?;
            }
            let asked = working.0.lock().unwrap().take();
            if let Some(tx) = asked {
                let _ = tx.send(self.still());
            }
            let writing = Instant::now();
            pipe.write_all(&frame).context("the encoder stopped")?;
            n += 1;
            // Fell behind (a stall): repeat the image so time stays exact.
            let due = ((util::qpc_secs() - t0) / period) as u64;
            if due > n + fps as u64 * 3 {
                bail!(if writing.elapsed() > Duration::from_secs(1) { "the encoder can't keep up" } else { "the PC was asleep or too busy" });
            }
            while n + 1 < due {
                pipe.write_all(&frame).context("the encoder stopped")?;
                n += 1;
            }
        }
        Ok(())
    }

    /// One picture of the screen, as BGRA rows (open the grabber with `Out::Bgra`).
    pub fn snapshot(&mut self) -> Result<Vec<u8>> {
        let t = Instant::now();
        // Until something was really presented; a screen where nothing moves at all may
        // only ever give its first picture.
        while !self.presented && !(self.desk.is_some() && t.elapsed() > Duration::from_millis(1200)) {
            self.poll(100)?;
            if t.elapsed() > Duration::from_secs(3) {
                bail!("no picture from the monitor");
            }
        }
        self.still()
    }

    /// The current desktop image at full size, whatever this grabber normally makes.
    fn still(&mut self) -> Result<Vec<u8>> {
        use std::mem::{replace, swap};
        let (rgb, y, uv, staging) = surfaces(&self.dev, Out::Bgra, self.disp.w, self.disp.h)?;
        let mut was = (replace(&mut self.rgb, rgb), replace(&mut self.y, y), replace(&mut self.uv, uv), replace(&mut self.staging, staging));
        let (out, slot, pending) = (replace(&mut self.out, Out::Bgra), replace(&mut self.next_slot, 0), std::mem::take(&mut self.pending));
        let mut px = vec![0u8; self.frame_bytes()];
        self.draw(false);
        let r = self.collect(&mut px);
        swap(&mut self.rgb, &mut was.0);
        swap(&mut self.y, &mut was.1);
        swap(&mut self.uv, &mut was.2);
        swap(&mut self.staging, &mut was.3);
        (self.out, self.next_slot, self.pending) = (out, slot, pending);
        r?;
        for p in px.chunks_exact_mut(4) {
            p[3] = 255;
        }
        Ok(px)
    }
}

/// A 1 ms-accurate sleep that doesn't change the whole PC's timer speed.
struct Timer(HANDLE);

impl Timer {
    fn new() -> Self {
        use windows::Win32::System::Threading::*;
        unsafe {
            Self(
                CreateWaitableTimerExW(None, None, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, TIMER_ALL_ACCESS.0)
                    .or_else(|_| CreateWaitableTimerExW(None, None, 0, TIMER_ALL_ACCESS.0))
                    .unwrap_or_default(),
            )
        }
    }

    fn sleep_until(&self, t: f64) {
        use windows::Win32::System::Threading::*;
        let left = t - util::qpc_secs();
        if left <= 0.0002 {
            return;
        }
        unsafe {
            let due = -((left * 1e7) as i64);
            if self.0.is_invalid() || SetWaitableTimer(self.0, &due, 0, None, None, false).is_err() {
                std::thread::sleep(Duration::from_secs_f64(left));
            } else {
                WaitForSingleObject(self.0, 1000);
            }
        }
    }
}

impl Drop for Timer {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Push a solid color through the real shaders, at half size, and read the result back.
    fn through(c: [u8; 3], out: Out) -> Vec<u8> {
        let screen = Display { index: 0, adapter: 0, output: 0, device: "test".into(), name: String::new(), w: 128, h: 128, x: 0, y: 0, rotated: false, hz: 60, primary: true };
        let mut g = Grabber::with_adapter(None, screen, 64, 64, out).unwrap();
        let px = [c[2], c[1], c[0], 255].repeat(128 * 128);
        let d = tex_desc(128, 128, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_BIND_SHADER_RESOURCE.0 as u32);
        let t = make_tex(&g.dev, &d, Some((&px, 128 * 4))).unwrap();
        g.desk = Some((t.clone(), make_srv(&g.dev, &t).unwrap(), d));
        g.draw(false);
        let mut o = vec![0u8; g.frame_bytes()];
        g.collect(&mut o).unwrap();
        o
    }

    #[test]
    fn colors_stay_as_they_are() {
        for c in [[0u8, 0, 0], [30, 30, 30], [128, 128, 128], [200, 40, 90], [18, 52, 86], [255, 255, 255]] {
            let o = through(c, Out::Bgra);
            assert_eq!([o[2], o[1], o[0]], c);
        }
    }

    #[test]
    fn nv12_levels() {
        // Video range, worked out from the definitions.
        for (colors, kr, kb) in [(Colors::Bt709, 0.2126, 0.0722), (Colors::Bt601, 0.299, 0.114)] {
            for c in [[0u8, 0, 0], [128, 128, 128], [255, 255, 255], [200, 40, 90], [20, 180, 60]] {
                let [r, g, b] = c.map(|v| v as f32 / 255.0);
                let y = kr * r + (1.0 - kr - kb) * g + kb * b;
                let want = [16.0 + 219.0 * y, 128.0 + 112.0 * (b - y) / (1.0 - kb), 128.0 + 112.0 * (r - y) / (1.0 - kr)];
                let o = through(c, Out::Nv12(colors));
                let got = [o[64 * 32 + 32], o[64 * 64 + 100], o[64 * 64 + 101]];
                assert!(got.iter().zip(want).all(|(g, w)| (*g as f32 - w).abs() <= 1.0), "{colors:?} {c:?}: {got:?}, wanted {want:?}");
            }
        }
    }
}
