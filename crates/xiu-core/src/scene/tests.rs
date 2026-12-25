use super::Chord::*;
use super::Input::*;
use super::*;
use crate::grid::{CellSize, cell_origin, grid_size, margins};

fn layout(size: (u32, u32), scale: f64) -> Grid {
    let cell = CellSize {
        width: (9. * scale).round() as u32,
        height: (21. * scale).round() as u32,
    };
    let margins = margins(scale);
    let (cols, rows) = grid_size(size, cell, margins);
    Grid {
        cell,
        margins,
        cols,
        rows,
    }
}

// Emulate the shader in f32 independently of the CPU projection and ray.
fn clip(camera: &Camera, u: f32, v: f32) -> [f32; 4] {
    let mul = |m: Matrix, p: [f32; 4]| -> [f32; 4] {
        std::array::from_fn(|i| (0..4).map(|j| m[j][i] * p[j]).sum())
    };
    mul(
        camera.projection(),
        mul(camera.model(), [2. * u - 1., 1. - 2. * v, 0., 1.]),
    )
}

#[test]
fn flat_is_exact_for_all_four_corners_and_every_cell() {
    for scale in [1.0, 1.5, 2.0] {
        let size = ((961. * scale) as u32, (543. * scale) as u32);
        let camera = Camera::new(size, Scene::default().pose()).unwrap();
        for (u, v) in [(0., 0.), (1., 0.), (0., 1.), (1., 1.)] {
            let [x, y, z, w] = clip(&camera, u, v);
            assert_eq!([x, y, w], [2. * u - 1., 1. - 2. * v, 1.]);
            assert!((0.0..w).contains(&z));
            assert_eq!(
                camera.project((u.into(), v.into())),
                Some((
                    f64::from(u) * f64::from(size.0),
                    f64::from(v) * f64::from(size.1)
                ))
            );
        }
        let grid = layout(size, scale);
        for row in 0..grid.rows {
            for col in 0..grid.cols {
                let (x, y) = cell_origin(row, col, grid.cell, grid.margins);
                for fraction in [0., 0.5] {
                    let p = (
                        f64::from(x) + fraction * f64::from(grid.cell.width),
                        f64::from(y) + fraction * f64::from(grid.cell.height),
                    );
                    assert_eq!(camera.cell_at(p, grid), Some((row, col)));
                }
            }
        }
    }
}

#[test]
fn padding_outside_and_stale_grid_sizes_never_snap_to_an_edge() {
    let size = (960, 540);
    assert!(Camera::new((0, 540), Pose::FLAT).is_none());
    let c = Camera::new(size, Pose::FLAT).unwrap();
    let mut g = layout(size, 1.);
    for p in [
        (5.99, 35.),
        (6., 34.99),
        (951., 35.),
        (6., 518.),
        (960., 35.),
        (6., 540.),
        (-1., 50.),
        (f64::NAN, 50.),
    ] {
        assert_eq!(c.cell_at(p, g), None);
        assert_eq!(c.pixel_at(p, g), None);
    }
    g.cols = 1;
    assert_eq!(c.cell_at((14.99, 35.), g), Some((0, 0)));
    assert_eq!(c.cell_at((15., 35.), g), None);
    g.cell.height = 0;
    assert_eq!(c.cell_at((6., 35.), g), None);
}

#[test]
fn original_text_pixels_and_projected_ime_bounds_follow_the_presented_panel() {
    let size = (960, 540);
    let grid = layout(size, 1.);
    let mut scene = Scene::default();
    let flat = Camera::new(size, scene.pose()).unwrap();
    assert_eq!(flat.pixel_at((6., 35.), grid), Some((0, 0)));
    assert_eq!(flat.pixel_at((301., 167.), grid), Some((132, 295)));
    assert_eq!(
        flat.project_area((300, 167), (18, 21)),
        Some(((300., 167.), (318., 188.)))
    );
    scene.input(LeftDown((200., 300.)), Ctrl, false);
    scene.input(Move((370., 419.)), Ctrl, false);
    scene.input(Wheel(-4.), Ctrl, false);
    let camera = Camera::new(size, scene.pose()).unwrap();
    let project = |x, y| camera.project((x / 960., y / 540.)).unwrap();
    let p = project(301.5, 167.5);
    assert_eq!(camera.pixel_at(p, grid), Some((132, 295)));
    assert_eq!(camera.cell_at(p, grid), Some((6, 32)));
    let (min, max) = camera.project_area((300, 167), (18, 21)).unwrap();
    let corners = [
        project(300., 167.),
        project(318., 167.),
        project(300., 188.),
        project(318., 188.),
    ];
    for (x, y) in corners {
        assert!((min.0..=max.0).contains(&x) && (min.1..=max.1).contains(&y));
    }
    for (u, v) in [min, max] {
        assert!(corners.iter().any(|p| p.0 == u) && corners.iter().any(|p| p.1 == v));
    }
}

