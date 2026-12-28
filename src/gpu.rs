use std::cell::RefCell;
use std::mem::{ManuallyDrop, transmute_copy};
use std::rc::Rc;
use windows::Win32::Foundation::{CloseHandle, GENERIC_ALL, HANDLE, HMODULE};
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::System::Threading::{CreateEventW, GetCurrentProcess, WaitForSingleObject};
use windows::core::{IUnknown, Interface, Result};

#[repr(C, align(16))]
#[derive(Clone, Copy, Default)]
pub struct Params {
    pub src_size: [u32; 2],
    pub dst_size: [u32; 2],
    pub view_off: [i32; 2],
    pub view_size: [u32; 2],
    pub cursor_pos: [f32; 2],
    pub cursor_size: [f32; 2],
    pub sharpness: f32,
    pub t: f32,
    pub level: u32,
    pub mode: u32,
    pub meter_pos: [f32; 2],
    pub meter_size: [f32; 2],
}

pub type Shader = ID3D12PipelineState;
pub type Weights = ID3D12Resource;

/// A texture and the state each of its mips was left in.
pub struct Image {
    raw: ID3D12Resource,
    states: RefCell<Vec<D3D12_RESOURCE_STATES>>,
}

/// One mip of an image, as a shader input or output.
#[derive(Clone)]
pub struct Handle {
    image: Rc<Image>,
    format: DXGI_FORMAT,
    mip: u32,
    /// Slice count of a texture array.
    slices: Option<u32>,
}

pub struct Tex {
    pub raw: Rc<Image>,
    pub srv: Vec<Handle>,
    pub uav: Vec<Handle>,
    pub width: u32,
    pub height: u32,
}

impl Tex {
    pub fn size(&self) -> [u32; 2] {
        [self.width, self.height]
    }
}

/// Command lists in flight, and how many dispatches each may hold.
const LISTS: usize = 8;
const DISPATCHES: usize = 256;
/// t0-t2 and u0-u2.
const VIEWS: usize = 6;
const PARAMS_STRIDE: usize = 256;

struct List {
    allocator: ID3D12CommandAllocator,
    params: ID3D12Resource,
    mapped: *mut u8,
    /// Everything the GPU may still be using.
    held: Vec<IUnknown>,
    value: u64,
}

struct Recorder {
    commands: ID3D12GraphicsCommandList,
    lists: Vec<List>,
    current: usize,
    count: usize,
    dirty: bool,
    /// Fence value the list being recorded will signal.
    next: u64,
    weights: Option<Weights>,
}

/// All processing runs on a D3D12 compute queue, which works beside the game instead of behind it.
/// The D3D11 device only serves the capture API.
pub struct Gpu {
    pub device: ID3D11Device,
    pub ctx: ID3D11DeviceContext,
    pub factory: IDXGIFactory6,
    pub name: String,
    base: ID3D12Device,
    queue: ID3D12CommandQueue,
    fence: ID3D12Fence,
    event: HANDLE,
    root: ID3D12RootSignature,
    heap: ID3D12DescriptorHeap,
    recorder: RefCell<Recorder>,
}

macro_rules! shader {
    ($gpu:expr, $name:literal) => {
        $gpu.compute_shader(include_bytes!(concat!(env!("OUT_DIR"), "/", $name, ".cso")))
    };
}
pub(crate) use shader;

pub fn list_adapters() -> Result<Vec<(IDXGIAdapter1, String)>> {
    let factory: IDXGIFactory6 = unsafe { CreateDXGIFactory1()? };
    let mut found = Vec::new();
    for i in 0.. {
        let Ok(adapter) = (unsafe { factory.EnumAdapterByGpuPreference::<IDXGIAdapter1>(i, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE) }) else { break };
        let desc = unsafe { adapter.GetDesc1()? };
        let len = desc.Description.iter().position(|&c| c == 0).unwrap_or(desc.Description.len());
        found.push((adapter, String::from_utf16_lossy(&desc.Description[..len])));
    }
    Ok(found)
}

/// A game that fills the GPU would otherwise leave the capture copy waiting behind its queue.
const GPU_PRIORITY_HIGH: i32 = 4;

