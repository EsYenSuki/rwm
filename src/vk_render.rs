//! Vulkan implementation of the small GL-compatibility subset used by rwm's
//! glyph/icon/quad/bloom renderers.
//!
//! All calls made through [`crate::gl_api`] and [`crate::gl::CompatGl`] land
//! here when `--vulkan` is active. Draw operations are recorded as an ordered
//! list of clears and textured/coloured quad batches, then submitted into the
//! shared DMA-BUF Vulkan image in [`submit_frame`]. No GL context or EGL
//! surface is involved.

#![allow(non_snake_case, dead_code)]

use std::collections::{HashMap, HashSet};
use std::error::Error;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::ptr;
use std::sync::{Arc, Condvar, Mutex, OnceLock, mpsc};

use ash::vk;

use crate::vk::{VkSurface, core};

pub type Result<T = ()> = std::result::Result<T, Box<dyn Error>>;

const VERTEX_SHADER_SPV: &[u8] = include_bytes!("shaders/quad.vert.spv");
const FRAGMENT_SHADER_SPV: &[u8] = include_bytes!("shaders/quad.frag.spv");

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Vertex {
    x: f32,
    y: f32,
    u: f32,
    v: f32,
    r: f32,
    g: f32,
    b: f32,
    a: f32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Push {
    mvp: [f32; 16],
    texel: [f32; 2],
    kind: u32,
    tex_flags: u32,
}

const NO_BLEND: BlendKey = BlendKey {
    src: vk::BlendFactor::ONE,
    dst: vk::BlendFactor::ZERO,
    src_a: vk::BlendFactor::ONE,
    dst_a: vk::BlendFactor::ZERO,
};

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct BlendKey {
    src: vk::BlendFactor,
    dst: vk::BlendFactor,
    src_a: vk::BlendFactor,
    dst_a: vk::BlendFactor,
}

struct PipelineSet {
    layout: vk::PipelineLayout,
    desc_layout: vk::DescriptorSetLayout,
    vs: vk::ShaderModule,
    fs: vk::ShaderModule,
    pipelines: HashMap<BlendKey, vk::Pipeline>,
}

impl PipelineSet {
    fn pipeline(&mut self, c: &ash::Device, key: BlendKey) -> Result<vk::Pipeline> {
        if let Some(p) = self.pipelines.get(&key) {
            return Ok(*p);
        }
        let rp = core()?.render_pass;
        let p = make_blend_pipeline(c, key, self.layout, rp, self.vs, self.fs)?;
        self.pipelines.insert(key, p);
        Ok(p)
    }
}

struct VkTexture {
    image: vk::Image,
    view: vk::ImageView,
    memory: vk::DeviceMemory,
    sampler: vk::Sampler,
    desc: vk::DescriptorSet,
    width: u32,
    height: u32,
    linear: bool,
    render_target: bool,
    vk_fb: vk::Framebuffer,
}

struct FramebufferInfo {
    tex: u32,
    width: u32,
    height: u32,
    vk_fb: vk::Framebuffer,
}

#[derive(Clone, Copy)]
struct Target {
    image: vk::Image,
    fb: vk::Framebuffer,
    width: u32,
    height: u32,
}

enum Op {
    Clear {
        target: Target,
        color: [f32; 4],
    },
    Draw {
        target: Target,
        vertices: Vec<Vertex>,
        tex: u32,
        blend: BlendKey,
        mvp: [f32; 16],
        scissor: Option<[i32; 4]>,
        blur_kind: u32,
        texel: [f32; 2],
    },
}

struct Renderer {
    surface: *const VkSurface,
    pipelines: PipelineSet,
    desc_pool: vk::DescriptorPool,
    vbo: vk::Buffer,
    vbo_mem: vk::DeviceMemory,
    vbo_size: u64,
    vbo_used: u64,
    vbo_ptr: *mut u8,
    cmd_pool: vk::CommandPool,
    cmd: vk::CommandBuffer,
    fence: vk::Fence,
    textures: HashMap<u32, VkTexture>,
    next_tex: u32,
    framebuffers: HashMap<u32, FramebufferInfo>,
    dead_framebuffers: Vec<vk::Framebuffer>,
    next_fb: u32,
    ops: Vec<Op>,
    // current GL-like state
    bound_tex: u32,
    tex_enabled: bool,
    blend_enabled: bool,
    bound_fb: u32,
    projection: [f32; 16],
    modelview: [f32; 16],
    matrix_mode: u32,
    proj_stack: Vec<[f32; 16]>,
    mv_stack: Vec<[f32; 16]>,
    color: [f32; 4],
    uv: [f32; 2],
    pending: Vec<Vertex>,
    scissor_box: [i32; 4],
    scissor_enabled: bool,
    blend: BlendKey,
    program: u32,
    texel: [f32; 2],
    mode: u32,
    clear_color: [f32; 4],
    viewport_w: u32,
    viewport_h: u32,
    dummy_desc: vk::DescriptorSet,
    /// Images written by the previous submission, so the next command buffer
    /// can insert a memory dependency without a global ALL_COMMANDS barrier.
    prev_written: HashSet<vk::Image>,
}

// The surface pointer refers to a live `VkSurface` owned by the single
// renderer thread; all access to `Renderer` is serialized by this mutex.
unsafe impl Send for Renderer {}

static RENDER: OnceLock<Mutex<Option<Renderer>>> = OnceLock::new();

fn with<R>(f: impl FnOnce(&mut Renderer) -> R) -> R {
    let mut guard = RENDER.get_or_init(|| Mutex::new(None)).lock().unwrap();
    let renderer = guard.as_mut().expect("Vulkan renderer not initialized");
    f(renderer)
}

fn try_with<R>(f: impl FnOnce(&mut Renderer) -> R) -> Option<R> {
    let mut guard = RENDER.get_or_init(|| Mutex::new(None)).lock().unwrap();
    guard.as_mut().map(f)
}

fn clear_op(r: &mut Renderer, blend: BlendKey) {
    if !r.pending.is_empty() {
        let blur_kind = if r.program != 0 { 1 + r.mode.min(1) } else { 0 };
        let vertices = std::mem::take(&mut r.pending);
        if let Ok(target) = current_target(r) {
            r.ops.push(Op::Draw {
                target,
                vertices,
                tex: if r.tex_enabled { r.bound_tex } else { 0 },
                blend: if r.blend_enabled { blend } else { NO_BLEND },
                mvp: mat_mul(r.projection, r.modelview),
                scissor: if r.scissor_enabled { Some(r.scissor_box) } else { None },
                blur_kind,
                texel: r.texel,
            });
        }
    }
}

fn blend_key_from_gl(src: u32, dst: u32, src_a: u32, dst_a: u32) -> BlendKey {
    fn factor(v: u32) -> vk::BlendFactor {
        match v {
            0 => vk::BlendFactor::ZERO,
            1 => vk::BlendFactor::ONE,
            0x0302 => vk::BlendFactor::SRC_ALPHA,
            0x0303 => vk::BlendFactor::ONE_MINUS_SRC_ALPHA,
            0x0300 => vk::BlendFactor::SRC_COLOR,
            0x0304 => vk::BlendFactor::DST_COLOR,
            0x0306 => vk::BlendFactor::DST_ALPHA,
            0x0307 => vk::BlendFactor::ONE_MINUS_DST_ALPHA,
            _ => vk::BlendFactor::ONE,
        }
    }
    BlendKey {
        src: factor(src),
        dst: factor(dst),
        src_a: factor(src_a),
        dst_a: factor(dst_a),
    }
}

fn mat_identity() -> [f32; 16] {
    [
        1.0, 0.0, 0.0, 0.0,
        0.0, 1.0, 0.0, 0.0,
        0.0, 0.0, 1.0, 0.0,
        0.0, 0.0, 0.0, 1.0,
    ]
}

fn mat_mul(a: [f32; 16], b: [f32; 16]) -> [f32; 16] {
    let mut out = [0.0; 16];
    for c in 0..4 {
        for row in 0..4 {
            out[c * 4 + row] = (0..4).map(|k| a[k * 4 + row] * b[c * 4 + k]).sum();
        }
    }
    out
}

/// Orthographic matrix with GL's top-left screen origin mapped onto Vulkan's
/// top-left framebuffer origin (NDC y = -1 at the top).
fn mat_ortho(l: f32, r: f32, b: f32, t: f32, n: f32, f: f32) -> [f32; 16] {
    [
        2.0 / (r - l), 0.0, 0.0, 0.0,
        0.0, -2.0 / (t - b), 0.0, 0.0,
        0.0, 0.0, 1.0 / (f - n), 0.0,
        -(r + l) / (r - l), (t + b) / (t - b), -n / (f - n), 1.0,
    ]
}

fn mat_translate(x: f32, y: f32, z: f32) -> [f32; 16] {
    let mut m = mat_identity();
    m[12] = x;
    m[13] = y;
    m[14] = z;
    m
}

fn mat_scale(x: f32, y: f32, z: f32) -> [f32; 16] {
    let mut m = mat_identity();
    m[0] = x;
    m[5] = y;
    m[10] = z;
    m
}

fn make_shader_module(c: &ash::Device, spv: &[u8]) -> Result<vk::ShaderModule> {
    // SPIR-V words must be 4-byte aligned; include_bytes! has alignment 1.
    let words: Vec<u32> = spv
        .chunks_exact(4)
        .map(|c| u32::from_le_bytes(c.try_into().unwrap()))
        .collect();
    unsafe {
        let info = vk::ShaderModuleCreateInfo::default().code(&words);
        Ok(c.create_shader_module(&info, None)?)
    }
}

fn make_blend_pipeline(
    c: &ash::Device,
    blend: BlendKey,
    layout: vk::PipelineLayout,
    rp: vk::RenderPass,
    vs: vk::ShaderModule,
    fs: vk::ShaderModule,
) -> Result<vk::Pipeline> {
    let stages = [
        vk::PipelineShaderStageCreateInfo::default()
            .stage(vk::ShaderStageFlags::VERTEX)
            .module(vs)
            .name(c"main"),
        vk::PipelineShaderStageCreateInfo::default()
            .stage(vk::ShaderStageFlags::FRAGMENT)
            .module(fs)
            .name(c"main"),
    ];
    let bindings = [
        vk::VertexInputBindingDescription::default()
            .binding(0)
            .stride(std::mem::size_of::<Vertex>() as u32)
            .input_rate(vk::VertexInputRate::VERTEX),
    ];
    let attrs = [
        vk::VertexInputAttributeDescription::default()
            .binding(0)
            .location(0)
            .format(vk::Format::R32G32_SFLOAT)
            .offset(0),
        vk::VertexInputAttributeDescription::default()
            .binding(0)
            .location(1)
            .format(vk::Format::R32G32_SFLOAT)
            .offset(8),
        vk::VertexInputAttributeDescription::default()
            .binding(0)
            .location(2)
            .format(vk::Format::R32G32B32A32_SFLOAT)
            .offset(16),
    ];
    let vi = vk::PipelineVertexInputStateCreateInfo::default()
        .vertex_binding_descriptions(&bindings)
        .vertex_attribute_descriptions(&attrs);
    let ia = vk::PipelineInputAssemblyStateCreateInfo::default()
        .topology(vk::PrimitiveTopology::TRIANGLE_LIST);
    let vp = vk::PipelineViewportStateCreateInfo::default()
        .viewport_count(1)
        .scissor_count(1);
    let rs = vk::PipelineRasterizationStateCreateInfo::default()
        .polygon_mode(vk::PolygonMode::FILL)
        .cull_mode(vk::CullModeFlags::NONE)
        .front_face(vk::FrontFace::CLOCKWISE)
        .line_width(1.0);
    let ms = vk::PipelineMultisampleStateCreateInfo::default()
        .rasterization_samples(vk::SampleCountFlags::TYPE_1);
    let ds = vk::PipelineDepthStencilStateCreateInfo::default();
    let color_attach = [vk::PipelineColorBlendAttachmentState::default()
        .blend_enable(true)
        .src_color_blend_factor(blend.src)
        .dst_color_blend_factor(blend.dst)
        .color_blend_op(vk::BlendOp::ADD)
        .src_alpha_blend_factor(blend.src_a)
        .dst_alpha_blend_factor(blend.dst_a)
        .alpha_blend_op(vk::BlendOp::ADD)
        .color_write_mask(vk::ColorComponentFlags::RGBA)];
    let cb = vk::PipelineColorBlendStateCreateInfo::default().attachments(&color_attach);
    let info = vk::GraphicsPipelineCreateInfo::default()
        .stages(&stages)
        .vertex_input_state(&vi)
        .input_assembly_state(&ia)
        .viewport_state(&vp)
        .rasterization_state(&rs)
        .multisample_state(&ms)
        .depth_stencil_state(&ds)
        .color_blend_state(&cb)
        .layout(layout)
        .render_pass(rp)
        .subpass(0);
    let mut result = unsafe { c.create_graphics_pipelines(vk::PipelineCache::null(), &[info], None) }
        .map_err(|(_, err)| err)?;
    Ok(result.remove(0))
}

fn make_pipelines(
    c: &ash::Device,
    desc_layout: vk::DescriptorSetLayout,
    rp: vk::RenderPass,
) -> Result<PipelineSet> {
    let vs = make_shader_module(c, VERTEX_SHADER_SPV)?;
    let fs = make_shader_module(c, FRAGMENT_SHADER_SPV)?;
    let pc_range = [vk::PushConstantRange::default()
        .stage_flags(vk::ShaderStageFlags::VERTEX | vk::ShaderStageFlags::FRAGMENT)
        .offset(0)
        .size(std::mem::size_of::<Push>() as u32)];
    let layout = unsafe {
        c.create_pipeline_layout(
            &vk::PipelineLayoutCreateInfo::default()
                .set_layouts(std::slice::from_ref(&desc_layout))
                .push_constant_ranges(&pc_range),
            None,
        )?
    };

    let key = BlendKey {
        src: vk::BlendFactor::ONE,
        dst: vk::BlendFactor::ONE_MINUS_SRC_ALPHA,
        src_a: vk::BlendFactor::ONE,
        dst_a: vk::BlendFactor::ONE_MINUS_SRC_ALPHA,
    };
    let mut pipelines = HashMap::new();
    for k in [
        key,
        NO_BLEND,
        BlendKey {
            src: vk::BlendFactor::SRC_ALPHA,
            dst: vk::BlendFactor::ONE_MINUS_SRC_ALPHA,
            src_a: vk::BlendFactor::ONE,
            dst_a: vk::BlendFactor::ONE_MINUS_SRC_ALPHA,
        },
        BlendKey {
            src: vk::BlendFactor::SRC_ALPHA,
            dst: vk::BlendFactor::ONE_MINUS_SRC_ALPHA,
            src_a: vk::BlendFactor::SRC_ALPHA,
            dst_a: vk::BlendFactor::ONE_MINUS_SRC_ALPHA,
        },
    ] {
        pipelines.insert(k, make_blend_pipeline(c, k, layout, rp, vs, fs)?);
    }
    Ok(PipelineSet {
        layout,
        desc_layout,
        vs,
        fs,
        pipelines,
    })
}

fn init(surface: &VkSurface) -> Result<Renderer> {
    let c = &core()?.device;
    let desc_layout = unsafe {
        c.create_descriptor_set_layout(
            &vk::DescriptorSetLayoutCreateInfo::default().bindings(&[
                vk::DescriptorSetLayoutBinding::default()
                    .binding(0)
                    .descriptor_type(vk::DescriptorType::COMBINED_IMAGE_SAMPLER)
                    .descriptor_count(1)
                    .stage_flags(vk::ShaderStageFlags::FRAGMENT),
            ]),
            None,
        )?
    };
    let desc_pool = unsafe {
        c.create_descriptor_pool(
            &vk::DescriptorPoolCreateInfo::default()
                .max_sets(16384)
                .pool_sizes(&[vk::DescriptorPoolSize::default()
                    .ty(vk::DescriptorType::COMBINED_IMAGE_SAMPLER)
                    .descriptor_count(16384)]),
            None,
        )?
    };
    let pipelines = make_pipelines(c, desc_layout, core()?.render_pass)?;

    // A dummy descriptor must always be bound when we draw untextured quads.
    // Pipeline layout declares a set at binding 0 for all draws, and the shader
    // only samples when kind != 0 and tex_flags has bit 0 set.
    let dummy_image = unsafe {
        c.create_image(
            &vk::ImageCreateInfo::default()
                .image_type(vk::ImageType::TYPE_2D)
                .format(vk::Format::B8G8R8A8_UNORM)
                .extent(vk::Extent3D { width: 1, height: 1, depth: 1 })
                .mip_levels(1)
                .array_layers(1)
                .samples(vk::SampleCountFlags::TYPE_1)
                .tiling(vk::ImageTiling::OPTIMAL)
                .usage(vk::ImageUsageFlags::SAMPLED | vk::ImageUsageFlags::TRANSFER_DST)
                .initial_layout(vk::ImageLayout::UNDEFINED),
            None,
        )?
    };
    let dummy_req = unsafe { c.get_image_memory_requirements(dummy_image) };
    let dummy_memory = unsafe {
        let mem = c.allocate_memory(
            &vk::MemoryAllocateInfo::default()
                .allocation_size(dummy_req.size)
                .memory_type_index(core()?.find_memory_type(dummy_req.memory_type_bits, vk::MemoryPropertyFlags::empty())?),
            None,
        )?;
        c.bind_image_memory(dummy_image, mem, 0)?;
        mem
    };
    let dummy_view = unsafe {
        c.create_image_view(
            &vk::ImageViewCreateInfo::default()
                .image(dummy_image)
                .view_type(vk::ImageViewType::TYPE_2D)
                .format(vk::Format::B8G8R8A8_UNORM)
                .subresource_range(vk::ImageSubresourceRange {
                    aspect_mask: vk::ImageAspectFlags::COLOR,
                    base_mip_level: 0,
                    level_count: 1,
                    base_array_layer: 0,
                    layer_count: 1,
                }),
            None,
        )?
    };
    let dummy_sampler = unsafe {
        c.create_sampler(
            &vk::SamplerCreateInfo::default()
                .mag_filter(vk::Filter::NEAREST)
                .min_filter(vk::Filter::NEAREST)
                .address_mode_u(vk::SamplerAddressMode::CLAMP_TO_EDGE)
                .address_mode_v(vk::SamplerAddressMode::CLAMP_TO_EDGE)
                .address_mode_w(vk::SamplerAddressMode::CLAMP_TO_EDGE),
            None,
        )?
    };
    let dummy_desc = unsafe {
        let sets = c.allocate_descriptor_sets(
            &vk::DescriptorSetAllocateInfo::default()
                .descriptor_pool(desc_pool)
                .set_layouts(std::slice::from_ref(&desc_layout)),
        )?;
        let set = sets[0];
        let info = [vk::DescriptorImageInfo::default()
            .sampler(dummy_sampler)
            .image_view(dummy_view)
            .image_layout(vk::ImageLayout::GENERAL)];
        c.update_descriptor_sets(
            &[vk::WriteDescriptorSet::default()
                .dst_set(set)
                .dst_binding(0)
                .descriptor_type(vk::DescriptorType::COMBINED_IMAGE_SAMPLER)
                .image_info(&info)],
            &[],
        );
        // Transition dummy image to GENERAL so it is valid for sampling.
        let pool = c.create_command_pool(
            &vk::CommandPoolCreateInfo::default().queue_family_index(core()?.queue_family),
            None,
        )?;
        let cmd = c.allocate_command_buffers(
            &vk::CommandBufferAllocateInfo::default().command_pool(pool).command_buffer_count(1).level(vk::CommandBufferLevel::PRIMARY),
        )?[0];
        let fence = c.create_fence(&vk::FenceCreateInfo::default(), None)?;
        c.begin_command_buffer(cmd, &vk::CommandBufferBeginInfo::default().flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT))?;
        c.cmd_pipeline_barrier(
            cmd,
            vk::PipelineStageFlags::TOP_OF_PIPE,
            vk::PipelineStageFlags::FRAGMENT_SHADER,
            vk::DependencyFlags::empty(),
            &[],
            &[],
            &[vk::ImageMemoryBarrier::default()
                .src_access_mask(vk::AccessFlags::empty())
                .dst_access_mask(vk::AccessFlags::SHADER_READ)
                .old_layout(vk::ImageLayout::UNDEFINED)
                .new_layout(vk::ImageLayout::GENERAL)
                .image(dummy_image)
                .subresource_range(vk::ImageSubresourceRange {
                    aspect_mask: vk::ImageAspectFlags::COLOR,
                    base_mip_level: 0,
                    level_count: 1,
                    base_array_layer: 0,
                    layer_count: 1,
                })],
        );
        c.end_command_buffer(cmd)?;
        c.queue_submit(core()?.queue, &[vk::SubmitInfo::default().command_buffers(std::slice::from_ref(&cmd))], fence)?;
        c.wait_for_fences(&[fence], true, u64::MAX)?;
        c.destroy_fence(fence, None);
        c.free_command_buffers(pool, &[cmd]);
        c.destroy_command_pool(pool, None);
        // keep dummy resources alive for process lifetime (leak is fine for singleton)
        let _ = (dummy_image, dummy_memory);
        let _ = dummy_view;
        let _ = dummy_sampler;
        set
    };

    let vbo_size = 8 * 1024 * 1024;
    let vbo_info = vk::BufferCreateInfo::default()
        .size(vbo_size)
        .usage(vk::BufferUsageFlags::VERTEX_BUFFER)
        .sharing_mode(vk::SharingMode::EXCLUSIVE);
    let vbo = unsafe { c.create_buffer(&vbo_info, None)? };
    let req = unsafe { c.get_buffer_memory_requirements(vbo) };
    let mt = core()?.find_memory_type(
        req.memory_type_bits,
        vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT,
    )?;
    let vbo_mem = unsafe {
        let mem = c.allocate_memory(
            &vk::MemoryAllocateInfo::default()
                .allocation_size(req.size)
                .memory_type_index(mt),
            None,
        )?;
        c.bind_buffer_memory(vbo, mem, 0)?;
        mem
    };
    // One persistent coherent map avoids map/unmap on every quad batch; the
    // Vulkan renderer is single-threaded and always waits on its fence before
    // reusing vertex bytes.
    let vbo_ptr = unsafe { c.map_memory(vbo_mem, 0, vbo_size, vk::MemoryMapFlags::empty())? as *mut u8 };

    let cmd_pool = unsafe {
        c.create_command_pool(
            &vk::CommandPoolCreateInfo::default()
                .queue_family_index(core()?.queue_family)
                .flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER),
            None,
        )?
    };
    let cmd = unsafe {
        c.allocate_command_buffers(
            &vk::CommandBufferAllocateInfo::default()
                .command_pool(cmd_pool)
                .level(vk::CommandBufferLevel::PRIMARY)
                .command_buffer_count(1),
        )?[0]
    };
    let fence = unsafe {
        c.create_fence(
            &vk::FenceCreateInfo::default().flags(vk::FenceCreateFlags::SIGNALED),
            None,
        )?
    };

    Ok(Renderer {
        surface,
        pipelines,
        desc_pool,
        vbo,
        vbo_mem,
        vbo_size,
        vbo_used: 0,
        vbo_ptr,
        cmd_pool,
        cmd,
        fence,
        textures: HashMap::new(),
        next_tex: 1,
        framebuffers: HashMap::new(),
        dead_framebuffers: Vec::new(),
        next_fb: 1,
        ops: Vec::new(),
        bound_tex: 0,
        tex_enabled: false,
        blend_enabled: false,
        bound_fb: 0,
        projection: mat_identity(),
        modelview: mat_identity(),
        matrix_mode: 0x1700,
        proj_stack: Vec::new(),
        mv_stack: Vec::new(),
        color: [1.0; 4],
        uv: [0.0; 2],
        pending: Vec::new(),
        scissor_box: [0; 4],
        scissor_enabled: false,
        blend: BlendKey {
            src: vk::BlendFactor::ONE,
            dst: vk::BlendFactor::ONE_MINUS_SRC_ALPHA,
            src_a: vk::BlendFactor::ONE,
            dst_a: vk::BlendFactor::ONE_MINUS_SRC_ALPHA,
        },
        program: 0,
        texel: [0.0; 2],
        mode: 0,
        clear_color: [0.0; 4],
        viewport_w: surface.width,
        viewport_h: surface.height,
        dummy_desc,
        prev_written: HashSet::new(),
    })
}

