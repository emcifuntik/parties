//! The [`PreviewReader`] of Direct3D 11: the user's own preview of a
//! captured screen or window, read back small (`crate::preview`).
//!
//! On the capture's own device a pixel shader draws the captured BGRA
//! texture, with the box filter of the send scaler
//! ([`scaler::BOX_FILTER`](super::scaler)), into two render targets of the
//! preview size: an `R8` plane of luma and an `R8G8` plane of chroma at
//! half the size in both directions, BT.709 limited range (the matrix the
//! window's shader assumes, [`bt709_limited`](crate::preview::bt709_limited)).
//! The chroma pass filters over the 2x2 pixels each chroma sample covers.
//! Both planes are copied into a staging pair of a ring of
//! [`PREVIEW_READBACK_SLOTS`]; the oldest pair is mapped with
//! `D3D11_MAP_FLAG_DO_NOT_WAIT`, so the capture thread never waits for
//! the GPU, and its rows are copied as they are into an NV12 buffer of the
//! preview's pool.
//!
//! Its test (`tests/gpu_preview.rs`) passes on WARP and on a GPU (an
//! NVIDIA RTX 5090, 2026-11-15).
//!
//! # Threading
//!
//! As the scaler's ([`super::scaler`]): the reader runs on the capture
//! thread, the scaler and the encoder on the encode thread, all on the
//! device's immediate context with multithread protection on. The reader
//! holds the device's lock (`ID3D11Multithread::Enter`) across its draw
//! and copies, and across each `Map` and `Unmap`, but not while it copies
//! the mapped rows. It has its own shaders, sampler, constant buffers and
//! targets: nothing it changes is the scaler's, and it unbinds its views
//! after its draws as the scaler does.
//!
//! # What it holds
//!
//! The shaders, the sampler and two constant buffers, made with the first
//! submission; one pair of render targets of the preview size; at most
//! [`PREVIEW_READBACK_SLOTS`] staging pairs; shader resource views of at
//! most [`MAX_INPUT_VIEWS`] captured textures. A new preview size makes
//! the targets and staging pairs anew. Everything is released when the
//! reader is dropped.

use parties_encdec::{
    FrameError, GpuFrame, NativeHandle, Nv12Frame, Nv12Pool, PixelFormat, Surface, SurfaceKind,
};
use windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_CONSTANT_BUFFER, D3D11_BIND_RENDER_TARGET, D3D11_BUFFER_DESC,
    D3D11_COMPARISON_NEVER, D3D11_CPU_ACCESS_READ, D3D11_FILTER_MIN_MAG_MIP_LINEAR,
    D3D11_MAP_FLAG_DO_NOT_WAIT, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_SAMPLER_DESC,
    D3D11_TEXTURE_ADDRESS_CLAMP, D3D11_TEXTURE2D_DESC, D3D11_USAGE, D3D11_USAGE_DEFAULT,
    D3D11_USAGE_STAGING, D3D11_VIEWPORT, ID3D11BlendState, ID3D11Buffer, ID3D11DepthStencilState,
    ID3D11DepthStencilView, ID3D11Device, ID3D11DeviceContext, ID3D11DomainShader,
    ID3D11GeometryShader, ID3D11HullShader, ID3D11InputLayout, ID3D11Multithread,
    ID3D11PixelShader, ID3D11RasterizerState, ID3D11RenderTargetView, ID3D11SamplerState,
    ID3D11ShaderResourceView, ID3D11Texture2D, ID3D11VertexShader,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_R8_UNORM, DXGI_FORMAT_R8G8_UNORM, DXGI_SAMPLE_DESC,
};
use windows::core::{Interface, s};

use super::scaler::{BOX_FILTER, Constants, Locked, MAX_INPUT_VIEWS, bytes, compile_hlsl};
use crate::preview::{
    Collected, PREVIEW_READBACK_SLOTS, PreviewError, PreviewReader, PreviewReaderFactory,
};
use crate::source::SourceError;

/// `DXGI_ERROR_WAS_STILL_DRAWING`: a `Map` with
/// `D3D11_MAP_FLAG_DO_NOT_WAIT` of a resource the GPU still works on.
const WAS_STILL_DRAWING: u32 = 0x887A_000A;

