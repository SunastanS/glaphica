use std::{io::Cursor, sync::Arc};

use ash::{Entry, Instance, khr, vk};
use glaphica_render::gpu::{GpuBuffer, GpuContext, GpuImage};
use winit::{
    raw_window_handle::{HasDisplayHandle, HasWindowHandle},
    window::Window,
};

use crate::Result;

// Retain the shared context until the window surface has been destroyed.
struct VulkanInstance {
    _entry: Entry,
    instance: Instance,
    surface_api: khr::surface::Instance,
    surface: vk::SurfaceKHR,
    window: Box<dyn Window>,
    shared: Arc<GpuContext>,
}

impl VulkanInstance {
    fn new(window: Box<dyn Window>, context: Arc<GpuContext>) -> Result<Self> {
        let entry = unsafe { Entry::load()? };
        let instance = context.instance.clone();
        let surface_api = khr::surface::Instance::new(&entry, &instance);
        let mut vulkan = Self {
            _entry: entry,
            instance,
            surface_api,
            surface: vk::SurfaceKHR::null(),
            window,
            shared: context.clone(),
        };
        unsafe {
            vulkan.surface = ash_window::create_surface(
                &vulkan._entry,
                &vulkan.instance,
                vulkan.window.display_handle()?.as_raw(),
                vulkan.window.window_handle()?.as_raw(),
                None,
            )?;
            let capabilities = vulkan
                .surface_api
                .get_physical_device_surface_capabilities(context.physical, vulkan.surface)?;
            let formats = vulkan
                .surface_api
                .get_physical_device_surface_formats(context.physical, vulkan.surface)?;
            if !vulkan.surface_api.get_physical_device_surface_support(
                context.physical,
                context.family,
                vulkan.surface,
            )? || !capabilities
                .supported_usage_flags
                .contains(vk::ImageUsageFlags::TRANSFER_DST)
                || surface_format(&formats).is_none()
            {
                return Err(
                    "The compute device cannot present an 8-bit RGBA/BGRA image to this window"
                        .into(),
                );
            }
        }
        Ok(vulkan)
    }
}

impl Drop for VulkanInstance {
    fn drop(&mut self) {
        unsafe {
            self.surface_api.destroy_surface(self.surface, None);
        }
    }
}

#[derive(Default)]
struct Upload {
    buffer: vk::Buffer,
    memory: vk::DeviceMemory,
    capacity: u64,
}

impl Upload {
    unsafe fn destroy(&mut self, device: &ash::Device) {
        unsafe {
            device.destroy_buffer(self.buffer, None);
            device.free_memory(self.memory, None);
        }
        *self = Self::default();
    }

    fn write(&mut self, vulkan: &VulkanInstance, bytes: &[u8]) -> Result<()> {
        let size = bytes.len() as u64;
        let device = &vulkan.shared.device;
        unsafe {
            if size > self.capacity {
                self.destroy(device);
                self.buffer = device.create_buffer(&vk::BufferCreateInfo::default()
                    .size(size).usage(vk::BufferUsageFlags::STORAGE_BUFFER)
                    .sharing_mode(vk::SharingMode::EXCLUSIVE), None)?;
                let req = device.get_buffer_memory_requirements(self.buffer);
                let props = vulkan.instance.get_physical_device_memory_properties(vulkan.shared.physical);
                let flags = vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT;
                let ty = (0..props.memory_type_count).find(|&i| req.memory_type_bits & (1<<i) != 0 &&
                    props.memory_types[i as usize].property_flags.contains(flags)).ok_or("No host-visible panel memory")?;
                self.memory = device.allocate_memory(&vk::MemoryAllocateInfo::default()
                    .allocation_size(req.size).memory_type_index(ty), None)?;
                device.bind_buffer_memory(self.buffer, self.memory, 0)?;
                self.capacity = size;
            }
            let dst = device.map_memory(self.memory, 0, size, vk::MemoryMapFlags::empty())?;
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), dst.cast(), bytes.len());
            device.unmap_memory(self.memory);
        }
        Ok(())
    }
}

