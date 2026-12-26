//! Keep vendor filtering at the standalone executable boundary. An embedded
//! renderer must not change Vulkan loader policy for other users of the process.
use crate::gpu::ContextGpu;
use anyhow::Result;
use std::time::Instant;
use wgpu::Backends;

#[derive(Clone, Copy)]
pub enum Discovery {
    Auto,
    System,
}

impl Discovery {
    pub fn open(self, gpu: &str, backend: Backends) -> Result<(ContextGpu, &'static str, f64)> {
        let start = Instant::now();
        let open = || pollster::block_on(ContextGpu::open(gpu, backend));
        let mut kind = "system";
        let context = if let Some(filter) = Filter::apply(self, gpu, backend) {
            let attempt = {
                let _guard = filter;
                open()
            };
            match attempt {
                Ok(context) => {
                    kind = "vendor";
                    context
                }
                Err(err) => {
                    eprintln!(
                        "Vendor-specific Vulkan discovery failed ({err:#}), retrying system discovery"
                    );
                    kind = "fallback";
                    open()?
                }
            }
        } else {
            open()?
        };
        Ok((context, kind, crate::ms(start, Instant::now())))
    }
}

#[cfg(not(all(windows, target_arch = "x86_64")))]
struct Filter;
#[cfg(not(all(windows, target_arch = "x86_64")))]
impl Filter {
    fn apply(_: Discovery, _: &str, _: Backends) -> Option<Self> {
        None
    }
}

#[cfg(all(windows, target_arch = "x86_64"))]
use windows::Filter;

#[cfg(all(windows, target_arch = "x86_64"))]
mod windows {
    use super::*;
    use std::env;

    const SELECT: &str = "VK_LOADER_DRIVERS_SELECT";
    const DISABLE: &str = "VK_LOADER_LAYERS_DISABLE";
    // Select a manifest already discovered by the OS. Never pin an absolute
    // DriverStore path. Both NVIDIA layers load the discrete driver even for
    // Intel-only offscreen work. Leave unrelated layers and capture tools alone.
    pub(super) struct Filter {
        intel: bool,
    }

    impl Filter {
        pub(super) fn apply(mode: Discovery, gpu: &str, backend: Backends) -> Option<Self> {
            if matches!(mode, Discovery::System) || backend != Backends::VULKAN {
                return None;
            }
            let (driver, intel) = match gpu.to_ascii_lowercase().as_str() {
                "intel" => ("igvk64.json", true),
                "nvidia" => ("nv-vk64.json", false),
                _ => return None,
            };
            // Respect pre-existing driver, layer, validation and debugging policy.
            if env::vars_os().any(|(key, _)| {
                key.to_string_lossy()
                    .to_ascii_uppercase()
                    .starts_with("VK_")
            }) {
                return None;
            }
            // SAFETY: set_var/remove_var are thread-safe on Windows. Only this
            // command-line process opens an instance, once, before serving stdin.
            unsafe {
                env::set_var(SELECT, driver);
                if intel {
                    env::set_var(DISABLE, "VK_LAYER_NV_optimus,VK_LAYER_NV_present");
                }
            }
            Some(Self { intel })
        }
    }
    impl Drop for Filter {
        fn drop(&mut self) {
            // SAFETY: Windows only, both keys were absent before apply.
            unsafe {
                env::remove_var(SELECT);
                if self.intel {
                    env::remove_var(DISABLE);
                }
            }
        }
    }
}