/// The reader's pixel shaders, after [`BOX_FILTER`]: luma into an `R8`
/// target, chroma into an `R8G8` target of half the size. BT.709 with
/// limited range, as `crate::preview::bt709_limited`.
const CONVERT_SHADER: &str = r"
float luma_of(float3 rgb)
{
    return dot(rgb, float3(0.2126, 0.7152, 0.0722));
}

float ps_luma(Vertex input) : SV_Target
{
    float3 rgb = box_filter(input.uv).rgb;
    return (16.0 + 219.0 * luma_of(rgb)) / 255.0;
}

float2 ps_chroma(Vertex input) : SV_Target
{
    float3 rgb = box_filter(input.uv).rgb;
    float luma = luma_of(rgb);
    float2 chroma = float2((rgb.b - luma) / 1.8556, (rgb.r - luma) / 1.5748);
    return (128.0 + 224.0 * chroma) / 255.0;
}
";

/// A failed call as a [`PreviewError`], a lost device as such.
fn platform_error(operation: &'static str, error: &windows::core::Error) -> PreviewError {
    match super::platform_error(operation, error) {
        SourceError::DeviceLost => PreviewError::DeviceLost,
        SourceError::Platform { operation, code } => PreviewError::Platform { operation, code },
        _ => PreviewError::Platform {
            operation,
            code: i64::from(error.code().0),
        },
    }
}

/// A plane of the chroma size of `size`: half of each side.
const fn chroma_size(size: (u32, u32)) -> (u32, u32) {
    (size.0 / 2, size.1 / 2)
}

/// The bytes of a mapped plane of `rows` rows of `row_bytes` bytes,
/// `RowPitch` apart: up to the end of the last row.
///
/// # Safety
///
/// `mapped` is the result of a successful `Map` of such a plane that is
/// not unmapped while the slice is used, and nothing writes to the plane
/// meanwhile.
#[allow(unsafe_code)]
unsafe fn mapped_rows(mapped: &D3D11_MAPPED_SUBRESOURCE, rows: u32, row_bytes: u32) -> &[u8] {
    let pitch = mapped.RowPitch as usize;
    let len = pitch * (rows as usize).saturating_sub(1) + row_bytes as usize;
    // SAFETY: the caller's contract: a mapped plane of `rows` rows `pitch`
    // bytes apart, each at least `row_bytes` long, readable up to the end
    // of its last row and alive while the slice is.
    unsafe { core::slice::from_raw_parts(mapped.pData.cast::<u8>(), len) }
}

/// Row `row` of a plane of rows `pitch` bytes apart, `width` bytes long.
fn row_of(bytes: &[u8], pitch: usize, width: u32, row: u32) -> Option<&[u8]> {
    let start = (row as usize).checked_mul(pitch)?;
    bytes.get(start..start.checked_add(width as usize)?)
}

/// What a draw needs and is made once.
struct Pipeline {
    vertex: ID3D11VertexShader,
    luma: ID3D11PixelShader,
    chroma: ID3D11PixelShader,
    sampler: ID3D11SamplerState,
    /// The constants of the luma pass and of the chroma pass, with what
    /// each holds now.
    constants: [(ID3D11Buffer, Option<Constants>); 2],
}

/// A shader resource view, with the texture it is of: the reference keeps
/// the texture's address from being reused while the view is cached.
struct InputView {
    key: usize,
    _texture: ID3D11Texture2D,
    view: ID3D11ShaderResourceView,
}

/// The render targets of one preview size.
struct Targets {
    size: (u32, u32),
    luma: (ID3D11Texture2D, ID3D11RenderTargetView),
    chroma: (ID3D11Texture2D, ID3D11RenderTargetView),
}

/// A submission that waits to be collected.
#[derive(Clone, Copy, Debug)]
struct Pending {
    sequence: u64,
    timestamp: i64,
    tag: i64,
}

/// A staging pair of the ring.
struct Slot {
    size: (u32, u32),
    luma: ID3D11Texture2D,
    chroma: ID3D11Texture2D,
    pending: Option<Pending>,
}