#[test]
fn drag_then_push_picks_the_cell_under_the_shader_projection() {
    let mut scene = Scene::default();
    for event in [
        LeftDown((80., 95.)),
        Move((140., 80.)),
        Move((240., 15.)),
        LeftUp,
        Wheel(-4.),
    ] {
        assert!(scene.input(event, Ctrl, false));
    }
    assert_eq!(
        (scene.pose.yaw, scene.pose.pitch, scene.pose.distance),
        (40., -20., 1.5)
    );
    for size in [(960, 540), (540, 960)] {
        let c = Camera::new(size, scene.pose()).unwrap();
        let g = layout(size, 1.);
        let (width, height) = (f64::from(size.0), f64::from(size.1));
        for (row, col) in [(0, 0), (8, 17), (g.rows - 1, g.cols - 1)] {
            let (x, y) = cell_origin(row, col, g.cell, g.margins);
            let uv = ((f64::from(x) + 4.5) / width, (f64::from(y) + 10.5) / height);
            let [a, b, z, w] = clip(&c, uv.0 as f32, uv.1 as f32);
            assert!(z > 0. && z < w);
            let p = (
                (1. + f64::from(a / w)) * width / 2.,
                (1. - f64::from(b / w)) * height / 2.,
            );
            let expected = c.project(uv).unwrap();
            assert!((p.0 - expected.0).hypot(p.1 - expected.1) < 0.001);
            assert_eq!(c.cell_at(p, g), Some((row, col)));
        }
        assert_eq!(c.uv_at((1., 1.)), None);
    }
}

#[test]
fn intersections_behind_the_eye_parallel_or_outside_depth_are_rejected() {
    for distance in [-1., 0.01, 11.] {
        let c = Camera::new(
            (200, 100),
            Pose {
                distance,
                ..Pose::FLAT
            },
        )
        .unwrap();
        assert_eq!(c.uv_at((100., 50.)), None);
        assert_eq!(c.project((0.5, 0.5)), None);
    }
    let edge = Camera::new(
        (200, 100),
        Pose {
            yaw: 90.,
            ..Pose::FLAT
        },
    )
    .unwrap();
    assert_eq!(edge.uv_at((100., 50.)), None);
}

#[test]
fn wheel_stops_and_both_resets_clear_pose_and_capture() {
    let mut s = Scene::default();
    assert_eq!(s.pose(), Pose::FLAT);
    for (delta, distance) in [(-0.5, 1.0625), (-1000., FARTHEST), (1000., NEAREST)] {
        assert!(s.input(Wheel(delta), Ctrl, false));
        assert_eq!(s.pose().distance(), distance);
    }
    s.input(LeftDown((0., 0.)), Ctrl, false);
    s.input(Move((1000., -1000.)), Ctrl, false);
    assert_eq!((s.pose.yaw, s.pose.pitch), (70., -70.));
    let fresh = Scene::default();
    assert_eq!(fresh.pose(), Pose::FLAT);
    assert_ne!(s, fresh);
    let mut from_command = command(&["reset".into()]).unwrap();
    assert_eq!(from_command, fresh);
    assert!(!from_command.input(Move((1., 1.)), Ctrl, false));
    assert!(!s.input(Digit0, Ctrl, false));
    assert!(s.input(Digit0, CtrlShift, true));
    assert_eq!(s, fresh);
    for args in [
        vec![],
        vec!["turn".into()],
        vec!["reset".into(), "x".into()],
    ] {
        assert_eq!(command(&args), Err("usage: scene reset"));
    }
}

#[test]
fn scene_has_no_storage_or_environment_path() {
    for source in [include_str!("../scene.rs"), include_str!("camera.rs")] {
        for token in [
            "fs::",
            "File::",
            "env::",
            "state::",
            "PlaceStore",
            "RegistryStore",
        ] {
            assert!(!source.contains(token), "scene must be transient: {token}");
        }
    }
}

#[test]
fn reporting_or_lost_capture_returns_the_mouse_and_cancels_the_drag() {
    let p = (50., 60.);
    let mut s = Scene::default();
    for (chord, owned) in [(Ctrl, true), (CtrlShift, false), (Other, false)] {
        assert!(!s.input(Wheel(-1.), chord, owned));
        assert!(!s.input(LeftDown(p), chord, owned));
        assert!(s.input(LeftDown(p), Ctrl, false));
        assert!(!s.input(Move((1., 2.)), chord, owned));
        assert!(!s.input(Move(p), Ctrl, false));
    }
    for event in [Cancel, LeftUp, Move((f64::NAN, 0.))] {
        assert!(s.input(LeftDown(p), Ctrl, false));
        s.input(event, Ctrl, false);
        assert!(!s.input(Move((1., 2.)), Ctrl, false));
    }
    assert!(!s.input(Wheel(f64::INFINITY), Ctrl, false));
    assert_eq!(s, Scene::default());
}