#[link(name = "gdi32")]
unsafe extern "system" {
    fn D3DKMTSetProcessSchedulingPriorityClass(process: HANDLE, class: i32) -> i32;
}

fn d3d11_device(adapter: &IDXGIAdapter1) -> Result<(ID3D11Device, ID3D11DeviceContext)> {
    let (mut device, mut ctx) = (None, None);
    unsafe {
        D3D11CreateDevice(
            adapter,
            D3D_DRIVER_TYPE_UNKNOWN,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            Some(&[D3D_FEATURE_LEVEL_11_0]),
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut ctx),
        )?;
        let (device, ctx): (ID3D11Device, ID3D11DeviceContext) = (device.unwrap(), ctx.unwrap());
        // Capture callbacks touch the device from another thread.
        let _ = device.cast::<ID3D11Multithread>()?.SetMultithreadProtected(true);
        // Best effort: needs elevation on some systems.
        let _ = device.cast::<IDXGIDevice>()?.SetGPUThreadPriority(7);
        let _ = D3DKMTSetProcessSchedulingPriorityClass(GetCurrentProcess(), GPU_PRIORITY_HIGH);
        Ok((device, ctx))
    }
}

fn root_signature(base: &ID3D12Device) -> Result<ID3D12RootSignature> {
    let range = |kind, offset| D3D12_DESCRIPTOR_RANGE { RangeType: kind, NumDescriptors: 3, OffsetInDescriptorsFromTableStart: offset, ..Default::default() };
    let ranges = [range(D3D12_DESCRIPTOR_RANGE_TYPE_SRV, 0), range(D3D12_DESCRIPTOR_RANGE_TYPE_UAV, 3)];
    let constants = |register| D3D12_ROOT_PARAMETER {
        ParameterType: D3D12_ROOT_PARAMETER_TYPE_CBV,
        Anonymous: D3D12_ROOT_PARAMETER_0 { Descriptor: D3D12_ROOT_DESCRIPTOR { ShaderRegister: register, RegisterSpace: 0 } },
        ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
    };
    let table = D3D12_ROOT_PARAMETER {
        ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
        Anonymous: D3D12_ROOT_PARAMETER_0 { DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE { NumDescriptorRanges: 2, pDescriptorRanges: ranges.as_ptr() } },
        ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
    };
    let parameters = [constants(0), constants(1), table];
    let sampler = D3D12_STATIC_SAMPLER_DESC {
        Filter: D3D12_FILTER_MIN_MAG_MIP_LINEAR,
        AddressU: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        AddressV: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        AddressW: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        MaxLOD: f32::MAX,
        ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
        ..Default::default()
    };
    let desc = D3D12_ROOT_SIGNATURE_DESC { NumParameters: 3, pParameters: parameters.as_ptr(), NumStaticSamplers: 1, pStaticSamplers: &sampler, ..Default::default() };
    unsafe {
        let mut blob = None;
        D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1, &mut blob, None)?;
        let blob = blob.unwrap();
        base.CreateRootSignature(0, std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize()))
    }
}

fn buffer(base: &ID3D12Device, len: usize, kind: D3D12_HEAP_TYPE) -> Result<ID3D12Resource> {
    let state = match kind {
        D3D12_HEAP_TYPE_UPLOAD => D3D12_RESOURCE_STATE_GENERIC_READ,
        D3D12_HEAP_TYPE_READBACK => D3D12_RESOURCE_STATE_COPY_DEST,
        _ => D3D12_RESOURCE_STATE_COMMON,
    };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: len as u64,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        ..Default::default()
    };
    let mut out = None;
    unsafe { base.CreateCommittedResource(&D3D12_HEAP_PROPERTIES { Type: kind, ..Default::default() }, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut out)? };
    Ok(out.unwrap())
}

fn map(buffer: &ID3D12Resource) -> Result<*mut u8> {
    let mut data = std::ptr::null_mut();
    unsafe { buffer.Map(0, None, Some(&mut data))? };
    Ok(data.cast())
}

// The descriptor structs own a reference that nothing releases, so lend the pointer without counting it.
fn lend(raw: &ID3D12Resource) -> ManuallyDrop<Option<ID3D12Resource>> {
    unsafe { transmute_copy(raw) }
}