/// The Direct3D 11 preview reader of one device. See the
/// [module documentation](self).
pub struct D3d11PreviewReader {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    multithread: ID3D11Multithread,
    pipeline: Option<Pipeline>,
    inputs: Vec<InputView>,
    targets: Option<Targets>,
    slots: Vec<Slot>,
    sequence: u64,
}

// SAFETY: the device is free-threaded; its immediate context is used only
// under the device's lock (`ID3D11Multithread::Enter`) with multithread
// protection on, and the reader is owned by one thread at a time
// (`PreviewReader: Send`, not `Sync`).
#[allow(unsafe_code)]
unsafe impl Send for D3d11PreviewReader {}

impl core::fmt::Debug for D3d11PreviewReader {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("D3d11PreviewReader")
            .field("ready", &self.pipeline.is_some())
            .field("inputs", &self.inputs.len())
            .field("slots", &self.slots.len())
            .field("size", &self.targets.as_ref().map(|targets| targets.size))
            .finish_non_exhaustive()
    }
}

/// Makes a 2D texture of one plane.
fn plane(
    device: &ID3D11Device,
    size: (u32, u32),
    format: DXGI_FORMAT,
    usage: D3D11_USAGE,
) -> Result<ID3D11Texture2D, PreviewError> {
    let staging = usage == D3D11_USAGE_STAGING;
    let desc = D3D11_TEXTURE2D_DESC {
        Width: size.0,
        Height: size.1,
        MipLevels: 1,
        ArraySize: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: usage,
        BindFlags: if staging {
            0
        } else {
            D3D11_BIND_RENDER_TARGET.0.cast_unsigned()
        },
        CPUAccessFlags: if staging {
            D3D11_CPU_ACCESS_READ.0.cast_unsigned()
        } else {
            0
        },
        MiscFlags: 0,
    };
    let mut texture = None;
    // SAFETY: a complete description of a one-plane texture; `texture` is
    // valid to write to; no initial data is passed.
    #[allow(unsafe_code)]
    unsafe { device.CreateTexture2D(&desc, None, Some(&mut texture)) }
        .map_err(|error| platform_error("CreateTexture2D", &error))?;
    texture.ok_or(PreviewError::Unavailable("no texture"))
}

/// A render target: a plane and its view.
fn target(
    device: &ID3D11Device,
    size: (u32, u32),
    format: DXGI_FORMAT,
) -> Result<(ID3D11Texture2D, ID3D11RenderTargetView), PreviewError> {
    let texture = plane(device, size, format, D3D11_USAGE_DEFAULT)?;
    let mut view = None;
    // SAFETY: a texture just made on this device with the render target
    // binding; no description: a view of the whole texture; `view` is valid
    // to write to.
    #[allow(unsafe_code)]
    unsafe { device.CreateRenderTargetView(&texture, None, Some(&mut view)) }
        .map_err(|error| platform_error("CreateRenderTargetView", &error))?;
    let view = view.ok_or(PreviewError::Unavailable("no render target view"))?;
    Ok((texture, view))
}

