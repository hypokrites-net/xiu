use std::{env, fs, io::BufReader, path::Path};
use xiu_draw::HeadlessDevice;

pub(super) fn write(path: &Path, (w, h): (u32, u32), pixels: &[u8]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut enc = png::Encoder::new(fs::File::create(path).unwrap(), w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header()
        .unwrap()
        .write_image_data(pixels)
        .unwrap();
}

#[derive(Clone, Copy)]
struct Limit {
    channel: u8,
    per_thousand: usize,
}

impl Limit {
    const fn allows(self, maximum: u8, differing: usize, pixels: usize) -> bool {
        maximum <= self.channel && differing * 1000 <= pixels * self.per_thousand
    }
}

// Limits against the blessed lavapipe references.
// - Software (Mesa lavapipe Vulkan / llvmpipe GL): 2 levels on 0.5%.
// - Hardware (RTX 5090, Vulkan and GL): every golden differs by at most 1 level; the most differing
//   pixels is builtin-powerline at 301/18810 (16.0 per thousand). Allow 2 levels on 2%, so a
//   3-level change fails anywhere.
const LIMITS: [Limit; 2] = [
    Limit {
        channel: 2,
        per_thousand: 5,
    },
    Limit {
        channel: 2,
        per_thousand: 20,
    },
];

fn enabled(key: &str) -> bool {
    env::var(key).as_deref() == Ok("1")
}

fn may_bless(cpu: bool, backend: wgpu::Backend, name: &str, driver: &str) -> bool {
    let name = name.to_ascii_lowercase();
    cpu && backend == wgpu::Backend::Vulkan
        && (name.contains("llvmpipe")
            || name.contains("lavapipe")
            || driver.to_ascii_lowercase().contains("lavapipe"))
}

#[test]
fn only_vulkan_lavapipe_can_bless() {
    use wgpu::Backend::{Gl, Vulkan};
    assert!(may_bless(true, Vulkan, "llvmpipe (LLVM)", "Mesa"));
    assert!(may_bless(true, Vulkan, "CPU", "lavapipe"));
    assert!(!may_bless(false, Vulkan, "NVIDIA GeForce RTX", "NVIDIA"));
    assert!(!may_bless(false, Vulkan, "llvmpipe", "Mesa"));
    assert!(!may_bless(true, Gl, "llvmpipe", "Mesa"));
    assert!(!may_bless(true, Vulkan, "SwiftShader", "Google"));
}

#[test]
fn limits_reject_three_hardware_levels() {
    let [software, hardware] = LIMITS;
    assert!(software.allows(0, 0, 1000));
    assert!(software.allows(2, 5, 1000));
    assert!(!software.allows(3, 1, 1000));
    assert!(!software.allows(1, 6, 1000));
    // The worst measured hardware golden: 1 level on 301 of 18810 pixels.
    assert!(hardware.allows(1, 301, 18810));
    assert!(hardware.allows(2, 20, 1000));
    assert!(!hardware.allows(3, 10, 1000));
    assert!(!hardware.allows(3, 1, 1000));
    assert!(!hardware.allows(1, 21, 1000));
}

/// Run exact pixel probes before this call. The first reference is drawn with lavapipe. Once
/// present it always goes through the ordinary comparison.
pub(super) fn pending_reference(gpu: &HeadlessDevice, name: &str, size: (u32, u32), pixels: &[u8]) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/goldens")
        .join(format!("{name}.png"));
    if path.try_exists().unwrap() || enabled("XIU_DRAW_BLESS") {
        golden(gpu, name, size, pixels);
    } else {
        eprintln!("Pixel probes passed; awaiting the first lavapipe reference for {name}.png");
    }
}

pub(super) fn golden(gpu: &HeadlessDevice, name: &str, size: (u32, u32), pixels: &[u8]) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let path = root.join("tests/goldens").join(format!("{name}.png"));
    let folder = root.join("../../target/xiu-draw-failures");
    let prefix = format!("xiu-render-{name}-{:?}", gpu.adapter.backend);
    let cpu = gpu.adapter.device_type == wgpu::DeviceType::Cpu;
    if enabled("XIU_DRAW_BLESS") {
        assert!(
            may_bless(
                cpu,
                gpu.adapter.backend,
                &gpu.adapter.name,
                &gpu.adapter.driver
            ),
            "XIU_DRAW_BLESS requires Mesa lavapipe Vulkan, got {:?}",
            gpu.adapter
        );
        write(&path, size, pixels);
    } else if !path.try_exists().unwrap() {
        if enabled("XIU_DRAW_GOLDENS_REQUIRED") {
            write(&folder.join(format!("{prefix}-actual.png")), size, pixels);
            fs::write(
                folder.join(format!("{prefix}-missing.txt")),
                format!("Missing reference tests/goldens/{name}.png\n"),
            )
            .unwrap();
            panic!("required golden {name}.png is missing");
        }
        eprintln!("Skipping missing golden {name}.png (pixel probes passed)");
        return;
    }
    let mut reader = png::Decoder::new(BufReader::new(fs::File::open(&path).unwrap()))
        .read_info()
        .unwrap();
    assert_eq!(
        (reader.info().bit_depth, reader.info().color_type),
        (png::BitDepth::Eight, png::ColorType::Rgba)
    );
    let expected_size = (reader.info().width, reader.info().height);
    let mut expected = vec![0; reader.output_buffer_size().unwrap()];
    reader.next_frame(&mut expected).unwrap();
    let (mut differing, mut maximum) = (0, 0u8);
    let mut diff = Vec::with_capacity(pixels.len());
    for (i, pixel) in pixels.as_chunks::<4>().0.iter().enumerate() {
        let (x, y) = ((i as u32) % size.0, (i as u32) / size.0);
        let delta = if x < expected_size.0 && y < expected_size.1 {
            let j = ((y * expected_size.0 + x) * 4) as usize;
            pixel
                .iter()
                .zip(&expected[j..j + 4])
                .map(|(a, b)| a.abs_diff(*b))
                .max()
                .unwrap()
        } else {
            255
        };
        differing += usize::from(delta != 0);
        maximum = maximum.max(delta);
        diff.extend_from_slice(&[delta, delta, delta, 255]);
    }
    let n = pixels.len() / 4;
    eprintln!(
        "{name} {:?} on {}: maximum {maximum}, differing {differing}/{n}",
        gpu.adapter.backend, gpu.adapter.name
    );
    let limit = LIMITS[usize::from(!cpu)];
    if size != expected_size || !limit.allows(maximum, differing, n) {
        write(&folder.join(format!("{prefix}-actual.png")), size, pixels);
        write(&folder.join(format!("{prefix}-diff.png")), size, &diff);
        panic!("{name} {size:?} exceeds pixel limits against {expected_size:?}");
    }
}