impl Recorder {
    fn hold(&mut self, item: &impl Interface) {
        self.lists[self.current].held.push(item.cast().unwrap());
    }

    fn transition(&mut self, handle: &Image, mip: u32, state: D3D12_RESOURCE_STATES) {
        let mut states = handle.states.borrow_mut();
        let before = std::mem::replace(&mut states[mip as usize], state);
        let barrier = if before != state {
            let subresource = if states.len() == 1 { D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES } else { mip };
            D3D12_RESOURCE_BARRIER {
                Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
                Anonymous: D3D12_RESOURCE_BARRIER_0 {
                    Transition: ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER { pResource: lend(&handle.raw), Subresource: subresource, StateBefore: before, StateAfter: state }),
                },
                ..Default::default()
            }
        } else if state == D3D12_RESOURCE_STATE_UNORDERED_ACCESS {
            D3D12_RESOURCE_BARRIER {
                Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
                Anonymous: D3D12_RESOURCE_BARRIER_0 { UAV: ManuallyDrop::new(D3D12_RESOURCE_UAV_BARRIER { pResource: lend(&handle.raw) }) },
                ..Default::default()
            }
        } else {
            return;
        };
        unsafe { self.commands.ResourceBarrier(&[barrier]) };
        self.dirty = true;
    }
}

