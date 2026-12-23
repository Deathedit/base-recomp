//! Guest physical memory owned by the GPU driver, for drivers that can't
//! import our memfd as a host pointer. amdgpu takes only anonymous memory
//! there (Mesa asks for `AMDGPU_GEM_USERPTR_ANONONLY`), and the physical
//! windows need a shared mapping to alias each other, so on RADV the import
//! fails and the renderer would copy through a mirror.
//!
//! Instead, before any guest code runs, a short-lived Vulkan device of the
//! renderer's GPU allocates the 512 MiB as exportable, host-cached memory
//! and exports it as a dma-buf. The platform maps that dma-buf into the
//! three physical windows in place of the memfd, and the renderer imports
//! it again (`import`): the CPU and the GPU then use the same pages.
//!
//! On by default for RADV only. `RECOMP_PHYSICAL_DMABUF=0` off, `=1` on for
//! any driver that can export and map a dma-buf (for testing).

use anyhow::Result;
use ash::vk;

#[cfg(target_os = "linux")]
mod sys {
    use super::*;
    use anyhow::{Context, anyhow, bail};
    use std::ffi::CStr;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::sync::OnceLock;

    const HANDLE: vk::ExternalMemoryHandleTypeFlags = vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT;
    const USAGE: vk::BufferUsageFlags = vk::BufferUsageFlags::from_raw(
        vk::BufferUsageFlags::STORAGE_BUFFER.as_raw() | vk::BufferUsageFlags::TRANSFER_SRC.as_raw() | vk::BufferUsageFlags::TRANSFER_DST.as_raw(),
    );

    /// The dma-buf, kept for the renderer's import.
    static FD: OnceLock<OwnedFd> = OnceLock::new();

    /// A copy of the dma-buf for one import (a successful import owns it).
    pub struct Shared(pub(super) OwnedFd);

    fn setting() -> Option<bool> {
        match std::env::var("RECOMP_PHYSICAL_DMABUF").as_deref() {
            Ok("0") => Some(false),
            Ok("1") => Some(true),
            _ => None,
        }
    }

    /// Whether any DRM device is an AMD GPU (cheap, so tests and other
    /// GPUs don't create a Vulkan instance for nothing).
    fn amd_present() -> bool {
        let Ok(dir) = std::fs::read_dir("/sys/class/drm") else { return false };
        dir.flatten().any(|e| {
            e.file_name().to_string_lossy().starts_with("renderD")
                && std::fs::read_to_string(e.path().join("device/vendor")).is_ok_and(|v| v.trim() == "0x1002")
        })
    }

    /// The dma-buf to map into the physical windows (`size` bytes), or None
    /// for the memfd. Logs why not, where it was tried.
    pub fn allocate(size: usize) -> Option<OwnedFd> {
        let forced = setting();
        if forced == Some(false) || (forced.is_none() && !amd_present()) {
            return None;
        }
        let t0 = std::time::Instant::now();
        let fd = match unsafe { try_allocate(size as u64, forced == Some(true)) } {
            Ok(fd) => fd,
            Err(e) => {
                tracing::info!("[memory] physical memory from the GPU driver: not used ({e:#}); a memfd instead");
                return None;
            }
        };
        if let Err(e) = check_map(&fd, size) {
            tracing::warn!("[memory] physical memory from the GPU driver: the dma-buf doesn't map ({e:#}); a memfd instead");
            return None;
        }
        let keep = match fd.try_clone() {
            Ok(k) => k,
            Err(e) => {
                tracing::warn!("[memory] physical memory from the GPU driver: dup failed ({e}); a memfd instead");
                return None;
            }
        };
        let _ = FD.set(keep);
        tracing::info!("[memory] physical memory from the GPU driver: a {} MiB dma-buf ({:.1} ms)", size >> 20, t0.elapsed().as_secs_f64() * 1e3);
        Some(fd)
    }

    pub fn renderer_fd() -> Option<Shared> {
        FD.get().and_then(|fd| fd.try_clone().ok()).map(Shared)
    }