pub struct Renderer {
    vulkan: VulkanInstance,
    device: ash::Device,
    physical: vk::PhysicalDevice,
    limits: vk::PhysicalDeviceLimits,
    queue: vk::Queue,
    swapchain_api: khr::swapchain::Device,
    swapchain: vk::SwapchainKHR,
    images: Vec<vk::Image>,
    extent: vk::Extent2D,
    upload_buffer: vk::Buffer,
    upload_memory: vk::DeviceMemory,
    descriptor_layout: vk::DescriptorSetLayout,
    descriptor_pool: vk::DescriptorPool,
    descriptor: vk::DescriptorSet,
    pipeline_layout: vk::PipelineLayout,
    pipeline: vk::Pipeline,
    source: Option<Arc<GpuBuffer>>,
    command_pool: vk::CommandPool,
    command: vk::CommandBuffer,
    acquired: vk::Semaphore,
    // Presentation can outlive a submission fence, so use one semaphore per swapchain image.
    presented: Vec<vk::Semaphore>,
    fence: vk::Fence,
    dirty: bool,
    bgra: bool,
    mesh: Upload,
    atlas: Upload,
    font: egui::ColorImage,
    atlas_dirty: bool,
}

impl Renderer {
    pub fn new(window: Box<dyn Window>, context: Arc<GpuContext>) -> Result<Self> {
        if !context.supports_swapchain {
            return Err("The compute device does not support Vulkan swapchains".into());
        }
        let vulkan = VulkanInstance::new(window, context.clone())?;
        let mut renderer = Self::initialize(
            vulkan,
            context.device.clone(),
            context.physical,
            context.family,
            context.queue,
        )?;
        renderer.create_pipeline()?;
        Ok(renderer)
    }