pub(crate) fn set_surface(surface: &VkSurface) {
    let mut guard = RENDER.get_or_init(|| Mutex::new(None)).lock().unwrap();
    match guard.as_mut() {
        Some(r) => {
            r.surface = surface;
            r.viewport_w = surface.width;
            r.viewport_h = surface.height;
        }
        None => {
            *guard = Some(init(surface).expect("init Vulkan renderer"));
        }
    }
}

pub(crate) fn end_frame_before_surface_drop() {
    let _ = submit_frame();
    // Wait for GPU work to finish before the surface's Vulkan objects are destroyed.
    // submit_frame() queues work but does not wait for completion.
    frame_busy_wait();
    if let Ok(c) = core() {
        let _ = unsafe { c.device.device_wait_idle() };
    }
    let mut guard = RENDER.get_or_init(|| Mutex::new(None)).lock().unwrap();
    if let Some(r) = guard.as_mut() {
        r.surface = ptr::null();
        if let Ok(c) = core() {
            unsafe {
                for fb in r.dead_framebuffers.drain(..) {
                    c.device.destroy_framebuffer(fb, None);
                }
            }
        }
    }
}

fn current_target(r: &Renderer) -> Result<Target> {
    if r.bound_fb == 0 {
        let s = unsafe { &*r.surface };
        return Ok(Target { image: s.image, fb: s.framebuffer, width: s.width, height: s.height });
    }
    let fb = r.framebuffers.get(&r.bound_fb).ok_or("Vulkan framebuffer handle not found")?;
    let tex = r.textures.get(&fb.tex).ok_or("Vulkan framebuffer texture not found")?;
    Ok(Target { image: tex.image, fb: tex.vk_fb, width: fb.width, height: fb.height })
}

