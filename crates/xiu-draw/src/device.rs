use xiu_core::RenderBackend;

/// The wgpu backend set for one of Xiu's renderers: exactly one backend, never DX12 or Metal.
pub fn wgpu_backends(backend: RenderBackend) -> wgpu::Backends {
    match backend {
        RenderBackend::Vulkan => wgpu::Backends::VULKAN,
        RenderBackend::Gl => wgpu::Backends::GL,
    }
}

/// WebGPU caps anisotropy at 16. Downlevel adapters can lack it entirely.
pub fn anisotropy(adapter: &wgpu::Adapter) -> u16 {
    if adapter
        .get_downlevel_capabilities()
        .flags
        .contains(wgpu::DownlevelFlags::ANISOTROPIC_FILTERING)
    {
        16
    } else {
        1
    }
}

/// The limits asked of a device: WebGL 2's, so the same device works everywhere, with the
/// adapter's own largest texture (a big window needs more than WebGL 2's 2048).
pub fn device_descriptor(adapter: &wgpu::Adapter) -> wgpu::DeviceDescriptor<'static> {
    wgpu::DeviceDescriptor {
        label: Some("liminal-xiu"),
        required_limits: wgpu::Limits::downlevel_webgl2_defaults()
            .using_resolution(adapter.limits()),
        ..Default::default()
    }
}

/// Whether a GPU test must fail when none of the requested backends has an adapter.
pub fn gpu_required() -> bool {
    std::env::var("XIU_GPU_REQUIRED").as_deref() == Ok("1")
}

pub use native::{HeadlessDevice, HeadlessError, find_adapter, headless_device};

mod native {
    use super::*;
    use std::fmt;
    use xiu_core::backend::{BACKEND_ENV, attempt_order};
    use xiu_glyphs::SharedDevice;

    /// A device opened without a surface, with the adapter information used to identify a snapshot.
    pub struct HeadlessDevice {
        pub backend: RenderBackend,
        pub adapter: wgpu::AdapterInfo,
        pub anisotropy: u16,
        pub device: SharedDevice,
        pub queue: wgpu::Queue,
    }

    #[derive(Debug)]
    pub enum HeadlessError {
        NoAdapter(wgpu::RequestAdapterError),
        WrongBackend(wgpu::Backend, RenderBackend),
        NoDevice(wgpu::RequestDeviceError),
    }

    impl fmt::Display for HeadlessError {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            match self {
                Self::NoAdapter(e) => write!(f, "no adapter: {e}"),
                Self::WrongBackend(actual, asked) => {
                    write!(f, "the adapter is {actual:?}, not {asked}")
                }
                Self::NoDevice(e) => write!(f, "no device: {e}"),
            }
        }
    }

    impl std::error::Error for HeadlessError {}

    impl HeadlessDevice {
        /// Opens an instance restricted to the given backend, as used by the snapshot renderer.
        pub fn for_backend(backend: RenderBackend) -> Result<Self, HeadlessError> {
            let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
            desc.backends = wgpu_backends(backend);
            let instance = wgpu::Instance::new(desc);
            let adapter =
                pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                    power_preference: wgpu::PowerPreference::HighPerformance,
                    force_fallback_adapter: false,
                    compatible_surface: None,
                    apply_limit_buckets: false,
                }))
                .map_err(HeadlessError::NoAdapter)?;
            let info = adapter.get_info();
            if !wgpu_backends(backend).contains(info.backend.into()) {
                return Err(HeadlessError::WrongBackend(info.backend, backend));
            }
            let (device, queue) =
                pollster::block_on(adapter.request_device(&device_descriptor(&adapter)))
                    .map_err(HeadlessError::NoDevice)?;
            Ok(Self {
                backend,
                adapter: info,
                anisotropy: anisotropy(&adapter),
                device: SharedDevice::new(device),
                queue,
            })
        }
    }

    /// The first of Xiu's backends, in `LIMINAL_XIU_BACKEND`'s order, with an adapter (no surface, no device opened):
    /// Classic mode checks this after window startup fails. `Err` names each backend tried.
    pub fn find_adapter() -> Result<RenderBackend, String> {
        let mut missing = Vec::new();
        for backend in attempt_order(std::env::var(BACKEND_ENV).ok().as_deref()) {
            let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
            desc.backends = wgpu_backends(backend);
            let instance = wgpu::Instance::new(desc);
            match pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                force_fallback_adapter: false,
                compatible_surface: None,
                apply_limit_buckets: false,
            })) {
                Ok(_) => return Ok(backend),
                Err(e) => missing.push(format!("{backend}: {e}")),
            }
        }
        Err(missing.join("; "))
    }

    /// Opens a test device in the order selected by `LIMINAL_XIU_BACKEND` and reports what drew.
    /// Missing adapters skip the test unless `XIU_GPU_REQUIRED=1`; device errors always fail it.
    pub fn headless_device() -> Option<HeadlessDevice> {
        let mut missing = Vec::new();
        for backend in attempt_order(std::env::var(BACKEND_ENV).ok().as_deref()) {
            match HeadlessDevice::for_backend(backend) {
                Ok(gpu) => {
                    let info = &gpu.adapter;
                    eprintln!(
                        "Xiu GPU: {} (backend {:?}, driver {:?} {:?}, device type {:?})",
                        info.name, info.backend, info.driver, info.driver_info, info.device_type
                    );
                    return Some(gpu);
                }
                Err(HeadlessError::NoAdapter(e)) => missing.push(format!("{backend}: {e}")),
                Err(e) => panic!("{backend}: {e}"),
            }
        }
        let missing = missing.join("; ");
        assert!(
            !gpu_required(),
            "XIU_GPU_REQUIRED=1 but no adapter: {missing}"
        );
        eprintln!("Skipping GPU test: no adapter: {missing}");
        None
    }
}
