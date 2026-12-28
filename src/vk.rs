//! Vulkan instance/device and zero-copy X11 presentation surface.
//!
//! The surface is a Vulkan image allocated with exportable DMA-BUF memory,
//! imported into X11 via DRI3 as an ARGB32 pixmap and wrapped in an XRender
//! picture. XRender composites that pixmap directly: there is no
//! `vkCmdCopyImageToBuffer`, no `glReadPixels` and no `XPutImage` copy.
//!
//! Selected at runtime with `--vulkan`.

#![allow(dead_code)]

use std::error::Error;
use std::ffi::c_void;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::ptr;
use std::sync::OnceLock;

use ash::{ext, khr, vk};
use x11::xlib;
use x11::xrender;
use x11rb::connection::Connection;
use x11rb::protocol::dri3::ConnectionExt as _;
use x11rb::protocol::render::ConnectionExt as _;
use x11rb::protocol::xproto::{ConnectionExt as _, Pixmap};
use x11rb::xcb_ffi::XCBConnection;

#[link(name = "X11-xcb")]
unsafe extern "C" {
    fn XGetXCBConnection(dpy: *mut xlib::Display) -> *mut c_void;
}

pub type Result<T = ()> = std::result::Result<T, Box<dyn Error>>;

pub struct VkCore {
    pub entry: ash::Entry,
    pub instance: ash::Instance,
    pub physical: vk::PhysicalDevice,
    pub device: ash::Device,
    pub queue: vk::Queue,
    pub queue_family: u32,
    pub memory_props: vk::PhysicalDeviceMemoryProperties,
    pub ext_image_drm: ext::image_drm_format_modifier::Device,
    pub khr_external_mem: khr::external_memory_fd::Device,
    /// Shared render pass used by all surfaces, pipelines and framebuffers.
    /// All color attachments use B8G8R8A8_UNORM with LOAD/STORE and GENERAL
    /// layout, so a single render pass is compatible with every target.
    pub render_pass: vk::RenderPass,
}

static CORE: OnceLock<std::result::Result<VkCore, String>> = OnceLock::new();

pub fn core() -> Result<&'static VkCore> {
    match CORE.get_or_init(|| VkCore::new().map_err(|e| e.to_string())) {
        Ok(c) => Ok(c),
        Err(e) => Err(e.clone().into()),
    }
}

impl VkCore {
    fn new() -> Result<Self> {
        let entry = unsafe { ash::Entry::load()? };
        let app = vk::ApplicationInfo::default()
            .application_name(c"rwm")
            .api_version(vk::make_api_version(0, 1, 1, 0));
        let exts = [
            khr::external_memory_capabilities::NAME.as_ptr(),
            khr::get_physical_device_properties2::NAME.as_ptr(),
        ];
        let create = vk::InstanceCreateInfo::default()
            .application_info(&app)
            .enabled_extension_names(&exts);
        let instance = unsafe { entry.create_instance(&create, None)? };

        let pdevs = unsafe { instance.enumerate_physical_devices()? };
        let physical = pdevs
            .iter()
            .copied()
            .find(|&p| {
                unsafe {
                    let exts = instance
                        .enumerate_device_extension_properties(p)
                        .unwrap_or_default();
                    exts.iter().any(|e| {
                        std::ffi::CStr::from_ptr(e.extension_name.as_ptr())
                            == ext::image_drm_format_modifier::NAME
                    })
                }
            })
            .or_else(|| pdevs.first().copied())
            .ok_or("no Vulkan physical device")?;
        let memory_props = unsafe { instance.get_physical_device_memory_properties(physical) };
        let qfamilies =
            unsafe { instance.get_physical_device_queue_family_properties(physical) };
        let queue_family = qfamilies
            .iter()
            .enumerate()
            .find(|(_, q)| q.queue_flags.contains(vk::QueueFlags::GRAPHICS))
            .map(|(i, _)| i as u32)
            .ok_or("no Vulkan graphics queue")?;

        let prio = [1.0f32];
        let qinfo = [vk::DeviceQueueCreateInfo::default()
            .queue_family_index(queue_family)
            .queue_priorities(&prio)];
        let dev_exts = [
            khr::external_memory::NAME.as_ptr(),
            khr::external_memory_fd::NAME.as_ptr(),
            ext::external_memory_dma_buf::NAME.as_ptr(),
            ext::image_drm_format_modifier::NAME.as_ptr(),
        ];
        let dcreate = vk::DeviceCreateInfo::default()
            .queue_create_infos(&qinfo)
            .enabled_extension_names(&dev_exts);
        let device = unsafe { instance.create_device(physical, &dcreate, None)? };
        let queue = unsafe { device.get_device_queue(queue_family, 0) };
        let ext_image_drm = ext::image_drm_format_modifier::Device::new(&instance, &device);
        let khr_external_mem = khr::external_memory_fd::Device::new(&instance, &device);

        let render_pass = unsafe {
            let attachment = [vk::AttachmentDescription::default()
                .format(vk::Format::B8G8R8A8_UNORM)
                .samples(vk::SampleCountFlags::TYPE_1)
                .load_op(vk::AttachmentLoadOp::LOAD)
                .store_op(vk::AttachmentStoreOp::STORE)
                .initial_layout(vk::ImageLayout::GENERAL)
                .final_layout(vk::ImageLayout::GENERAL)];
            let color_ref = [vk::AttachmentReference {
                attachment: 0,
                layout: vk::ImageLayout::GENERAL,
            }];
            let subpass = [vk::SubpassDescription::default()
                .pipeline_bind_point(vk::PipelineBindPoint::GRAPHICS)
                .color_attachments(&color_ref)];
            device.create_render_pass(
                &vk::RenderPassCreateInfo::default()
                    .attachments(&attachment)
                    .subpasses(&subpass),
                None,
            )?
        };

        Ok(Self {
            entry,
            instance,
            physical,
            device,
            queue,
            queue_family,
            memory_props,
            ext_image_drm,
            khr_external_mem,
            render_pass,
        })
    }

