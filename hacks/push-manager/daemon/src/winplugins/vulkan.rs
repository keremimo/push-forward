//! Does Vulkan work on this Push? DXVK draws Direct3D with it, and with a driver that does not start a
//! plugin's window would stay empty. So we ask `vulkaninfo --summary`, and take DXVK only after a yes.
//!
//! Yes means: a device that is no processor, with Vulkan 1.3 or newer. DXVK 2 needs 1.3.

/// What DXVK needs at least.
const LEAST: (u32, u32) = (1, 3);

/// The name of the first device that will do. None: no driver, no such device, or another text.
pub fn device(summary: &str) -> Option<String> {
    let (_, devices) = summary.split_once("\nDevices:")?;
    // "GPU0:", then its lines with a tab in front
    let mut blocks = devices.split("\nGPU").skip(1);
    blocks.find_map(|block| {
        let value = |name: &str| {
            let line = block.lines().find(|l| l.trim_start().starts_with(name))?;
            Some(line.split_once('=')?.1.trim())
        };
        // "4206847 (1.3.255)"
        let version = value("apiVersion")?.split_once('(')?.1;
        let mut numbers = version.split('.').map(|n| n.parse::<u32>().ok());
        let version = (numbers.next()??, numbers.next()??);
        let chip = !value("deviceType")?.ends_with("_CPU");
        (version >= LEAST && chip).then(|| value("deviceName").unwrap_or("?").to_owned())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// as vulkaninfo 1.3.204 of Ubuntu 22.04 writes it
    fn summary(version: &str, kind: &str) -> String {
        format!(
            "==========\nVULKANINFO\n==========\n\nVulkan Instance Version: 1.3.204\n\n\
             Instance Layers: count = 1\n--------------------------\n\
             VK_LAYER_MESA_overlay       Mesa Overlay layer           1.3.211  version 1\n\n\
             Devices:\n========\nGPU0:\n\tapiVersion         = 4206847 ({version})\n\
             \tdriverVersion      = 1 (0x0001)\n\tvendorID           = 0x8086\n\
             \tdeviceType         = PHYSICAL_DEVICE_TYPE_{kind}\n\
             \tdeviceName         = Intel(R) Xe Graphics (TGL GT2)\n\
             \tdriverID           = DRIVER_ID_INTEL_OPEN_SOURCE_MESA\n"
        )
    }

    #[test]
    fn a_chip_with_vulkan_1_3_will_do() {
        let name = Some("Intel(R) Xe Graphics (TGL GT2)".to_owned());
        assert_eq!(device(&summary("1.3.255", "INTEGRATED_GPU")), name);
        assert_eq!(device(&summary("1.4.0", "DISCRETE_GPU")), name);
        assert_eq!(device(&summary("2.0.1", "INTEGRATED_GPU")), name);
    }

    /// an old driver, or one that draws with the processor: DXVK would be slow or not start
    #[test]
    fn less_will_not_do() {
        assert_eq!(device(&summary("1.2.199", "INTEGRATED_GPU")), None);
        assert_eq!(device(&summary("1.3.255", "CPU")), None);
        assert_eq!(device(&summary("no number", "INTEGRATED_GPU")), None);
    }

    /// the second device counts when the first does not
    #[test]
    fn any_device_counts() {
        let two = summary("1.3.255", "CPU")
            + "GPU1:\n\tapiVersion         = 4206847 (1.3.255)\n\
               \tdeviceType         = PHYSICAL_DEVICE_TYPE_INTEGRATED_GPU\n\
               \tdeviceName         = chip\n";
        assert_eq!(device(&two), Some("chip".to_owned()));
    }

    /// no driver: the tool says so and lists no device
    #[test]
    fn no_driver_is_no() {
        let none = "ERROR: [Loader Message] Code 0 : loader_get_json: Failed to open JSON file /x\n\
                    Cannot create Vulkan instance.\n\
                    ERROR at ./vulkaninfo/vulkaninfo.h:649:vkCreateInstance failed with ERROR_INCOMPATIBLE_DRIVER\n";
        assert_eq!(device(none), None);
        assert_eq!(device(""), None);
        assert_eq!(device("\nDevices:\n========\n"), None);
    }
}