impl D3d11PreviewReader {
    /// The reader of `device`. Nothing is made on the GPU until the first
    /// submission.
    ///
    /// # Errors
    ///
    /// [`PreviewError::Platform`] when the device's interfaces cannot be
    /// had; [`PreviewError::DeviceLost`] when it is lost.
    pub fn new(device: ID3D11Device) -> Result<Self, PreviewError> {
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
            targets: None,
            slots: Vec::with_capacity(PREVIEW_READBACK_SLOTS),
            sequence: 0,
        })
    }

    /// A factory of readers of `device`, for the preview of a share.
    #[must_use]
    pub fn factory(device: ID3D11Device) -> PreviewReaderFactory {
        // The handle carries the device into the factory's closure, which
        // must be `Sync`.
        let device = NativeHandle::new(device);
        PreviewReaderFactory::new(move || {
            let device = device
                .downcast_ref::<ID3D11Device>()
                .cloned()
                .ok_or(PreviewError::Unavailable("not a Direct3D 11 device"))?;
            Ok(Box::new(Self::new(device)?) as Box<dyn PreviewReader>)
        })
    }

    /// The shaders, the sampler and the constant buffers.
    fn make_pipeline(device: &ID3D11Device) -> Result<Pipeline, PreviewError> {
        let source = format!("{BOX_FILTER}{CONVERT_SHADER}");
        let compile = |entry, target| {
            compile_hlsl(&source, s!("parties-preview"), entry, target).map_err(|error| match error
            {
                Some(error) => platform_error("D3DCompile", &error),
                None => PreviewError::Unavailable("the shader compiler gave nothing"),
            })
        };
        let vertex_code = compile(s!("vs_main"), s!("vs_4_0"))?;
        let luma_code = compile(s!("ps_luma"), s!("ps_4_0"))?;
        let chroma_code = compile(s!("ps_chroma"), s!("ps_4_0"))?;
        let (mut vertex, mut luma, mut chroma) = (None, None, None);
        // SAFETY: the bytes are compiled shaders of the matching stage;
        // the outputs are valid to write to; no class linkage.
        #[allow(unsafe_code)]
        unsafe {
            device
                .CreateVertexShader(bytes(&vertex_code), None, Some(&mut vertex))
                .map_err(|error| platform_error("CreateVertexShader", &error))?;
            device
                .CreatePixelShader(bytes(&luma_code), None, Some(&mut luma))
                .map_err(|error| platform_error("CreatePixelShader", &error))?;
            device
                .CreatePixelShader(bytes(&chroma_code), None, Some(&mut chroma))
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
        let missing = || PreviewError::Unavailable("a pipeline object was not made");
        let mut constants = Vec::with_capacity(2);
        for _ in 0..2 {
            let mut buffer = None;
            // SAFETY: a complete description of a 48-byte constant buffer
            // (a multiple of 16); no initial data; `buffer` is valid to
            // write to.
            #[allow(unsafe_code)]
            unsafe { device.CreateBuffer(&buffer_desc, None, Some(&mut buffer)) }
                .map_err(|error| platform_error("CreateBuffer", &error))?;
            constants.push((buffer.ok_or_else(missing)?, None));
        }
        let constants: [(ID3D11Buffer, Option<Constants>); 2] =
            constants.try_into().map_err(|_| missing())?;
        Ok(Pipeline {
            vertex: vertex.ok_or_else(missing)?,
            luma: luma.ok_or_else(missing)?,
            chroma: chroma.ok_or_else(missing)?,
            sampler: sampler.ok_or_else(missing)?,
            constants,
        })
    }

    /// The shader resource view of `texture`, from the cache or made.
    fn input_view(
        &mut self,
        texture: &ID3D11Texture2D,
    ) -> Result<ID3D11ShaderResourceView, PreviewError> {
        let key = texture.as_raw() as usize;
        if let Some(input) = self.inputs.iter().find(|input| input.key == key) {
            return Ok(input.view.clone());
        }
        let mut view = None;
        // SAFETY: a live texture of this device (checked by the caller)
        // with the shader resource binding (the capture ring's); no
        // description: a view of the whole texture in its own format;
        // `view` is valid to write to.
        #[allow(unsafe_code)]
        unsafe {
            self.device
                .CreateShaderResourceView(texture, None, Some(&mut view))
        }
        .map_err(|error| platform_error("CreateShaderResourceView", &error))?;
        let view = view.ok_or(PreviewError::Unavailable("no shader resource view"))?;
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

    /// The index of a staging pair of `size` that waits for nothing, made
    /// or remade when needed; `None` when every pair of the ring waits.
    fn free_slot(&mut self, size: (u32, u32)) -> Result<Option<usize>, PreviewError> {
        let index = match self.slots.iter().position(|slot| slot.pending.is_none()) {
            Some(index) => index,
            None if self.slots.len() < PREVIEW_READBACK_SLOTS => {
                let slot = self.make_slot(size)?;
                self.slots.push(slot);
                self.slots.len() - 1
            }
            None => return Ok(None),
        };
        if self.slots[index].size != size {
            self.slots[index] = self.make_slot(size)?;
        }
        Ok(Some(index))
    }

    fn make_slot(&self, size: (u32, u32)) -> Result<Slot, PreviewError> {
        Ok(Slot {
            size,
            luma: plane(
                &self.device,
                size,
                DXGI_FORMAT_R8_UNORM,
                D3D11_USAGE_STAGING,
            )?,
            chroma: plane(
                &self.device,
                chroma_size(size),
                DXGI_FORMAT_R8G8_UNORM,
                D3D11_USAGE_STAGING,
            )?,
            pending: None,
        })
    }

    /// The draws and the copies into slot `index`, under the device's lock.
    fn draw(
        &mut self,
        source: &ID3D11Texture2D,
        frame: &GpuFrame,
        size: (u32, u32),
        index: usize,
    ) -> Result<(), PreviewError> {
        let Surface::D3d11(texture) = &frame.surface else {
            return Err(PreviewError::UnsupportedSurface(frame.surface.kind()));
        };
        let layout = texture.layout;
        let multithread = self.multithread.clone();
        let _locked = Locked::new(&multithread);
        let input = self.input_view(source)?;
        if self.pipeline.is_none() {
            self.pipeline = Some(Self::make_pipeline(&self.device)?);
        }
        if self.targets.as_ref().map(|targets| targets.size) != Some(size) {
            self.targets = None;
            self.targets = Some(Targets {
                size,
                luma: target(&self.device, size, DXGI_FORMAT_R8_UNORM)?,
                chroma: target(&self.device, chroma_size(size), DXGI_FORMAT_R8G8_UNORM)?,
            });
        }
        let (Some(pipeline), Some(targets)) = (self.pipeline.as_mut(), self.targets.as_ref())
        else {
            return Err(PreviewError::Unavailable("no pipeline"));
        };
        let slot = &self.slots[index];
        let context = &self.context;
        let surface = (layout.surface_width, layout.surface_height);
        let crop = (layout.crop_x, layout.crop_y);
        let visible = (frame.width, frame.height);
        let passes = [
            (&pipeline.luma, &targets.luma.1, size),
            (&pipeline.chroma, &targets.chroma.1, chroma_size(size)),
        ];
        for ((shader, view, placed), (buffer, written)) in
            passes.into_iter().zip(pipeline.constants.iter_mut())
        {
            let constants = Constants::new(surface, crop, visible, placed);
            if *written != Some(constants) {
                // SAFETY: the buffer is a live constant buffer of
                // `size_of::<Constants>()` bytes, which `constants` is,
                // laid out as the shader declares it (`repr(C)`, 16-byte
                // rows); the device's lock is held.
                #[allow(unsafe_code)]
                unsafe {
                    context.UpdateSubresource(
                        &*buffer,
                        0,
                        None,
                        (&raw const constants).cast(),
                        0,
                        0,
                    );
                }
                *written = Some(constants);
            }
            let viewport = D3D11_VIEWPORT {
                TopLeftX: 0.0,
                TopLeftY: 0.0,
                Width: placed.0 as f32,
                Height: placed.1 as f32,
                MinDepth: 0.0,
                MaxDepth: 1.0,
            };
            // SAFETY: every object is a live object of this device; the
            // view arrays live across the calls; the source is bound for
            // reading and the target for writing, never one texture both
            // ways, and both are unbound after the draws. The device's lock
            // is held.
            #[allow(unsafe_code)]
            unsafe {
                context.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
                context.IASetInputLayout(None::<&ID3D11InputLayout>);
                context.VSSetShader(&pipeline.vertex, None);
                context.HSSetShader(None::<&ID3D11HullShader>, None);
                context.DSSetShader(None::<&ID3D11DomainShader>, None);
                context.GSSetShader(None::<&ID3D11GeometryShader>, None);
                context.PSSetShader(shader, None);
                context.PSSetShaderResources(0, Some(&[Some(input.clone())]));
                context.PSSetSamplers(0, Some(&[Some(pipeline.sampler.clone())]));
                context.PSSetConstantBuffers(0, Some(&[Some(buffer.clone())]));
                context.RSSetState(None::<&ID3D11RasterizerState>);
                context.RSSetViewports(Some(&[viewport]));
                context.OMSetBlendState(None::<&ID3D11BlendState>, None, u32::MAX);
                context.OMSetDepthStencilState(None::<&ID3D11DepthStencilState>, 0);
                context.OMSetRenderTargets(
                    Some(&[Some(view.clone())]),
                    None::<&ID3D11DepthStencilView>,
                );
                context.Draw(3, 0);
            }
        }
        // SAFETY: as above; each staging texture was made at the size and
        // format of its render target, which `CopyResource` requires. The
        // flush hands the work to the GPU, so that a later `Map` that does
        // not wait finds it done.
        #[allow(unsafe_code)]
        unsafe {
            context.OMSetRenderTargets(None, None::<&ID3D11DepthStencilView>);
            context.PSSetShaderResources(0, Some(&[None]));
            context.CopyResource(&slot.luma, &targets.luma.0);
            context.CopyResource(&slot.chroma, &targets.chroma.0);
            context.Flush();
        }
        Ok(())
    }

    /// Maps `texture` without waiting. `Ok(None)`: the GPU is not done.
    /// The device's lock must be held.
    fn map(
        &self,
        texture: &ID3D11Texture2D,
    ) -> Result<Option<D3D11_MAPPED_SUBRESOURCE>, PreviewError> {
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: a live staging texture of this device with CPU read
        // access; `mapped` is valid to write to; the device's lock is held.
        #[allow(unsafe_code)]
        let result = unsafe {
            self.context.Map(
                texture,
                0,
                D3D11_MAP_READ,
                D3D11_MAP_FLAG_DO_NOT_WAIT.0.cast_unsigned(),
                Some(&mut mapped),
            )
        };
        match result {
            Ok(()) if mapped.pData.is_null() => Err(PreviewError::Unavailable("a null mapping")),
            Ok(()) => Ok(Some(mapped)),
            Err(error) if error.code().0.cast_unsigned() == WAS_STILL_DRAWING => Ok(None),
            Err(error) => Err(platform_error("ID3D11DeviceContext::Map", &error)),
        }
    }

    /// Unmaps `texture`. The device's lock must be held.
    fn unmap(&self, texture: &ID3D11Texture2D) {
        // SAFETY: the texture was mapped by `map` and the slices into it
        // are gone.
        #[allow(unsafe_code)]
        unsafe {
            self.context.Unmap(texture, 0);
        }
    }

    /// Collects slot `index`, whose submission is the oldest.
    fn collect_slot(&mut self, index: usize, pool: &Nv12Pool) -> Result<Collected, PreviewError> {
        let (size, pending) = {
            let slot = &self.slots[index];
            let Some(pending) = slot.pending else {
                return Ok(Collected::Idle);
            };
            (slot.size, pending)
        };
        let (luma, chroma) = (
            self.slots[index].luma.clone(),
            self.slots[index].chroma.clone(),
        );
        let mapped = {
            let _locked = Locked::new(&self.multithread);
            match self.map(&luma)? {
                None => None,
                Some(luma_rows) => match self.map(&chroma) {
                    Ok(Some(chroma_rows)) => Some((luma_rows, chroma_rows)),
                    other => {
                        self.unmap(&luma);
                        other?;
                        None
                    }
                },
            }
        };
        let Some((luma_rows, chroma_rows)) = mapped else {
            return Ok(Collected::NotReady);
        };
        let (width, height) = size;
        // SAFETY: both textures were mapped just above and are unmapped
        // below, after the last use of these slices. An R8 plane `width`
        // wide and an R8G8 plane `width / 2` wide both have rows of
        // `width` bytes; the planes have `height` and `height / 2` rows.
        #[allow(unsafe_code)]
        let (luma_bytes, chroma_bytes) = unsafe {
            (
                mapped_rows(&luma_rows, height, width),
                mapped_rows(&chroma_rows, height / 2, width),
            )
        };
        let (luma_pitch, chroma_pitch) =
            (luma_rows.RowPitch as usize, chroma_rows.RowPitch as usize);
        let copied = Nv12Frame::copy_rows(
            pool,
            width,
            height,
            |row| row_of(luma_bytes, luma_pitch, width, row),
            |row| row_of(chroma_bytes, chroma_pitch, width, row),
        );
        {
            let _locked = Locked::new(&self.multithread);
            self.unmap(&luma);
            self.unmap(&chroma);
        }
        self.slots[index].pending = None;
        match copied {
            Ok(frame) => Ok(Collected::Picture {
                frame: GpuFrame::from_nv12(frame, pending.timestamp),
                tag: pending.tag,
            }),
            Err(FrameError::PoolExhausted) => Ok(Collected::Exhausted),
            Err(error) => Err(PreviewError::Frame(error)),
        }
    }

    /// `error`, or a lost device when the device was removed meanwhile.
    fn checked(&self, error: PreviewError) -> PreviewError {
        if error == PreviewError::DeviceLost {
            return error;
        }
        // SAFETY: a live device; the call only reads its state.
        #[allow(unsafe_code)]
        let removed = unsafe { self.device.GetDeviceRemovedReason() }.is_err();
        if removed {
            PreviewError::DeviceLost
        } else {
            error
        }
    }

    /// The bytes of one set of planes of `size`.
    fn planes_bytes(size: (u32, u32)) -> u64 {
        let (w, h) = (u64::from(size.0), u64::from(size.1));
        let (cw, ch) = (w / 2, h / 2);
        w * h + cw * ch * 2
    }
}

impl PreviewReader for D3d11PreviewReader {
    fn submit(
        &mut self,
        frame: &GpuFrame,
        size: (u32, u32),
        tag: i64,
    ) -> Result<bool, PreviewError> {
        let Surface::D3d11(texture) = &frame.surface else {
            return Err(PreviewError::UnsupportedSurface(frame.surface.kind()));
        };
        let layout = texture.layout;
        if layout.format != PixelFormat::Bgra8 {
            return Err(PreviewError::UnsupportedSurface(SurfaceKind::D3d11));
        }
        let Some(source) = texture.texture.downcast_ref::<ID3D11Texture2D>() else {
            return Err(PreviewError::UnsupportedSurface(SurfaceKind::D3d11));
        };
        // SAFETY: a live texture; the call returns its device with a
        // reference.
        #[allow(unsafe_code)]
        let owner = unsafe { source.GetDevice() }
            .map_err(|error| platform_error("ID3D11Texture2D::GetDevice", &error))?;
        if owner.as_raw() != self.device.as_raw() {
            return Err(PreviewError::UnsupportedSurface(SurfaceKind::D3d11));
        }
        let visible = (frame.width, frame.height);
        let inside = layout.crop_x.saturating_add(visible.0) <= layout.surface_width
            && layout.crop_y.saturating_add(visible.1) <= layout.surface_height;
        let even =
            size.0 >= 2 && size.1 >= 2 && size.0.is_multiple_of(2) && size.1.is_multiple_of(2);
        if !inside || !even || visible.0 == 0 || visible.1 == 0 {
            return Err(PreviewError::UnsupportedSurface(SurfaceKind::D3d11));
        }
        let index = match self.free_slot(size) {
            Ok(Some(index)) => index,
            Ok(None) => return Ok(false),
            Err(error) => return Err(self.checked(error)),
        };
        if let Err(error) = self.draw(source, frame, size, index) {
            return Err(self.checked(error));
        }
        self.sequence = self.sequence.wrapping_add(1);
        self.slots[index].pending = Some(Pending {
            sequence: self.sequence,
            timestamp: frame.timestamp,
            tag,
        });
        Ok(true)
    }

    fn collect(&mut self, pool: &Nv12Pool) -> Result<Collected, PreviewError> {
        let oldest = self
            .slots
            .iter()
            .enumerate()
            .filter_map(|(index, slot)| slot.pending.map(|pending| (pending.sequence, index)))
            .min()
            .map(|(_, index)| index);
        let Some(index) = oldest else {
            return Ok(Collected::Idle);
        };
        self.collect_slot(index, pool)
            .map_err(|error| self.checked(error))
    }

    fn memory_bytes(&self) -> u64 {
        let targets = self
            .targets
            .as_ref()
            .map_or(0, |targets| Self::planes_bytes(targets.size));
        let slots: u64 = self
            .slots
            .iter()
            .map(|slot| Self::planes_bytes(slot.size))
            .sum();
        targets + slots
    }
}