    pub fn find_memory_type(
        &self,
        type_bits: u32,
        flags: vk::MemoryPropertyFlags,
    ) -> Result<u32> {
        for i in 0..self.memory_props.memory_type_count {
            if (type_bits & (1 << i)) != 0
                && self.memory_props.memory_types[i as usize]
                    .property_flags
                    .contains(flags)
            {
                return Ok(i);
            }
        }
        Err("no suitable Vulkan memory type".into())
    }
}

pub struct VkSurface {
    pub(crate) dpy: *mut xlib::Display,
    /// The XCB connection embedded in `dpy` (borrowed, never disconnected).
    /// DRI3 and XRender resources are created on this connection so they belong
    /// to the same X11 client as Xlib's picture/composite calls.
    pub(crate) dri3_conn: Option<XCBConnection>,
    pub(crate) pixmap: Pixmap,
    pub(crate) picture: xrender::Picture,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) format: vk::Format,
    pub(crate) image: vk::Image,
    pub(crate) memory: vk::DeviceMemory,
    pub(crate) view: vk::ImageView,
    pub(crate) framebuffer: vk::Framebuffer,
    pub(crate) command_pool: vk::CommandPool,
    pub(crate) command_buffer: vk::CommandBuffer,
}

impl VkSurface {
    pub fn new(
        dpy: *mut xlib::Display,
        _visual: *mut xlib::Visual,
        width: u32,
        height: u32,
    ) -> Result<Self> {
        let width = width.max(1);
        let height = height.max(1);
        let core = core()?;
        let format = vk::Format::B8G8R8A8_UNORM;
        // DRM_FORMAT_MOD_LINEAR: exported as ARGB8888 (DRM fourcc AR24).
        let modifier = 0u64;

        let mut modifier_list =
            vk::ImageDrmFormatModifierListCreateInfoEXT::default()
                .drm_format_modifiers(std::slice::from_ref(&modifier));
        let mut ext_mem = vk::ExternalMemoryImageCreateInfo::default()
            .handle_types(vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT);
        ext_mem.p_next =
            (&mut modifier_list as *mut vk::ImageDrmFormatModifierListCreateInfoEXT) as *mut _;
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
            .tiling(vk::ImageTiling::DRM_FORMAT_MODIFIER_EXT)
            .usage(vk::ImageUsageFlags::COLOR_ATTACHMENT
                | vk::ImageUsageFlags::SAMPLED
                | vk::ImageUsageFlags::TRANSFER_SRC
                | vk::ImageUsageFlags::TRANSFER_DST)
            .sharing_mode(vk::SharingMode::EXCLUSIVE)
            .initial_layout(vk::ImageLayout::UNDEFINED)
            .push_next(&mut ext_mem);
        let image = unsafe { core.device.create_image(&image_info, None)? };
        let req = unsafe { core.device.get_image_memory_requirements(image) };
        let mem_type = core.find_memory_type(req.memory_type_bits, vk::MemoryPropertyFlags::empty())?;
        let mut export_info = vk::ExportMemoryAllocateInfo::default()
            .handle_types(vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT);
        let alloc_info = vk::MemoryAllocateInfo::default()
            .allocation_size(req.size)
            .memory_type_index(mem_type)
            .push_next(&mut export_info);
        let memory = unsafe { core.device.allocate_memory(&alloc_info, None)? };
        unsafe { core.device.bind_image_memory(image, memory, 0)? };

        let mut props = vk::ImageDrmFormatModifierPropertiesEXT::default();
        unsafe {
            core.ext_image_drm
                .get_image_drm_format_modifier_properties(image, &mut props)?
        };

        let sub = vk::ImageSubresource {
            aspect_mask: vk::ImageAspectFlags::MEMORY_PLANE_0_EXT,
            mip_level: 0,
            array_layer: 0,
        };
        let layout = unsafe { core.device.get_image_subresource_layout(image, sub) };
        let stride = (layout.row_pitch as u32).max(width * 4);
        let offset = layout.offset as u32;

        let fd_info = vk::MemoryGetFdInfoKHR::default()
            .memory(memory)
            .handle_type(vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT);
        let fd = unsafe { core.khr_external_mem.get_memory_fd(&fd_info)? };
        let dmabuf_fd = unsafe { OwnedFd::from_raw_fd(fd) };

        let (dri3_conn, pixmap, picture) =
            Self::create_x_pixmap_from_dmabuf(dpy, width, height, &dmabuf_fd, stride, offset, modifier)?;
        drop(dmabuf_fd);

        let range = vk::ImageSubresourceRange {
            aspect_mask: vk::ImageAspectFlags::COLOR,
            base_mip_level: 0,
            level_count: 1,
            base_array_layer: 0,
            layer_count: 1,
        };
        let view_info = vk::ImageViewCreateInfo::default()
            .image(image)
            .view_type(vk::ImageViewType::TYPE_2D)
            .format(format)
            .subresource_range(range);
        let view = unsafe { core.device.create_image_view(&view_info, None)? };

        let attachments = [view];
        let fb_info = vk::FramebufferCreateInfo::default()
            .render_pass(core.render_pass)
            .attachments(&attachments)
            .width(width)
            .height(height)
            .layers(1);
        let framebuffer = unsafe { core.device.create_framebuffer(&fb_info, None)? };
        let pool_info = vk::CommandPoolCreateInfo::default()
            .queue_family_index(core.queue_family)
            .flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER);
        let command_pool = unsafe { core.device.create_command_pool(&pool_info, None)? };
        let alloc = vk::CommandBufferAllocateInfo::default()
            .command_pool(command_pool)
            .level(vk::CommandBufferLevel::PRIMARY)
            .command_buffer_count(1);
        let command_buffer = unsafe { core.device.allocate_command_buffers(&alloc)?[0] };

