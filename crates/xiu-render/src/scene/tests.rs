use super::*;
use std::mem::{align_of, offset_of, size_of};
use wgpu::naga::{self, AddressSpace, ShaderStage, TypeInner, valid};
use xiu_core::scene::{Chord, Input, Pose, Scene};

fn moved(events: &[Input]) -> Camera {
    let mut scene = Scene::default();
    for &event in events {
        assert!(scene.input(event, Chord::Ctrl, false));
    }
    Camera::new((960, 540), scene.pose()).unwrap()
}

#[test]
fn movement_only_writes_the_changed_uniform() {
    let flat = moved(&[]);
    let turned = moved(&[Input::LeftDown((0., 0.)), Input::Move((80., 40.))]);
    let away = moved(&[Input::Wheel(-8.)]);
    let mut uniform = PanelUniform::new(&flat);
    let mut writes = Vec::new();
    for camera in [&flat, &turned, &turned, &away, &flat] {
        uniform.update(camera, |bytes| writes.push(*bytes));
    }
    assert_eq!(writes.len(), 3);
    for (bytes, camera) in writes.iter().zip([turned, away, flat]) {
        let words: Vec<_> = bytes
            .as_chunks::<4>()
            .0
            .iter()
            .copied()
            .map(f32::from_le_bytes)
            .collect();
        assert_eq!(&words[..16], camera.projection().as_flattened());
        assert_eq!(&words[16..], camera.model().as_flattened());
    }
    assert_eq!(uniform, PanelUniform::new(&flat));
    assert_ne!(writes[0], writes[1]);
    assert_ne!(writes[1], writes[2]);
}

#[test]
fn the_depth_pass_and_camera_share_webgpu_depth() {
    let depth = depth_state();
    assert_eq!(depth.format, wgpu::TextureFormat::Depth24Plus);
    assert_eq!(depth.depth_write_enabled, Some(true));
    assert_eq!(depth.depth_compare, Some(wgpu::CompareFunction::LessEqual));
    assert_eq!(DEPTH_OPS.load, wgpu::LoadOp::Clear(1.));
    assert_eq!(DEPTH_OPS.store, wgpu::StoreOp::Discard);
    let mut last = 0.;
    for lines in [100., 0., -100.] {
        let c = if lines == 0. {
            moved(&[])
        } else {
            moved(&[Input::Wheel(lines)])
        };
        let p = c.projection();
        let z = c.model()[3][2];
        let depth = (p[2][2] * z + p[3][2]) / (p[2][3] * z + p[3][3]);
        assert!(last < depth && depth < 1.);
        last = depth;
    }
}

#[test]
fn mip_chain_and_filtering_respect_texture_and_adapter_limits() {
    for (size, levels) in [((1, 1), 1), ((1, 7), 3), ((32, 3), 6), ((511, 1024), 11)] {
        for (limit, expected) in [(0, 1), (1, 1), (4, 4), (16, 16), (32, 16)] {
            let s = Sampling::new(size, limit);
            assert_eq!(s.levels, levels);
            assert_eq!(s.flat.lod_max_clamp, 0.);
            assert_eq!(s.flat.min_filter, FilterMode::Nearest);
            assert_eq!(s.flat.mag_filter, FilterMode::Nearest);
            assert_eq!(s.flat.anisotropy_clamp, 1);
            assert_eq!(s.filtered.anisotropy_clamp, expected);
            assert_eq!(s.filtered.min_filter, FilterMode::Linear);
            assert_eq!(s.filtered.mag_filter, FilterMode::Linear);
            assert_eq!(s.filtered.mipmap_filter, MipmapFilterMode::Linear);
            assert_eq!(s.filtered.lod_max_clamp, (levels - 1) as f32);
        }
    }
}

#[test]
fn refresh_measures_projected_edges_and_caps_the_raster() {
    assert_eq!(raster_size(&moved(&[]), 2048), Some((960, 540)));
    assert_eq!(
        raster_size(&moved(&[Input::Wheel(-8.)]), 2048),
        Some((480, 270))
    );
    let close = moved(&[Input::Wheel(2.)]);
    assert_eq!(raster_size(&close, 2048), Some((1200, 675)));
    assert_eq!(raster_size(&close, 1024), Some((1024, 675)));
    let turned = moved(&[Input::LeftDown((0., 0.)), Input::Move((120., 0.))]);
    // At 30 degrees the near vertical edge has z = 1 - sin(30)/2.
    assert_eq!(raster_size(&turned, 2048).unwrap().1, 720);
}

#[test]
fn registered_pass_runs_after_the_panel_and_is_absent_by_default() {
    type Log = Vec<&'static str>;
    struct Recorder;
    impl PostPass<Log, u32> for Recorder {
        fn record(&mut self, log: &mut Log, target: &u32) {
            assert_eq!(*target, 9);
            log.push("post");
        }
    }
    let mut pass = PanelPass::default();
    let mut log = Log::new();
    let panel = |log: &mut Log, _: &u32| log.push("panel");
    pass.record(&mut log, &9, panel);
    pass.set_post_pass(Some(Box::new(Recorder)));
    pass.record(&mut log, &9, panel);
    pass.set_post_pass(None);
    pass.record(&mut log, &9, panel);
    assert_eq!(log, ["panel", "panel", "post", "panel"]);
}

#[test]
fn naga_validates_panel_and_matches_rust_uniform_offsets() {
    let module = naga::front::wgsl::parse_str(SHADER).unwrap();
    let info = valid::Validator::new(valid::ValidationFlags::all(), valid::Capabilities::empty())
        .validate(&module)
        .unwrap();
    let entry = |name: &str, stage| {
        module
            .entry_points
            .iter()
            .position(|e| e.name == name && e.stage == stage)
            .unwrap()
    };
    let (handle, uniform) = module
        .global_variables
        .iter()
        .find(|(_, var)| {
            var.binding
                .as_ref()
                .is_some_and(|b| b.group == 0 && b.binding == 0)
        })
        .unwrap();
    assert_eq!(uniform.space, AddressSpace::Uniform);
    let vertex = info.get_entry_point(entry("vs", ShaderStage::Vertex));
    let fragment = info.get_entry_point(entry("fs", ShaderStage::Fragment));
    assert!(vertex[handle].contains(valid::GlobalUse::READ));
    assert!(fragment[handle].is_empty());
    let TypeInner::Struct { members, span } = &module.types[uniform.ty].inner else {
        panic!("expected a uniform block");
    };
    assert_eq!(*span as usize, size_of::<PanelUniform>());
    assert_eq!(*span as usize, size_of::<UniformData>());
    assert_eq!(align_of::<PanelUniform>(), 16);
    let expected = [
        ("projection", offset_of!(PanelUniform, projection)),
        ("model", offset_of!(PanelUniform, model)),
    ];
    assert_eq!(members.len(), expected.len());
    for (member, (name, offset)) in members.iter().zip(expected) {
        assert_eq!(member.name.as_deref(), Some(name));
        assert_eq!(member.offset as usize, offset);
        assert!(matches!(
            module.types[member.ty].inner,
            TypeInner::Matrix {
                columns: naga::VectorSize::Quad,
                rows: naga::VectorSize::Quad,
                scalar: naga::Scalar::F32
            }
        ));
    }
    assert_eq!(
        PanelUniform::new(&Camera::new((1, 1), Pose::FLAT).unwrap())
            .bytes()
            .len(),
        *span as usize
    );
}
