use std::{
    ffi::CStr,
    io::Cursor,
    mem::size_of,
    sync::{
        Arc, Weak,
        atomic::{AtomicU64, Ordering},
    },
};

use ash::{Entry, Instance, vk};

use crate::storage::Rect;

const MAX_DISPATCHES: u32 = 4096;
const BATCH_DISPATCHES: u32 = 64;
const MAX_ALLOCATED_BYTES: u64 = 512 * 1024 * 1024;
const STORAGE_USAGE: vk::BufferUsageFlags = vk::BufferUsageFlags::from_raw(
    vk::BufferUsageFlags::STORAGE_BUFFER.as_raw()
        | vk::BufferUsageFlags::TRANSFER_SRC.as_raw()
        | vk::BufferUsageFlags::TRANSFER_DST.as_raw(),
);
const STAGING_USAGE: vk::BufferUsageFlags = vk::BufferUsageFlags::from_raw(
    vk::BufferUsageFlags::TRANSFER_SRC.as_raw() | vk::BufferUsageFlags::TRANSFER_DST.as_raw(),
);

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Params {
    pub meta: [u32; 4],
    pub sizes: [u32; 4],
    pub color: [f32; 4],
    pub brush: [f32; 4],
    pub extra: [f32; 4],
    pub region: [u32; 4],
    pub inverse: [f64; 4],
}

const _: [(); 128] = [(); size_of::<Params>()];

#[derive(Clone, Copy, Debug, Default)]
pub struct GpuStats {
    pub dispatches: u64,
    pub dispatch_pixels: u64,
    pub submissions: u64,
    pub waits: u64,
    pub upload_bytes: u64,
    pub readback_bytes: u64,
    pub allocations: u64,
    pub reused_allocations: u64,
    pub allocated_bytes: u64,
    pub peak_allocated_bytes: u64,
}

#[derive(Default)]
struct AllocationStats {
    bytes: AtomicU64,
    peak: AtomicU64,
    live: AtomicU64,
    total: AtomicU64,
}

pub struct GpuContext {
    _entry: Entry,
    pub instance: Instance,
    pub device: ash::Device,
    pub physical: vk::PhysicalDevice,
    pub queue: vk::Queue,
    pub family: u32,
    pub supports_swapchain: bool,
    memory: vk::PhysicalDeviceMemoryProperties,
    limits: vk::PhysicalDeviceLimits,
    name: String,
    allocations: AllocationStats,
}

impl Drop for GpuContext {
    fn drop(&mut self) {
        // Every buffer and renderer holds this context until its own GPU references retire.
        unsafe {
            let _ = self.device.device_wait_idle();
            self.device.destroy_device(None);
            self.instance.destroy_instance(None);
        }
    }
}

pub struct GpuBuffer {
    pub buffer: vk::Buffer,
    /// Allocated buffer range, including alignment padding.
    pub size: u64,
    pub(crate) logical_len: usize,
    context: Arc<GpuContext>,
    memory: vk::DeviceMemory,
    allocation_size: u64,
    usage: vk::BufferUsageFlags,
    properties: vk::MemoryPropertyFlags,
}

impl GpuBuffer {
    pub fn belongs_to(&self, context: &Arc<GpuContext>) -> bool {
        Arc::ptr_eq(&self.context, context)
    }
}

impl Drop for GpuBuffer {
    fn drop(&mut self) {
        // Submitted commands retain an Arc, so the last reference cannot precede completion.
        unsafe {
            self.context.device.destroy_buffer(self.buffer, None);
            self.context.device.free_memory(self.memory, None);
        }
        self.context
            .allocations
            .bytes
            .fetch_sub(self.allocation_size, Ordering::Relaxed);
        self.context
            .allocations
            .live
            .fetch_sub(1, Ordering::Relaxed);
    }
}

pub type Buffer = Arc<GpuBuffer>;

#[derive(Clone)]
pub struct GpuImage {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) buffer: Buffer,
    pub(crate) change: Option<(Weak<GpuBuffer>, Rect)>,
}

impl GpuImage {
    pub(crate) fn changed_region(&self, base: &Buffer) -> Option<Rect> {
        if Arc::ptr_eq(&self.buffer, base) {
            Some(Rect::default())
        } else {
            self.change.as_ref().and_then(|(previous, rect)| {
                previous.ptr_eq(&Arc::downgrade(base)).then_some(*rect)
            })
        }
    }

    pub fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    pub fn buffer(&self) -> &Buffer {
        &self.buffer
    }
}

#[derive(Default)]
struct Batch {
    command_pool: vk::CommandPool,
    command: vk::CommandBuffer,
    fence: vk::Fence,
    descriptor_pool: vk::DescriptorPool,
    retained: Vec<Buffer>,
    in_flight: bool,
    dispatches: u32,
    has_commands: bool,
}

