mod interior;

use lhtml_display_list::DisplayList;
use std::{
    env, fs,
    io::BufReader,
    path::{Path, PathBuf},
};
use xiu_draw::{HeadlessDevice, Rgba8Image};

pub fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

pub fn fixture(name: &str) -> DisplayList {
    DisplayList::from_bytes(&fs::read(fixtures().join(format!("{name}.lhdl"))).unwrap()).unwrap()
}

pub fn read_png(path: &Path) -> Rgba8Image {
    let mut reader = png::Decoder::new(BufReader::new(fs::File::open(path).unwrap()))
        .read_info()
        .unwrap();
    let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut pixels).unwrap();
    assert_eq!(
        (info.bit_depth, info.color_type),
        (png::BitDepth::Eight, png::ColorType::Rgba)
    );
    pixels.truncate(info.buffer_size());
    Rgba8Image {
        width: info.width,
        height: info.height,
        pixels,
    }
}

fn write_png(path: &Path, width: u32, height: u32, pixels: &[u8]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut enc = png::Encoder::new(fs::File::create(path).unwrap(), width, height);
    enc.set_depth(png::BitDepth::Eight);
    enc.set_color(png::ColorType::Rgba);
    enc.write_header()
        .unwrap()
        .write_image_data(pixels)
        .unwrap();
}

fn failures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/xiu-draw-failures")
}

pub fn probe_failure(actual: &Rgba8Image, x: u32, y: u32, expected: [u8; 4]) {
    let thread = std::thread::current();
    let name = thread.name().unwrap_or("pixel-probe").replace(':', "-");
    let dir = failures();
    write_png(
        &dir.join(format!("{name}-actual.png")),
        actual.width,
        actual.height,
        &actual.pixels,
    );
    let mut diff = vec![0; actual.pixels.len()];
    for p in diff.as_chunks_mut::<4>().0 {
        p[3] = 255;
    }
    let i = ((y * actual.width + x) * 4) as usize;
    let d = actual.pixels[i..i + 4]
        .iter()
        .zip(expected)
        .map(|(a, b)| a.abs_diff(b))
        .max()
        .unwrap();
    diff[i..i + 3].fill(d);
    write_png(
        &dir.join(format!("{name}-diff.png")),
        actual.width,
        actual.height,
        &diff,
    );
}

#[derive(Clone, Copy)]
struct Tolerance {
    class: &'static str,
    channel: u8,
    per_thousand: usize,
}

const LIMITS: [Tolerance; 3] = [
    Tolerance {
        class: "software",
        channel: 2,
        per_thousand: 5,
    },
    Tolerance {
        class: "hardware",
        channel: 16,
        per_thousand: 20,
    },
    Tolerance {
        class: "tiny-skia",
        channel: 24,
        per_thousand: 15,
    },
];

// Half black over white lies exactly between two UNORM8 greys. On RTX 5090
// Vulkan and GL the half-covered row (6/256) and the outer layer alone
// (36/120) read 128 where lavapipe reads 127. Allow a higher count only
// when *every* difference is that tie. All other checks still apply.
fn half_grey_tie(limit: Tolerance, name: &str, actual: [u8; 4], expected: [u8; 4]) -> bool {
    limit.class == "hardware"
        && matches!(name, "nested-clips" | "nested-opacity")
        && expected == [127, 127, 127, 255]
        && actual == [128, 128, 128, 255]
}

#[test]
fn only_the_hardware_half_grey_tie_gets_a_count_exception() {
    let [software, hardware, oracle] = LIMITS;
    let expected = [127, 127, 127, 255];
    let rounded = [128, 128, 128, 255];
    for name in ["nested-clips", "nested-opacity"] {
        assert!(half_grey_tie(hardware, name, rounded, expected));
        assert!(!half_grey_tie(software, name, rounded, expected));
        assert!(!half_grey_tie(oracle, name, rounded, expected));
        assert!(!half_grey_tie(
            hardware,
            name,
            [129, 129, 129, 255],
            expected
        ));
        assert!(!half_grey_tie(
            hardware,
            name,
            [128, 127, 128, 255],
            expected
        ));
    }
    assert!(!half_grey_tie(
        hardware,
        "rounded-border",
        rounded,
        expected
    ));
}