impl Gpu {
    pub fn new(index: usize) -> Result<Self> {
        let mut adapters = list_adapters()?;
        if index >= adapters.len() {
            return Err(windows::core::Error::new(DXGI_ERROR_NOT_FOUND, "GPU index out of range, see `dlss6 gpus`"));
        }
        let (adapter, name) = adapters.swap_remove(index);
        let (device, ctx) = d3d11_device(&adapter)?;
        #[cfg(test)]
        unsafe {
            let mut debug: Option<ID3D12Debug> = None;
            if D3D12GetDebugInterface(&mut debug).is_ok() {
                debug.unwrap().EnableDebugLayer();
            }
        }
        unsafe {
            let mut base: Option<ID3D12Device> = None;
            D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_11_0, &mut base)?;
            let base = base.unwrap();
            let queue = base.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                Type: D3D12_COMMAND_LIST_TYPE_COMPUTE,
                Priority: D3D12_COMMAND_QUEUE_PRIORITY_HIGH.0,
                ..Default::default()
            })?;
            let heap = base.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                NumDescriptors: (LISTS * DISPATCHES * VIEWS) as u32,
                Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                ..Default::default()
            })?;
            let mut lists = Vec::new();
            for _ in 0..LISTS {
                let params = buffer(&base, DISPATCHES * PARAMS_STRIDE, D3D12_HEAP_TYPE_UPLOAD)?;
                lists.push(List { allocator: base.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_COMPUTE)?, mapped: map(&params)?, params, held: Vec::new(), value: 0 });
            }
            let commands: ID3D12GraphicsCommandList = base.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_COMPUTE, &lists[0].allocator, None)?;
            let root = root_signature(&base)?;
            let gpu = Self {
                device,
                ctx,
                factory: CreateDXGIFactory1()?,
                name,
                fence: base.CreateFence(0, D3D12_FENCE_FLAG_NONE)?,
                event: CreateEventW(None, false, false, None)?,
                recorder: RefCell::new(Recorder { commands, lists, current: 0, count: 0, dirty: false, next: 1, weights: None }),
                base,
                queue,
                root,
                heap,
            };
            gpu.prepare(&gpu.recorder.borrow().commands);
            Ok(gpu)
        }
    }

    fn prepare(&self, commands: &ID3D12GraphicsCommandList) {
        unsafe {
            commands.SetDescriptorHeaps(&[Some(self.heap.clone())]);
            commands.SetComputeRootSignature(&self.root);
        }
    }

    /// Problems the D3D12 debug layer found, or None where Windows does not have it installed.
    #[cfg(test)]
    pub fn complaints(&self) -> Option<Vec<String>> {
        let info: ID3D12InfoQueue = self.base.cast().ok()?;
        let mut out = Vec::new();
        unsafe {
            for i in 0..info.GetNumStoredMessages() {
                let mut len = 0;
                let _ = info.GetMessage(i, None, &mut len);
                let mut data = vec![0u64; len.div_ceil(8)];
                let message = data.as_mut_ptr().cast::<D3D12_MESSAGE>();
                info.GetMessage(i, Some(message), &mut len).ok()?;
                if (*message).Severity.0 <= D3D12_MESSAGE_SEVERITY_WARNING.0 {
                    out.push(std::ffi::CStr::from_ptr((*message).pDescription.cast()).to_string_lossy().into_owned());
                }
            }
        }
        Some(out)
    }

    /// True once the device stopped working.
    pub fn lost(&self) -> bool {
        unsafe { self.device.GetDeviceRemovedReason().is_err() || self.base.GetDeviceRemovedReason().is_err() }
    }

    /// Sends what was recorded so far and returns the fence value that marks its end.
    pub fn flush(&self) -> Result<u64> {
        let mut rec = self.recorder.borrow_mut();
        if !rec.dirty {
            return Ok(rec.next - 1);
        }
        let value = rec.next;
        unsafe {
            rec.commands.Close()?;
            self.queue.ExecuteCommandLists(&[Some(rec.commands.cast()?)]);
            self.queue.Signal(&self.fence, value)?;
        }
        let current = rec.current;
        rec.lists[current].value = value;
        (rec.next, rec.current, rec.count, rec.dirty) = (value + 1, (current + 1) % LISTS, 0, false);
        let rec = &mut *rec;
        let list = &mut rec.lists[rec.current];
        self.wait_for(list.value)?;
        list.held.clear();
        unsafe {
            list.allocator.Reset()?;
            rec.commands.Reset(&list.allocator, None)?;
        }
        self.prepare(&rec.commands);
        Ok(value)
    }

    pub fn is_done(&self, value: u64) -> bool {
        unsafe { self.fence.GetCompletedValue() >= value }
    }

    pub fn wait_for(&self, value: u64) -> Result<()> {
        if !self.is_done(value) {
            unsafe {
                self.fence.SetEventOnCompletion(value, self.event)?;
                if WaitForSingleObject(self.event, 5000).0 != 0 {
                    return Err(DXGI_ERROR_DEVICE_HUNG.into());
                }
            }
        }
        Ok(())
    }

    pub fn compute_shader(&self, bytecode: &[u8]) -> Result<Shader> {
        let desc = D3D12_COMPUTE_PIPELINE_STATE_DESC {
            pRootSignature: unsafe { transmute_copy(&self.root) },
            CS: D3D12_SHADER_BYTECODE { pShaderBytecode: bytecode.as_ptr().cast(), BytecodeLength: bytecode.len() },
            ..Default::default()
        };
        unsafe { self.base.CreateComputePipelineState(&desc) }
    }

    fn image(&self, size: [u32; 2], format: DXGI_FORMAT, mips: u32, slices: u32, writable: bool) -> Result<Rc<Image>> {
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: size[0] as u64,
            Height: size[1],
            DepthOrArraySize: slices as u16,
            MipLevels: mips as u16,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Flags: if writable { D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS } else { D3D12_RESOURCE_FLAG_NONE },
            ..Default::default()
        };
        let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
        let mut raw = None;
        unsafe { self.base.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COMMON, None, &mut raw)? };
        Ok(Rc::new(Image { raw: raw.unwrap(), states: RefCell::new(vec![D3D12_RESOURCE_STATE_COMMON; mips as usize]) }))
    }

    pub fn texture(&self, width: u32, height: u32, format: DXGI_FORMAT, mips: u32, writable: bool) -> Result<Tex> {
        let raw = self.image([width, height], format, mips, 1, writable)?;
        let srv: Vec<Handle> = (0..mips).map(|mip| Handle { image: raw.clone(), format, mip, slices: None }).collect();
        Ok(Tex { uav: if writable { srv.clone() } else { Vec::new() }, srv, raw, width, height })
    }

    /// Half-float texture array, one slice per four network channels.
    pub fn features(&self, width: u32, height: u32, slices: u32) -> Result<Handle> {
        let format = DXGI_FORMAT_R16G16B16A16_FLOAT;
        Ok(Handle { image: self.image([width, height], format, 1, slices, true)?, format, mip: 0, slices: Some(slices) })
    }

    /// Texture that D3D11 writes and D3D12 reads.
    pub fn shared_texture(&self, size: [u32; 2], format: DXGI_FORMAT) -> Result<(ID3D11Texture2D, Rc<Image>)> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: size[0],
            Height: size[1],
            MipLevels: 1,
            ArraySize: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_RENDER_TARGET.0) as u32,
            MiscFlags: (D3D11_RESOURCE_MISC_SHARED.0 | D3D11_RESOURCE_MISC_SHARED_NTHANDLE.0) as u32,
            ..Default::default()
        };
        unsafe {
            let mut old = None;
            self.device.CreateTexture2D(&desc, None, Some(&mut old))?;
            let old: ID3D11Texture2D = old.unwrap();
            let handle = old.cast::<IDXGIResource1>()?.CreateSharedHandle(None, GENERIC_ALL.0, None)?;
            let mut raw: Option<ID3D12Resource> = None;
            let opened = self.base.OpenSharedHandle(handle, &mut raw);
            let _ = CloseHandle(handle);
            opened?;
            Ok((old, Rc::new(Image { raw: raw.unwrap(), states: RefCell::new(vec![D3D12_RESOURCE_STATE_COMMON]) })))
        }
    }

    /// Leaves an image in the state other queues and devices expect.
    pub fn release(&self, image: &Image) {
        self.recorder.borrow_mut().transition(image, 0, D3D12_RESOURCE_STATE_COMMON);
    }

    /// Copies a whole single-mip image.
    pub fn copy(&self, from: &Image, to: &Image) {
        let mut rec = self.recorder.borrow_mut();
        rec.transition(from, 0, D3D12_RESOURCE_STATE_COPY_SOURCE);
        rec.transition(to, 0, D3D12_RESOURCE_STATE_COPY_DEST);
        unsafe { rec.commands.CopyResource(&to.raw, &from.raw) };
        rec.hold(&from.raw);
        rec.hold(&to.raw);
    }

    /// Read-only constant buffer; `data` length must be a multiple of 16.
    pub fn constants(&self, data: &[u8]) -> Result<Weights> {
        let len = data.len().next_multiple_of(256);
        let (staging, out) = (buffer(&self.base, len, D3D12_HEAP_TYPE_UPLOAD)?, buffer(&self.base, len, D3D12_HEAP_TYPE_DEFAULT)?);
        {
            let mut rec = self.recorder.borrow_mut();
            unsafe {
                map(&staging)?.copy_from_nonoverlapping(data.as_ptr(), data.len());
                rec.commands.CopyBufferRegion(&out, 0, &staging, 0, len as u64);
            }
            rec.hold(&staging);
            rec.hold(&out);
            rec.dirty = true;
        }
        // Buffers fall back to the common state between lists, so no barrier is needed later.
        self.flush()?;
        Ok(out)
    }

    pub fn bind_weights(&self, buffer: &Weights) {
        self.recorder.borrow_mut().weights = Some(buffer.clone());
    }

    fn footprint(width: u32, height: u32, format: DXGI_FORMAT) -> D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
        D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
            Offset: 0,
            Footprint: D3D12_SUBRESOURCE_FOOTPRINT { Format: format, Width: width, Height: height, Depth: 1, RowPitch: (width * 4).next_multiple_of(D3D12_TEXTURE_DATA_PITCH_ALIGNMENT) },
        }
    }

    pub fn upload(&self, tex: &Tex, pixels: &[u8]) -> Result<()> {
        assert_eq!(pixels.len(), (tex.width * tex.height * 4) as usize);
        let layout = Self::footprint(tex.width, tex.height, tex.srv[0].format);
        let pitch = layout.Footprint.RowPitch as usize;
        let staging = buffer(&self.base, pitch * tex.height as usize, D3D12_HEAP_TYPE_UPLOAD)?;
        let data = map(&staging)?;
        for (y, row) in pixels.chunks_exact(tex.width as usize * 4).enumerate() {
            unsafe { data.add(y * pitch).copy_from_nonoverlapping(row.as_ptr(), row.len()) };
        }
        let mut rec = self.recorder.borrow_mut();
        rec.transition(&tex.raw, 0, D3D12_RESOURCE_STATE_COPY_DEST);
        unsafe { rec.commands.CopyTextureRegion(&texture_end(&tex.raw), 0, 0, 0, &buffer_end(&staging, layout), None) };
        rec.hold(&staging);
        rec.hold(&tex.raw.raw);
        Ok(())
    }

    /// Reads back a 4-byte-per-pixel texture, tightly packed.
    pub fn read(&self, image: &Rc<Image>) -> Result<Vec<u8>> {
        let desc = unsafe { image.raw.GetDesc() };
        let layout = Self::footprint(desc.Width as u32, desc.Height, desc.Format);
        let pitch = layout.Footprint.RowPitch as usize;
        let staging = buffer(&self.base, pitch * desc.Height as usize, D3D12_HEAP_TYPE_READBACK)?;
        {
            let mut rec = self.recorder.borrow_mut();
            rec.transition(image, 0, D3D12_RESOURCE_STATE_COPY_SOURCE);
            unsafe { rec.commands.CopyTextureRegion(&buffer_end(&staging, layout), 0, 0, 0, &texture_end(image), None) };
            rec.hold(&staging);
            rec.hold(&image.raw);
            rec.dirty = true;
        }
        self.wait_for(self.flush()?)?;
        let data = map(&staging)?;
        let row = desc.Width as usize * 4;
        let mut out = Vec::with_capacity(row * desc.Height as usize);
        for y in 0..desc.Height as usize {
            out.extend_from_slice(unsafe { std::slice::from_raw_parts(data.add(y * pitch), row) });
        }
        Ok(out)
    }

    pub fn dispatch(&self, shader: &Shader, params: &Params, srvs: [Option<&Handle>; 3], uav_slot: u32, uav: &Handle, size: [u32; 2]) -> Result<()> {
        self.dispatch_groups(shader, params, srvs, uav_slot, uav, [size[0].div_ceil(8), size[1].div_ceil(8)])
    }

    pub fn dispatch_groups(&self, shader: &Shader, params: &Params, srvs: [Option<&Handle>; 3], uav_slot: u32, uav: &Handle, groups: [u32; 2]) -> Result<()> {
        if self.recorder.borrow().count == DISPATCHES {
            self.flush()?;
        }
        let mut rec = self.recorder.borrow_mut();
        let slot = rec.count;
        rec.count += 1;
        rec.dirty = true;
        for handle in srvs.into_iter().flatten() {
            rec.transition(&handle.image, handle.mip, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE);
            rec.hold(&handle.image.raw);
        }
        rec.transition(&uav.image, uav.mip, D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
        rec.hold(&uav.image.raw);
        rec.hold(shader);
        unsafe {
            let step = self.base.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV) as usize;
            let first = (rec.current * DISPATCHES + slot) * VIEWS * step;
            let table = self.heap.GetCPUDescriptorHandleForHeapStart().ptr + first;
            for (i, srv) in srvs.into_iter().enumerate() {
                self.write_srv(srv, D3D12_CPU_DESCRIPTOR_HANDLE { ptr: table + i * step });
            }
            for i in 0..3 {
                self.write_uav((i == uav_slot as usize).then_some(uav), D3D12_CPU_DESCRIPTOR_HANDLE { ptr: table + (3 + i) * step });
            }
            let list = &rec.lists[rec.current];
            list.mapped.add(slot * PARAMS_STRIDE).cast::<Params>().write(*params);
            rec.commands.SetPipelineState(shader);
            rec.commands.SetComputeRootConstantBufferView(0, list.params.GetGPUVirtualAddress() + (slot * PARAMS_STRIDE) as u64);
            if let Some(weights) = &rec.weights {
                rec.commands.SetComputeRootConstantBufferView(1, weights.GetGPUVirtualAddress());
            }
            rec.commands.SetComputeRootDescriptorTable(2, D3D12_GPU_DESCRIPTOR_HANDLE { ptr: self.heap.GetGPUDescriptorHandleForHeapStart().ptr + first as u64 });
            rec.commands.Dispatch(groups[0], groups[1], 1);
        }
        if let Some(weights) = rec.weights.clone() {
            rec.hold(&weights);
        }
        Ok(())
    }

    unsafe fn write_srv(&self, handle: Option<&Handle>, at: D3D12_CPU_DESCRIPTOR_HANDLE) {
        let mut desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
            Format: handle.map_or(DXGI_FORMAT_R8G8B8A8_UNORM, |h| h.format),
            ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
            Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
            Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 { Texture2D: D3D12_TEX2D_SRV { MostDetailedMip: handle.map_or(0, |h| h.mip), MipLevels: 1, ..Default::default() } },
        };
        if let Some(slices) = handle.and_then(|h| h.slices) {
            desc.ViewDimension = D3D12_SRV_DIMENSION_TEXTURE2DARRAY;
            desc.Anonymous.Texture2DArray = D3D12_TEX2D_ARRAY_SRV { MipLevels: 1, ArraySize: slices, ..Default::default() };
        }
        unsafe { self.base.CreateShaderResourceView(handle.map(|h| &h.image.raw), Some(&desc), at) };
    }

    unsafe fn write_uav(&self, handle: Option<&Handle>, at: D3D12_CPU_DESCRIPTOR_HANDLE) {
        let mut desc = D3D12_UNORDERED_ACCESS_VIEW_DESC {
            Format: handle.map_or(DXGI_FORMAT_R8G8B8A8_UNORM, |h| h.format),
            ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2D,
            Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 { Texture2D: D3D12_TEX2D_UAV { MipSlice: handle.map_or(0, |h| h.mip), PlaneSlice: 0 } },
        };
        if let Some(slices) = handle.and_then(|h| h.slices) {
            desc.ViewDimension = D3D12_UAV_DIMENSION_TEXTURE2DARRAY;
            desc.Anonymous.Texture2DArray = D3D12_TEX2D_ARRAY_UAV { ArraySize: slices, ..Default::default() };
        }
        unsafe { self.base.CreateUnorderedAccessView(handle.map(|h| &h.image.raw), None, Some(&desc), at) };
    }
}

