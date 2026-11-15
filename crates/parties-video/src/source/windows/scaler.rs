//! The [`GpuScaler`] of Direct3D 11: a pixel shader that draws the captured
//! BGRA texture into a BGRA texture of the encode size, with a box filter,
//! on the capture's own device.
//!
//! Its test (`tests/gpu_scale.rs`) passes on WARP, Windows' software
//! rasteriser, and on a GPU (an NVIDIA RTX 5090, 2026-11-15), where it
//! also scaled a real share in front of NVENC.
//!
//! # The filter
//!
//! The C++ scales with a pixel shader that takes one bilinear sample per
//! output pixel. That is a 2x2 box at exactly 2:1 and fine below it; beyond
//! 2:1 (a quarter, a 4K screen under a 720-line limit) one tap skips source
//! pixels and thin text aliases. Here each output pixel takes
//! [`box_taps`] bilinear samples per axis, spread evenly over the source
//! pixels it covers: each sample averages a pair of pixels, so together
//! they average all of them. At 2:1 and below that is the single tap; at
//! 4:1 it is an exact 4x4 box (two by two samples, each on a pixel
//! boundary).
//!
//! # Why not the video processor
//!
//! `ID3D11VideoProcessor` (`VideoProcessorBlt`) scales without a shader to
//! compile, and it was the first version of this module. Two things
//! decided against it:
//!
//! - Its filter is the driver's and Direct3D does not specify it; some
//!   drivers scale with few taps unless a vendor extension asks for more,
//!   so the quality of a 4:1 reduction would depend on the GPU.
//! - WARP has no video device (`ID3D11VideoDevice`), so the video processor
//!   cannot be tested without a GPU at all: the test of that version failed
//!   on WARP with exactly that. The shader runs the same on WARP as on a
//!   GPU, so its test checks the real filter.
//!
//! Its one advantage, converting to NV12 on the way, is not wanted: NVENC
//! and AMF take BGRA textures only (`check_texture_input` of
//! `parties-encdec`), and Media Foundation converts on its own.
//!
//! The shaders are compiled from source once per scaler, for the first
//! frame that needs scaling (`D3DCompile` of `d3dcompiler_47.dll`, part of
//! Windows since 8.1): no build step, no bytecode in the repository.
//!
//! # Threading
//!
//! The capture thread copies into its ring on the device's immediate
//! context while the encode thread scales and encodes on it. The device's
//! multithread protection makes each call atomic (the source turns it on;
//! the scaler does too); the scaler also holds the device's lock
//! (`ID3D11Multithread::Enter`) across its sequence of calls, so that the
//! state it sets and the draw that uses it are one unit. Nothing else on
//! the device uses the graphics pipeline (the capture copies, the encoders
//! read textures), so the scaler sets all its draw needs, unbinds its
//! views after it, and restores nothing else.
//!
//! # What it holds
//!
//! The shaders, the sampler and the constant buffer, made once; the pool of
//! targets ([`TargetPool`]: [`SCALE_POOL_TARGETS`](crate::scale::SCALE_POOL_TARGETS)
//! textures of the encode size with their render target views); and shader
//! resource views of the textures it was given, at most
//! [`MAX_INPUT_VIEWS`]: the capture ring hands out the same four textures
//! again and again. Everything is released when the scaler is dropped.

use parties_encdec::{
    D3d11Texture, GpuFrame, NativeHandle, PixelFormat, Surface, SurfaceKind, SurfaceLayout,
};
use windows::Win32::Graphics::Direct3D::Fxc::{D3DCOMPILE_OPTIMIZATION_LEVEL3, D3DCompile};
use windows::Win32::Graphics::Direct3D::{D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST, ID3DBlob};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_CONSTANT_BUFFER, D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE,
    D3D11_BUFFER_DESC, D3D11_COMPARISON_NEVER, D3D11_FILTER_MIN_MAG_MIP_LINEAR, D3D11_SAMPLER_DESC,
    D3D11_TEXTURE_ADDRESS_CLAMP, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11_VIEWPORT,
    ID3D11BlendState, ID3D11Buffer, ID3D11DepthStencilState, ID3D11DepthStencilView, ID3D11Device,
    ID3D11DeviceContext, ID3D11DomainShader, ID3D11GeometryShader, ID3D11HullShader,
    ID3D11InputLayout, ID3D11Multithread, ID3D11PixelShader, ID3D11RasterizerState,
    ID3D11RenderTargetView, ID3D11SamplerState, ID3D11ShaderResourceView, ID3D11Texture2D,
    ID3D11VertexShader,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::core::{Interface, PCSTR, s};