fn compare(
    gpu: &HeadlessDevice,
    name: &str,
    actual: &Rgba8Image,
    path: &Path,
    mask: &[u8],
    limit: Tolerance,
) {
    let expected = read_png(path);
    assert_eq!(
        (actual.width, actual.height),
        (expected.width, expected.height)
    );
    assert_eq!(actual.pixels.len(), mask.len() * 4);
    let mut count = 0;
    let mut only_ties = true;
    let mut maximum = 0;
    let mut interior = [0u8; 2];
    let mut diff = Vec::with_capacity(actual.pixels.len());
    for ((a, b), &allowed) in actual
        .pixels
        .as_chunks::<4>()
        .0
        .iter()
        .zip(expected.pixels.as_chunks::<4>().0.iter())
        .zip(mask)
    {
        let d = a.iter().zip(b).map(|(x, y)| x.abs_diff(*y)).max().unwrap();
        maximum = maximum.max(d);
        if d > 0 {
            count += 1;
            only_ties &= half_grey_tie(limit, name, *a, *b);
        }
        if (allowed as usize) < interior.len() {
            interior[allowed as usize] = interior[allowed as usize].max(d);
        }
        diff.extend_from_slice(&[d, d, d, 255]);
    }
    let n = mask.len();
    let class = limit.class;
    eprintln!(
        "{name} {class} {:?} on {}: max {maximum}, differing {count}/{n}, opaque interior {}, translucent/filtered interior {}",
        gpu.adapter.backend, gpu.adapter.name, interior[0], interior[1]
    );
    if maximum > limit.channel
        || (!only_ties && count * 1000 > n * limit.per_thousand)
        || interior[0] != 0
        || interior[1] > 1
    {
        let folder = failures();
        let prefix = format!("{name}-{class}-{:?}", gpu.adapter.backend);
        write_png(
            &folder.join(format!("{prefix}-actual.png")),
            actual.width,
            actual.height,
            &actual.pixels,
        );
        write_png(
            &folder.join(format!("{prefix}-diff.png")),
            actual.width,
            actual.height,
            &diff,
        );
        panic!("{name} exceeds the {class} pixel limits");
    }
}

fn enabled(key: &str) -> bool {
    env::var(key).as_deref() == Ok("1")
}

pub fn golden(
    gpu: &HeadlessDevice,
    name: &str,
    list: &DisplayList,
    actual: &Rgba8Image,
    oracle: bool,
) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/goldens")
        .join(format!("{name}.png"));
    let mask = interior::mask(list, actual.width, actual.height);
    if oracle {
        compare(
            gpu,
            name,
            actual,
            &fixtures().join(format!("{name}.png")),
            &mask,
            LIMITS[2],
        );
    }
    let cpu = gpu.adapter.device_type == wgpu::DeviceType::Cpu;
    if enabled("XIU_DRAW_BLESS") {
        let name = gpu.adapter.name.to_ascii_lowercase();
        let driver = gpu.adapter.driver.to_ascii_lowercase();
        assert!(
            cpu && gpu.adapter.backend == wgpu::Backend::Vulkan
                && (name.contains("llvmpipe")
                    || name.contains("lavapipe")
                    || driver.contains("lavapipe")),
            "XIU_DRAW_BLESS requires Mesa lavapipe Vulkan; got {:?}",
            gpu.adapter
        );
        write_png(&path, actual.width, actual.height, &actual.pixels);
    } else if !path.try_exists().unwrap() {
        if enabled("XIU_DRAW_GOLDENS_REQUIRED") {
            let folder = failures();
            write_png(
                &folder.join(format!("{name}-actual.png")),
                actual.width,
                actual.height,
                &actual.pixels,
            );
            fs::write(
                folder.join(format!("{name}-missing.txt")),
                format!("Missing reference tests/goldens/{name}.png\n"),
            )
            .unwrap();
            panic!("required golden {name}.png is missing");
        }
        eprintln!("Skipping missing golden {name}.png");
        return;
    }
    compare(gpu, name, actual, &path, &mask, LIMITS[usize::from(!cpu)]);
}
