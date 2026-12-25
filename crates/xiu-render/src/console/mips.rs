use crate::snapshot::console_fixture::{TestConsole, term};
use xiu_draw::headless_device;

#[test]
fn console_mips_average_the_preceding_level_only_after_a_nonidentity_repaint() {
    let Some(gpu) = headless_device() else { return };
    let mut t = term(11, 5);
    t.advance(b"\x1b[?25l\x1b[41mAb\x1b[44mCD\x1b[2;3H\x1b[0mWide");
    let mut scene = TestConsole::new(&gpu, &t, 1., 5 * 128 * 128);
    scene.paint(&gpu, &t);
    assert_eq!(scene.painter.recorded.mip_passes, 0);

    use xiu_core::scene::{Chord, Input, Scene};
    let mut controls = Scene::default();
    controls.input(Input::Wheel(-8.), Chord::Ctrl, false);
    scene.painter.set_scene(controls.pose(), false);
    t.advance(b"\x1b[3;2H\x1b[38;2;245;220;128mMip");
    scene.paint(&gpu, &t);
    let (mut w, mut h) = scene.size;
    let levels = w.max(h).ilog2() + 1;
    assert_eq!(scene.painter.recorded.mip_passes, (levels - 1) as usize);
    let texture = scene.painter.console_texture();
    assert_eq!(texture.mip_level_count(), levels);
    let mut previous = scene.pixels(&gpu, true);
    for level in 1..levels {
        let (nw, nh) = ((w / 2).max(1), (h / 2).max(1));
        let image = crate::snapshot::read_level(
            &gpu.device,
            &gpu.queue,
            texture,
            (nw, nh),
            level,
            gpu.backend,
        )
        .unwrap();
        for y in 0..nh {
            for x in 0..nw {
                let dest = ((y * nw + x) * 4) as usize;
                for channel in 0..4 {
                    let mut sum = 0u16;
                    for dy in 0..2 {
                        for dx in 0..2 {
                            let src = (((2 * y + dy).min(h - 1) * w + (2 * x + dx).min(w - 1)) * 4)
                                as usize;
                            sum += u16::from(previous[src + channel]);
                        }
                    }
                    let average = ((sum + 2) / 4) as u8;
                    let actual = image[dest + channel];
                    assert!(
                        actual.abs_diff(average) <= 1,
                        "level {level} ({x},{y}) channel {channel}: {actual} vs average {average}"
                    );
                }
            }
        }
        previous = image;
        (w, h) = (nw, nh);
    }
    scene.paint(&gpu, &t);
    assert_eq!(scene.painter.recorded.mip_passes, 0);
}