use crate::scale::{GpuScaler, ScaleError, ScalerFactory, TargetPool, box_taps, placement};
use crate::source::SourceError;

/// Shader resource views the scaler keeps, one per texture it was given:
/// twice the capture ring (`screen::RING_TEXTURES`). A texture beyond it
/// empties the cache first (the capture made a new ring).
pub const MAX_INPUT_VIEWS: usize = 8;

/// Bytes per pixel of a BGRA target.
const BGRA_BYTES: u64 = 4;

/// The shaders' common part: the vertex shader and the box filter, which
/// the preview reader (`super::preview`) draws with too. Registers: `t0`
/// the source texture, `s0` a linear sampler that clamps, `b0` the
/// [`Constants`].
pub(super) const BOX_FILTER: &str = r"
Texture2D<float4> source : register(t0);
SamplerState linear_clamp : register(s0);

cbuffer Constants : register(b0)
{
    float2 origin;      // the visible picture's top left, in source texels
    float2 extent;      // its size, in source texels
    float2 inv_source;  // 1 / the source surface's size
    float2 ratio;       // source texels per output pixel
    float2 tap_step;    // between two taps, in source texels
    uint2 taps;         // taps per axis, 1 to 8
};

struct Vertex
{
    float4 position : SV_Position;
    float2 uv : TEXCOORD0;
};

// One triangle that covers the viewport; no vertex buffer.
Vertex vs_main(uint id : SV_VertexID)
{
    Vertex vertex;
    vertex.uv = float2((id << 1) & 2, id & 2);
    vertex.position = float4(vertex.uv * float2(2.0, -2.0) + float2(-1.0, 1.0), 0.0, 1.0);
    return vertex;
}

// A box over the source texels the output pixel at `uv` covers, made of
// taps.x * taps.y bilinear samples evenly spread over it.
float4 box_filter(float2 uv)
{
    float2 centre = origin + uv * extent;
    float2 first = centre - 0.5 * ratio + 0.5 * tap_step;
    float4 sum = 0.0;
    [loop] for (uint y = 0; y < taps.y; ++y)
    {
        [loop] for (uint x = 0; x < taps.x; ++x)
        {
            float2 at = (first + float2(x, y) * tap_step) * inv_source;
            sum += source.SampleLevel(linear_clamp, at, 0.0);
        }
    }
    return sum / float(taps.x * taps.y);
}
";

/// The scaler's pixel shader, after [`BOX_FILTER`].
const SCALE_SHADER: &str = r"
float4 ps_main(Vertex input) : SV_Target
{
    return box_filter(input.uv);
}
";

/// The constant buffer, as the shader declares it: 48 bytes.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Constants {
    origin: [f32; 2],
    extent: [f32; 2],
    inv_source: [f32; 2],
    ratio: [f32; 2],
    tap_step: [f32; 2],
    taps: [u32; 2],
}

impl Constants {
    /// The constants for a visible picture of `visible` at `crop` in a
    /// surface of `surface`, drawn into `placed` pixels.
    pub(super) fn new(
        surface: (u32, u32),
        crop: (u32, u32),
        visible: (u32, u32),
        placed: (u32, u32),
    ) -> Self {
        let axis = |visible: u32, placed: u32| {
            let ratio = visible as f32 / placed.max(1) as f32;
            let taps = box_taps(visible, placed);
            (ratio, ratio / taps as f32, taps)
        };
        let (ratio_x, step_x, taps_x) = axis(visible.0, placed.0);
        let (ratio_y, step_y, taps_y) = axis(visible.1, placed.1);
        Self {
            origin: [crop.0 as f32, crop.1 as f32],
            extent: [visible.0 as f32, visible.1 as f32],
            inv_source: [1.0 / surface.0.max(1) as f32, 1.0 / surface.1.max(1) as f32],
            ratio: [ratio_x, ratio_y],
            tap_step: [step_x, step_y],
            taps: [taps_x, taps_y],
        }
    }
}