impl Drop for Gpu {
    fn drop(&mut self) {
        if let Ok(value) = self.flush() {
            let _ = self.wait_for(value);
        }
        unsafe { let _ = CloseHandle(self.event); }
    }
}

/// The graphics queue swap chains insist on. It only copies finished frames to the screen.
pub struct Screen {
    pub queue: ID3D12CommandQueue,
    fence: ID3D12Fence,
    event: HANDLE,
    count: u64,
    /// Prerecorded copy and last flip of each buffer.
    copies: Vec<(ID3D12GraphicsCommandList, ID3D12CommandAllocator, u64)>,
}

impl Screen {
    pub fn new(gpu: &Gpu) -> Result<Self> {
        let desc = D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, Priority: D3D12_COMMAND_QUEUE_PRIORITY_HIGH.0, ..Default::default() };
        unsafe { Ok(Self { queue: gpu.base.CreateCommandQueue(&desc)?, fence: gpu.base.CreateFence(0, D3D12_FENCE_FLAG_NONE)?, event: CreateEventW(None, false, false, None)?, count: 0, copies: Vec::new() }) }
    }

    pub fn add(&mut self, gpu: &Gpu, canvas: &Image, buffer: ID3D12Resource) -> Result<()> {
        let barrier = |raw: &ID3D12Resource, before, after| D3D12_RESOURCE_BARRIER {
            Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
            Anonymous: D3D12_RESOURCE_BARRIER_0 {
                Transition: ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER { pResource: lend(raw), Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES, StateBefore: before, StateAfter: after }),
            },
            ..Default::default()
        };
        unsafe {
            let allocator: ID3D12CommandAllocator = gpu.base.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)?;
            let list: ID3D12GraphicsCommandList = gpu.base.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None)?;
            list.ResourceBarrier(&[barrier(&canvas.raw, D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_COPY_SOURCE), barrier(&buffer, D3D12_RESOURCE_STATE_PRESENT, D3D12_RESOURCE_STATE_COPY_DEST)]);
            list.CopyResource(&buffer, &canvas.raw);
            list.ResourceBarrier(&[barrier(&canvas.raw, D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_COMMON), barrier(&buffer, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_PRESENT)]);
            list.Close()?;
            self.copies.push((list, allocator, 0));
        }
        Ok(())
    }

    pub fn copy(&self, gpu: &Gpu, index: usize, canvas: &Image) -> Result<()> {
        gpu.release(canvas);
        let drawn = gpu.flush()?;
        unsafe {
            self.queue.Wait(&gpu.fence, drawn)?;
            self.queue.ExecuteCommandLists(&[Some(self.copies[index].0.cast()?)]);
        }
        Ok(())
    }

    /// Call after the flip of buffer `index`.
    pub fn mark(&mut self, index: usize) -> Result<()> {
        self.count += 1;
        self.copies[index].2 = self.count;
        unsafe { self.queue.Signal(&self.fence, self.count) }
    }

    pub fn wait(&self, index: usize) {
        self.wait_until(self.copies[index].2);
    }

    pub fn wait_all(&self) {
        self.wait_until(self.count);
    }

    fn wait_until(&self, value: u64) {
        unsafe {
            // Bounded, so a lost device cannot hang the program.
            if self.fence.GetCompletedValue() < value && self.fence.SetEventOnCompletion(value, self.event).is_ok() {
                WaitForSingleObject(self.event, 2000);
            }
        }
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        self.wait_all();
        unsafe { let _ = CloseHandle(self.event); }
    }
}