    fn initialize(
        vulkan: VulkanInstance,
        device: ash::Device,
        physical: vk::PhysicalDevice,
        family: u32,
        queue: vk::Queue,
    ) -> Result<Self> {
        let swapchain_api = khr::swapchain::Device::new(&vulkan.instance, &device);
        let limits = unsafe {
            vulkan
                .instance
                .get_physical_device_properties(physical)
                .limits
        };
        // Null handles let Drop also clean up a partially initialized renderer on errors.
        let mut renderer = Self {
            vulkan,
            device,
            physical,
            limits,
            queue,
            swapchain_api,
            swapchain: vk::SwapchainKHR::null(),
            images: Vec::new(),
            extent: vk::Extent2D::default(),
            upload_buffer: vk::Buffer::null(),
            upload_memory: vk::DeviceMemory::null(),
            descriptor_layout: vk::DescriptorSetLayout::null(),
            descriptor_pool: vk::DescriptorPool::null(),
            descriptor: vk::DescriptorSet::null(),
            pipeline_layout: vk::PipelineLayout::null(),
            pipeline: vk::Pipeline::null(),
            source: None,
            command_pool: vk::CommandPool::null(),
            command: vk::CommandBuffer::null(),
            acquired: vk::Semaphore::null(),
            presented: Vec::new(),
            fence: vk::Fence::null(),
            dirty: true,
            bgra: false,
            mesh: Upload::default(),
            atlas: Upload::default(),
            font: egui::ColorImage::filled([1,1], egui::Color32::WHITE),
            atlas_dirty: true,
        };
        unsafe {
            renderer.command_pool = renderer.device.create_command_pool(
                &vk::CommandPoolCreateInfo::default()
                    .queue_family_index(family)
                    .flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER),
                None,
            )?;
            renderer.command = renderer.device.allocate_command_buffers(
                &vk::CommandBufferAllocateInfo::default()
                    .command_pool(renderer.command_pool)
                    .level(vk::CommandBufferLevel::PRIMARY)
                    .command_buffer_count(1),
            )?[0];
            renderer.acquired = renderer
                .device
                .create_semaphore(&vk::SemaphoreCreateInfo::default(), None)?;
            renderer.fence = renderer.device.create_fence(
                &vk::FenceCreateInfo::default().flags(vk::FenceCreateFlags::SIGNALED),
                None,
            )?;
        }
        Ok(renderer)
    }

    pub fn window(&self) -> &dyn Window {
        self.vulkan.window.as_ref()
    }

    pub fn resize(&mut self) {
        self.dirty = true;
        self.window().request_redraw();
    }

    pub fn draw(&mut self, image: &GpuImage, scale: f32, offset: [f32; 2], meshes: &[egui::ClippedPrimitive], scale_factor: f32, textures: egui::TexturesDelta) -> Result<bool> {
        let (changed, free_font) = crate::overlay::update_atlas(&mut self.font, textures)?;
        self.atlas_dirty |= changed;
        let result = self.draw_frame(image, scale, offset, meshes, scale_factor);
        if free_font {
            self.font = egui::ColorImage::filled([1, 1], egui::Color32::WHITE);
            self.atlas_dirty = true;
        }
        result
    }

    fn draw_frame(&mut self, image: &GpuImage, scale: f32, offset: [f32; 2], meshes: &[egui::ClippedPrimitive], scale_factor: f32) -> Result<bool> {
        let source = image.buffer();
        if !source.belongs_to(&self.vulkan.shared) {
            return Err("GPU presentation image belongs to another device".into());
        }
        if !scale.is_finite() || scale <= 0.0 || offset.iter().any(|v| !v.is_finite()) {
            return Err("Invalid presentation transform".into());
        }
        let (width, height) = image.dimensions();
        if !self.prepare_frame()? {
            return Ok(false);
        }
        self.allocate_pixels()?;
        let words = crate::overlay::tile_meshes(meshes, scale_factor, [self.extent.width, self.extent.height])?;
        let bytes = unsafe { std::slice::from_raw_parts(words.as_ptr().cast::<u8>(), words.len()*4) };
        if bytes.len().max(self.font.as_raw().len()) > self.limits.max_storage_buffer_range as usize {
            return Err("Panel exceeds GPU storage buffer limit".into());
        }
        self.mesh.write(&self.vulkan, bytes)?;
        if self.atlas_dirty {
            self.atlas.write(&self.vulkan, self.font.as_raw())?;
            self.atlas_dirty = false;
        }
        let buffers = [
            vk::DescriptorBufferInfo::default()
                .buffer(source.buffer)
                .range(source.size),
            vk::DescriptorBufferInfo::default()
                .buffer(self.upload_buffer)
                .range(u64::from(self.extent.width) * u64::from(self.extent.height) * 4),
            vk::DescriptorBufferInfo::default().buffer(self.mesh.buffer).range(bytes.len() as u64),
            vk::DescriptorBufferInfo::default().buffer(self.atlas.buffer).range(self.font.as_raw().len() as u64),
        ];
        let writes: Vec<_> = buffers
            .iter()
            .enumerate()
            .map(|(binding, buffer)| {
                vk::WriteDescriptorSet::default()
                    .dst_set(self.descriptor)
                    .dst_binding(binding as u32)
                    .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                    .buffer_info(std::slice::from_ref(buffer))
            })
            .collect();
        unsafe { self.device.update_descriptor_sets(&writes, &[]) };
        let params = [
            width,
            height,
            self.extent.width,
            self.extent.height,
            scale.to_bits(),
            offset[0].to_bits(),
            offset[1].to_bits(),
            0,
            u32::from(self.bgra),
            self.extent.width.div_ceil(32),
            self.font.width() as u32,
            self.font.height() as u32,
        ];
        // Evaluation and presentation share one queue; the frame fence retains the source.
        self.source = Some(source.clone());
        self.present(params)
    }

    fn prepare_frame(&mut self) -> Result<bool> {
        let size = self.window().surface_size();
        if size.width == 0 || size.height == 0 {
            return Ok(false);
        }
        if self.dirty && !self.recreate_swapchain()? {
            return Ok(false);
        }
        unsafe { self.device.wait_for_fences(&[self.fence], true, u64::MAX)? };
        self.source = None;
        Ok(true)
    }

    fn present(&mut self, params: [u32; 12]) -> Result<bool> {
        let mut presented = false;
        // One frame is submitted at a time; presentation semaphores belong to swapchain images.
        unsafe {
            let (index, suboptimal) = match self.swapchain_api.acquire_next_image(
                self.swapchain,
                u64::MAX,
                self.acquired,
                vk::Fence::null(),
            ) {
                Ok(result) => result,
                Err(vk::Result::ERROR_OUT_OF_DATE_KHR) => {
                    self.resize();
                    return Ok(false);
                }
                Err(error) => return Err(error.into()),
            };
            self.device
                .reset_command_buffer(self.command, vk::CommandBufferResetFlags::empty())?;
            self.device.begin_command_buffer(
                self.command,
                &vk::CommandBufferBeginInfo::default()
                    .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT),
            )?;
            {
                // Include earlier submissions: graph output may come from either upload or compute.
                let barrier = vk::MemoryBarrier::default()
                    .src_access_mask(
                        vk::AccessFlags::SHADER_WRITE
                            | vk::AccessFlags::TRANSFER_WRITE
                            | vk::AccessFlags::TRANSFER_READ,
                    )
                    .dst_access_mask(vk::AccessFlags::SHADER_READ | vk::AccessFlags::SHADER_WRITE);
                self.device.cmd_pipeline_barrier(
                    self.command,
                    vk::PipelineStageFlags::COMPUTE_SHADER | vk::PipelineStageFlags::TRANSFER,
                    vk::PipelineStageFlags::COMPUTE_SHADER,
                    vk::DependencyFlags::empty(),
                    &[barrier],
                    &[],
                    &[],
                );
                self.device.cmd_bind_pipeline(
                    self.command,
                    vk::PipelineBindPoint::COMPUTE,
                    self.pipeline,
                );
                self.device.cmd_bind_descriptor_sets(
                    self.command,
                    vk::PipelineBindPoint::COMPUTE,
                    self.pipeline_layout,
                    0,
                    &[self.descriptor],
                    &[],
                );
                self.device.cmd_push_constants(
                    self.command,
                    self.pipeline_layout,
                    vk::ShaderStageFlags::COMPUTE,
                    0,
                    std::slice::from_raw_parts(params.as_ptr().cast::<u8>(), 48),
                );
                self.device.cmd_dispatch(
                    self.command,
                    self.extent.width.div_ceil(8),
                    self.extent.height.div_ceil(8),
                    1,
                );
                let barrier = vk::BufferMemoryBarrier::default()
                    .src_access_mask(vk::AccessFlags::SHADER_WRITE)
                    .dst_access_mask(vk::AccessFlags::TRANSFER_READ)
                    .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .buffer(self.upload_buffer)
                    .offset(0)
                    .size(vk::WHOLE_SIZE);
                self.device.cmd_pipeline_barrier(
                    self.command,
                    vk::PipelineStageFlags::COMPUTE_SHADER,
                    vk::PipelineStageFlags::TRANSFER,
                    vk::DependencyFlags::empty(),
                    &[],
                    &[barrier],
                    &[],
                );
            }
            let range = vk::ImageSubresourceRange::default()
                .aspect_mask(vk::ImageAspectFlags::COLOR)
                .level_count(1)
                .layer_count(1);
            let barrier = vk::ImageMemoryBarrier::default()
                .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                .image(self.images[index as usize])
                .subresource_range(range)
                // The complete image is overwritten; its previous contents can be discarded.
                .old_layout(vk::ImageLayout::UNDEFINED)
                .new_layout(vk::ImageLayout::TRANSFER_DST_OPTIMAL)
                .dst_access_mask(vk::AccessFlags::TRANSFER_WRITE);
            self.device.cmd_pipeline_barrier(
                self.command,
                // Match the acquire semaphore's wait stage before changing the image layout.
                vk::PipelineStageFlags::TRANSFER,
                vk::PipelineStageFlags::TRANSFER,
                vk::DependencyFlags::empty(),
                &[],
                &[],
                &[barrier],
            );
            let copy = vk::BufferImageCopy::default()
                .image_subresource(
                    vk::ImageSubresourceLayers::default()
                        .aspect_mask(vk::ImageAspectFlags::COLOR)
                        .layer_count(1),
                )
                .image_extent(vk::Extent3D {
                    width: self.extent.width,
                    height: self.extent.height,
                    depth: 1,
                });
            self.device.cmd_copy_buffer_to_image(
                self.command,
                self.upload_buffer,
                self.images[index as usize],
                vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                &[copy],
            );
            self.device.cmd_pipeline_barrier(
                self.command,
                vk::PipelineStageFlags::TRANSFER,
                vk::PipelineStageFlags::BOTTOM_OF_PIPE,
                vk::DependencyFlags::empty(),
                &[],
                &[],
                &[barrier
                    .old_layout(vk::ImageLayout::TRANSFER_DST_OPTIMAL)
                    .new_layout(vk::ImageLayout::PRESENT_SRC_KHR)
                    .src_access_mask(vk::AccessFlags::TRANSFER_WRITE)
                    .dst_access_mask(vk::AccessFlags::empty())],
            );
            self.device.end_command_buffer(self.command)?;
            let wait = [self.acquired];
            let stages = [vk::PipelineStageFlags::TRANSFER];
            let signal = [self.presented[index as usize]];
            let commands = [self.command];
            let submit = vk::SubmitInfo::default()
                .wait_semaphores(&wait)
                .wait_dst_stage_mask(&stages)
                .command_buffers(&commands)
                .signal_semaphores(&signal);
            // Reset only after acquisition succeeds, so an out-of-date acquire cannot deadlock.
            self.device.reset_fences(&[self.fence])?;
            self.device
                .queue_submit(self.queue, &[submit], self.fence)?;
            let swapchains = [self.swapchain];
            let indices = [index];
            let present = vk::PresentInfoKHR::default()
                .wait_semaphores(&signal)
                .swapchains(&swapchains)
                .image_indices(&indices);
            self.window().pre_present_notify();
            self.dirty = suboptimal;
            match self.swapchain_api.queue_present(self.queue, &present) {
                Ok(suboptimal) => {
                    self.dirty |= suboptimal;
                    presented = true;
                }
                Err(vk::Result::ERROR_OUT_OF_DATE_KHR) => self.dirty = true,
                Err(error) => return Err(error.into()),
            }
        }
        if self.dirty {
            self.window().request_redraw();
        }
        Ok(presented)
    }

    fn recreate_swapchain(&mut self) -> Result<bool> {
        unsafe {
            let capabilities = self
                .vulkan
                .surface_api
                .get_physical_device_surface_capabilities(self.physical, self.vulkan.surface)?;
            let size = self.window().surface_size();
            let extent = if capabilities.current_extent.width != u32::MAX {
                capabilities.current_extent
            } else {
                vk::Extent2D {
                    width: size.width.clamp(
                        capabilities.min_image_extent.width,
                        capabilities.max_image_extent.width,
                    ),
                    height: size.height.clamp(
                        capabilities.min_image_extent.height,
                        capabilities.max_image_extent.height,
                    ),
                }
            };
            if extent.width == 0 || extent.height == 0 {
                return Ok(false);
            }
            let formats = self
                .vulkan
                .surface_api
                .get_physical_device_surface_formats(self.physical, self.vulkan.surface)?;
            let format = surface_format(&formats).ok_or("No supported swapchain pixel format")?;
            let composite_alpha = [
                vk::CompositeAlphaFlagsKHR::OPAQUE,
                vk::CompositeAlphaFlagsKHR::PRE_MULTIPLIED,
                vk::CompositeAlphaFlagsKHR::POST_MULTIPLIED,
                vk::CompositeAlphaFlagsKHR::INHERIT,
            ]
            .into_iter()
            .find(|mode| capabilities.supported_composite_alpha.contains(*mode))
            .ok_or("No supported swapchain composite alpha mode")?;
            let mut count = capabilities.min_image_count + 1;
            if capabilities.max_image_count > 0 {
                count = count.min(capabilities.max_image_count);
            }
            self.device.device_wait_idle()?;
            self.destroy_swapchain();
            let info = vk::SwapchainCreateInfoKHR::default()
                .surface(self.vulkan.surface)
                .min_image_count(count)
                .image_format(format.format)
                .image_color_space(format.color_space)
                .image_extent(extent)
                .image_array_layers(1)
                .image_usage(vk::ImageUsageFlags::TRANSFER_DST)
                .image_sharing_mode(vk::SharingMode::EXCLUSIVE)
                .pre_transform(capabilities.current_transform)
                .composite_alpha(composite_alpha)
                .present_mode(vk::PresentModeKHR::FIFO)
                .clipped(true);
            self.swapchain = self.swapchain_api.create_swapchain(&info, None)?;
            self.images = self.swapchain_api.get_swapchain_images(self.swapchain)?;
            self.extent = extent;
            for _ in &self.images {
                self.presented.push(
                    self.device
                        .create_semaphore(&vk::SemaphoreCreateInfo::default(), None)?,
                );
            }
            self.bgra = matches!(
                format.format,
                vk::Format::B8G8R8A8_SRGB | vk::Format::B8G8R8A8_UNORM
            );
            self.dirty = false;
        }
        Ok(true)
    }

    fn allocate_pixels(&mut self) -> Result<()> {
        if self.upload_buffer != vk::Buffer::null() {
            return Ok(());
        }
        let size = u64::from(self.extent.width)
            .checked_mul(u64::from(self.extent.height))
            .and_then(|pixels| pixels.checked_mul(4))
            .ok_or("Presentation size overflows")?;
        unsafe {
            {
                if size > u64::from(self.limits.max_storage_buffer_range)
                    || self.extent.width.div_ceil(8) > self.limits.max_compute_work_group_count[0]
                    || self.extent.height.div_ceil(8) > self.limits.max_compute_work_group_count[1]
                {
                    return Err("Window exceeds GPU presentation limits".into());
                }
            }
            self.upload_buffer = self.device.create_buffer(
                &vk::BufferCreateInfo::default()
                    .size(size)
                    .usage(
                        vk::BufferUsageFlags::TRANSFER_SRC | vk::BufferUsageFlags::STORAGE_BUFFER,
                    )
                    .sharing_mode(vk::SharingMode::EXCLUSIVE),
                None,
            )?;
            let requirements = self
                .device
                .get_buffer_memory_requirements(self.upload_buffer);
            let properties = self
                .vulkan
                .instance
                .get_physical_device_memory_properties(self.physical);
            let memory_type = (0..properties.memory_type_count)
                .find(|&index| {
                    requirements.memory_type_bits & (1 << index) != 0
                        && properties.memory_types[index as usize]
                            .property_flags
                            .contains(vk::MemoryPropertyFlags::DEVICE_LOCAL)
                })
                .ok_or("No compatible presentation buffer memory")?;
            self.upload_memory = self.device.allocate_memory(
                &vk::MemoryAllocateInfo::default()
                    .allocation_size(requirements.size)
                    .memory_type_index(memory_type),
                None,
            )?;
            self.device
                .bind_buffer_memory(self.upload_buffer, self.upload_memory, 0)?;
        }
        Ok(())
    }

    fn create_pipeline(&mut self) -> Result<()> {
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
            self.descriptor_layout = self.device.create_descriptor_set_layout(
                &vk::DescriptorSetLayoutCreateInfo::default().bindings(&bindings),
                None,
            )?;
            let sizes = [vk::DescriptorPoolSize::default()
                .ty(vk::DescriptorType::STORAGE_BUFFER)
                .descriptor_count(4)];
            self.descriptor_pool = self.device.create_descriptor_pool(
                &vk::DescriptorPoolCreateInfo::default()
                    .max_sets(1)
                    .pool_sizes(&sizes),
                None,
            )?;
            let layouts = [self.descriptor_layout];
            self.descriptor = self.device.allocate_descriptor_sets(
                &vk::DescriptorSetAllocateInfo::default()
                    .descriptor_pool(self.descriptor_pool)
                    .set_layouts(&layouts),
            )?[0];
            let ranges = [vk::PushConstantRange::default()
                .stage_flags(vk::ShaderStageFlags::COMPUTE)
                .size(48)];
            self.pipeline_layout = self.device.create_pipeline_layout(
                &vk::PipelineLayoutCreateInfo::default()
                    .set_layouts(&layouts)
                    .push_constant_ranges(&ranges),
                None,
            )?;
            let words =
                ash::util::read_spv(&mut Cursor::new(include_bytes!("shaders/display.comp.spv")))?;
            let module = self
                .device
                .create_shader_module(&vk::ShaderModuleCreateInfo::default().code(&words), None)?;
            let stage = vk::PipelineShaderStageCreateInfo::default()
                .stage(vk::ShaderStageFlags::COMPUTE)
                .module(module)
                .name(c"main");
            let result = self.device.create_compute_pipelines(
                vk::PipelineCache::null(),
                &[vk::ComputePipelineCreateInfo::default()
                    .stage(stage)
                    .layout(self.pipeline_layout)],
                None,
            );
            self.device.destroy_shader_module(module, None);
            match result {
                Ok(pipelines) => self.pipeline = pipelines[0],
                Err((pipelines, error)) => {
                    for pipeline in pipelines {
                        self.device.destroy_pipeline(pipeline, None);
                    }
                    return Err(error.into());
                }
            }
        }
        Ok(())
    }

    fn destroy_swapchain(&mut self) {
        // SAFETY: Callers wait for the device to be idle. Null handles are valid to destroy.
        self.source = None;
        unsafe {
            self.device.destroy_buffer(self.upload_buffer, None);
            self.device.free_memory(self.upload_memory, None);
            self.upload_buffer = vk::Buffer::null();
            self.upload_memory = vk::DeviceMemory::null();
            for semaphore in self.presented.drain(..) {
                self.device.destroy_semaphore(semaphore, None);
            }
            self.images.clear();
            self.swapchain_api.destroy_swapchain(self.swapchain, None);
            self.swapchain = vk::SwapchainKHR::null();
        }
    }
}