/// A failed call as a [`ScaleError`], a lost device as such.
fn platform_error(operation: &'static str, error: &windows::core::Error) -> ScaleError {
    match super::platform_error(operation, error) {
        SourceError::DeviceLost => ScaleError::DeviceLost,
        SourceError::Platform { operation, code } => ScaleError::Platform { operation, code },
        _ => ScaleError::Platform {
            operation,
            code: i64::from(error.code().0),
        },
    }
}

/// A target of the pool: its render target view, and the handle the frames
/// carry, which owns the texture. The handle is made once, so the encoder
/// sees the same [`NativeHandle`] (and the same texture) every time this
/// target comes round.
struct Target {
    view: ID3D11RenderTargetView,
    handle: NativeHandle,
}

/// A shader resource view, with the texture it is of: the reference keeps
/// the texture's address from being reused while the view is cached.
struct InputView {
    key: usize,
    _texture: ID3D11Texture2D,
    view: ID3D11ShaderResourceView,
}

/// What a draw needs and is made once.
struct Pipeline {
    vertex: ID3D11VertexShader,
    pixel: ID3D11PixelShader,
    sampler: ID3D11SamplerState,
    constants: ID3D11Buffer,
    /// What `constants` holds now.
    written: Option<Constants>,
}

/// The Direct3D 11 scaler of one device. See the
/// [module documentation](self).
pub struct D3d11Scaler {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    multithread: ID3D11Multithread,
    pipeline: Option<Pipeline>,
    inputs: Vec<InputView>,
    pool: TargetPool<Target>,
}

// SAFETY: the device is free-threaded; its immediate context is used only
// under the device's lock (`ID3D11Multithread::Enter`) with multithread
// protection on, and the scaler is owned by one thread at a time
// (`GpuScaler: Send`, not `Sync`).
#[allow(unsafe_code)]
unsafe impl Send for D3d11Scaler {}

impl core::fmt::Debug for D3d11Scaler {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("D3d11Scaler")
            .field("ready", &self.pipeline.is_some())
            .field("inputs", &self.inputs.len())
            .field("targets", &self.pool.len())
            .field("size", &self.pool.size())
            .finish_non_exhaustive()
    }
}

/// Holds the device's lock while alive.
pub(super) struct Locked<'a>(&'a ID3D11Multithread);

impl<'a> Locked<'a> {
    pub(super) fn new(multithread: &'a ID3D11Multithread) -> Self {
        // SAFETY: a live interface of the device; `Enter` takes the
        // device's critical section, which `Drop` leaves on this thread.
        #[allow(unsafe_code)]
        unsafe {
            multithread.Enter();
        }
        Self(multithread)
    }
}

impl Drop for Locked<'_> {
    fn drop(&mut self) {
        // SAFETY: entered in `new` on this thread.
        #[allow(unsafe_code)]
        unsafe {
            self.0.Leave();
        }
    }
}

/// Compiles one entry point of `source`, named `name` in the compiler's
/// messages. `Err(None)`: the compiler succeeded and gave nothing.
pub(super) fn compile_hlsl(
    source: &str,
    name: PCSTR,
    entry: PCSTR,
    target: PCSTR,
) -> Result<ID3DBlob, Option<windows::core::Error>> {
    let mut code = None;
    let mut errors = None;
    // SAFETY: the source pointer and length are those of a live `&str`;
    // the names are NUL-terminated literals; `code` and `errors` are valid
    // to write to. No defines, no include handler.
    #[allow(unsafe_code)]
    let compiled = unsafe {
        D3DCompile(
            source.as_ptr().cast(),
            source.len(),
            name,
            None,
            None,
            entry,
            target,
            D3DCOMPILE_OPTIMIZATION_LEVEL3,
            0,
            &mut code,
            Some(&mut errors),
        )
    };
    match (compiled, code) {
        (Ok(()), Some(code)) => Ok(code),
        (Err(error), _) => Err(Some(error)),
        (Ok(()), None) => Err(None),
    }
}

/// Compiles one entry point of the scaler's shaders.
fn compile(entry: PCSTR, target: PCSTR) -> Result<ID3DBlob, ScaleError> {
    let source = format!("{BOX_FILTER}{SCALE_SHADER}");
    compile_hlsl(&source, s!("parties-scale"), entry, target).map_err(|error| match error {
        Some(error) => platform_error("D3DCompile", &error),
        None => ScaleError::Unavailable("the shader compiler gave nothing"),
    })
}