fn texture_end(image: &Image) -> D3D12_TEXTURE_COPY_LOCATION {
    D3D12_TEXTURE_COPY_LOCATION { pResource: lend(&image.raw), Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX, Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 } }
}

fn buffer_end(raw: &ID3D12Resource, layout: D3D12_PLACED_SUBRESOURCE_FOOTPRINT) -> D3D12_TEXTURE_COPY_LOCATION {
    D3D12_TEXTURE_COPY_LOCATION { pResource: lend(raw), Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT, Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: layout } }
}

/// Timestamp pair, polled without stalling so it can run in the live loop.
pub struct GpuTimer {
    heap: ID3D12QueryHeap,
    result: ID3D12Resource,
    mapped: *const u64,
    frequency: f64,
    pending: Option<u64>,
}

impl GpuTimer {
    pub fn new(gpu: &Gpu) -> Result<Self> {
        let mut heap = None;
        unsafe { gpu.base.CreateQueryHeap(&D3D12_QUERY_HEAP_DESC { Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP, Count: 2, NodeMask: 0 }, &mut heap)? };
        let result = buffer(&gpu.base, 16, D3D12_HEAP_TYPE_READBACK)?;
        Ok(Self { heap: heap.unwrap(), mapped: map(&result)?.cast(), result, frequency: unsafe { gpu.queue.GetTimestampFrequency()? } as f64, pending: None })
    }

