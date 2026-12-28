//! Which graphics card draws the window, as the system's own counters know it. The graphics library says that of the
//! adapter in use. A name or a place in a list would not do: two cards can have the same name, and every list has an
//! order of its own.

/// What tells one card of this computer from any other.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CardId {
    /// The number that Windows gives the adapter for as long as it runs.
    Luid(u64),
    /// The place on the PCI bus, `0000:01:00.0`, as Linux names it.
    Pci(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Card {
    pub name: String,
    pub id: CardId,
}

impl Card {
    /// The card behind `adapter`. None where the graphics library does not say it: with OpenGL, for a renderer without
    /// a card, and for the stand-in of a virtual machine.
    pub fn of(adapter: &wgpu::Adapter) -> Option<Self> {
        let info = adapter.get_info();
        #[cfg(windows)]
        let id = CardId::Luid(luid(adapter)?);
        #[cfg(not(windows))]
        let id = CardId::Pci(pci(&info.device_pci_bus_id)?);
        Some(Self {
            name: info.name.trim().to_owned(),
            id,
        })
    }
}

/// A place on the PCI bus as Linux writes it. Nothing else gets into the name of a file.
#[cfg(any(not(windows), test))]
fn pci(told: &str) -> Option<String> {
    let told = told.trim().to_ascii_lowercase();
    let mut parts = told.split([':', '.']);
    let widths = [4, 2, 2, 1];
    let fits = widths.iter().all(|&width| {
        parts
            .next()
            .is_some_and(|part| part.len() == width && part.bytes().all(|b| b.is_ascii_hexdigit()))
    });
    let separated = told.get(4..5) == Some(":") && told.get(7..8) == Some(":");
    (fits && separated && parts.next().is_none() && told.get(10..11) == Some(".")).then_some(told)
}

/// `VkPhysicalDeviceIDProperties`, of Vulkan 1.1.
#[cfg(windows)]
#[repr(C)]
struct IdProperties {
    kind: u32,
    next: *mut std::ffi::c_void,
    device_uuid: [u8; 16],
    driver_uuid: [u8; 16],
    luid: [u8; 8],
    node_mask: u32,
    luid_valid: u32,
}

#[cfg(windows)]
fn luid(adapter: &wgpu::Adapter) -> Option<u64> {
    const VULKAN_1_1: u32 = 1 << 22 | 1 << 12;
    const ID_PROPERTIES: u32 = 1_000_071_004;
    // SAFETY: the adapter is only asked for what it is, and nothing of it is destroyed.
    let hal = unsafe { adapter.as_hal::<wgpu::hal::api::Vulkan>() }?;
    let shared = hal.shared_instance();
    if shared.instance_api_version() < VULKAN_1_1 {
        return None;
    }
    let (instance, device) = (shared.raw_instance(), hal.raw_physical_device());
    let mut properties = Default::default();
    // SAFETY: the device is one of this instance, whose version has the call; nothing is chained to the structure.
    unsafe { instance.get_physical_device_properties2(device, &mut properties) };
    if properties.properties.api_version < VULKAN_1_1 {
        return None;
    }
    let mut ids = IdProperties {
        kind: ID_PROPERTIES,
        next: std::ptr::null_mut(),
        device_uuid: [0; 16],
        driver_uuid: [0; 16],
        luid: [0; 8],
        node_mask: 0,
        luid_valid: 0,
    };
    properties.p_next = (&raw mut ids).cast();
    // SAFETY: as above, and `ids` is laid out as the structure that its kind names, which a device of this version
    // fills in. It lives until after the call.
    unsafe { instance.get_physical_device_properties2(device, &mut properties) };
    (ids.luid_valid != 0).then(|| u64::from_le_bytes(ids.luid))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A driver writes into this structure by its own idea of it.
    #[cfg(all(windows, target_pointer_width = "64"))]
    #[test]
    fn the_structure_for_the_number_of_a_card_is_laid_out_as_in_vulkan() {
        use std::mem::{offset_of, size_of};
        assert_eq!(size_of::<IdProperties>(), 64);
        assert_eq!(offset_of!(IdProperties, next), 8);
        assert_eq!(offset_of!(IdProperties, luid), 48);
        assert_eq!(offset_of!(IdProperties, luid_valid), 60);
    }

    /// The place becomes a part of a file's name, so only a place on the bus may pass.
    #[test]
    fn a_card_on_linux_is_known_by_its_place_on_the_bus_alone() {
        assert_eq!(pci("0000:01:00.0").as_deref(), Some("0000:01:00.0"));
        assert_eq!(pci("0000:C1:00.0\n").as_deref(), Some("0000:c1:00.0"));
        for bad in [
            "",
            "01:00.0",
            "0000:01:00",
            "0000:01:00.0.0",
            "0000.01.00.0",
            "0000:01:00:0",
            "../../:01:00.0",
            "0000:01:0g.0",
        ] {
            assert_eq!(pci(bad), None, "{bad:?}");
        }
    }
}
