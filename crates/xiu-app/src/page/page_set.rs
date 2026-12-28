// SPDX-License-Identifier: BSD-3-Clause
//! The page set of crates/xiu-draw/tests/fixtures/pages, described in SOURCES.md beside it.
#[path = "../../../xiu-draw/tests/page_set/pictures.rs"]
pub(crate) mod pictures;

use super::LocalPage;
use lhtml_engine::{Engine, display_list::DisplayList};
use std::{fs, path::Path};
use xiu_draw::{Drawer, GlyphCache, Skipped, headless_device};
use xiu_render::page::PageSource;

const SCALES: [(&str, f32); 3] = [("1", 1.), ("1.5", 1.5), ("2", 2.)];
const VIEWPORT: [f32; 2] = [160., 128.];

fn portable_list(list: &DisplayList, root: &Path) -> String {
    let mut portable = list.clone();
    for image in &mut portable.images {
        let url = url::Url::parse(&image.url).unwrap();
        if url.scheme() == "file" {
            let canonical = fs::canonicalize(url.to_file_path().unwrap()).unwrap();
            let relative = canonical
                .strip_prefix(fs::canonicalize(root).unwrap())
                .unwrap();
            image.url = relative.to_str().unwrap().replace('\\', "/");
        }
    }
    portable.to_json() + "\n"
}

fn compare_list(want: &str, got: &str, page: &str, scale: &str) -> Result<(), String> {
    if want != got {
        let mismatch = want
            .lines()
            .zip(got.lines())
            .position(|(a, b)| a != b)
            .unwrap_or_else(|| want.lines().count().min(got.lines().count()));
        return Err(format!(
            "{page} at {scale}x: display list line {} differs\n  expected: {}\n    actual: {}",
            mismatch + 1,
            want.lines().nth(mismatch).unwrap_or("<end>"),
            got.lines().nth(mismatch).unwrap_or("<end>"),
        ));
    }
    Ok(())
}

#[test]
fn frozen_page_set() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../xiu-draw/tests/fixtures/pages");
    let bless = std::env::var("XIU_BLESS_PAGE").ok();
    let gpu = headless_device();
    let mut renderer = gpu.as_ref().map(|gpu| {
        (
            Drawer::new(&gpu.device, &gpu.queue),
            GlyphCache::for_renderer(&gpu.device, &gpu.queue),
        )
    });
    if renderer.is_none() {
        eprintln!("Skipping page-set pixels: no graphics adapter; checking display lists");
    }
    let mut paths: Vec<_> = fs::read_dir(&root)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "html"))
        .collect();
    paths.sort();
    assert_eq!(paths.len(), 50, "the frozen page inventory changed");
    let names: Vec<_> = paths
        .iter()
        .map(|path| path.file_stem().unwrap().to_str().unwrap())
        .collect();
    if let Some(name) = &bless {
        assert!(names.contains(&name.as_str()), "unknown page {name}");
    }
    let mut failures = Vec::new();
    let mut expected_pictures = Vec::new();
    for (path, name) in paths.iter().zip(names) {
        let update = bless.as_deref() == Some(name);
        let list_path = root.join(format!("{name}.json"));
        let mut baseline = (!update).then(|| {
            fs::read_to_string(&list_path)
                .unwrap_or_else(|e| panic!("{name}: reference display list unreadable: {e}"))
                .replace("\r\n", "\n")
        });
        let mut page = LocalPage::load(path, Engine::with_fixed_font(), |_, _| None)
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        let mut pictures = Vec::new();
        for (scale_name, scale) in SCALES {
            page.layout(VIEWPORT, scale)
                .unwrap_or_else(|e| panic!("{name} at {scale_name}x: {e}"));
            let (list, fonts, images) = page.parts();
            let actual = portable_list(list, &root);
            if let Err(error) = compare_list(
                baseline.get_or_insert_with(|| actual.clone()),
                &actual,
                name,
                scale_name,
            ) {
                assert!(!update, "{error}");
                failures.push(error);
            }
            let filename = format!("{name}@{scale_name}.png");
            let picture = root.join(&filename);
            assert!(
                !update || renderer.is_some(),
                "{name}: updating pictures requires a graphics adapter"
            );
            expected_pictures.push(filename);
            if let Some((drawer, cache)) = renderer.as_mut() {
                let (actual, report) = drawer
                    .render_offscreen(list, scale, cache, fonts, images)
                    .unwrap_or_else(|e| panic!("{name} at {scale_name}x: {e}"));
                assert_eq!(
                    report.skipped,
                    Skipped::default(),
                    "{name} at {scale_name}x"
                );
                if update {
                    pictures.push((picture, actual));
                } else {
                    let result = pictures::read_png(&picture)
                        .map_err(|e| {
                            format!("{name} at {scale_name}x: reference picture unreadable: {e}")
                        })
                        .and_then(|want| pictures::compare(name, scale_name, &want, &actual));
                    if let Err(error) = result {
                        failures.push(error);
                    }
                }
            }
        }
        if update {
            for (path, image) in pictures {
                pictures::write_png(&path, &image);
            }
            fs::write(list_path, baseline.unwrap()).unwrap();
        }
    }
    let mut bytes = 0;
    for entry in fs::read_dir(&root).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name().into_string().unwrap();
        if name.ends_with(".png") && name != "quadrants.png" {
            assert!(
                expected_pictures.contains(&name),
                "stale reference picture {name}"
            );
            bytes += entry.metadata().unwrap().len();
        }
    }
    for picture in &expected_pictures {
        assert!(
            root.join(picture).is_file(),
            "missing reference picture {picture}"
        );
    }
    assert!(bytes < 2 * 1024 * 1024, "page pictures total {bytes} bytes");
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    eprintln!(
        "Checked {} pages at {} scales and {} reference PNGs ({bytes} bytes)",
        paths.len(),
        SCALES.len(),
        expected_pictures.len()
    );
}