    /// Returns false when the previous measurement is still in flight.
    pub fn begin(&mut self, gpu: &Gpu) -> bool {
        if self.pending.is_some() {
            return false;
        }
        unsafe { gpu.recorder.borrow().commands.EndQuery(&self.heap, D3D12_QUERY_TYPE_TIMESTAMP, 0) };
        true
    }

    pub fn end(&mut self, gpu: &Gpu) {
        let mut rec = gpu.recorder.borrow_mut();
        unsafe {
            rec.commands.EndQuery(&self.heap, D3D12_QUERY_TYPE_TIMESTAMP, 1);
            rec.commands.ResolveQueryData(&self.heap, D3D12_QUERY_TYPE_TIMESTAMP, 0, 2, &self.result, 0);
        }
        rec.hold(&self.heap);
        rec.hold(&self.result);
        rec.dirty = true;
        self.pending = Some(rec.next);
    }

    pub fn poll(&mut self, gpu: &Gpu) -> Option<f64> {
        self.pending.filter(|&value| gpu.is_done(value))?;
        self.pending = None;
        let [start, end] = unsafe { [self.mapped.read_volatile(), self.mapped.add(1).read_volatile()] };
        Some(end.saturating_sub(start) as f64 * 1000.0 / self.frequency)
    }

    pub fn wait(&mut self, gpu: &Gpu) -> f64 {
        let done = gpu.flush().and_then(|value| gpu.wait_for(value));
        done.ok().and_then(|_| self.poll(gpu)).unwrap_or(f64::NAN)
    }
}