        let s = Self {
            dpy,
            dri3_conn: Some(dri3_conn),
            pixmap,
            picture,
            width,
            height,
            format,
            image,
            memory,
            view,
            framebuffer,
            command_pool,
            command_buffer,
        };
        // Start transparent: XRender composites the Vulkan image directly.
        unsafe {
            let fence = core
                .device
                .create_fence(&vk::FenceCreateInfo::default(), None)?;
            core.device.begin_command_buffer(
                s.command_buffer,
                &vk::CommandBufferBeginInfo::default()
                    .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT),
            )?;
            core.device.cmd_pipeline_barrier(
                s.command_buffer,
                vk::PipelineStageFlags::TOP_OF_PIPE,
                vk::PipelineStageFlags::TRANSFER | vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT | vk::PipelineStageFlags::ALL_GRAPHICS,
                vk::DependencyFlags::empty(),
                &[],
                &[],
                &[vk::ImageMemoryBarrier::default()
                    .src_access_mask(vk::AccessFlags::empty())
                    .dst_access_mask(vk::AccessFlags::TRANSFER_WRITE | vk::AccessFlags::TRANSFER_READ | vk::AccessFlags::COLOR_ATTACHMENT_WRITE | vk::AccessFlags::COLOR_ATTACHMENT_READ | vk::AccessFlags::SHADER_READ | vk::AccessFlags::MEMORY_READ | vk::AccessFlags::MEMORY_WRITE)
                    .old_layout(vk::ImageLayout::UNDEFINED)
                    .new_layout(vk::ImageLayout::GENERAL)
                    .image(s.image)
                    .subresource_range(range)],
            );
            core.device.cmd_clear_color_image(
                s.command_buffer,
                s.image,
                vk::ImageLayout::GENERAL,
                &vk::ClearColorValue {
                    float32: [0.0, 0.0, 0.0, 0.0],
                },
                &[range],
            );
            core.device.end_command_buffer(s.command_buffer)?;
            core.device.queue_submit(
                core.queue,
                &[vk::SubmitInfo::default()
                    .command_buffers(std::slice::from_ref(&s.command_buffer))],
                fence,
            )?;
            core.device.wait_for_fences(&[fence], true, u64::MAX)?;
            core.device.destroy_fence(fence, None);
        }
        crate::gl_api::set_vulkan_active(true);
        Ok(s)
    }

    fn create_x_pixmap_from_dmabuf(
        dpy: *mut xlib::Display,
        width: u32,
        height: u32,
        fd: &OwnedFd,
        stride: u32,
        offset: u32,
        modifier: u64,
    ) -> Result<(XCBConnection, Pixmap, xrender::Picture)> {
        unsafe {
            // Use the XCB connection owned by libX11 so pixmap/picture IDs are
            // in the same X client resource space as XRenderComposite on `dpy`.
            let raw = XGetXCBConnection(dpy);
            if raw.is_null() {
                return Err("libX11 was not built with XCB support".into());
            }
            let conn = XCBConnection::from_raw_xcb_connection(raw, false)
                .map_err(|e| format!("XGetXCBConnection wrapper: {e}"))?;
            let screen_num = xlib::XDefaultScreen(dpy) as usize;
            let root = conn.setup().roots[screen_num].root;
            let pixmap: Pixmap = conn.generate_id()?;

            let dup_fd = libc::dup(fd.as_raw_fd());
            if dup_fd < 0 {
                return Err("dup(dmabuf fd) failed".into());
            }
            let owned = OwnedFd::from_raw_fd(dup_fd);
            let buffers_ok = {
                let res = conn.dri3_pixmap_from_buffers(
                    pixmap,
                    root,
                    width as u16,
                    height as u16,
                    stride,
                    offset,
                    0,
                    0,
                    0,
                    0,
                    0,
                    0,
                    32,
                    32,
                    modifier,
                    vec![owned],
                );
                match res {
                    Ok(cookie) => cookie.check().is_ok(),
                    Err(_) => false,
                }
            };

            let final_pixmap = if buffers_ok {
                pixmap
            } else {
                let pixmap2: Pixmap = conn.generate_id()?;
                let dup_fd2 = libc::dup(fd.as_raw_fd());
                if dup_fd2 < 0 {
                    return Err("DRI3 pixmap_from_buffers failed and dup failed".into());
                }
                let owned2 = OwnedFd::from_raw_fd(dup_fd2);
                let size = stride * height;
                conn.dri3_pixmap_from_buffer(
                    pixmap2,
                    root,
                    size,
                    width as u16,
                    height as u16,
                    stride as u16,
                    32,
                    32,
                    owned2,
                )
                .map_err(|e| format!("DRI3 pixmap_from_buffer failed: {e}"))?
                .check()
                .map_err(|e| format!("DRI3 pixmap_from_buffer check failed: {e}"))?;
                pixmap2
            };
            if !buffers_ok {
                // The unused `pixmap` ID was never created on the server; free
                // nothing for it.
            }

            let fmt = xrender::XRenderFindStandardFormat(dpy, xrender::PictStandardARGB32);
            if fmt.is_null() {
                return Err("XRender has no ARGB32 picture format".into());
            }
            let fmt_id = (*fmt).id as u32;
            let picture: u32 = conn.generate_id()?;
            conn.render_create_picture(
                picture,
                final_pixmap,
                fmt_id,
                &x11rb::protocol::render::CreatePictureAux::default(),
            )
            .map_err(|e| format!("XRenderCreatePicture for Vulkan dmabuf: {e}"))?
            .check()
            .map_err(|e| format!("XRenderCreatePicture for Vulkan dmabuf failed: {e}"))?;
            conn.flush()?;
            Ok((conn, final_pixmap, picture as xrender::Picture))
        }
    }

    pub fn picture(&self) -> xrender::Picture {
        self.picture
    }
    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }
    pub fn make_current(&self) -> Result<()> {
        crate::gl_api::set_vulkan_active(true);
        crate::vk_render::set_surface(self);
        Ok(())
    }
    /// Waits until the frame is complete on the GPU, so XRender can read it.
    pub fn finish(&mut self) -> Result<()> {
        self.submit_async()?;
        // The shared image barrier in submit_frame makes the DMA-BUF content
        // visible to XRender before the frame-done signal.
        crate::vk_render::wait_frame()?;
        Ok(())
    }

    /// Queues the frame without waiting. Returns `true` when the GPU is still
    /// writing the surface; XRender may read it only after
    /// `vk_render::frame_idle()` reports completion.
    pub fn submit_async(&mut self) -> Result<bool> {
        crate::vk_render::set_surface(self);
        crate::vk_render::submit_frame_async()
    }
    pub fn resize(&mut self, width: u32, height: u32) -> Result<()> {
        let width = width.max(1);
        let height = height.max(1);
        if (width, height) == (self.width, self.height) {
            return Ok(());
        }
        crate::vk_render::end_frame_before_surface_drop();
        let dpy = self.dpy;
        let new = Self::new(dpy, ptr::null_mut(), width, height)?;
        *self = new;
        crate::vk_render::set_surface(self);
        Ok(())
    }
}