    /// Maps and unmaps the dma-buf once, so a driver that exports but can't
    /// map is found before the windows depend on it.
    fn check_map(fd: &OwnedFd, size: usize) -> Result<()> {
        unsafe {
            let p = libc::mmap(std::ptr::null_mut(), size, libc::PROT_READ | libc::PROT_WRITE, libc::MAP_SHARED, fd.as_raw_fd(), 0);
            if p == libc::MAP_FAILED {
                bail!("mmap: {}", std::io::Error::last_os_error());
            }
            // One write and read back through the mapping.
            let w = p as *mut u32;
            w.write_volatile(0x1234_5678);
            let ok = w.read_volatile() == 0x1234_5678;
            w.write_volatile(0);
            libc::munmap(p, size);
            if !ok {
                bail!("a write through the mapping didn't read back");
            }
        }
        Ok(())
    }

    unsafe fn try_allocate(size: u64, any_driver: bool) -> Result<OwnedFd> {
        let _init = crate::gpu::VULKAN_INIT.lock().unwrap_or_else(|e| e.into_inner());
        unsafe {
            let entry = ash::Entry::load().context("loading Vulkan")?;
            // Not the title's name: this runs before the config is loaded.
            let app = vk::ApplicationInfo::default()
                .application_name(c"recomp-runtime")
                .engine_name(c"recomp-runtime physical memory")
                .api_version(vk::make_api_version(0, 1, 3, 0));
            let instance = entry.create_instance(&vk::InstanceCreateInfo::default().application_info(&app), None).context("vkCreateInstance")?;
            let r = allocate_on(&instance, size, any_driver);
            instance.destroy_instance(None);
            r
        }
    }

    unsafe fn allocate_on(instance: &ash::Instance, size: u64, any_driver: bool) -> Result<OwnedFd> {
        unsafe {
            let (physical, family, props) = super::super::device::choose_physical(instance)?;
            let name = CStr::from_ptr(props.device_name.as_ptr()).to_string_lossy().into_owned();
            let driver = super::super::device::driver_id(instance, physical);
            if driver != vk::DriverId::MESA_RADV && !any_driver {
                bail!("{name} isn't on RADV");
            }
            let exts = instance.enumerate_device_extension_properties(physical)?;
            let has = |n: &CStr| exts.iter().any(|e| CStr::from_ptr(e.extension_name.as_ptr()) == n);
            if !has(ash::khr::external_memory_fd::NAME) || !has(ash::ext::external_memory_dma_buf::NAME) {
                bail!("{name} has no dma-buf export");
            }
            let mut ext_props = vk::ExternalBufferProperties::default();
            instance.get_physical_device_external_buffer_properties(
                physical,
                &vk::PhysicalDeviceExternalBufferInfo::default().usage(USAGE).handle_type(HANDLE),
                &mut ext_props,
            );
            if !ext_props.external_memory_properties.external_memory_features.contains(vk::ExternalMemoryFeatureFlags::EXPORTABLE) {
                bail!("{name} can't export a storage buffer as a dma-buf");
            }
            let memory = instance.get_physical_device_memory_properties(physical);
            let dev_exts = [ash::khr::external_memory_fd::NAME.as_ptr(), ash::ext::external_memory_dma_buf::NAME.as_ptr()];
            let priorities = [1.0f32];
            let queues = [vk::DeviceQueueCreateInfo::default().queue_family_index(family).queue_priorities(&priorities)];
            let device = instance
                .create_device(physical, &vk::DeviceCreateInfo::default().queue_create_infos(&queues).enabled_extension_names(&dev_exts), None)
                .context("vkCreateDevice")?;
            let r = export_on(instance, &device, &memory, size, &name);
            device.destroy_device(None);
            r
        }
    }