fn upload_texture(
    r: &mut Renderer,
    id: u32,
    width: u32,
    height: u32,
    pixels: Option<&[u8]>, // RGBA or BGRA bytes, len = w*h*4
    bgra_input: bool,
    linear: bool,
) -> Result<()> {
    frame_busy_wait();
    let c = &core()?.device;
    let format = vk::Format::B8G8R8A8_UNORM;
    let image_info = vk::ImageCreateInfo::default()
        .image_type(vk::ImageType::TYPE_2D)
        .format(format)
        .extent(vk::Extent3D {
            width,
            height,
            depth: 1,
        })
        .mip_levels(1)
        .array_layers(1)
        .samples(vk::SampleCountFlags::TYPE_1)
        .tiling(vk::ImageTiling::OPTIMAL)
        .usage(vk::ImageUsageFlags::COLOR_ATTACHMENT
            | vk::ImageUsageFlags::SAMPLED
            | vk::ImageUsageFlags::TRANSFER_DST)
        .sharing_mode(vk::SharingMode::EXCLUSIVE)
        .initial_layout(vk::ImageLayout::UNDEFINED);
    let image = unsafe { c.create_image(&image_info, None)? };
    let req = unsafe { c.get_image_memory_requirements(image) };
    let mt = core()?.find_memory_type(req.memory_type_bits, vk::MemoryPropertyFlags::empty())?;
    let memory = unsafe {
        c.allocate_memory(
            &vk::MemoryAllocateInfo::default()
                .allocation_size(req.size)
                .memory_type_index(mt),
            None,
        )?
    };
    unsafe { c.bind_image_memory(image, memory, 0)? };
    let view = unsafe {
        c.create_image_view(
            &vk::ImageViewCreateInfo::default()
                .image(image)
                .view_type(vk::ImageViewType::TYPE_2D)
                .format(format)
                .subresource_range(vk::ImageSubresourceRange {
                    aspect_mask: vk::ImageAspectFlags::COLOR,
                    base_mip_level: 0,
                    level_count: 1,
                    base_array_layer: 0,
                    layer_count: 1,
                }),
            None,
        )?
    };
    let sampler = unsafe {
        c.create_sampler(
            &vk::SamplerCreateInfo::default()
                .mag_filter(if linear {
                    vk::Filter::LINEAR
                } else {
                    vk::Filter::NEAREST
                })
                .min_filter(if linear {
                    vk::Filter::LINEAR
                } else {
                    vk::Filter::NEAREST
                })
                .address_mode_u(vk::SamplerAddressMode::CLAMP_TO_EDGE)
                .address_mode_v(vk::SamplerAddressMode::CLAMP_TO_EDGE)
                .address_mode_w(vk::SamplerAddressMode::CLAMP_TO_EDGE)
                .unnormalized_coordinates(false),
            None,
        )?
    };
    let desc = unsafe {
        let sets = c.allocate_descriptor_sets(
            &vk::DescriptorSetAllocateInfo::default()
                .descriptor_pool(r.desc_pool)
                .set_layouts(std::slice::from_ref(&r.pipelines.desc_layout)),
        )?[0];
        let info = [vk::DescriptorImageInfo::default()
            .sampler(sampler)
            .image_view(view)
            .image_layout(vk::ImageLayout::GENERAL)];
        c.update_descriptor_sets(
            &[vk::WriteDescriptorSet::default()
                .dst_set(sets)
                .dst_binding(0)
                .descriptor_type(vk::DescriptorType::COMBINED_IMAGE_SAMPLER)
                .image_info(&info)],
            &[],
        );
        sets
    };
    let vk_fb = unsafe {
        c.create_framebuffer(
            &vk::FramebufferCreateInfo::default()
                .render_pass(core()?.render_pass)
                .attachments(std::slice::from_ref(&view))
                .width(width)
                .height(height)
                .layers(1),
            None,
        )?
    };
    if let Some(src) = pixels && !src.is_empty() {
        let size = src.len() as u64;
        let buf = unsafe {
            c.create_buffer(
                &vk::BufferCreateInfo::default()
                    .size(size)
                    .usage(vk::BufferUsageFlags::TRANSFER_SRC)
                    .sharing_mode(vk::SharingMode::EXCLUSIVE),
                None,
            )?
        };
        let req = unsafe { c.get_buffer_memory_requirements(buf) };
        let mt = core()?.find_memory_type(
            req.memory_type_bits,
            vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT,
        )?;
        let mem = unsafe {
            c.allocate_memory(
                &vk::MemoryAllocateInfo::default()
                    .allocation_size(req.size)
                    .memory_type_index(mt),
                None,
            )?
        };
        unsafe {
            c.bind_buffer_memory(buf, mem, 0)?;
            let dst = c.map_memory(mem, 0, size, vk::MemoryMapFlags::empty())?;
            let rgba = src.as_ptr();
            let out = dst as *mut u8;
            // Vulkan B8G8R8A8_UNORM matches XRender ARGB32 on little-endian.
            // GL_BGRA uploads are already in that byte order; RGBA needs R/B swap.
            if bgra_input {
                std::ptr::copy_nonoverlapping(rgba, out, src.len());
            } else {
                for i in (0..src.len()).step_by(4) {
                    *out.add(i) = *rgba.add(i + 2);
                    *out.add(i + 1) = *rgba.add(i + 1);
                    *out.add(i + 2) = *rgba.add(i);
                    *out.add(i + 3) = *rgba.add(i + 3);
                }
            }
            c.unmap_memory(mem);
        }
        let fence = unsafe {
            c.create_fence(&vk::FenceCreateInfo::default(), None)?
        };
        let copy_cmd = unsafe {
            c.allocate_command_buffers(
                &vk::CommandBufferAllocateInfo::default()
                    .command_pool(r.cmd_pool)
                    .level(vk::CommandBufferLevel::PRIMARY)
                    .command_buffer_count(1),
            )?[0]
        };
        unsafe {
            c.begin_command_buffer(copy_cmd, &vk::CommandBufferBeginInfo::default()
                .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT))?;
            c.cmd_pipeline_barrier(
                copy_cmd,
                vk::PipelineStageFlags::TOP_OF_PIPE,
                vk::PipelineStageFlags::TRANSFER,
                vk::DependencyFlags::empty(),
                &[],
                &[],
                &[vk::ImageMemoryBarrier::default()
                    .src_access_mask(vk::AccessFlags::empty())
                    .dst_access_mask(vk::AccessFlags::TRANSFER_WRITE)
                    .old_layout(vk::ImageLayout::UNDEFINED)
                    .new_layout(vk::ImageLayout::GENERAL)
                    .image(image)
                    .subresource_range(vk::ImageSubresourceRange {
                        aspect_mask: vk::ImageAspectFlags::COLOR,
                        base_mip_level: 0,
                        level_count: 1,
                        base_array_layer: 0,
                        layer_count: 1,
                    })],
            );
            let region = [vk::BufferImageCopy::default()
                .buffer_offset(0)
                .buffer_row_length(0)
                .buffer_image_height(0)
                .image_subresource(vk::ImageSubresourceLayers {
                    aspect_mask: vk::ImageAspectFlags::COLOR,
                    mip_level: 0,
                    base_array_layer: 0,
                    layer_count: 1,
                })
                .image_extent(vk::Extent3D { width, height, depth: 1 })];
            c.cmd_copy_buffer_to_image(
                copy_cmd,
                buf,
                image,
                vk::ImageLayout::GENERAL,
                &region,
            );
            c.cmd_pipeline_barrier(
                copy_cmd,
                vk::PipelineStageFlags::TRANSFER,
                vk::PipelineStageFlags::FRAGMENT_SHADER
                    | vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT,
                vk::DependencyFlags::empty(),
                &[],
                &[],
                &[vk::ImageMemoryBarrier::default()
                    .src_access_mask(vk::AccessFlags::TRANSFER_WRITE)
                    .dst_access_mask(vk::AccessFlags::SHADER_READ | vk::AccessFlags::COLOR_ATTACHMENT_READ | vk::AccessFlags::COLOR_ATTACHMENT_WRITE)
                    .old_layout(vk::ImageLayout::GENERAL)
                    .new_layout(vk::ImageLayout::GENERAL)
                    .image(image)
                    .subresource_range(vk::ImageSubresourceRange {
                        aspect_mask: vk::ImageAspectFlags::COLOR,
                        base_mip_level: 0,
                        level_count: 1,
                        base_array_layer: 0,
                        layer_count: 1,
                    })],
            );
            c.end_command_buffer(copy_cmd)?;
            c.queue_submit(
                core()?.queue,
                &[vk::SubmitInfo::default().command_buffers(std::slice::from_ref(&copy_cmd))],
                fence,
            )?;
            c.wait_for_fences(&[fence], true, u64::MAX)?;
            c.destroy_fence(fence, None);
            c.free_command_buffers(r.cmd_pool, &[copy_cmd]);
            c.destroy_buffer(buf, None);
            c.free_memory(mem, None);
        }
    } else {
        // Render-target / empty texture: transition UNDEFINED -> GENERAL.
        let fence = unsafe { c.create_fence(&vk::FenceCreateInfo::default(), None)? };
        let cmd = unsafe {
            c.allocate_command_buffers(
                &vk::CommandBufferAllocateInfo::default()
                    .command_pool(r.cmd_pool)
                    .level(vk::CommandBufferLevel::PRIMARY)
                    .command_buffer_count(1),
            )?[0]
        };
        unsafe {
            c.begin_command_buffer(cmd, &vk::CommandBufferBeginInfo::default()
                .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT))?;
            c.cmd_pipeline_barrier(
                cmd,
                vk::PipelineStageFlags::TOP_OF_PIPE,
                vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT
                    | vk::PipelineStageFlags::FRAGMENT_SHADER
                    | vk::PipelineStageFlags::TRANSFER,
                vk::DependencyFlags::empty(),
                &[],
                &[],
                &[vk::ImageMemoryBarrier::default()
                    .src_access_mask(vk::AccessFlags::empty())
                    .dst_access_mask(vk::AccessFlags::COLOR_ATTACHMENT_READ
                        | vk::AccessFlags::COLOR_ATTACHMENT_WRITE
                        | vk::AccessFlags::SHADER_READ
                        | vk::AccessFlags::TRANSFER_WRITE)
                    .old_layout(vk::ImageLayout::UNDEFINED)
                    .new_layout(vk::ImageLayout::GENERAL)
                    .image(image)
                    .subresource_range(vk::ImageSubresourceRange {
                        aspect_mask: vk::ImageAspectFlags::COLOR,
                        base_mip_level: 0,
                        level_count: 1,
                        base_array_layer: 0,
                        layer_count: 1,
                    })],
            );
            c.end_command_buffer(cmd)?;
            c.queue_submit(core()?.queue, &[vk::SubmitInfo::default().command_buffers(std::slice::from_ref(&cmd))], fence)?;
            c.wait_for_fences(&[fence], true, u64::MAX)?;
            c.destroy_fence(fence, None);
            c.free_command_buffers(r.cmd_pool, &[cmd]);
        }
    }

    if let Some(old) = r.textures.insert(
        id,
        VkTexture {
            image,
            view,
            memory,
            sampler,
            desc,
            width,
            height,
            linear,
            render_target: pixels.is_none(),
            vk_fb,
        },
    ) {
        unsafe {
            if old.vk_fb != vk::Framebuffer::null() {
                c.destroy_framebuffer(old.vk_fb, None);
            }
            let _ = c.free_descriptor_sets(r.desc_pool, std::slice::from_ref(&old.desc));
            c.destroy_sampler(old.sampler, None);
            c.destroy_image_view(old.view, None);
            c.destroy_image(old.image, None);
            c.free_memory(old.memory, None);
        }
    }
    Ok(())
}

/// Targeted image memory barrier: only the named images and the relevant
/// pipeline stages are synchronized. A global `ALL_COMMANDS` barrier on every
/// quad stalls the whole GPU and is what makes multi-pass bloom stutter.
fn image_barriers(
    c: &ash::Device,
    cmd: vk::CommandBuffer,
    images: &[vk::Image],
    src_stage: vk::PipelineStageFlags,
    dst_stage: vk::PipelineStageFlags,
    src_access: vk::AccessFlags,
    dst_access: vk::AccessFlags,
) {
    if images.is_empty() {
        return;
    }
    let range = vk::ImageSubresourceRange {
        aspect_mask: vk::ImageAspectFlags::COLOR,
        base_mip_level: 0,
        level_count: 1,
        base_array_layer: 0,
        layer_count: 1,
    };
    let barriers: Vec<vk::ImageMemoryBarrier> = images
        .iter()
        .map(|&image| {
            vk::ImageMemoryBarrier::default()
                .src_access_mask(src_access)
                .dst_access_mask(dst_access)
                .old_layout(vk::ImageLayout::GENERAL)
                .new_layout(vk::ImageLayout::GENERAL)
                .image(image)
                .subresource_range(range)
        })
        .collect();
    unsafe {
        c.cmd_pipeline_barrier(
            cmd,
            src_stage,
            dst_stage,
            vk::DependencyFlags::empty(),
            &[],
            &[],
            &barriers,
        );
    }
}

fn write_barrier_flags() -> (
    vk::PipelineStageFlags,
    vk::AccessFlags,
) {
    (
        vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT | vk::PipelineStageFlags::TRANSFER,
        vk::AccessFlags::COLOR_ATTACHMENT_WRITE | vk::AccessFlags::TRANSFER_WRITE,
    )
}

fn ensure_vbo(r: &mut Renderer, needed: u64) -> Result<()> {
    if needed <= r.vbo_size {
        return Ok(());
    }
    let c = &core()?.device;
    frame_busy_wait();
    unsafe {
        c.unmap_memory(r.vbo_mem);
        c.destroy_buffer(r.vbo, None);
        c.free_memory(r.vbo_mem, None);
        let new_size = needed.next_power_of_two();
        let vbo = c.create_buffer(
            &vk::BufferCreateInfo::default()
                .size(new_size)
                .usage(vk::BufferUsageFlags::VERTEX_BUFFER)
                .sharing_mode(vk::SharingMode::EXCLUSIVE),
            None,
        )?;
        let req = c.get_buffer_memory_requirements(vbo);
        let mt = core()?.find_memory_type(
            req.memory_type_bits,
            vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT,
        )?;
        let mem = c.allocate_memory(
            &vk::MemoryAllocateInfo::default()
                .allocation_size(req.size)
                .memory_type_index(mt),
            None,
        )?;
        c.bind_buffer_memory(vbo, mem, 0)?;
        let ptr = c.map_memory(mem, 0, new_size, vk::MemoryMapFlags::empty())? as *mut u8;
        r.vbo = vbo;
        r.vbo_mem = mem;
        r.vbo_size = new_size;
        r.vbo_used = 0;
        r.vbo_ptr = ptr;
    }
    Ok(())
}

fn destroy_dead_framebuffers(r: &mut Renderer) {
    if let Ok(c) = core() {
        unsafe {
            for fb in r.dead_framebuffers.drain(..) {
                c.device.destroy_framebuffer(fb, None);
            }
        }
    }
}

fn flush_and_wait(r: &mut Renderer) -> Result<()> {
    submit_frame_inner(r, true)?;
    frame_busy_wait();
    destroy_dead_framebuffers(r);
    Ok(())
}

/// Screen-space bounding box of a quad batch after its MVP transform.
/// The projection maps GL top-left coordinates onto Vulkan's top-left
/// framebuffer origin, so the result is in top-left pixel coordinates.
fn draw_bbox(mvp: &[f32; 16], vertices: &[Vertex], w: u32, h: u32) -> Option<[f32; 4]> {
    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for v in vertices {
        let x = mvp[0] * v.x + mvp[4] * v.y + mvp[12];
        let y = mvp[1] * v.x + mvp[5] * v.y + mvp[13];
        let pw = mvp[3] * v.x + mvp[7] * v.y + mvp[15];
        if pw.abs() < 1e-6 {
            continue;
        }
        let sx = (x / pw + 1.0) * 0.5 * w as f32;
        let sy = (y / pw + 1.0) * 0.5 * h as f32;
        min_x = min_x.min(sx);
        min_y = min_y.min(sy);
        max_x = max_x.max(sx);
        max_y = max_y.max(sy);
    }
    if min_x.is_finite() && min_y.is_finite() {
        Some([min_x, min_y, max_x, max_y])
    } else {
        None
    }
}

fn intersect_scissor(a: [i32; 4], b: [i32; 4]) -> [i32; 4] {
    let x0 = a[0].max(b[0]);
    let y0 = a[1].max(b[1]);
    let x1 = (a[0] + a[2]).min(b[0] + b[2]);
    let y1 = (a[1] + a[3]).min(b[1] + b[3]);
    [x0, y0, (x1 - x0).max(0), (y1 - y0).max(0)]
}