impl Drop for VkSurface {
    fn drop(&mut self) {
        crate::vk_render::end_frame_before_surface_drop();
        unsafe {
            if let Ok(c) = core() {
                let _ = c.device.device_wait_idle();
                c.device.destroy_command_pool(self.command_pool, None);
                c.device.destroy_framebuffer(self.framebuffer, None);
                c.device.destroy_image_view(self.view, None);
                c.device.destroy_image(self.image, None);
                c.device.free_memory(self.memory, None);
            }
            if let Some(conn) = self.dri3_conn.as_ref() {
                if self.picture != 0 {
                    let _ = conn.render_free_picture(self.picture as u32);
                }
                if self.pixmap != 0 {
                    let _ = conn.free_pixmap(self.pixmap);
                }
                let _ = conn.flush();
            }
        }
        self.dri3_conn = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::env;
    use std::ffi::CString;

    /// End-to-end test of the zero-copy Vulkan -> DMA-BUF -> DRI3 -> XRender
    /// surface. Set `RWM_VULKAN_X11_TEST=1` and run with `DISPLAY` pointing at
    /// an X server with DRI3 (and a Vulkan ICD with DMA-BUF export support).
    #[test]
    fn dri3_dmabuf_surface() {
        if env::var_os("RWM_VULKAN_X11_TEST").is_none() {
            return;
        }
        let name = env::var("DISPLAY").unwrap_or_else(|_| ":0".into());
        let cname = CString::new(name).unwrap();
        let dpy = unsafe { xlib::XOpenDisplay(cname.as_ptr()) };
        assert!(!dpy.is_null(), "cannot open X display");
        let _guard = crate::gl_api::GPU_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut surface = VkSurface::new(dpy, ptr::null_mut(), 64, 64)
            .expect("Vulkan zero-copy DRI3 surface creation");
        assert_eq!(surface.size(), (64, 64));
        assert_ne!(surface.pixmap, 0);
        assert_ne!(surface.picture, 0);
        surface.make_current().unwrap();
        let c = crate::gl_api::compat().unwrap();
        unsafe {
            crate::gl_api::Viewport(0, 0, 64, 64);
            crate::gl_api::ClearColor(0.0, 0.0, 0.0, 0.0);
            crate::gl_api::Clear(0x4000);
            c.matrix_mode(0x1701);
            c.load_identity();
            c.ortho(0.0, 64.0, 64.0, 0.0, -1.0, 1.0);
            c.matrix_mode(0x1700);
            c.load_identity();
            c.color4f(1.0, 0.0, 0.0, 1.0);
            c.begin(0x0007);
            c.vertex2f(0.0, 0.0);
            c.vertex2f(64.0, 0.0);
            c.vertex2f(64.0, 64.0);
            c.vertex2f(0.0, 64.0);
            c.end();
        }
        surface.finish().unwrap();
        let pixel = unsafe {
            let img = xlib::XGetImage(
                dpy,
                surface.pixmap as u64,
                4,
                4,
                1,
                1,
                !0,
                xlib::ZPixmap,
            );
            assert!(!img.is_null(), "XGetImage on DRI3 dmabuf pixmap failed");
            let px = *((*img).data as *const u32);
            xlib::XDestroyImage(img);
            px
        };
        assert_eq!(pixel & 0x00ff_ffff, 0x00ff_0000, "expected red in X pixmap");
        unsafe { xlib::XCloseDisplay(dpy) };
    }
}