    unsafe fn export_on(instance: &ash::Instance, device: &ash::Device, memory: &vk::PhysicalDeviceMemoryProperties, size: u64, name: &str) -> Result<OwnedFd> {
        unsafe {
            let mut ext = vk::ExternalMemoryBufferCreateInfo::default().handle_types(HANDLE);
            let buffer = device.create_buffer(&vk::BufferCreateInfo::default().size(size).usage(USAGE).push_next(&mut ext), None)?;
            let req = device.get_buffer_memory_requirements(buffer);
            // The CPU runs the game out of this memory: it must be cached.
            let want = vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT | vk::MemoryPropertyFlags::HOST_CACHED;
            let ty = (0..memory.memory_type_count)
                .find(|&i| req.memory_type_bits & (1 << i) != 0 && memory.memory_types[i as usize].property_flags.contains(want));
            let Some(ty) = ty else {
                device.destroy_buffer(buffer, None);
                bail!("{name} has no host-cached memory for the buffer");
            };
            let mut export = vk::ExportMemoryAllocateInfo::default().handle_types(HANDLE);
            let mut dedicated = vk::MemoryDedicatedAllocateInfo::default().buffer(buffer);
            let info = vk::MemoryAllocateInfo::default().allocation_size(req.size).memory_type_index(ty).push_next(&mut export).push_next(&mut dedicated);
            let mem = match device.allocate_memory(&info, None) {
                Ok(m) => m,
                Err(e) => {
                    device.destroy_buffer(buffer, None);
                    return Err(anyhow!("vkAllocateMemory ({} MiB, export): {e}", req.size >> 20));
                }
            };
            let fd_dev = ash::khr::external_memory_fd::Device::new(instance, device);
            let fd = fd_dev.get_memory_fd(&vk::MemoryGetFdInfoKHR::default().memory(mem).handle_type(HANDLE));
            // The dma-buf holds the memory from here on.
            device.free_memory(mem, None);
            device.destroy_buffer(buffer, None);
            Ok(OwnedFd::from_raw_fd(fd.context("vkGetMemoryFdKHR (dma-buf)")?))
        }
    }

    /// The renderer's buffer over the dma-buf (`size` bytes).
    pub unsafe fn import(
        instance: &ash::Instance,
        device: &ash::Device,
        memory: &vk::PhysicalDeviceMemoryProperties,
        fd: Shared,
        size: u64,
        usage: vk::BufferUsageFlags,
    ) -> Result<(vk::Buffer, vk::DeviceMemory)> {
        unsafe {
            let fd_dev = ash::khr::external_memory_fd::Device::new(instance, device);
            let mut fd_props = vk::MemoryFdPropertiesKHR::default();
            fd_dev.get_memory_fd_properties(HANDLE, fd.0.as_raw_fd(), &mut fd_props).context("vkGetMemoryFdPropertiesKHR")?;
            let mut ext = vk::ExternalMemoryBufferCreateInfo::default().handle_types(HANDLE);
            let buffer = device.create_buffer(&vk::BufferCreateInfo::default().size(size).usage(usage).push_next(&mut ext), None)?;
            let req = device.get_buffer_memory_requirements(buffer);
            let bits = req.memory_type_bits & fd_props.memory_type_bits;
            let pick = |f: vk::MemoryPropertyFlags| (0..memory.memory_type_count).find(|&i| bits & (1 << i) != 0 && memory.memory_types[i as usize].property_flags.contains(f));
            let Some(ty) = pick(vk::MemoryPropertyFlags::HOST_CACHED).or_else(|| pick(vk::MemoryPropertyFlags::empty())) else {
                device.destroy_buffer(buffer, None);
                bail!("no memory type for the dma-buf (buffer {:#x}, dma-buf {:#x})", req.memory_type_bits, fd_props.memory_type_bits);
            };
            let mut import = vk::ImportMemoryFdInfoKHR::default().handle_type(HANDLE).fd(fd.0.as_raw_fd());
            let mut dedicated = vk::MemoryDedicatedAllocateInfo::default().buffer(buffer);
            let info = vk::MemoryAllocateInfo::default().allocation_size(req.size).memory_type_index(ty).push_next(&mut import).push_next(&mut dedicated);
            let mem = match device.allocate_memory(&info, None) {
                Ok(m) => m,
                Err(e) => {
                    device.destroy_buffer(buffer, None);
                    bail!("vkAllocateMemory (dma-buf import): {e}");
                }
            };
            // A successful import owns the fd.
            std::mem::forget(fd);
            if let Err(e) = device.bind_buffer_memory(buffer, mem, 0) {
                device.free_memory(mem, None);
                device.destroy_buffer(buffer, None);
                bail!("vkBindBufferMemory (dma-buf): {e}");
            }
            Ok((buffer, mem))
        }
    }
}

#[cfg(not(target_os = "linux"))]
mod sys {
    use super::*;

    /// No dma-bufs here.
    pub enum Shared {}

    pub fn renderer_fd() -> Option<Shared> {
        None
    }

    pub unsafe fn import(
        _: &ash::Instance,
        _: &ash::Device,
        _: &vk::PhysicalDeviceMemoryProperties,
        fd: Shared,
        _: u64,
        _: vk::BufferUsageFlags,
    ) -> Result<(vk::Buffer, vk::DeviceMemory)> {
        match fd {}
    }
}

pub use sys::*;