pub struct Gpu {
    context: Arc<GpuContext>,
    descriptor_layout: vk::DescriptorSetLayout,
    pipeline_layout: vk::PipelineLayout,
    pipeline: vk::Pipeline,
    batches: Vec<Batch>,
    active: Option<usize>,
    next_batch: usize,
    pool: Vec<Buffer>,
    stats: GpuStats,
    pub(crate) graph_cache: crate::gpu_graph::GraphCache,
}

impl Gpu {
    pub fn new() -> Result<Self, String> {
        let context = Arc::new(create_context()?);
        // Null handles let Drop cover initialization failures at any stage.
        let mut gpu = Self {
            context,
            descriptor_layout: vk::DescriptorSetLayout::null(),
            pipeline_layout: vk::PipelineLayout::null(),
            pipeline: vk::Pipeline::null(),
            batches: Vec::new(),
            active: None,
            next_batch: 0,
            pool: Vec::new(),
            stats: GpuStats::default(),
            graph_cache: Default::default(),
        };
        gpu.initialize()?;
        Ok(gpu)
    }

    fn initialize(&mut self) -> Result<(), String> {
        let device = &self.context.device;
        unsafe {
            let bindings: Vec<_> = (0..4)
                .map(|binding| {
                    vk::DescriptorSetLayoutBinding::default()
                        .binding(binding)
                        .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                        .descriptor_count(1)
                        .stage_flags(vk::ShaderStageFlags::COMPUTE)
                })
                .collect();
            self.descriptor_layout = device
                .create_descriptor_set_layout(
                    &vk::DescriptorSetLayoutCreateInfo::default().bindings(&bindings),
                    None,
                )
                .map_err(|error| error.to_string())?;
            let layouts = [self.descriptor_layout];
            let constants = [vk::PushConstantRange::default()
                .stage_flags(vk::ShaderStageFlags::COMPUTE)
                .size(size_of::<Params>() as u32)];
            self.pipeline_layout = device
                .create_pipeline_layout(
                    &vk::PipelineLayoutCreateInfo::default()
                        .set_layouts(&layouts)
                        .push_constant_ranges(&constants),
                    None,
                )
                .map_err(|error| error.to_string())?;
            let code =
                ash::util::read_spv(&mut Cursor::new(include_bytes!("shaders/image.comp.spv")))
                    .map_err(|error| error.to_string())?;
            let shader = device
                .create_shader_module(&vk::ShaderModuleCreateInfo::default().code(&code), None)
                .map_err(|error| error.to_string())?;
            let stage = vk::PipelineShaderStageCreateInfo::default()
                .stage(vk::ShaderStageFlags::COMPUTE)
                .module(shader)
                .name(c"main");
            let result = device.create_compute_pipelines(
                vk::PipelineCache::null(),
                &[vk::ComputePipelineCreateInfo::default()
                    .stage(stage)
                    .layout(self.pipeline_layout)],
                None,
            );
            device.destroy_shader_module(shader, None);
            match result {
                Ok(pipelines) => self.pipeline = pipelines[0],
                Err((pipelines, error)) => {
                    for pipeline in pipelines {
                        device.destroy_pipeline(pipeline, None);
                    }
                    return Err(error.to_string());
                }
            }
            for _ in 0..3 {
                self.batches.push(Batch::default());
                let batch = self.batches.last_mut().unwrap();
                batch.command_pool = device
                    .create_command_pool(
                        &vk::CommandPoolCreateInfo::default()
                            .queue_family_index(self.context.family)
                            .flags(vk::CommandPoolCreateFlags::TRANSIENT),
                        None,
                    )
                    .map_err(|error| error.to_string())?;
                batch.command = device
                    .allocate_command_buffers(
                        &vk::CommandBufferAllocateInfo::default()
                            .command_pool(batch.command_pool)
                            .level(vk::CommandBufferLevel::PRIMARY)
                            .command_buffer_count(1),
                    )
                    .map_err(|error| error.to_string())?[0];
                batch.fence = device
                    .create_fence(&vk::FenceCreateInfo::default(), None)
                    .map_err(|error| error.to_string())?;
                let pools = [vk::DescriptorPoolSize::default()
                    .ty(vk::DescriptorType::STORAGE_BUFFER)
                    .descriptor_count(MAX_DISPATCHES * 4)];
                batch.descriptor_pool = device
                    .create_descriptor_pool(
                        &vk::DescriptorPoolCreateInfo::default()
                            .max_sets(MAX_DISPATCHES)
                            .pool_sizes(&pools),
                        None,
                    )
                    .map_err(|error| error.to_string())?;
            }
        }
        Ok(())
    }