/// Top-left pixel box of a GL bottom-left scissor, clamped to `h`.
fn topleft_from_scissor(s: [i32; 4], h: i32) -> [i32; 4] {
    let y1 = h - s[1].max(0);
    let y0 = (h - s[1] - s[3]).max(0);
    [s[0].max(0), y0, (s[0] + s[2]).max(0), y1]
}

/// GL bottom-left scissor of a top-left pixel box.
fn scissor_from_topleft(b: [i32; 4], h: i32) -> [i32; 4] {
    [b[0], h - b[3], (b[2] - b[0]).max(0), (b[3] - b[1]).max(0)]
}

fn expand_box(b: [i32; 4], kx: i32, ky: i32, w: i32, h: i32) -> [i32; 4] {
    [
        (b[0] - kx).clamp(0, w),
        (b[1] - ky).clamp(0, h),
        (b[2] + kx).clamp(0, w),
        (b[3] + ky).clamp(0, h),
    ]
}

/// Restrict multi-pass Kawase bloom to progressively nested scissors.
///
/// Ping/pong buffers retain the previous frame's glow, so every tap of pass
/// `i` must read a pixel that pass `i - 1` actually wrote (or that the bounded
/// source clear zeroed). Starting from the final composite footprint and
/// expanding backwards by each pass's kernel radius produces nested boxes
/// `S_1 ⊇ ... ⊇ S_5` that are bit-identical to full-screen passes with
/// arbitrary stale buffer contents, while shading only the glow's footprint
/// around each 22x22 icon or short app name.
fn restrict_bloom_scissors(ops: &mut [Op], textures: &HashMap<u32, VkTexture>) {
    let mut i = 0;
    while i < ops.len() {
        let is_blur = |op: &Op| matches!(op, Op::Draw { blur_kind, .. } if *blur_kind != 0);
        if !is_blur(&ops[i]) {
            i += 1;
            continue;
        }
        let start = i;
        while i < ops.len() && is_blur(&ops[i]) {
            i += 1;
        }
        let end = i;
        let Op::Draw { tex: src_tex, .. } = &ops[start] else {
            continue;
        };
        let Some(src_image) = textures.get(src_tex).map(|t| t.image) else {
            continue;
        };
        let mut bbox: Option<[f32; 4]> = None;
        let mut clear_idx: Option<usize> = None;
        let mut k = start;
        while k > 0 {
            k -= 1;
            match &ops[k] {
                Op::Draw {
                    target,
                    vertices,
                    blur_kind: 0,
                    mvp,
                    ..
                } if target.image == src_image => {
                    if let Some(b) = draw_bbox(mvp, vertices, target.width, target.height) {
                        bbox = Some(match bbox {
                            Some(cur) => [
                                cur[0].min(b[0]),
                                cur[1].min(b[1]),
                                cur[2].max(b[2]),
                                cur[3].max(b[3]),
                            ],
                            None => b,
                        });
                    }
                }
                Op::Clear { target, .. } if target.image == src_image => {
                    clear_idx = Some(k);
                    break;
                }
                _ => break,
            }
        }
        let Some([min_x, min_y, max_x, max_y]) = bbox else {
            continue;
        };
        // Per-pass sample radius in pixels, including bilinear filtering and
        // floating-point rounding slack.
        let mut kernels = Vec::with_capacity(end - start);
        let (mut fw, mut fh) = (0i32, 0i32);
        for op in &ops[start..end] {
            let Op::Draw {
                texel, target, ..
            } = op
            else {
                continue;
            };
            let kx = (texel[0] * target.width as f32).abs().ceil() as i32 + 2;
            let ky = (texel[1] * target.height as f32).abs().ceil() as i32 + 2;
            kernels.push([kx, ky]);
            fw = target.width as i32;
            fh = target.height as i32;
        }
        if kernels.len() != end - start || fw == 0 || fh == 0 {
            continue;
        }
        let total_x: i32 = kernels.iter().map(|k| k[0]).sum();
        let total_y: i32 = kernels.iter().map(|k| k[1]).sum();
        let visible = expand_box(
            [
                min_x.floor() as i32,
                min_y.floor() as i32,
                max_x.ceil() as i32,
                max_y.ceil() as i32,
            ],
            total_x,
            total_y,
            fw,
            fh,
        );
        // The final composite draws the last blurred texture onto the surface.
        // Only `Bloom::render` (same-size full-screen composite) is clipped;
        // other composites (e.g. render_local's sub-rect) keep their scissor.
        let Op::Draw { target: last_target, .. } = &ops[end - 1] else {
            continue;
        };
        let last_out_image = last_target.image;
        let Some(comp) = ops.get(end).and_then(|op| match op {
            Op::Draw {
                target,
                tex,
                blur_kind: 0,
                scissor,
                ..
            } if target.width as i32 == fw
                && target.height as i32 == fh
                && textures.get(tex).is_some_and(|t| t.image == last_out_image) =>
            {
                Some((*scissor, target.height as i32))
            }
            _ => None,
        }) else {
            continue;
        };
        let box_last = match comp.0 {
            Some(caller) => intersect_box(visible, topleft_from_scissor(caller, fh)),
            None => visible,
        };
        if box_last[2] <= box_last[0] || box_last[3] <= box_last[1] {
            continue;
        }
        // Walk backwards: pass i must cover pass i+1's sample taps.
        let mut boxes = vec![[0; 4]; kernels.len()];
        let last_idx = boxes.len() - 1;
        boxes[last_idx] = box_last;
        for idx in (1..kernels.len()).rev() {
            let [kx, ky] = kernels[idx];
            let next = boxes[idx];
            boxes[idx - 1] = expand_box(next, kx, ky, fw, fh);
        }
        for (j, op) in ops[start..end].iter_mut().enumerate() {
            if let Op::Draw { scissor, .. } = op {
                *scissor = Some(scissor_from_topleft(boxes[j], fh));
            }
        }
        let composite_scissor = scissor_from_topleft(box_last, comp.1);
        if let Op::Draw { scissor, .. } = &mut ops[end] {
            *scissor = Some(match comp.0 {
                Some(caller) => intersect_scissor(caller, composite_scissor),
                None => composite_scissor,
            });
        }
        // Clear only the region the first blur pass can sample. No later blur
        // tap can reach outside it, so stale source pixels never leak in.
        let [kx, ky] = kernels[0];
        let clear = expand_box(boxes[0], kx, ky, fw, fh);
        if let Some(ci) = clear_idx
            && let Op::Clear { target, color } = ops[ci]
        {
            let proj = mat_ortho(
                0.0,
                target.width as f32,
                target.height as f32,
                0.0,
                -1.0,
                1.0,
            );
            let [r, g, b, a] = color;
            let pts = [
                (clear[0] as f32, clear[1] as f32),
                (clear[2] as f32, clear[1] as f32),
                (clear[2] as f32, clear[3] as f32),
                (clear[0] as f32, clear[1] as f32),
                (clear[2] as f32, clear[3] as f32),
                (clear[0] as f32, clear[3] as f32),
            ];
            ops[ci] = Op::Draw {
                target,
                vertices: pts
                    .iter()
                    .map(|&(x, y)| Vertex {
                        x,
                        y,
                        u: 0.0,
                        v: 0.0,
                        r,
                        g,
                        b,
                        a,
                    })
                    .collect(),
                tex: 0,
                blend: NO_BLEND,
                mvp: proj,
                scissor: None,
                blur_kind: 0,
                texel: [0.0; 2],
            };
        }
    }
}

fn intersect_box(a: [i32; 4], b: [i32; 4]) -> [i32; 4] {
    [
        a[0].max(b[0]),
        a[1].max(b[1]),
        a[2].min(b[2]),
        a[3].min(b[3]),
    ]
}

fn submit_frame_inner(r: &mut Renderer, restrict_bloom: bool) -> Result<bool> {
    clear_op(r, r.blend);
    if r.ops.is_empty() {
        // Still reap framebuffers once prior work is known complete.
        frame_busy_wait();
        destroy_dead_framebuffers(r);
        return Ok(false);
    }
    let ops = std::mem::take(&mut r.ops);
    record_ops(r, ops, restrict_bloom)
}

/// Records `ops` into the frame command buffer and submits it. Runs on the
/// render thread for queued frames and inline for synchronous callers.
fn record_ops(r: &mut Renderer, mut ops: Vec<Op>, restrict_bloom: bool) -> Result<bool> {
    frame_busy_wait();
    if restrict_bloom {
        restrict_bloom_scissors(&mut ops, &r.textures);
    }
    let c = &core()?.device;
    let (write_stages, write_access) = write_barrier_flags();
    let mut written: HashSet<vk::Image> = HashSet::new();
    let mut open_pass: Option<(vk::Framebuffer, Target)> = None;

    unsafe {
        destroy_dead_framebuffers(r);
        r.vbo_used = 0;
        c.reset_command_buffer(r.cmd, vk::CommandBufferResetFlags::empty())?;
        c.begin_command_buffer(
            r.cmd,
            &vk::CommandBufferBeginInfo::default()
                .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT),
        )?;

        for op in ops {
            match op {
                Op::Clear { target, color } => {
                    if open_pass.take().is_some() {
                        c.cmd_end_render_pass(r.cmd);
                    }
                    if written.contains(&target.image) || r.prev_written.contains(&target.image) {
                        image_barriers(
                            c,
                            r.cmd,
                            &[target.image],
                            write_stages,
                            vk::PipelineStageFlags::TRANSFER,
                            write_access,
                            vk::AccessFlags::TRANSFER_WRITE,
                        );
                    }
                    c.cmd_clear_color_image(
                        r.cmd,
                        target.image,
                        vk::ImageLayout::GENERAL,
                        &vk::ClearColorValue { float32: color },
                        &[vk::ImageSubresourceRange {
                            aspect_mask: vk::ImageAspectFlags::COLOR,
                            base_mip_level: 0,
                            level_count: 1,
                            base_array_layer: 0,
                            layer_count: 1,
                        }],
                    );
                    written.insert(target.image);
                }
                Op::Draw {
                    target,
                    vertices,
                    tex,
                    blend,
                    mvp,
                    scissor,
                    blur_kind,
                    texel,
                } => {
                    let tex_image = r.textures.get(&tex).map(|t| t.image);
                    let read_barrier = tex_image.is_some_and(|img| {
                        written.contains(&img) || r.prev_written.contains(&img)
                    });
                    let attach_barrier =
                        written.contains(&target.image) || r.prev_written.contains(&target.image);
                    // Barriers cannot be inserted inside an active render pass.
                    // Consecutive draws to the same target with no barrier stay
                    // inside one render pass, avoiding per-draw load/store.
                    let same_pass = open_pass.is_some_and(|(fb, _)| fb == target.fb);
                    if !same_pass {
                        if open_pass.take().is_some() {
                            c.cmd_end_render_pass(r.cmd);
                        }
                    }
                    if open_pass.is_none()
                        && (read_barrier || attach_barrier)
                    {
                        let mut bars = Vec::with_capacity(2);
                        let mut dst_stages = vk::PipelineStageFlags::empty();
                        let mut dst_access = vk::AccessFlags::empty();
                        if read_barrier {
                            bars.push((
                                tex_image.unwrap(),
                                vk::PipelineStageFlags::FRAGMENT_SHADER,
                                vk::AccessFlags::SHADER_READ,
                            ));
                            dst_stages |= vk::PipelineStageFlags::FRAGMENT_SHADER;
                            dst_access |= vk::AccessFlags::SHADER_READ;
                        }
                        if attach_barrier {
                            bars.push((
                                target.image,
                                vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT,
                                vk::AccessFlags::COLOR_ATTACHMENT_WRITE
                                    | vk::AccessFlags::COLOR_ATTACHMENT_READ,
                            ));
                            dst_stages |= vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT;
                            dst_access |= vk::AccessFlags::COLOR_ATTACHMENT_WRITE
                                | vk::AccessFlags::COLOR_ATTACHMENT_READ;
                        }
                        let range = vk::ImageSubresourceRange {
                            aspect_mask: vk::ImageAspectFlags::COLOR,
                            base_mip_level: 0,
                            level_count: 1,
                            base_array_layer: 0,
                            layer_count: 1,
                        };
                        let barriers: Vec<vk::ImageMemoryBarrier> = bars
                            .iter()
                            .map(|&(image, _, _)| {
                                vk::ImageMemoryBarrier::default()
                                    .src_access_mask(write_access)
                                    .dst_access_mask(dst_access)
                                    .old_layout(vk::ImageLayout::GENERAL)
                                    .new_layout(vk::ImageLayout::GENERAL)
                                    .image(image)
                                    .subresource_range(range)
                            })
                            .collect();
                        c.cmd_pipeline_barrier(
                            r.cmd,
                            write_stages,
                            dst_stages,
                            vk::DependencyFlags::empty(),
                            &[],
                            &[],
                            &barriers,
                        );
                    }

                    let size = (vertices.len() * std::mem::size_of::<Vertex>()) as u64;
                    ensure_vbo(r, size)?;
                    std::ptr::copy_nonoverlapping(
                        vertices.as_ptr() as *const u8,
                        r.vbo_ptr.add(r.vbo_used as usize),
                        size as usize,
                    );
                    let offset = r.vbo_used;
                    r.vbo_used += size;

                    if open_pass.is_none() {
                        let rp = core()?.render_pass;
                        let begin = vk::RenderPassBeginInfo::default()
                            .render_pass(rp)
                            .framebuffer(target.fb)
                            .render_area(vk::Rect2D {
                                offset: vk::Offset2D { x: 0, y: 0 },
                                extent: vk::Extent2D { width: target.width, height: target.height },
                            })
                            .clear_values(&[vk::ClearValue {
                                color: vk::ClearColorValue { float32: [0.0; 4] },
                            }]);
                        c.cmd_begin_render_pass(r.cmd, &begin, vk::SubpassContents::INLINE);
                        open_pass = Some((target.fb, target));
                    }
                    let pipeline = r.pipelines.pipeline(c, blend)?;
                    c.cmd_bind_pipeline(r.cmd, vk::PipelineBindPoint::GRAPHICS, pipeline);
                    let vp = [vk::Viewport {
                        x: 0.0,
                        y: 0.0,
                        width: target.width as f32,
                        height: target.height as f32,
                        min_depth: 0.0,
                        max_depth: 1.0,
                    }];
                    c.cmd_set_viewport(r.cmd, 0, &vp);
                    let sc = match scissor {
                        Some([sx, sy, sw, sh]) => {
                            let y = (target.height as i32 - sy - sh).max(0);
                            vk::Rect2D {
                                offset: vk::Offset2D { x: sx, y },
                                extent: vk::Extent2D {
                                    width: sw.max(0) as u32,
                                    height: sh.max(0) as u32,
                                },
                            }
                        }
                        None => vk::Rect2D {
                            offset: vk::Offset2D { x: 0, y: 0 },
                            extent: vk::Extent2D { width: target.width, height: target.height },
                        },
                    };
                    c.cmd_set_scissor(r.cmd, 0, &[sc]);
                    c.cmd_bind_vertex_buffers(r.cmd, 0, &[r.vbo], &[offset]);
                    let mut tex_flags = 0u32;
                    let mut desc = r.dummy_desc;
                    if let Some(t) = r.textures.get(&tex) {
                        tex_flags |= 1;
                        if t.render_target {
                            tex_flags |= 2;
                        }
                        desc = t.desc;
                    }
                    c.cmd_bind_descriptor_sets(
                        r.cmd,
                        vk::PipelineBindPoint::GRAPHICS,
                        r.pipelines.layout,
                        0,
                        std::slice::from_ref(&desc),
                        &[],
                    );
                    let push = Push {
                        mvp,
                        texel,
                        kind: blur_kind,
                        tex_flags,
                    };
                    c.cmd_push_constants(
                        r.cmd,
                        r.pipelines.layout,
                        vk::ShaderStageFlags::VERTEX | vk::ShaderStageFlags::FRAGMENT,
                        0,
                        std::slice::from_raw_parts(
                            &push as *const Push as *const u8,
                            std::mem::size_of::<Push>(),
                        ),
                    );
                    c.cmd_draw(r.cmd, vertices.len() as u32, 1, 0, 0);
                    written.insert(target.image);
                }
            }
        }
        if open_pass.take().is_some() {
            c.cmd_end_render_pass(r.cmd);
        }
        // Make the shared presentation image visible to XRender before the
        // fence signals. Without this, XRender can read stale DMA-BUF pixels.
        if !r.surface.is_null() {
            let img = (*r.surface).image;
            if written.contains(&img) {
                image_barriers(
                    c,
                    r.cmd,
                    &[img],
                    vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT,
                    vk::PipelineStageFlags::TRANSFER | vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT,
                    vk::AccessFlags::COLOR_ATTACHMENT_WRITE,
                    vk::AccessFlags::MEMORY_READ
                        | vk::AccessFlags::TRANSFER_READ
                        | vk::AccessFlags::COLOR_ATTACHMENT_READ,
                );
            }
        }
        c.end_command_buffer(r.cmd)?;
        c.queue_submit(
            core()?.queue,
            &[vk::SubmitInfo::default().command_buffers(std::slice::from_ref(&r.cmd))],
            r.fence,
        )?;
        frame_submitted(r.fence);
        r.prev_written = written;
    }
    Ok(true)
}