/// The bytes of a compiled shader.
pub(super) fn bytes(blob: &ID3DBlob) -> &[u8] {
    // SAFETY: a blob from `D3DCompile` holds `GetBufferSize` bytes at
    // `GetBufferPointer`, alive and unchanged as long as the blob is, which
    // the borrow of `blob` covers.
    #[allow(unsafe_code)]
    unsafe {
        core::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize())
    }
}

impl D3d11Scaler {
    /// The scaler of `device`. Nothing is made on the GPU until the first
    /// frame.
    ///
    /// # Errors
    ///
    /// [`ScaleError::Platform`] when the device's interfaces cannot be had;
    /// [`ScaleError::DeviceLost`] when it is lost.
    pub fn new(device: ID3D11Device) -> Result<Self, ScaleError> {
        let multithread: ID3D11Multithread = device
            .cast()
            .map_err(|error| platform_error("QueryInterface(ID3D11Multithread)", &error))?;
        // SAFETY: a live interface of the device; the call sets a flag.
        #[allow(unsafe_code)]
        let _ = unsafe { multithread.SetMultithreadProtected(true) };
        // SAFETY: a live device; the call only returns its immediate
        // context.
        #[allow(unsafe_code)]
        let context = unsafe { device.GetImmediateContext() }
            .map_err(|error| platform_error("GetImmediateContext", &error))?;
        Ok(Self {
            device,
            context,
            multithread,
            pipeline: None,
            inputs: Vec::with_capacity(MAX_INPUT_VIEWS),
            pool: TargetPool::new(),
        })
    }

    /// A factory of scalers of `device`, for the send pipeline.
    #[must_use]
    pub fn factory(device: ID3D11Device) -> ScalerFactory {
        // The handle carries the device into the factory's closure, which
        // must be `Sync`, as the encoders' configuration carries it.
        let device = NativeHandle::new(device);
        ScalerFactory::new(move || {
            let device = device
                .downcast_ref::<ID3D11Device>()
                .cloned()
                .ok_or(ScaleError::Unavailable("not a Direct3D 11 device"))?;
            Ok(Box::new(Self::new(device)?) as Box<dyn GpuScaler>)
        })
    }

    /// The shaders, the sampler and the constant buffer.
    fn make_pipeline(device: &ID3D11Device) -> Result<Pipeline, ScaleError> {
        let vertex_code = compile(s!("vs_main"), s!("vs_4_0"))?;
        let pixel_code = compile(s!("ps_main"), s!("ps_4_0"))?;
        let mut vertex = None;
        let mut pixel = None;
        // SAFETY: the bytes are compiled shaders of the matching stage;
        // the outputs are valid to write to; no class linkage.
        #[allow(unsafe_code)]
        unsafe {
            device
                .CreateVertexShader(bytes(&vertex_code), None, Some(&mut vertex))
                .map_err(|error| platform_error("CreateVertexShader", &error))?;
            device
                .CreatePixelShader(bytes(&pixel_code), None, Some(&mut pixel))
                .map_err(|error| platform_error("CreatePixelShader", &error))?;
        }
        let sampler_desc = D3D11_SAMPLER_DESC {
            Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
            AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
            AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
            AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
            MipLODBias: 0.0,
            MaxAnisotropy: 1,
            ComparisonFunc: D3D11_COMPARISON_NEVER,
            BorderColor: [0.0; 4],
            MinLOD: 0.0,
            MaxLOD: 0.0,
        };
        let mut sampler = None;
        // SAFETY: a complete description; `sampler` is valid to write to.
        #[allow(unsafe_code)]
        unsafe { device.CreateSamplerState(&sampler_desc, Some(&mut sampler)) }
            .map_err(|error| platform_error("CreateSamplerState", &error))?;
        let buffer_desc = D3D11_BUFFER_DESC {
            ByteWidth: size_of::<Constants>() as u32,
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_CONSTANT_BUFFER.0.cast_unsigned(),
            CPUAccessFlags: 0,
            MiscFlags: 0,
            StructureByteStride: 0,
        };
        let mut constants = None;
        // SAFETY: a complete description of a 48-byte constant buffer (a
        // multiple of 16); no initial data; `constants` is valid to write
        // to.
        #[allow(unsafe_code)]
        unsafe { device.CreateBuffer(&buffer_desc, None, Some(&mut constants)) }
            .map_err(|error| platform_error("CreateBuffer", &error))?;
        let missing = || ScaleError::Unavailable("a pipeline object was not made");
        Ok(Pipeline {
            vertex: vertex.ok_or_else(missing)?,
            pixel: pixel.ok_or_else(missing)?,
            sampler: sampler.ok_or_else(missing)?,
            constants: constants.ok_or_else(missing)?,
            written: None,
        })
    }