    pub fn context(&self) -> Arc<GpuContext> {
        self.context.clone()
    }
    pub fn device_name(&self) -> &str {
        &self.context.name
    }

    /// Dispatch and transfer counters count recorded work, including an aborted batch.
    pub fn stats(&self) -> GpuStats {
        let mut stats = self.stats;
        stats.allocations = self.context.allocations.total.load(Ordering::Relaxed);
        stats.allocated_bytes = self.context.allocations.bytes.load(Ordering::Relaxed);
        stats.peak_allocated_bytes = self.context.allocations.peak.load(Ordering::Relaxed);
        stats
    }

    pub fn dispatch_count(&self) -> u64 {
        self.stats.dispatches
    }

    pub(crate) fn begin(&mut self) -> Result<(), String> {
        if self.active.is_some() {
            return Ok(());
        }
        let index = self.next_batch;
        self.wait_batch(index)?;
        let batch = &mut self.batches[index];
        unsafe {
            self.context
                .device
                .reset_command_pool(batch.command_pool, vk::CommandPoolResetFlags::empty())
                .map_err(|error| error.to_string())?;
            self.context
                .device
                .reset_descriptor_pool(batch.descriptor_pool, vk::DescriptorPoolResetFlags::empty())
                .map_err(|error| error.to_string())?;
            self.context
                .device
                .begin_command_buffer(
                    batch.command,
                    &vk::CommandBufferBeginInfo::default()
                        .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT),
                )
                .map_err(|error| error.to_string())?;
        }
        batch.dispatches = 0;
        batch.has_commands = false;
        self.active = Some(index);
        self.next_batch = (index + 1) % self.batches.len();
        Ok(())
    }

    pub(crate) fn abort(&mut self) {
        self.graph_cache.clear();
        if let Some(index) = self.active.take() {
            let batch = &mut self.batches[index];
            // An unsubmitted command buffer has no device-side users.
            unsafe {
                let _ = self
                    .context
                    .device
                    .reset_command_pool(batch.command_pool, vk::CommandPoolResetFlags::empty());
                let _ = self.context.device.reset_descriptor_pool(
                    batch.descriptor_pool,
                    vk::DescriptorPoolResetFlags::empty(),
                );
            }
            batch.retained.clear();
            batch.has_commands = false;
            batch.dispatches = 0;
        }
    }

    pub(crate) fn allocate(&mut self, byte_len: usize) -> Result<Buffer, String> {
        self.begin()?;
        let buffer = self.acquire(
            byte_len,
            STORAGE_USAGE,
            vk::MemoryPropertyFlags::DEVICE_LOCAL,
            vk::MemoryPropertyFlags::DEVICE_LOCAL,
        )?;
        let index = self.active.unwrap();
        unsafe {
            self.context.device.cmd_fill_buffer(
                self.batches[index].command,
                buffer.buffer,
                0,
                buffer.size,
                0,
            );
        }
        self.batches[index].retained.push(buffer.clone());
        self.batches[index].has_commands = true;
        self.transfer_barrier();
        Ok(buffer)
    }

    pub(crate) fn upload(&mut self, bytes: &[u8]) -> Result<Buffer, String> {
        self.begin()?;
        let buffer = self.acquire(
            bytes.len(),
            STORAGE_USAGE,
            vk::MemoryPropertyFlags::DEVICE_LOCAL,
            vk::MemoryPropertyFlags::DEVICE_LOCAL,
        )?;
        let staging = self.acquire(
            bytes.len(),
            STAGING_USAGE,
            vk::MemoryPropertyFlags::HOST_VISIBLE,
            vk::MemoryPropertyFlags::HOST_COHERENT,
        )?;
        self.write_host(&staging, bytes)?;
        let index = self.active.unwrap();
        unsafe {
            self.context.device.cmd_copy_buffer(
                self.batches[index].command,
                staging.buffer,
                buffer.buffer,
                &[vk::BufferCopy::default().size(buffer.size)],
            );
        }
        self.batches[index]
            .retained
            .extend([buffer.clone(), staging]);
        self.batches[index].has_commands = true;
        self.stats.upload_bytes = self.stats.upload_bytes.saturating_add(bytes.len() as u64);
        self.transfer_barrier();
        Ok(buffer)
    }

    pub(crate) fn copy(&mut self, source: &Buffer, destination: &Buffer) -> Result<(), String> {
        self.begin()?;
        let index = self.active.unwrap();
        unsafe {
            self.context.device.cmd_copy_buffer(
                self.batches[index].command,
                source.buffer,
                destination.buffer,
                &[vk::BufferCopy::default().size(source.size)],
            );
        }
        self.batches[index]
            .retained
            .extend([source.clone(), destination.clone()]);
        self.batches[index].has_commands = true;
        self.transfer_barrier();
        Ok(())
    }

    pub(crate) fn dispatch(
        &mut self,
        params: Params,
        inputs: [&Buffer; 3],
        output: &Buffer,
    ) -> Result<(), String> {
        // gpu_graph derives extents from its images and allocates a distinct output.
        let [_, _, region_width, region_height] = params.region;
        let groups = [region_width.div_ceil(8), region_height.div_ceil(8)];
        self.begin()?;
        if self.batches[self.active.unwrap()].dispatches >= BATCH_DISPATCHES {
            self.submit()?;
            self.begin()?;
        }
        let index = self.active.unwrap();
        let batch = &self.batches[index];
        let infos: Vec<_> = inputs
            .into_iter()
            .chain([output])
            .map(|buffer| {
                vk::DescriptorBufferInfo::default()
                    .buffer(buffer.buffer)
                    .range(buffer.size)
            })
            .collect();
        unsafe {
            let layouts = [self.descriptor_layout];
            let set = self
                .context
                .device
                .allocate_descriptor_sets(
                    &vk::DescriptorSetAllocateInfo::default()
                        .descriptor_pool(batch.descriptor_pool)
                        .set_layouts(&layouts),
                )
                .map_err(|error| error.to_string())?[0];
            let writes: Vec<_> = infos
                .iter()
                .enumerate()
                .map(|(binding, info)| {
                    vk::WriteDescriptorSet::default()
                        .dst_set(set)
                        .dst_binding(binding as u32)
                        .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                        .buffer_info(std::slice::from_ref(info))
                })
                .collect();
            self.context.device.update_descriptor_sets(&writes, &[]);
            self.context.device.cmd_bind_pipeline(
                batch.command,
                vk::PipelineBindPoint::COMPUTE,
                self.pipeline,
            );
            self.context.device.cmd_bind_descriptor_sets(
                batch.command,
                vk::PipelineBindPoint::COMPUTE,
                self.pipeline_layout,
                0,
                &[set],
                &[],
            );
            // repr(C) contains only scalar arrays and has the shader's exact push-constant layout.
            let bytes = std::slice::from_raw_parts(
                (&params as *const Params).cast::<u8>(),
                size_of::<Params>(),
            );
            self.context.device.cmd_push_constants(
                batch.command,
                self.pipeline_layout,
                vk::ShaderStageFlags::COMPUTE,
                0,
                bytes,
            );
            self.context
                .device
                .cmd_dispatch(batch.command, groups[0], groups[1], 1);
        }
        self.batches[index]
            .retained
            .extend(inputs.into_iter().chain([output]).cloned());
        self.batches[index].dispatches += 1;
        self.batches[index].has_commands = true;
        self.stats.dispatches = self.stats.dispatches.saturating_add(1);
        self.stats.dispatch_pixels = self
            .stats
            .dispatch_pixels
            .saturating_add(u64::from(region_width) * u64::from(region_height));
        self.barrier(
            vk::PipelineStageFlags::COMPUTE_SHADER,
            vk::AccessFlags::SHADER_WRITE,
        );
        Ok(())
    }

    pub fn submit(&mut self) -> Result<(), String> {
        let Some(index) = self.active else {
            return Ok(());
        };
        let result = (|| {
            let batch = &mut self.batches[index];
            unsafe {
                self.context
                    .device
                    .end_command_buffer(batch.command)
                    .map_err(|error| error.to_string())?;
                if !batch.has_commands {
                    self.active = None;
                    batch.retained.clear();
                    return Ok(());
                }
                self.context
                    .device
                    .reset_fences(&[batch.fence])
                    .map_err(|error| error.to_string())?;
                let commands = [batch.command];
                if let Err(error) = self.context.device.queue_submit(
                    self.context.queue,
                    &[vk::SubmitInfo::default().command_buffers(&commands)],
                    batch.fence,
                ) {
                    // Device loss may make submission state uncertain; wait before releasing resources.
                    let _ = self.context.device.device_wait_idle();
                    return Err(error.to_string());
                }
            }
            batch.in_flight = true;
            self.active = None;
            self.stats.submissions = self.stats.submissions.saturating_add(1);
            Ok(())
        })();
        if result.is_err() {
            // Keep active set until success so every failure can discard its commands and cache entries.
            self.abort();
        }
        result
    }

    pub(crate) fn readback(&mut self, buffer: &Buffer) -> Result<Vec<u8>, String> {
        self.begin()?;
        let staging = self.acquire(
            buffer.logical_len,
            STAGING_USAGE,
            vk::MemoryPropertyFlags::HOST_VISIBLE,
            vk::MemoryPropertyFlags::HOST_COHERENT | vk::MemoryPropertyFlags::HOST_CACHED,
        )?;
        let index = self.active.unwrap();
        unsafe {
            self.context.device.cmd_copy_buffer(
                self.batches[index].command,
                buffer.buffer,
                staging.buffer,
                &[vk::BufferCopy::default().size(buffer.size)],
            );
            self.context.device.cmd_pipeline_barrier(
                self.batches[index].command,
                vk::PipelineStageFlags::TRANSFER,
                vk::PipelineStageFlags::HOST,
                vk::DependencyFlags::empty(),
                &[vk::MemoryBarrier::default()
                    .src_access_mask(vk::AccessFlags::TRANSFER_WRITE)
                    .dst_access_mask(vk::AccessFlags::HOST_READ)],
                &[],
                &[],
            );
        }
        self.batches[index]
            .retained
            .extend([buffer.clone(), staging.clone()]);
        self.batches[index].has_commands = true;
        self.stats.readback_bytes = self
            .stats
            .readback_bytes
            .saturating_add(buffer.logical_len as u64);
        self.submit()?;
        self.wait_batch(index)?;
        self.read_host(&staging)
    }

    fn acquire(
        &mut self,
        byte_len: usize,
        usage: vk::BufferUsageFlags,
        required: vk::MemoryPropertyFlags,
        preferred: vk::MemoryPropertyFlags,
    ) -> Result<Buffer, String> {
        self.retire_completed()?;
        if let Some(buffer) = self.reuse(byte_len, usage, required) {
            return Ok(buffer);
        }
        let size = byte_len
            .max(4)
            .checked_add(3)
            .ok_or("GPU allocation size overflow")? as u64
            & !3;
        if usage.contains(vk::BufferUsageFlags::STORAGE_BUFFER)
            && size > u64::from(self.context.limits.max_storage_buffer_range)
        {
            return Err("GPU buffer exceeds maxStorageBufferRange".into());
        }
        let buffer = unsafe {
            self.context.device.create_buffer(
                &vk::BufferCreateInfo::default()
                    .size(size)
                    .usage(usage)
                    .sharing_mode(vk::SharingMode::EXCLUSIVE),
                None,
            )
        }
        .map_err(|error| error.to_string())?;
        let requirements = unsafe { self.context.device.get_buffer_memory_requirements(buffer) };
        match self.ensure_budget(requirements.size, byte_len, usage, required) {
            Ok(Some(reused)) => {
                unsafe {
                    self.context.device.destroy_buffer(buffer, None);
                }
                return Ok(reused);
            }
            Ok(None) => {}
            Err(error) => {
                unsafe {
                    self.context.device.destroy_buffer(buffer, None);
                }
                return Err(error);
            }
        }
        let allocation = (|| {
            let mut memory_types: Vec<_> = (0..self.context.memory.memory_type_count)
                .filter(|index| {
                    let properties =
                        self.context.memory.memory_types[*index as usize].property_flags;
                    requirements.memory_type_bits & (1 << index) != 0
                        && properties.contains(required)
                        && !properties.intersects(
                            vk::MemoryPropertyFlags::LAZILY_ALLOCATED
                                | vk::MemoryPropertyFlags::PROTECTED,
                        )
                })
                .collect();
            let host_visible = required.contains(vk::MemoryPropertyFlags::HOST_VISIBLE);
            memory_types.sort_by_key(|index| {
                let memory_type = self.context.memory.memory_types[*index as usize];
                let properties = memory_type.property_flags;
                let heap_size =
                    self.context.memory.memory_heaps[memory_type.heap_index as usize].size;
                let preference = u64::from((properties & preferred).as_raw().count_ones());
                // Discrete GPUs may expose a small HOST_VISIBLE VRAM aperture alongside full VRAM.
                // Keep storage in full VRAM and staging in system RAM; UMA remains a valid fallback.
                std::cmp::Reverse(if host_visible {
                    (
                        !properties.contains(vk::MemoryPropertyFlags::DEVICE_LOCAL),
                        preference,
                        heap_size,
                    )
                } else {
                    (
                        !properties.contains(vk::MemoryPropertyFlags::HOST_VISIBLE),
                        heap_size,
                        preference,
                    )
                })
            });
            if memory_types.is_empty() {
                return Err("no compatible Vulkan memory type".into());
            }
            let mut selected = None;
            let mut allocation_error = None;
            for memory_type in memory_types {
                match unsafe {
                    self.context.device.allocate_memory(
                        &vk::MemoryAllocateInfo::default()
                            .allocation_size(requirements.size)
                            .memory_type_index(memory_type),
                        None,
                    )
                } {
                    Ok(memory) => {
                        selected = Some((memory_type, memory));
                        break;
                    }
                    Err(
                        error @ (vk::Result::ERROR_OUT_OF_DEVICE_MEMORY
                        | vk::Result::ERROR_OUT_OF_HOST_MEMORY),
                    ) => {
                        allocation_error = Some(error);
                    }
                    Err(error) => return Err(error.to_string()),
                }
            }
            let (memory_type, memory) = selected.ok_or_else(|| {
                format!(
                    "Vulkan memory allocation failed for every compatible memory type: {}",
                    allocation_error.unwrap(),
                )
            })?;
            if let Err(error) = unsafe { self.context.device.bind_buffer_memory(buffer, memory, 0) }
            {
                unsafe {
                    self.context.device.free_memory(memory, None);
                }
                return Err(error.to_string());
            }
            let counters = &self.context.allocations;
            let total = counters
                .bytes
                .fetch_add(requirements.size, Ordering::Relaxed)
                + requirements.size;
            counters.peak.fetch_max(total, Ordering::Relaxed);
            counters.live.fetch_add(1, Ordering::Relaxed);
            counters.total.fetch_add(1, Ordering::Relaxed);
            Ok(Arc::new(GpuBuffer {
                buffer,
                memory,
                size,
                logical_len: byte_len,
                context: self.context.clone(),
                allocation_size: requirements.size,
                usage,
                properties: self.context.memory.memory_types[memory_type as usize].property_flags,
            }))
        })();
        match allocation {
            Ok(allocation) => {
                self.pool.push(allocation.clone());
                Ok(allocation)
            }
            Err(error) => {
                unsafe {
                    self.context.device.destroy_buffer(buffer, None);
                }
                Err(error)
            }
        }
    }

    fn reuse(
        &mut self,
        byte_len: usize,
        usage: vk::BufferUsageFlags,
        required: vk::MemoryPropertyFlags,
    ) -> Option<Buffer> {
        let buffer = self.pool.iter().find(|buffer| {
            Arc::strong_count(buffer) == 1
                && Arc::weak_count(buffer) == 0
                && buffer.logical_len == byte_len
                && buffer.usage == usage
                && buffer.properties.contains(required)
        })?;
        self.stats.reused_allocations = self.stats.reused_allocations.saturating_add(1);
        Some(buffer.clone())
    }

    fn ensure_budget(
        &mut self,
        needed: u64,
        byte_len: usize,
        usage: vk::BufferUsageFlags,
        required: vk::MemoryPropertyFlags,
    ) -> Result<Option<Buffer>, String> {
        let fits = |gpu: &Self| {
            gpu.context
                .allocations
                .bytes
                .load(Ordering::Relaxed)
                .checked_add(needed)
                .is_some_and(|bytes| bytes <= MAX_ALLOCATED_BYTES)
                && gpu.context.allocations.live.load(Ordering::Relaxed)
                    < u64::from(gpu.context.limits.max_memory_allocation_count)
        };
        if fits(self) {
            return Ok(None);
        }
        self.graph_cache.clear();
        if let Some(buffer) = self.reuse(byte_len, usage, required) {
            return Ok(Some(buffer));
        }
        self.pool.retain(|buffer| Arc::strong_count(buffer) != 1);
        if fits(self) {
            return Ok(None);
        }
        self.submit()?;
        // Memory pressure retires submissions, never buffers still owned by an image or renderer.
        for offset in 0..self.batches.len() {
            let index = (self.next_batch + offset) % self.batches.len();
            self.wait_batch(index)?;
            if let Some(buffer) = self.reuse(byte_len, usage, required) {
                self.begin()?;
                return Ok(Some(buffer));
            }
            self.pool.retain(|buffer| Arc::strong_count(buffer) != 1);
            if fits(self) {
                self.begin()?;
                return Ok(None);
            }
        }
        self.begin()?;
        Err("live GPU resources exceed the 512 MiB budget or device allocation count".into())
    }

    fn write_host(&self, buffer: &GpuBuffer, bytes: &[u8]) -> Result<(), String> {
        unsafe {
            let mapped = self
                .context
                .device
                .map_memory(
                    buffer.memory,
                    0,
                    vk::WHOLE_SIZE,
                    vk::MemoryMapFlags::empty(),
                )
                .map_err(|error| error.to_string())?;
            std::ptr::write_bytes(mapped.cast::<u8>(), 0, buffer.size as usize);
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), mapped.cast::<u8>(), bytes.len());
            // Whole-allocation mapping/flush covers the device's noncoherent atom alignment.
            let result = if buffer
                .properties
                .contains(vk::MemoryPropertyFlags::HOST_COHERENT)
            {
                Ok(())
            } else {
                self.context
                    .device
                    .flush_mapped_memory_ranges(&[vk::MappedMemoryRange::default()
                        .memory(buffer.memory)
                        .size(vk::WHOLE_SIZE)])
                    .map_err(|error| error.to_string())
            };
            self.context.device.unmap_memory(buffer.memory);
            result
        }
    }

    fn read_host(&self, buffer: &GpuBuffer) -> Result<Vec<u8>, String> {
        unsafe {
            let mapped = self
                .context
                .device
                .map_memory(
                    buffer.memory,
                    0,
                    vk::WHOLE_SIZE,
                    vk::MemoryMapFlags::empty(),
                )
                .map_err(|error| error.to_string())?;
            let result = (|| {
                if !buffer
                    .properties
                    .contains(vk::MemoryPropertyFlags::HOST_COHERENT)
                {
                    self.context
                        .device
                        .invalidate_mapped_memory_ranges(&[vk::MappedMemoryRange::default()
                            .memory(buffer.memory)
                            .size(vk::WHOLE_SIZE)])
                        .map_err(|error| error.to_string())?;
                }
                Ok(std::slice::from_raw_parts(mapped.cast::<u8>(), buffer.logical_len).to_vec())
            })();
            self.context.device.unmap_memory(buffer.memory);
            result
        }
    }

    fn transfer_barrier(&self) {
        self.barrier(
            vk::PipelineStageFlags::TRANSFER,
            vk::AccessFlags::TRANSFER_WRITE,
        );
    }

    fn barrier(&self, source_stage: vk::PipelineStageFlags, source_access: vk::AccessFlags) {
        unsafe {
            self.context.device.cmd_pipeline_barrier(
                self.batches[self.active.unwrap()].command,
                source_stage,
                vk::PipelineStageFlags::COMPUTE_SHADER | vk::PipelineStageFlags::TRANSFER,
                vk::DependencyFlags::empty(),
                &[vk::MemoryBarrier::default()
                    .src_access_mask(source_access)
                    .dst_access_mask(
                        vk::AccessFlags::SHADER_READ
                            | vk::AccessFlags::SHADER_WRITE
                            | vk::AccessFlags::TRANSFER_READ
                            | vk::AccessFlags::TRANSFER_WRITE,
                    )],
                &[],
                &[],
            );
        }
    }

    fn retire_completed(&mut self) -> Result<(), String> {
        for batch in &mut self.batches {
            if batch.in_flight
                && unsafe { self.context.device.get_fence_status(batch.fence) }
                    .map_err(|error| error.to_string())?
            {
                batch.in_flight = false;
                batch.retained.clear();
            }
        }
        Ok(())
    }

    fn wait_batch(&mut self, index: usize) -> Result<(), String> {
        let batch = &mut self.batches[index];
        if batch.in_flight {
            self.stats.waits = self.stats.waits.saturating_add(1);
            unsafe {
                self.context
                    .device
                    .wait_for_fences(&[batch.fence], true, u64::MAX)
            }
            .map_err(|error| error.to_string())?;
            batch.in_flight = false;
        }
        batch.retained.clear();
        Ok(())
    }
}