/// Frame bookkeeping shared by the recorder, the fence waiter and the event
/// loop. `busy` is set while a submitted frame executes on the GPU; `queued`
/// counts frames requested but not yet recorded.
struct FrameState {
    busy: bool,
    queued: usize,
}

struct FrameShared {
    state: Mutex<FrameState>,
    changed: Condvar,
}

/// A frame requested by the event loop: the ops captured at request time and
/// the surface they present to.
struct FrameJob {
    ops: Vec<Op>,
    surface: usize,
}

struct FrameSync {
    shared: Arc<FrameShared>,
    fences: mpsc::Sender<(vk::Fence, std::time::Instant)>,
    jobs: mpsc::Sender<FrameJob>,
    fd: OwnedFd,
}

static FRAME_SYNC: OnceLock<FrameSync> = OnceLock::new();

/// Wakes the event loop. Written only when no frame is queued or executing.
fn signal_frame_done(efd: RawFd) {
    let one: u64 = 1;
    unsafe {
        libc::write(efd, (&one as *const u64).cast(), 8);
    }
}

fn frame_sync() -> &'static FrameSync {
    FRAME_SYNC.get_or_init(|| {
        let efd = unsafe { libc::eventfd(0, libc::EFD_NONBLOCK | libc::EFD_CLOEXEC) };
        assert!(efd >= 0, "eventfd for Vulkan frame completion failed");
        let shared = Arc::new(FrameShared {
            state: Mutex::new(FrameState { busy: false, queued: 0 }),
            changed: Condvar::new(),
        });
        let (fence_tx, fence_rx) = mpsc::channel::<(vk::Fence, std::time::Instant)>();
        let (job_tx, job_rx) = mpsc::channel::<FrameJob>();

        let waiter = shared.clone();
        std::thread::Builder::new()
            .name("rwm-vk-frame".into())
            .spawn(move || {
                while let Ok((fence, submitted)) = fence_rx.recv() {
                    if let Ok(c) = core() {
                        unsafe {
                            let _ = c.device.wait_for_fences(&[fence], true, u64::MAX);
                            let _ = c.device.reset_fences(&[fence]);
                        }
                    }
                    trace("gpu", submitted.elapsed());
                    let mut st = waiter.state.lock().unwrap();
                    st.busy = false;
                    let idle = st.queued == 0;
                    drop(st);
                    waiter.changed.notify_all();
                    if idle {
                        signal_frame_done(efd);
                    }
                }
            })
            .expect("spawn Vulkan frame thread");

        let recorder = shared.clone();
        std::thread::Builder::new()
            .name("rwm-vk-record".into())
            .spawn(move || {
                while let Ok(job) = job_rx.recv() {
                    let started = std::time::Instant::now();
                    let result = {
                        let mut guard = RENDER.get_or_init(|| Mutex::new(None)).lock().unwrap();
                        match guard.as_mut() {
                            Some(r) => {
                                r.surface = job.surface as *const VkSurface;
                                record_ops(r, job.ops, true)
                            }
                            None => Ok(false),
                        }
                    };
                    trace("record", started.elapsed());
                    if let Err(e) = result {
                        eprintln!("rwm: Vulkan frame failed: {e}");
                    }
                    let mut st = recorder.state.lock().unwrap();
                    st.queued -= 1;
                    let idle = !st.busy && st.queued == 0;
                    drop(st);
                    recorder.changed.notify_all();
                    if idle {
                        signal_frame_done(efd);
                    }
                }
            })
            .expect("spawn Vulkan render thread");

        FrameSync {
            shared,
            fences: fence_tx,
            jobs: job_tx,
            fd: unsafe { OwnedFd::from_raw_fd(efd) },
        }
    })
}

/// Blocks until no submitted frame is still executing on the GPU. Safe to call
/// while holding the renderer lock: the waiter thread never takes it.
pub(crate) fn frame_busy_wait() {
    let shared = &frame_sync().shared;
    let mut st = shared.state.lock().unwrap();
    while st.busy {
        st = shared.changed.wait(st).unwrap();
    }
}

/// Blocks until every requested frame is recorded and no GPU work is pending.
/// Must not be called while holding the renderer lock.
pub(crate) fn frame_wait_idle() {
    let shared = &frame_sync().shared;
    let mut st = shared.state.lock().unwrap();
    while st.busy || st.queued > 0 {
        st = shared.changed.wait(st).unwrap();
    }
}

fn frame_submitted(fence: vk::Fence) {
    let sync = frame_sync();
    sync.shared.state.lock().unwrap().busy = true;
    let _ = sync.fences.send((fence, std::time::Instant::now()));
}

/// Prints per-frame timings to stderr when `RWM_VK_TRACE` is set.
fn trace(stage: &str, elapsed: std::time::Duration) {
    static ON: OnceLock<bool> = OnceLock::new();
    if *ON.get_or_init(|| std::env::var_os("RWM_VK_TRACE").is_some()) {
        eprintln!("rwm-vk: {stage} {:.2} ms", elapsed.as_secs_f64() * 1000.0);
    }
}

/// True when every requested frame has been recorded and completed on the GPU.
pub(crate) fn frame_idle() -> bool {
    let st = frame_sync().shared.state.lock().unwrap();
    !st.busy && st.queued == 0
}

/// Descriptor that becomes readable when a submitted frame completes.
pub(crate) fn frame_fd() -> RawFd {
    frame_sync().fd.as_raw_fd()
}

/// Clears the completion eventfd so poll() sleeps until the next frame.
pub(crate) fn frame_drain() {
    let mut buf = [0u8; 8];
    unsafe {
        libc::read(frame_fd(), buf.as_mut_ptr().cast(), buf.len());
    }
}

pub(crate) fn wait_frame() -> Result<()> {
    frame_wait_idle();
    let mut guard = RENDER.get_or_init(|| Mutex::new(None)).lock().unwrap();
    if let Some(r) = guard.as_mut() {
        destroy_dead_framebuffers(r);
    }
    Ok(())
}

pub(crate) fn submit_frame() -> Result<()> {
    submit_frame_async()?;
    frame_wait_idle();
    Ok(())
}

/// Queues the current frame for the render thread and returns without
/// recording or waiting. Returns whether work was queued; when true, the
/// surface contents are only valid after [`frame_idle`] reports completion.
pub(crate) fn submit_frame_async() -> Result<bool> {
    let job = {
        let mut guard = RENDER.get_or_init(|| Mutex::new(None)).lock().unwrap();
        let r = match guard.as_mut() {
            Some(r) if !r.surface.is_null() => r,
            _ => return Ok(false),
        };
        clear_op(r, r.blend);
        if r.ops.is_empty() {
            return Ok(false);
        }
        FrameJob {
            ops: std::mem::take(&mut r.ops),
            surface: r.surface as usize,
        }
    };
    let sync = frame_sync();
    sync.shared.state.lock().unwrap().queued += 1;
    sync.jobs.send(job).map_err(|_| "Vulkan render thread stopped")?;
    Ok(true)
}

#[cfg(test)]
fn submit_frame_restricted(restrict_bloom: bool) -> Result<()> {
    let mut guard = RENDER.get_or_init(|| Mutex::new(None)).lock().unwrap();
    let r = match guard.as_mut() {
        Some(r) if !r.surface.is_null() => r,
        _ => return Ok(()),
    };
    submit_frame_inner(r, restrict_bloom).map(|_| ())
}

// ---------------------------------------------------------------------------
// GL-like API used by gl_api.rs / CompatGl
// ---------------------------------------------------------------------------

pub fn viewport(x: i32, y: i32, w: i32, h: i32) {
    with(|r| {
        r.viewport_w = w.max(1) as u32;
        r.viewport_h = h.max(1) as u32;
        let _ = (x, y);
    });
}

pub fn clear_color(red: f32, green: f32, blue: f32, alpha: f32) {
    with(|r| r.clear_color = [red, green, blue, alpha]);
}

pub fn clear(_mask: u32) {
    let _ = with(|r| -> Result<()> {
        clear_op(r, r.blend);
        if let Ok(target) = current_target(r) {
            r.ops.push(Op::Clear {
                target,
                color: r.clear_color,
            });
        }
        Ok(())
    });
}

pub fn enable(cap: u32) {
    with(|r| {
        clear_op(r, r.blend);
        match cap {
            0x0C11 => r.scissor_enabled = true,   // GL_SCISSOR_TEST
            0x0DE1 => r.tex_enabled = true,       // GL_TEXTURE_2D
            0x0BE2 => r.blend_enabled = true,     // GL_BLEND
            _ => {}
        }
    });
}

pub fn disable(cap: u32) {
    with(|r| {
        clear_op(r, r.blend);
        match cap {
            0x0C11 => r.scissor_enabled = false,
            0x0DE1 => r.tex_enabled = false,
            0x0BE2 => r.blend_enabled = false,
            _ => {}
        }
    });
}

pub fn is_enabled(cap: u32) -> u8 {
    with(|r| match cap {
        0x0C11 => r.scissor_enabled as u8,
        0x0DE1 => r.tex_enabled as u8,
        0x0BE2 => r.blend_enabled as u8,
        _ => 0,
    })
}

pub fn scissor(x: i32, y: i32, w: i32, h: i32) {
    with(|r| {
        clear_op(r, r.blend);
        r.scissor_box = [x, y, w, h];
    });
}

pub fn get_integerv(pname: u32, data: *mut i32) {
    if pname == 0x0C10 {
        // GL_SCISSOR_BOX
        with(|r| unsafe { std::ptr::copy_nonoverlapping(r.scissor_box.as_ptr(), data, 4) });
    }
}

pub fn blend_func(src: u32, dst: u32) {
    with(|r| {
        let k = blend_key_from_gl(src, dst, src, dst);
        clear_op(r, r.blend);
        r.blend = k;
    });
}

pub fn blend_func_separate(src: u32, dst: u32, src_a: u32, dst_a: u32) {
    with(|r| {
        let k = blend_key_from_gl(src, dst, src_a, dst_a);
        clear_op(r, r.blend);
        r.blend = k;
    });
}

pub fn active_texture(_unit: u32) {}

pub fn pixel_storei(_pname: u32, _param: i32) {}

pub fn gen_textures(n: i32, textures: *mut u32) {
    with(|r| {
        for i in 0..n as usize {
            let id = r.next_tex;
            r.next_tex += 1;
            unsafe { *textures.add(i) = id };
        }
    });
}

pub(crate) fn debug_stats() -> (usize, usize, usize) {
    with(|r| (r.textures.len(), r.framebuffers.len(), r.ops.len()))
}


pub fn delete_textures(n: i32, textures: *const u32) {
    frame_wait_idle();
    let _ = with(|r| -> Result<()> {
        let c = &core()?.device;
        for i in 0..n as usize {
            let id = unsafe { *textures.add(i) };
            if let Some(t) = r.textures.remove(&id) {
                unsafe {
                    if t.vk_fb != vk::Framebuffer::null() {
                        c.destroy_framebuffer(t.vk_fb, None);
                    }
                    let _ = c.free_descriptor_sets(r.desc_pool, std::slice::from_ref(&t.desc));
                    c.destroy_sampler(t.sampler, None);
                    c.destroy_image_view(t.view, None);
                    c.destroy_image(t.image, None);
                    c.free_memory(t.memory, None);
                }
            }
        }
        Ok(())
    });
}

pub fn bind_texture(_target: u32, texture: u32) {
    with(|r| {
        clear_op(r, r.blend);
        r.bound_tex = texture;
    });
}