    /// The shader resource view of `texture`, from the cache or made.
    fn input_view(
        &mut self,
        texture: &ID3D11Texture2D,
    ) -> Result<ID3D11ShaderResourceView, ScaleError> {
        let key = texture.as_raw() as usize;
        if let Some(input) = self.inputs.iter().find(|input| input.key == key) {
            return Ok(input.view.clone());
        }
        let mut view = None;
        // SAFETY: a live texture of this device (checked by the caller);
        // no description: a view of the whole texture in its own format;
        // `view` is valid to write to.
        #[allow(unsafe_code)]
        unsafe {
            self.device
                .CreateShaderResourceView(texture, None, Some(&mut view))
        }
        .map_err(|error| platform_error("CreateShaderResourceView", &error))?;
        let view = view.ok_or(ScaleError::Unavailable("no shader resource view"))?;
        if self.inputs.len() >= MAX_INPUT_VIEWS {
            self.inputs.clear();
        }
        self.inputs.push(InputView {
            key,
            _texture: texture.clone(),
            view: view.clone(),
        });
        Ok(view)
    }

    /// Makes a target of `size`: a BGRA texture the shader draws into and
    /// an encoder reads.
    fn make_target(device: &ID3D11Device, size: (u32, u32)) -> Result<Target, ScaleError> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: size.0,
            Height: size.1,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0).cast_unsigned(),
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let mut texture = None;
        // SAFETY: a complete description of a BGRA texture; `texture` is
        // valid to write to; no initial data is passed.
        #[allow(unsafe_code)]
        unsafe { device.CreateTexture2D(&desc, None, Some(&mut texture)) }
            .map_err(|error| platform_error("CreateTexture2D", &error))?;
        let texture = texture.ok_or(ScaleError::Unavailable("no texture"))?;
        let mut view = None;
        // SAFETY: a texture just made on this device with the render target
        // binding; no description: a view of the whole texture; `view` is
        // valid to write to.
        #[allow(unsafe_code)]
        unsafe { device.CreateRenderTargetView(&texture, None, Some(&mut view)) }
            .map_err(|error| platform_error("CreateRenderTargetView", &error))?;
        let view = view.ok_or(ScaleError::Unavailable("no render target view"))?;
        Ok(Target {
            view,
            handle: NativeHandle::new(texture),
        })
    }

    /// The draw, under the device's lock.
    fn draw(
        &mut self,
        source: &ID3D11Texture2D,
        layout: SurfaceLayout,
        visible: (u32, u32),
        size: (u32, u32),
    ) -> Result<NativeHandle, ScaleError> {
        let multithread = self.multithread.clone();
        let _locked = Locked::new(&multithread);
        let input = self.input_view(source)?;
        if self.pipeline.is_none() {
            self.pipeline = Some(Self::make_pipeline(&self.device)?);
        }
        let Some(pipeline) = self.pipeline.as_mut() else {
            return Err(ScaleError::Unavailable("no pipeline"));
        };
        let placed = placement(visible, size);
        let constants = Constants::new(
            (layout.surface_width, layout.surface_height),
            (layout.crop_x, layout.crop_y),
            visible,
            placed,
        );
        let context = &self.context;
        if pipeline.written != Some(constants) {
            // SAFETY: the buffer is a live constant buffer of
            // `size_of::<Constants>()` bytes, which `constants` is, laid out
            // as the shader declares it (`repr(C)`, 16-byte rows); the
            // device's lock is held.
            #[allow(unsafe_code)]
            unsafe {
                context.UpdateSubresource(
                    &pipeline.constants,
                    0,
                    None,
                    (&raw const constants).cast(),
                    0,
                    0,
                );
            }
            pipeline.written = Some(constants);
        }
        let device = &self.device;
        let target = self.pool.next(size, || Self::make_target(device, size))?;
        let viewport = D3D11_VIEWPORT {
            TopLeftX: 0.0,
            TopLeftY: 0.0,
            Width: placed.0 as f32,
            Height: placed.1 as f32,
            MinDepth: 0.0,
            MaxDepth: 1.0,
        };
        // SAFETY: every object is a live object of this device; the view
        // arrays live across the calls; the source is bound for reading and
        // the target for writing, never one texture both ways, and both are
        // unbound after the draw. The device's lock is held.
        #[allow(unsafe_code)]
        unsafe {
            if placed != size {
                // The strip an odd capture leaves is black.
                context.ClearRenderTargetView(&target.view, &[0.0, 0.0, 0.0, 1.0]);
            }
            context.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            context.IASetInputLayout(None::<&ID3D11InputLayout>);
            context.VSSetShader(&pipeline.vertex, None);
            context.HSSetShader(None::<&ID3D11HullShader>, None);
            context.DSSetShader(None::<&ID3D11DomainShader>, None);
            context.GSSetShader(None::<&ID3D11GeometryShader>, None);
            context.PSSetShader(&pipeline.pixel, None);
            context.PSSetShaderResources(0, Some(&[Some(input)]));
            context.PSSetSamplers(0, Some(&[Some(pipeline.sampler.clone())]));
            context.PSSetConstantBuffers(0, Some(&[Some(pipeline.constants.clone())]));
            context.RSSetState(None::<&ID3D11RasterizerState>);
            context.RSSetViewports(Some(&[viewport]));
            context.OMSetBlendState(None::<&ID3D11BlendState>, None, u32::MAX);
            context.OMSetDepthStencilState(None::<&ID3D11DepthStencilState>, 0);
            context.OMSetRenderTargets(
                Some(&[Some(target.view.clone())]),
                None::<&ID3D11DepthStencilView>,
            );
            context.Draw(3, 0);
            context.OMSetRenderTargets(None, None::<&ID3D11DepthStencilView>);
            context.PSSetShaderResources(0, Some(&[None]));
        }
        Ok(target.handle.clone())
    }
}