impl Drop for Renderer {
    fn drop(&mut self) {
        unsafe {
            let _ = self.device.device_wait_idle();
            self.destroy_swapchain();
            self.mesh.destroy(&self.device);
            self.atlas.destroy(&self.device);
            self.device.destroy_fence(self.fence, None);
            self.device.destroy_semaphore(self.acquired, None);
            self.device.destroy_command_pool(self.command_pool, None);
            self.device.destroy_pipeline(self.pipeline, None);
            self.device
                .destroy_pipeline_layout(self.pipeline_layout, None);
            self.device
                .destroy_descriptor_pool(self.descriptor_pool, None);
            self.device
                .destroy_descriptor_set_layout(self.descriptor_layout, None);
        }
    }
}

fn surface_format(formats: &[vk::SurfaceFormatKHR]) -> Option<vk::SurfaceFormatKHR> {
    for preferred in [
        vk::Format::B8G8R8A8_SRGB,
        vk::Format::R8G8B8A8_SRGB,
        vk::Format::B8G8R8A8_UNORM,
        vk::Format::R8G8B8A8_UNORM,
    ] {
        if let Some(format) = formats.iter().find(|format| {
            (format.format == preferred || format.format == vk::Format::UNDEFINED)
                && format.color_space == vk::ColorSpaceKHR::SRGB_NONLINEAR
        }) {
            return Some(vk::SurfaceFormatKHR {
                format: preferred,
                color_space: format.color_space,
            });
        }
    }
    None
}