pub fn tex_parameteri(_target: u32, pname: u32, param: i32) {
    with(|r| {
        if let Some(t) = r.textures.get_mut(&r.bound_tex) {
            if pname == 0x2801 || pname == 0x2800 {
                t.linear = param == 0x2601; // GL_LINEAR
            }
        }
    });
}

/// `pixels` is RGBA8 top-down, or null for an uninitialized render-target image.
pub fn tex_image2d(
    _target: u32,
    _level: i32,
    _internal: i32,
    width: i32,
    height: i32,
    _border: i32,
    format: u32,
    _ty: u32,
    pixels: *const std::ffi::c_void,
) {
    if width <= 0 || height <= 0 {
        return;
    }
    let slice = if pixels.is_null() {
        None
    } else {
        Some(unsafe {
            std::slice::from_raw_parts(
                pixels as *const u8,
                (width as usize) * (height as usize) * 4,
            )
        })
    };
    // Queued frames may still sample a texture this replaces; let them finish
    // before its old images are destroyed. New textures need no wait.
    if with(|r| r.textures.contains_key(&r.bound_tex)) {
        frame_wait_idle();
    }
    let _ = with(|r| -> Result<()> {
        let linear = r
            .textures
            .get(&r.bound_tex)
            .map(|t| t.linear)
            .unwrap_or(true);
        upload_texture(
            r,
            r.bound_tex,
            width as u32,
            height as u32,
            slice,
            format == 0x80E1, // GL_BGRA
            linear,
        )
    });
}

pub fn gen_framebuffers(n: i32, fbs: *mut u32) {
    with(|r| {
        for i in 0..n as usize {
            let id = r.next_fb;
            r.next_fb += 1;
            unsafe { *fbs.add(i) = id };
        }
    });
}

pub fn delete_framebuffers(n: i32, fbs: *const u32) {
    with(|r| {
        for i in 0..n as usize {
            let id = unsafe { *fbs.add(i) };
            r.framebuffers.remove(&id);
        }
    });
}

pub fn framebuffer_texture2d(
    _target: u32,
    _attachment: u32,
    _textarget: u32,
    texture: u32,
    _level: i32,
) {
    let _ = with(|r| -> Result<()> {
        clear_op(r, r.blend);
        if let Some(existing) = r.framebuffers.get(&r.bound_fb) {
            if existing.tex == texture {
                return Ok(());
            }
        }
        let (w, h) = {
            let tex = r.textures.get(&texture).ok_or("bloom texture missing")?;
            (tex.width, tex.height)
        };
        r.framebuffers.insert(
            r.bound_fb,
            FramebufferInfo {
                tex: texture,
                width: w,
                height: h,
                vk_fb: vk::Framebuffer::null(),
            },
        );
        Ok(())
    });
}

pub fn bind_framebuffer(_target: u32, framebuffer: u32) {
    with(|r| {
        clear_op(r, r.blend);
        r.bound_fb = framebuffer;
    });
}

pub fn check_framebuffer_status(_target: u32) -> u32 {
    with(|r| {
        if r.bound_fb == 0 || r.framebuffers.contains_key(&r.bound_fb) {
            0x8CD5 // GL_FRAMEBUFFER_COMPLETE
        } else {
            0x8D56 // GL_FRAMEBUFFER_INCOMPLETE_ATTACHMENT
        }
    })
}

pub fn get_error() -> u32 {
    0
}

pub fn finish() {
    let _ = submit_frame();
}

pub fn create_shader(_kind: u32) -> u32 {
    1
}
pub fn shader_source(
    _shader: u32,
    _count: i32,
    _src: *const *const i8,
    _len: *const i32,
) {}
pub fn compile_shader(_shader: u32) {}
pub fn get_shaderiv(_shader: u32, _pname: u32, data: *mut i32) {
    unsafe { *data = 1 };
}
pub fn get_shader_info_log(_shader: u32, _max: i32, _len: *mut i32, _log: *mut i8) {}
pub fn delete_shader(_shader: u32) {}
pub fn create_program() -> u32 {
    1
}
pub fn attach_shader(_program: u32, _shader: u32) {}
pub fn link_program(_program: u32) {}
pub fn get_programiv(_program: u32, _pname: u32, data: *mut i32) {
    unsafe { *data = 1 };
}
pub fn get_program_info_log(_program: u32, _max: i32, _len: *mut i32, _log: *mut i8) {}
pub fn delete_program(_program: u32) {}
pub fn get_uniform_location(program: u32, name: *const i8) -> i32 {
    let _ = program;
    let s = unsafe { std::ffi::CStr::from_ptr(name) }.to_bytes();
    if s == b"mode" { 2 } else { 1 }
}
pub fn use_program(program: u32) {
    with(|r| {
        clear_op(r, r.blend);
        r.program = program;
    });
}
pub fn uniform1i(loc: i32, v: i32) {
    with(|r| {
        if loc == 2 {
            r.mode = v as u32;
        }
    });
}
pub fn uniform2f(_loc: i32, x: f32, y: f32) {
    with(|r| r.texel = [x, y]);
}

// CompatGl equivalents
pub fn compat_begin(mode: u32) {
    if mode != 0x0007 {
        // GL_QUADS
        return;
    }
    with(|r| {
        r.pending.clear();
        r.uv = [0.0; 2];
    });
}

pub fn compat_end() {
    let blend = with(|r| r.blend);
    clear_op_spawn(blend);
}

fn clear_op_spawn(blend: BlendKey) {
    with(|r| {
        if !r.pending.is_empty() {
            let blur_kind = if r.program != 0 { 1 + r.mode.min(1) } else { 0 };
            let vertices = std::mem::take(&mut r.pending);
            if let Ok(target) = current_target(r) {
                r.ops.push(Op::Draw {
                    target,
                    vertices,
                    tex: if r.tex_enabled { r.bound_tex } else { 0 },
                    blend: if r.blend_enabled { blend } else { NO_BLEND },
                    mvp: mat_mul(r.projection, r.modelview),
                    scissor: if r.scissor_enabled { Some(r.scissor_box) } else { None },
                    blur_kind,
                    texel: r.texel,
                });
            }
        }
    });
}

pub fn compat_color4f(r: f32, g: f32, b: f32, a: f32) {
    with(|s| s.color = [r, g, b, a]);
}
pub fn compat_load_identity() {
    with(|r| *active_matrix(r) = mat_identity());
}
pub fn compat_matrix_mode(mode: u32) {
    with(|r| r.matrix_mode = mode);
}
fn active_matrix(r: &mut Renderer) -> &mut [f32; 16] {
    if r.matrix_mode == 0x1701 {
        &mut r.projection
    } else {
        &mut r.modelview
    }
}
pub fn compat_ortho(l: f64, rr: f64, b: f64, t: f64, n: f64, f: f64) {
    with(|r| {
        let m = mat_ortho(l as f32, rr as f32, b as f32, t as f32, n as f32, f as f32);
        *active_matrix(r) = mat_mul(*active_matrix(r), m);
    });
}
pub fn compat_push_matrix() {
    with(|r| {
        if r.matrix_mode == 0x1701 {
            r.proj_stack.push(r.projection);
        } else {
            r.mv_stack.push(r.modelview);
        }
    });
}
pub fn compat_pop_matrix() {
    with(|r| {
        if r.matrix_mode == 0x1701 {
            if let Some(m) = r.proj_stack.pop() { r.projection = m; }
        } else if let Some(m) = r.mv_stack.pop() {
            r.modelview = m;
        }
    });
}
pub fn compat_scalef(x: f32, y: f32, z: f32) {
    with(|r| {
        let m = active_matrix(r);
        *m = mat_mul(*m, mat_scale(x, y, z));
    });
}
pub fn compat_translatef(x: f32, y: f32, z: f32) {
    with(|r| {
        let m = active_matrix(r);
        *m = mat_mul(*m, mat_translate(x, y, z));
    });
}
pub fn compat_tex_coord2f(s: f32, t: f32) {
    with(|r| r.uv = [s, t]);
}
pub fn compat_vertex2f(x: f32, y: f32) {
    with(|r| {
        let [u, v] = r.uv;
        let [cr, cg, cb, ca] = r.color;
        r.pending.push(Vertex {
            x, y, u, v, r: cr, g: cg, b: cb, a: ca,
        });
        // GL_QUADS -> split into triangles every 4 vertices.
        let n = r.pending.len();
        if n % 4 == 0 {
            let q = &r.pending[n - 4..n];
            let tri1 = [q[0], q[1], q[2]];
            let tri2 = [q[0], q[2], q[3]];
            r.pending.truncate(n - 4);
            r.pending.extend_from_slice(&tri1);
            r.pending.extend_from_slice(&tri2);
        }
    });
}
pub fn compat_tex_envf(_t: u32, _p: u32, _v: f32) {}
pub fn compat_tex_envi(_t: u32, _p: u32, _v: i32) {}

#[cfg(test)]
mod tests {
    use super::*;
    use ash::vk::Handle;
    use crate::gl_api;
    use ash::vk;

    fn test_lock() -> std::sync::MutexGuard<'static, ()> {
        crate::gl_api::GPU_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Activates Vulkan dispatch for a test and always restores EGL dispatch
    /// on drop, including when an assertion unwinds.
    struct VulkanTestGuard;

    impl VulkanTestGuard {
        fn new() -> Self {
            gl_api::set_vulkan_active(true);
            Self
        }
    }

    impl Drop for VulkanTestGuard {
        fn drop(&mut self) {
            gl_api::set_vulkan_active(false);
        }
    }

    /// Headless Vulkan surface (no DRI3/X11 pixmap) for testing the render
    /// pipelines and verifying pixels via a test-only copy to host memory.
    struct HeadlessSurface {
        width: u32,
        height: u32,
        image: vk::Image,
        memory: vk::DeviceMemory,
        view: vk::ImageView,
        framebuffer: vk::Framebuffer,
        command_pool: vk::CommandPool,
        command_buffer: vk::CommandBuffer,
    }

    impl HeadlessSurface {
        fn new(width: u32, height: u32) -> Result<Self> {
            let c = &core()?.device;
            let format = vk::Format::B8G8R8A8_UNORM;
            let image = unsafe {
                c.create_image(
                    &vk::ImageCreateInfo::default()
                        .image_type(vk::ImageType::TYPE_2D)
                        .format(format)
                        .extent(vk::Extent3D { width, height, depth: 1 })
                        .mip_levels(1)
                        .array_layers(1)
                        .samples(vk::SampleCountFlags::TYPE_1)
                        .tiling(vk::ImageTiling::OPTIMAL)
                        .usage(vk::ImageUsageFlags::COLOR_ATTACHMENT
                            | vk::ImageUsageFlags::SAMPLED
                            | vk::ImageUsageFlags::TRANSFER_SRC
                            | vk::ImageUsageFlags::TRANSFER_DST)
                        .initial_layout(vk::ImageLayout::GENERAL),
                    None,
                )?
            };
            let req = unsafe { c.get_image_memory_requirements(image) };
            let memory = unsafe {
                let mem = c.allocate_memory(
                    &vk::MemoryAllocateInfo::default()
                        .allocation_size(req.size)
                        .memory_type_index(core()?.find_memory_type(
                            req.memory_type_bits,
                            vk::MemoryPropertyFlags::empty(),
                        )?),
                    None,
                )?;
                c.bind_image_memory(image, mem, 0)?;
                mem
            };
            let view = unsafe {
                c.create_image_view(
                    &vk::ImageViewCreateInfo::default()
                        .image(image)
                        .view_type(vk::ImageViewType::TYPE_2D)
                        .format(format)
                        .subresource_range(vk::ImageSubresourceRange {
                            aspect_mask: vk::ImageAspectFlags::COLOR,
                            base_mip_level: 0,
                            level_count: 1,
                            base_array_layer: 0,
                            layer_count: 1,
                        }),
                    None,
                )?
            };
            let rp = core()?.render_pass;
            let framebuffer = unsafe {
                c.create_framebuffer(
                    &vk::FramebufferCreateInfo::default()
                        .render_pass(rp)
                        .attachments(std::slice::from_ref(&view))
                        .width(width)
                        .height(height)
                        .layers(1),
                    None,
                )?
            };
            let command_pool = unsafe {
                c.create_command_pool(
                    &vk::CommandPoolCreateInfo::default()
                        .queue_family_index(core()?.queue_family)
                        .flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER),
                    None,
                )?
            };
            let command_buffer = unsafe {
                c.allocate_command_buffers(
                    &vk::CommandBufferAllocateInfo::default()
                        .command_pool(command_pool)
                        .level(vk::CommandBufferLevel::PRIMARY)
                        .command_buffer_count(1),
                )?[0]
            };
            Ok(Self {
                width,
                height,
                image,
                memory,
                view,
                framebuffer,
                command_pool,
                command_buffer,
            })
        }

        fn surface(&self, dpy: *mut x11::xlib::Display) -> VkSurface {
            VkSurface {
                dpy,
                dri3_conn: None,
                pixmap: 0,
                picture: 0,
                width: self.width,
                height: self.height,
                format: vk::Format::B8G8R8A8_UNORM,
                image: self.image,
                memory: self.memory,
                view: self.view,
                framebuffer: self.framebuffer,
                command_pool: self.command_pool,
                command_buffer: self.command_buffer,
            }
        }