impl GpuScaler for D3d11Scaler {
    fn scale(&mut self, frame: &GpuFrame, width: u32, height: u32) -> Result<GpuFrame, ScaleError> {
        let Surface::D3d11(texture) = &frame.surface else {
            return Err(ScaleError::UnsupportedSurface(frame.surface.kind()));
        };
        let layout = texture.layout;
        if layout.format != PixelFormat::Bgra8 {
            return Err(ScaleError::UnsupportedSurface(SurfaceKind::D3d11));
        }
        let Some(source) = texture.texture.downcast_ref::<ID3D11Texture2D>() else {
            return Err(ScaleError::UnsupportedSurface(SurfaceKind::D3d11));
        };
        // SAFETY: a live texture; the call returns its device with a
        // reference.
        #[allow(unsafe_code)]
        let owner = unsafe { source.GetDevice() }
            .map_err(|error| platform_error("ID3D11Texture2D::GetDevice", &error))?;
        if owner.as_raw() != self.device.as_raw() {
            return Err(ScaleError::UnsupportedSurface(SurfaceKind::D3d11));
        }
        let visible = (frame.width, frame.height);
        let inside = layout.crop_x.saturating_add(visible.0) <= layout.surface_width
            && layout.crop_y.saturating_add(visible.1) <= layout.surface_height;
        if !inside || width == 0 || height == 0 || visible.0 == 0 || visible.1 == 0 {
            return Err(ScaleError::UnsupportedSurface(SurfaceKind::D3d11));
        }
        let handle = match self.draw(source, layout, visible, (width, height)) {
            Ok(handle) => handle,
            Err(ScaleError::DeviceLost) => return Err(ScaleError::DeviceLost),
            Err(error) => {
                // A failure that is a removed device in disguise.
                // SAFETY: a live device; the call only reads its state.
                #[allow(unsafe_code)]
                let removed = unsafe { self.device.GetDeviceRemovedReason() }.is_err();
                return Err(if removed {
                    ScaleError::DeviceLost
                } else {
                    error
                });
            }
        };
        Ok(GpuFrame {
            timestamp: frame.timestamp,
            width,
            height,
            surface: Surface::D3d11(D3d11Texture {
                texture: handle,
                layout: SurfaceLayout::uncropped(width, height, PixelFormat::Bgra8),
            }),
        })
    }

    fn memory_bytes(&self) -> u64 {
        self.pool.memory_bytes(BGRA_BYTES)
    }
}
