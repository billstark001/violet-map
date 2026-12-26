//! Split the Vulkan loader's two-call extension enumeration from creation.
//! Run in a fresh process. "after" moves discovery after the instance exists.
#[cfg(not(windows))]
fn main() {
    eprintln!("Windows Vulkan probe");
}

#[cfg(windows)]
fn main() -> anyhow::Result<()> {
    use anyhow::ensure;
    use ash::{Entry, ext, khr, vk};
    use std::{ptr, time::Instant};
    let after = std::env::args().nth(1).as_deref() == Some("after");
    let mut marks = serde_json::json!({"after":after});
    let begin = Instant::now();
    let mut last = begin;
    let mut mark = |name: &str| {
        let now = Instant::now();
        marks[name] = ((now - last).as_secs_f64() * 1000.).into();
        last = now;
    };
    // SAFETY: use the system loader, keep Entry and all argument storage alive
    // through destroy_instance. No logical devices or other children are created.
    unsafe {
        let entry = Entry::load()?;
        mark("loader");
        let version = entry
            .try_enumerate_instance_version()?
            .unwrap_or(vk::API_VERSION_1_0);
        mark("version");
        let app = vk::ApplicationInfo::default()
            .application_name(c"wgpu")
            .engine_name(c"wgpu-hal")
            .application_version(1)
            .engine_version(2)
            .api_version(vk::API_VERSION_1_3);
        let names = [
            khr::surface::NAME,
            khr::win32_surface::NAME,
            ext::swapchain_colorspace::NAME,
            khr::get_physical_device_properties2::NAME,
        ];
        let list = names.map(|n| n.as_ptr());
        let info = vk::InstanceCreateInfo::default()
            .application_info(&app)
            .enabled_extension_names(&list);
        let mut instance = None;
        if after {
            instance = Some(entry.create_instance(&info, None)?);
            mark("create");
        }
        let enumerate = entry.fp_v1_0().enumerate_instance_extension_properties;
        let mut count = 0;
        enumerate(ptr::null(), &mut count, ptr::null_mut()).result()?;
        mark("extensionCount");
        let mut items = vec![vk::ExtensionProperties::default(); count as usize];
        enumerate(ptr::null(), &mut count, items.as_mut_ptr()).result()?;
        mark("extensionList");
        ensure!(
            names.iter().all(|name| items
                .iter()
                .any(|p| p.extension_name_as_c_str() == Ok(*name))),
            "Missing required probe extension"
        );
        let layers = entry.enumerate_instance_layer_properties()?;
        mark("layers");
        let instance = match instance {
            Some(i) => i,
            None => {
                let i = entry.create_instance(&info, None)?;
                mark("create");
                i
            }
        };
        let total = begin.elapsed().as_secs_f64() * 1000.;
        let devices = instance.enumerate_physical_devices()?;
        mark("adapters");
        instance.destroy_instance(None);
        marks["total"] = total.into();
        marks["deviceCount"] = devices.len().into();
        marks["layerCount"] = layers.len().into();
        marks["extensionTotal"] = count.into();
        marks["loaderVersion"] = version.into();
    }
    println!("{marks}");
    Ok(())
}