impl Drop for Gpu {
    fn drop(&mut self) {
        // Shared render work owns its buffers independently; only this runtime's batches need retiring here.
        for index in 0..self.batches.len() {
            if self.wait_batch(index).is_err() {
                unsafe {
                    let _ = self.context.device.device_wait_idle();
                }
                break;
            }
        }
        unsafe {
            for batch in &self.batches {
                self.context
                    .device
                    .destroy_descriptor_pool(batch.descriptor_pool, None);
                self.context.device.destroy_fence(batch.fence, None);
                self.context
                    .device
                    .destroy_command_pool(batch.command_pool, None);
            }
            self.context.device.destroy_pipeline(self.pipeline, None);
            self.context
                .device
                .destroy_pipeline_layout(self.pipeline_layout, None);
            self.context
                .device
                .destroy_descriptor_set_layout(self.descriptor_layout, None);
        }
    }
}

fn create_context() -> Result<GpuContext, String> {
    let entry = unsafe { Entry::load() }.map_err(|error| error.to_string())?;
    let extensions = unsafe { entry.enumerate_instance_extension_properties(None) }
        .map_err(|error| error.to_string())?;
    let surface_names = [
        c"VK_KHR_surface",
        c"VK_KHR_xlib_surface",
        c"VK_KHR_xcb_surface",
        c"VK_KHR_wayland_surface",
        c"VK_KHR_win32_surface",
        c"VK_EXT_metal_surface",
    ];
    let enabled: Vec<_> = surface_names
        .into_iter()
        .filter(|name| {
            extensions.iter().any(|extension| {
                (unsafe { CStr::from_ptr(extension.extension_name.as_ptr()) }) == *name
            })
        })
        .map(CStr::as_ptr)
        .collect();
    let application = vk::ApplicationInfo::default()
        .application_name(c"Glaphica")
        .api_version(vk::API_VERSION_1_0);
    let instance = unsafe {
        entry.create_instance(
            &vk::InstanceCreateInfo::default()
                .application_info(&application)
                .enabled_extension_names(&enabled),
            None,
        )
    }
    .map_err(|error| error.to_string())?;
    let result = (|| {
        let devices =
            unsafe { instance.enumerate_physical_devices() }.map_err(|error| error.to_string())?;
        let mut candidates = Vec::new();
        for physical in devices {
            let properties = unsafe { instance.get_physical_device_properties(physical) };
            let features = unsafe { instance.get_physical_device_features(physical) };
            let limits = properties.limits;
            if features.shader_float64 == vk::FALSE
                || limits.max_push_constants_size < size_of::<Params>() as u32
                || limits.max_per_stage_descriptor_storage_buffers < 4
                || limits.max_descriptor_set_storage_buffers < 4
                || limits.max_compute_work_group_invocations < 64
                || limits.max_compute_work_group_size[0] < 8
                || limits.max_compute_work_group_size[1] < 8
            {
                continue;
            }
            let families =
                unsafe { instance.get_physical_device_queue_family_properties(physical) };
            let family = families
                .iter()
                .enumerate()
                .filter(|(_, family)| {
                    family.queue_count > 0 && family.queue_flags.contains(vk::QueueFlags::COMPUTE)
                })
                .min_by_key(|(_, family)| !family.queue_flags.contains(vk::QueueFlags::GRAPHICS));
            if let Some((family, queue)) = family {
                let rank = match properties.device_type {
                    vk::PhysicalDeviceType::DISCRETE_GPU => 0,
                    vk::PhysicalDeviceType::INTEGRATED_GPU => 1,
                    vk::PhysicalDeviceType::VIRTUAL_GPU => 2,
                    vk::PhysicalDeviceType::CPU => 3,
                    _ => 4,
                };
                candidates.push((
                    !queue.queue_flags.contains(vk::QueueFlags::GRAPHICS),
                    rank,
                    physical,
                    family as u32,
                    properties,
                    features,
                ));
            }
        }
        candidates.sort_by_key(|candidate| (candidate.0, candidate.1));
        let (_, _, physical, family, properties, available_features) = candidates
            .into_iter()
            .next()
            .ok_or("no Vulkan compute device supports shaderFloat64 and four storage bindings")?;
        let device_extensions = unsafe { instance.enumerate_device_extension_properties(physical) }
            .map_err(|error| error.to_string())?;
        let supports_swapchain = device_extensions.iter().any(|extension| {
            (unsafe { CStr::from_ptr(extension.extension_name.as_ptr()) })
                == ash::khr::swapchain::NAME
        });
        let enabled_device = if supports_swapchain {
            vec![ash::khr::swapchain::NAME.as_ptr()]
        } else {
            Vec::new()
        };
        let priorities = [1.0];
        let queues = [vk::DeviceQueueCreateInfo::default()
            .queue_family_index(family)
            .queue_priorities(&priorities)];
        let features = vk::PhysicalDeviceFeatures::default()
            .shader_float64(true)
            .robust_buffer_access(available_features.robust_buffer_access != vk::FALSE);
        let device = unsafe {
            instance.create_device(
                physical,
                &vk::DeviceCreateInfo::default()
                    .queue_create_infos(&queues)
                    .enabled_features(&features)
                    .enabled_extension_names(&enabled_device),
                None,
            )
        }
        .map_err(|error| error.to_string())?;
        let memory = unsafe { instance.get_physical_device_memory_properties(physical) };
        let name = unsafe { CStr::from_ptr(properties.device_name.as_ptr()) }
            .to_string_lossy()
            .into_owned();
        let queue = unsafe { device.get_device_queue(family, 0) };
        Ok((
            device,
            physical,
            queue,
            family,
            supports_swapchain,
            memory,
            properties.limits,
            name,
        ))
    })();
    match result {
        Ok((device, physical, queue, family, supports_swapchain, memory, limits, name)) => {
            Ok(GpuContext {
                _entry: entry,
                instance,
                device,
                physical,
                queue,
                family,
                supports_swapchain,
                memory,
                limits,
                name,
                allocations: AllocationStats::default(),
            })
        }
        Err(error) => {
            unsafe {
                instance.destroy_instance(None);
            }
            Err(error)
        }
    }
}