        fn read_pixel(&self, x: u32, y: u32) -> Result<[u8; 4]> {
            let c = &core()?.device;
            let buf = unsafe {
                c.create_buffer(
                    &vk::BufferCreateInfo::default()
                        .size(4)
                        .usage(vk::BufferUsageFlags::TRANSFER_DST),
                    None,
                )?
            };
            let req = unsafe { c.get_buffer_memory_requirements(buf) };
            let mem = unsafe {
                let mem = c.allocate_memory(
                    &vk::MemoryAllocateInfo::default()
                        .allocation_size(req.size)
                        .memory_type_index(core()?.find_memory_type(
                            req.memory_type_bits,
                            vk::MemoryPropertyFlags::HOST_VISIBLE
                                | vk::MemoryPropertyFlags::HOST_COHERENT,
                        )?),
                    None,
                )?;
                c.bind_buffer_memory(buf, mem, 0)?;
                mem
            };
            let copy = unsafe {
                c.allocate_command_buffers(
                    &vk::CommandBufferAllocateInfo::default()
                        .command_pool(self.command_pool)
                        .level(vk::CommandBufferLevel::PRIMARY)
                        .command_buffer_count(1),
                )?[0]
            };
            let fence = unsafe { c.create_fence(&vk::FenceCreateInfo::default(), None)? };
            unsafe {
                c.begin_command_buffer(
                    copy,
                    &vk::CommandBufferBeginInfo::default()
                        .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT),
                )?;
                c.cmd_copy_image_to_buffer(
                    copy,
                    self.image,
                    vk::ImageLayout::GENERAL,
                    buf,
                    &[vk::BufferImageCopy::default()
                        .buffer_offset(0)
                        .image_subresource(vk::ImageSubresourceLayers {
                            aspect_mask: vk::ImageAspectFlags::COLOR,
                            mip_level: 0,
                            base_array_layer: 0,
                            layer_count: 1,
                        })
                        .image_offset(vk::Offset3D { x: x as i32, y: y as i32, z: 0 })
                        .image_extent(vk::Extent3D { width: 1, height: 1, depth: 1 })],
                );
                c.end_command_buffer(copy)?;
                c.queue_submit(
                    core()?.queue,
                    &[vk::SubmitInfo::default().command_buffers(std::slice::from_ref(&copy))],
                    fence,
                )?;
                c.wait_for_fences(&[fence], true, u64::MAX)?;
                let p = c.map_memory(mem, 0, 4, vk::MemoryMapFlags::empty())? as *const u8;
                let px = std::slice::from_raw_parts(p, 4).try_into().unwrap();
                c.unmap_memory(mem);
                c.destroy_fence(fence, None);
                c.free_command_buffers(self.command_pool, &[copy]);
                c.destroy_buffer(buf, None);
                c.free_memory(mem, None);
                Ok(px)
            }
        }

        /// Copy the whole surface into host memory in one command for bit-exact
        /// comparisons of full frames.
        fn read_pixels(&self) -> Result<Vec<[u8; 4]>> {
            let c = &core()?.device;
            let size = (self.width * self.height * 4) as u64;
            let buf = unsafe {
                c.create_buffer(
                    &vk::BufferCreateInfo::default()
                        .size(size)
                        .usage(vk::BufferUsageFlags::TRANSFER_DST),
                    None,
                )?
            };
            let req = unsafe { c.get_buffer_memory_requirements(buf) };
            let mem = unsafe {
                let mem = c.allocate_memory(
                    &vk::MemoryAllocateInfo::default()
                        .allocation_size(req.size)
                        .memory_type_index(core()?.find_memory_type(
                            req.memory_type_bits,
                            vk::MemoryPropertyFlags::HOST_VISIBLE
                                | vk::MemoryPropertyFlags::HOST_COHERENT,
                        )?),
                    None,
                )?;
                c.bind_buffer_memory(buf, mem, 0)?;
                mem
            };
            let copy = unsafe {
                c.allocate_command_buffers(
                    &vk::CommandBufferAllocateInfo::default()
                        .command_pool(self.command_pool)
                        .level(vk::CommandBufferLevel::PRIMARY)
                        .command_buffer_count(1),
                )?[0]
            };
            let fence = unsafe { c.create_fence(&vk::FenceCreateInfo::default(), None)? };
            unsafe {
                c.begin_command_buffer(
                    copy,
                    &vk::CommandBufferBeginInfo::default()
                        .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT),
                )?;
                c.cmd_copy_image_to_buffer(
                    copy,
                    self.image,
                    vk::ImageLayout::GENERAL,
                    buf,
                    &[vk::BufferImageCopy::default()
                        .buffer_row_length(self.width)
                        .buffer_image_height(self.height)
                        .image_subresource(vk::ImageSubresourceLayers {
                            aspect_mask: vk::ImageAspectFlags::COLOR,
                            mip_level: 0,
                            base_array_layer: 0,
                            layer_count: 1,
                        })
                        .image_extent(vk::Extent3D {
                            width: self.width,
                            height: self.height,
                            depth: 1,
                        })],
                );
                c.end_command_buffer(copy)?;
                c.queue_submit(
                    core()?.queue,
                    &[vk::SubmitInfo::default().command_buffers(std::slice::from_ref(&copy))],
                    fence,
                )?;
                c.wait_for_fences(&[fence], true, u64::MAX)?;
                let p = c.map_memory(mem, 0, size, vk::MemoryMapFlags::empty())? as *const u8;
                let raw = std::slice::from_raw_parts(p, size as usize);
                let out = raw
                    .chunks_exact(4)
                    .map(|c| [c[0], c[1], c[2], c[3]])
                    .collect();
                c.unmap_memory(mem);
                c.destroy_fence(fence, None);
                c.free_command_buffers(self.command_pool, &[copy]);
                c.destroy_buffer(buf, None);
                c.free_memory(mem, None);
                Ok(out)
            }
        }

        fn destroy(&self) {
            let c = &core().unwrap().device;
            unsafe {
                c.destroy_command_pool(self.command_pool, None);
                c.destroy_framebuffer(self.framebuffer, None);
                c.destroy_image_view(self.view, None);
                c.destroy_image(self.image, None);
                c.free_memory(self.memory, None);
            }
        }
    }

    fn orthographic(c: &gl_api::CompatGl, width: f64, height: f64) {
        c.matrix_mode(0x1701);
        c.load_identity();
        c.ortho(0.0, width, height, 0.0, -1.0, 1.0);
        c.matrix_mode(0x1700);
        c.load_identity();
    }

    fn quad(c: &gl_api::CompatGl, x: f32, y: f32, w: f32, h: f32) {
        c.begin(0x0007);
        c.tex_coord2f(0.0, 0.0);
        c.vertex2f(x, y);
        c.tex_coord2f(1.0, 0.0);
        c.vertex2f(x + w, y);
        c.tex_coord2f(1.0, 1.0);
        c.vertex2f(x + w, y + h);
        c.tex_coord2f(0.0, 1.0);
        c.vertex2f(x, y + h);
        c.end();
    }

    #[test]
    fn vulkan_quad_texture_and_bloom() {
        let _guard = test_lock();
        if core().is_err() {
            eprintln!("skipping Vulkan renderer test: no Vulkan driver available");
            return;
        }
        let headless = HeadlessSurface::new(64, 64).unwrap();
        let surface = headless.surface(std::ptr::null_mut());
        let _vulkan = VulkanTestGuard::new();
        set_surface(&surface);
        let c = gl_api::compat().unwrap();

        unsafe {
            gl_api::Viewport(0, 0, 64, 64);
            gl_api::ClearColor(0.0, 0.0, 0.0, 0.0);
            gl_api::Clear(0x4000);
            gl_api::Enable(0x0BE2);
            gl_api::BlendFuncSeparate(1, 0x0303, 1, 0x0303);
            orthographic(c, 64.0, 64.0);

            // Plain red quad in the top-left quadrant (Vulkan pixel y=0 is top).
            c.color4f(1.0, 0.0, 0.0, 1.0);
            quad(c, 0.0, 0.0, 32.0, 32.0);
            submit_frame().unwrap();
            assert_eq!(headless.read_pixel(4, 4).unwrap(), [0, 0, 255, 255]);

            // RGBA icon/glyph texture on the right half -> green.
            let mut tex = 0;
            gl_api::GenTextures(1, &mut tex);
            gl_api::BindTexture(0x0DE1, tex);
            gl_api::TexParameteri(0x0DE1, 0x2800, 0x2601);
            gl_api::TexParameteri(0x0DE1, 0x2801, 0x2601);
            let pixels = [0u8, 255, 0, 255, 0, 255, 0, 255, 0, 255, 0, 255, 0, 255, 0, 255];
            gl_api::TexImage2D(
                0x0DE1, 0, 0x1908, 2, 2, 0, 0x1908, 0x1401,
                pixels.as_ptr() as *const _,
            );
            gl_api::Enable(gl_api::TEXTURE_2D);
            gl_api::BlendFuncSeparate(0x0302, 0x0303, 1, 0x0303);
            c.color4f(1.0, 1.0, 1.0, 1.0);
            quad(c, 32.0, 0.0, 32.0, 32.0);
            submit_frame().unwrap();
            assert_eq!(headless.read_pixel(40, 4).unwrap(), [0, 255, 0, 255]);

            // Offscreen render target + Kawase blur program + final composite.
            let mut fbo = 0;
            let mut rt = [0, 0];
            gl_api::GenFramebuffers(1, &mut fbo);
            gl_api::GenTextures(2, rt.as_mut_ptr());
            for &t in &rt {
                gl_api::BindTexture(0x0DE1, t);
                gl_api::TexParameteri(0x0DE1, 0x2800, 0x2601);
                gl_api::TexParameteri(0x0DE1, 0x2801, 0x2601);
                gl_api::TexImage2D(0x0DE1, 0, 0x1908, 64, 64, 0, 0x1908, 0x1401, std::ptr::null());
            }
            gl_api::BindTexture(0x0DE1, 0);
            gl_api::BindFramebuffer(0x8D40, fbo);
            gl_api::FramebufferTexture2D(0x8D40, 0x8CE0, 0x0DE1, rt[0], 0);
            assert_eq!(gl_api::CheckFramebufferStatus(0x8D40), 0x8CD5);
            gl_api::Disable(gl_api::TEXTURE_2D);
            gl_api::BlendFuncSeparate(1, 0x0303, 1, 0x0303);
            c.color4f(0.0, 0.0, 1.0, 1.0);
            quad(c, 0.0, 32.0, 32.0, 32.0);
            gl_api::BindTexture(0x0DE1, 0);
            submit_frame().unwrap();
            gl_api::BindFramebuffer(0x8D40, fbo);
            gl_api::FramebufferTexture2D(0x8D40, 0x8CE0, 0x0DE1, rt[0], 0);

            // Blur pass reads rt[0] into rt[1].
            gl_api::UseProgram(1);
            gl_api::Uniform1i(1, 0);
            gl_api::Uniform1i(2, 0);
            gl_api::Uniform2f(1, 1.0 / 64.0, 1.0 / 64.0);
            gl_api::FramebufferTexture2D(0x8D40, 0x8CE0, 0x0DE1, rt[1], 0);
            gl_api::Enable(gl_api::TEXTURE_2D);
            gl_api::BindTexture(0x0DE1, rt[0]);
            c.color4f(1.0, 1.0, 1.0, 1.0);
            quad(c, 0.0, 0.0, 64.0, 64.0);
            gl_api::UseProgram(0);
            submit_frame().unwrap();

            // Composite the blurred target onto the shared surface.
            gl_api::BindFramebuffer(0x8D40, 0);
            gl_api::BindTexture(0x0DE1, rt[1]);
            quad(c, 0.0, 32.0, 64.0, 32.0);
            submit_frame().unwrap();
            let px = headless.read_pixel(16, 48).unwrap();
            // B8G8R8A8 byte order: px[0] is blue.
            assert!(px[0] > 20, "expected blue bloom contribution, got {px:?}");

            gl_api::BindTexture(0x0DE1, 0);
            gl_api::DeleteTextures(3, [tex, rt[0], rt[1]].as_ptr());
            gl_api::DeleteFramebuffers(1, &fbo);
        }
        end_frame_before_surface_drop();
        // The test-owned HeadlessSurface frees the Vulkan objects; don't let
        // VkSurface::drop destroy the same handles a second time.
        std::mem::forget(surface);
        headless.destroy();
    }

    #[test]
    fn vulkan_icon_into_bloom_fbo() {
        let _guard = test_lock();
        if core().is_err() {
            eprintln!("skipping Vulkan test: no Vulkan driver available");
            return;
        }
        let headless = HeadlessSurface::new(64, 64).unwrap();
        let surface = headless.surface(std::ptr::null_mut());
        let _vulkan = VulkanTestGuard::new();
        set_surface(&surface);
        let c = gl_api::compat().unwrap();

        unsafe {
            gl_api::Viewport(0, 0, 64, 64);
            gl_api::ClearColor(0.0, 0.0, 0.0, 0.0);
            gl_api::Clear(0x4000);
            gl_api::Enable(0x0BE2);
            gl_api::BlendFuncSeparate(1, 0x0303, 1, 0x0303);
            orthographic(c, 64.0, 64.0);

            // Plain red quad in the top-left quadrant.
            c.color4f(1.0, 0.0, 0.0, 1.0);
            quad(c, 0.0, 0.0, 32.0, 32.0);
            submit_frame().unwrap();
            assert_eq!(headless.read_pixel(4, 4).unwrap(), [0, 0, 255, 255]);

            // RGBA icon texture on the right half -> green.
            let mut tex = 0;
            gl_api::GenTextures(1, &mut tex);
            gl_api::BindTexture(0x0DE1, tex);
            gl_api::TexParameteri(0x0DE1, 0x2800, 0x2601);
            gl_api::TexParameteri(0x0DE1, 0x2801, 0x2601);
            let pixels = [0u8, 255, 0, 255, 0, 255, 0, 255, 0, 255, 0, 255, 0, 255, 0, 255];
            gl_api::TexImage2D(
                0x0DE1, 0, 0x1908, 2, 2, 0, 0x1908, 0x1401,
                pixels.as_ptr() as *const _,
            );
            gl_api::Enable(gl_api::TEXTURE_2D);
            gl_api::BlendFuncSeparate(0x0302, 0x0303, 1, 0x0303);
            c.color4f(1.0, 1.0, 1.0, 1.0);
            quad(c, 32.0, 0.0, 32.0, 32.0);
            submit_frame().unwrap();
            assert_eq!(headless.read_pixel(40, 4).unwrap(), [0, 255, 0, 255]);

            // Now test drawing into an offscreen FBO and compositing back.
            let mut fbo = 0;
            let mut rt = 0;
            gl_api::GenFramebuffers(1, &mut fbo);
            gl_api::GenTextures(1, &mut rt);
            gl_api::BindTexture(0x0DE1, rt);
            gl_api::TexParameteri(0x0DE1, 0x2800, 0x2601);
            gl_api::TexParameteri(0x0DE1, 0x2801, 0x2601);
            gl_api::TexImage2D(0x0DE1, 0, 0x1908, 64, 64, 0, 0x1908, 0x1401, std::ptr::null());
            gl_api::BindTexture(0x0DE1, 0);

            gl_api::BindFramebuffer(0x8D40, fbo);
            gl_api::FramebufferTexture2D(0x8D40, 0x8CE0, 0x0DE1, rt, 0);
            assert_eq!(gl_api::CheckFramebufferStatus(0x8D40), 0x8CD5);
            gl_api::Viewport(0, 0, 64, 64);
            gl_api::ClearColor(0.0, 0.0, 0.0, 0.0);
            gl_api::Clear(0x4000);
            gl_api::Enable(gl_api::TEXTURE_2D);
            gl_api::BlendFuncSeparate(0x0302, 0x0303, 1, 0x0303);
            gl_api::BindTexture(0x0DE1, tex);
            c.color4f(1.0, 1.0, 1.0, 1.0);
            quad(c, 0.0, 0.0, 32.0, 32.0);
            gl_api::BindTexture(0x0DE1, 0);
            submit_frame().unwrap();

            // Composite FBO onto screen.
            gl_api::BindFramebuffer(0x8D40, 0);
            gl_api::Viewport(0, 0, 64, 64);
            gl_api::ClearColor(0.0, 0.0, 0.0, 0.0);
            gl_api::Clear(0x4000);
            gl_api::Enable(gl_api::TEXTURE_2D);
            gl_api::BlendFuncSeparate(1, 0x0303, 1, 0x0303);
            gl_api::BindTexture(0x0DE1, rt);
            c.color4f(1.0, 1.0, 1.0, 1.0);
            quad(c, 0.0, 0.0, 64.0, 64.0);
            gl_api::BindTexture(0x0DE1, 0);
            submit_frame().unwrap();

            let px = headless.read_pixel(4, 60).unwrap();
            assert!(px[1] > 20, "icon via FBO composite: expected green, got {px:?}");

            gl_api::DeleteTextures(2, [tex, rt].as_ptr());
            gl_api::DeleteFramebuffers(1, &fbo);
        }
        end_frame_before_surface_drop();
        std::mem::forget(surface);
        headless.destroy();
    }
    #[test]
    fn bloom_scissor_covers_source_support_only() {
        let w = 256u32;
        let h = 256u32;
        let proj = mat_ortho(0.0, w as f32, h as f32, 0.0, -1.0, 1.0);
        let src_img = vk::Image::from_raw(1);
        let ping_img = vk::Image::from_raw(2);
        let pong_img = vk::Image::from_raw(3);
        let mut textures = HashMap::new();
        for (id, image) in [(1, src_img), (2, ping_img), (3, pong_img)] {
            textures.insert(
                id,
                VkTexture {
                    image,
                    view: vk::ImageView::null(),
                    memory: vk::DeviceMemory::null(),
                    sampler: vk::Sampler::null(),
                    desc: vk::DescriptorSet::null(),
                    width: w,
                    height: h,
                    linear: true,
                    render_target: true,
                    vk_fb: vk::Framebuffer::null(),
                },
            );
        }
        let target = |image| Target {
            image,
            fb: vk::Framebuffer::null(),
            width: w,
            height: h,
        };
        let quad = |x: f32, y: f32, size: f32| {
            let pts = [
                (x, y),
                (x + size, y),
                (x + size, y + size),
                (x, y),
                (x + size, y + size),
                (x, y + size),
            ];
            pts.iter()
                .map(|&(x, y)| Vertex {
                    x,
                    y,
                    u: 0.0,
                    v: 0.0,
                    r: 1.0,
                    g: 1.0,
                    b: 1.0,
                    a: 1.0,
                })
                .collect()
        };
        let mut ops = vec![
            Op::Clear {
                target: target(src_img),
                color: [0.0; 4],
            },
            Op::Draw {
                target: target(src_img),
                vertices: quad(32.0, 32.0, 24.0),
                tex: 0,
                blend: NO_BLEND,
                mvp: proj,
                scissor: None,
                blur_kind: 0,
                texel: [0.0; 2],
            },
        ];
        // Five Kawase passes with blur=2 (scales 0.5, 1, 1.5, 1, 0.5).
        for (pass, scale) in [0.5f32, 1.0, 1.5, 1.0, 0.5].iter().enumerate() {
            let out = if pass % 2 == 0 { ping_img } else { pong_img };
            let inp = if pass % 2 == 0 { 1 } else { 2 };
            ops.push(Op::Draw {
                target: target(out),
                vertices: quad(0.0, 0.0, 256.0),
                tex: inp,
                blend: NO_BLEND,
                mvp: proj,
                scissor: None,
                blur_kind: 1 + (pass == 2) as u32,
                texel: [2.0 * scale / w as f32, 2.0 * scale / h as f32],
            });
        }
        // Final composite samples the last (pong) texture.
        ops.push(Op::Draw {
            target: target(vk::Image::from_raw(9)),
            vertices: quad(0.0, 0.0, 256.0),
            tex: 2,
            blend: NO_BLEND,
            mvp: proj,
            scissor: None,
            blur_kind: 0,
            texel: [0.0; 2],
        });

        restrict_bloom_scissors(&mut ops, &textures);
        let boxes: Vec<[i32; 4]> = ops[2..7]
            .iter()
            .map(|op| match op {
                Op::Draw { scissor: Some(s), .. } => topleft_from_scissor(*s, h as i32),
                _ => panic!("expected scissored blur draw"),
            })
            .collect();
        // Progressive boxes: each pass covers the previous pass's sample taps.
        for win in boxes.windows(2) {
            assert!(win[0][0] <= win[1][0] && win[0][1] <= win[1][1]);
            assert!(win[0][2] >= win[1][2] && win[0][3] >= win[1][3]);
        }
        // Source [32,56] expanded by the sum of pass kernels; far smaller than 256x256.
        assert!(boxes[4][0] >= 12 && boxes[4][0] <= 15, "last box={:?}", boxes[4]);
        assert!(boxes[4][2] <= 76 && boxes[4][3] <= 76, "last box={:?}", boxes[4]);
        assert!(boxes[0][2] < 128 && boxes[0][3] < 128, "first box too large: {:?}", boxes[0]);
        let composite = match ops.last().unwrap() {
            Op::Draw { scissor, .. } => *scissor,
            _ => panic!("expected composite draw"),
        };
        assert_eq!(composite, Some(match &ops[6] {
            Op::Draw { scissor: Some(s), .. } => *s,
            _ => panic!("expected last blur scissor"),
        }));
        // The full source clear becomes a bounded no-blend quad covering the
        // first pass's entire sample region (its box expanded by kernel 1).
        let expected = expand_box(boxes[0], 3, 3, w as i32, h as i32);
        match &ops[0] {
            Op::Draw { vertices, mvp, tex, blend, blur_kind, scissor, .. } => {
                assert_eq!((*tex, *blur_kind, *scissor), (0, 0, None));
                assert!(*blend == NO_BLEND);
                assert!(vertices.iter().all(|v| [v.r, v.g, v.b, v.a] == [0.0; 4]));
                let bb = draw_bbox(mvp, vertices, w, h).unwrap();
                assert_eq!(bb, [expected[0] as f32, expected[1] as f32,
                                expected[2] as f32, expected[3] as f32],
                           "clear quad bbox={bb:?} expected={expected:?}");
            }
            _ => panic!("expected bounded clear quad"),
        }
    }

    /// Bit-exact comparison of the full Kawase bloom chain with scissor
    /// restriction on and off, on the real Vulkan device. This guards the
    /// support-radius math and the bounded source clear against visual drift.
    #[test]
    fn bloom_scissor_matches_unrestricted_pixels() {
        let _guard = test_lock();
        if core().is_err() {
            eprintln!("skipping Vulkan test: no Vulkan driver available");
            return;
        }
        let w = 128u32;
        let headless = HeadlessSurface::new(w, w).unwrap();
        let surface = headless.surface(std::ptr::null_mut());
        let _vulkan = VulkanTestGuard::new();
        set_surface(&surface);
        let c = gl_api::compat().unwrap();

        let mut fbo = 0;
        let mut rt = [0, 0, 0];
        unsafe {
            gl_api::GenFramebuffers(1, &mut fbo);
            gl_api::GenTextures(3, rt.as_mut_ptr());
            for &t in &rt {
                gl_api::BindTexture(0x0DE1, t);
                gl_api::TexParameteri(0x0DE1, 0x2800, 0x2601);
                gl_api::TexParameteri(0x0DE1, 0x2801, 0x2601);
                gl_api::TexImage2D(0x0DE1, 0, 0x1908, w as i32, w as i32, 0, 0x1908, 0x1401, std::ptr::null());
            }
            gl_api::BindTexture(0x0DE1, 0);

            let background = || {
                gl_api::BindFramebuffer(0x8D40, 0);
                gl_api::Viewport(0, 0, w as i32, w as i32);
                gl_api::Disable(gl_api::SCISSOR_TEST);
                gl_api::Disable(gl_api::TEXTURE_2D);
                gl_api::ClearColor(0.05, 0.07, 0.11, 1.0);
                gl_api::Clear(0x4000);
                orthographic(c, w as f64, w as f64);
            };
            let bloom_canvas = |blur: f32, x: f32, y: f32, size: f32, color: [f32; 4]| {
                // Mirrors Bloom::render: clear source, draw small icon, five
                // Kawase passes, then composite over the surface under the
                // caller's scissor.
                gl_api::Disable(gl_api::SCISSOR_TEST);
                gl_api::BindFramebuffer(0x8D40, fbo);
                gl_api::FramebufferTexture2D(0x8D40, 0x8CE0, 0x0DE1, rt[0], 0);
                gl_api::Viewport(0, 0, w as i32, w as i32);
                gl_api::ClearColor(0.0, 0.0, 0.0, 0.0);
                gl_api::Clear(0x4000);
                gl_api::Enable(gl_api::BLEND);
                gl_api::BlendFuncSeparate(0x0302, 0x0303, 1, 0x0303);
                c.color4f(color[0], color[1], color[2], color[3]);
                quad(c, x, y, size, size);
                gl_api::Disable(gl_api::BLEND);

                gl_api::UseProgram(1);
                gl_api::Enable(gl_api::TEXTURE_2D);
                gl_api::Uniform1i(1, 0);
                let mut input = rt[0];
                let mut output = rt[1];
                for (pass, scale) in [0.5f32, 1.0, 1.5, 1.0, 0.5].iter().enumerate() {
                    gl_api::Uniform1i(2, if pass == 2 { 1 } else { 0 });
                    gl_api::FramebufferTexture2D(0x8D40, 0x8CE0, 0x0DE1, output, 0);
                    gl_api::ActiveTexture(gl_api::TEXTURE0);
                    gl_api::BindTexture(0x0DE1, input);
                    gl_api::Uniform2f(1, blur * scale / w as f32, blur * scale / w as f32);
                    // Bloom's flipped-V full-screen quad.
                    c.begin(0x0007);
                    c.tex_coord2f(0.0, 1.0);
                    c.vertex2f(0.0, 0.0);
                    c.tex_coord2f(1.0, 1.0);
                    c.vertex2f(w as f32, 0.0);
                    c.tex_coord2f(1.0, 0.0);
                    c.vertex2f(w as f32, w as f32);
                    c.tex_coord2f(0.0, 0.0);
                    c.vertex2f(0.0, w as f32);
                    c.end();
                    let drawn = output;
                    input = drawn;
                    output = if drawn == rt[1] { rt[2] } else { rt[1] };
                }
                gl_api::UseProgram(0);
                gl_api::BindFramebuffer(0x8D40, 0);
                gl_api::Enable(gl_api::SCISSOR_TEST);
                gl_api::Scissor(0, 10, w as i32, 106);
                gl_api::Enable(gl_api::BLEND);
                gl_api::BlendFuncSeparate(0x0302, 0x0303, 1, 0x0303);
                gl_api::BindTexture(0x0DE1, input);
                c.color4f(1.0, 1.0, 1.0, 0.8);
                // Bloom::render composites with the same flipped-V quad as its
                // offscreen passes (the shader flips V again for FBO textures).
                c.begin(0x0007);
                c.tex_coord2f(0.0, 1.0);
                c.vertex2f(0.0, 0.0);
                c.tex_coord2f(1.0, 1.0);
                c.vertex2f(w as f32, 0.0);
                c.tex_coord2f(1.0, 0.0);
                c.vertex2f(w as f32, w as f32);
                c.tex_coord2f(0.0, 0.0);
                c.vertex2f(0.0, w as f32);
                c.end();
                gl_api::Disable(gl_api::SCISSOR_TEST);
                gl_api::BindTexture(0x0DE1, 0);
            };
            // Multiple frames with shifting bloom footprints exercise stale
            // ping/pong and source contents carried over from prior frames.
            for frame in 0..4u32 {
                let dx = frame as f32 * 7.0;
                let scene = || {
                    bloom_canvas(3.0, 20.0 + dx, 24.0 + dx, 22.0, [0.2, 1.0, 0.3, 1.0]);
                    bloom_canvas(8.0, 66.0 - dx, 72.0 - dx, 14.0, [1.0, 0.4, 0.2, 1.0]);
                };

                background();
                scene();
                submit_frame_restricted(false).unwrap();
                let reference = headless.read_pixels().unwrap();
                assert!(reference.iter().any(|p| p.iter().copied().max().unwrap() > 40), "expected visible bloom");

                background();
                scene();
                submit_frame_restricted(true).unwrap();
                let optimized = headless.read_pixels().unwrap();
                let diffs: Vec<(usize, usize, [u8; 4], [u8; 4])> = optimized
                    .iter()
                    .zip(reference.iter())
                    .enumerate()
                    .filter_map(|(i, (a, b))| {
                        (a != b).then(|| (i % w as usize, i / w as usize, *a, *b))
                    })
                    .collect();
                let max_diff = diffs.iter().map(|(_, _, a, b)| {
                    (0..4).map(|i| (a[i] as i32 - b[i] as i32).abs()).max().unwrap()
                }).max().unwrap_or(0);
                assert!(
                    diffs.is_empty(),
                    "frame {frame}: scissored bloom changed {} pixels; max_diff={}; first={:?}; worst={:?}",
                    diffs.len(), max_diff,
                    diffs.iter().take(4).collect::<Vec<_>>(),
                    diffs.iter().max_by_key(|d| (0..4).map(|i| (d.2[i] as i32 - d.3[i] as i32).abs()).max().unwrap())
                );
            }
            gl_api::DeleteTextures(3, [rt[0], rt[1], rt[2]].as_ptr());
            gl_api::DeleteFramebuffers(1, &fbo);
        }
        end_frame_before_surface_drop();
        std::mem::forget(surface);
        headless.destroy();
    }

}
