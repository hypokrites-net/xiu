//! Test-only edge mask at scale one. Polygons classify pixel centres for tolerance checks.
//! This produces no colours and reads no pixels from either image.
use lhtml_display_list::{
    BorderStyle, DisplayItem as Item, DisplayList, ImageRendering, Radii, Rect, Size,
};

type Point = [f32; 2];
type Matrix = [f32; 6];
const IDENTITY: Matrix = [1., 0., 0., 1., 0., 0.];
const EDGE: u8 = 255;

fn map(m: Matrix, [x, y]: Point) -> Point {
    [m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]]
}

fn compose(a: Matrix, b: Matrix) -> Matrix {
    let [x, y] = map(a, [b[4], b[5]]);
    [
        a[0] * b[0] + a[2] * b[1],
        a[1] * b[0] + a[3] * b[1],
        a[0] * b[2] + a[2] * b[3],
        a[1] * b[2] + a[3] * b[3],
        x,
        y,
    ]
}

fn corners(r: Rect) -> [Point; 4] {
    [
        [r.x, r.y],
        [r.x + r.width, r.y],
        [r.x + r.width, r.y + r.height],
        [r.x, r.y + r.height],
    ]
}

fn scaled(r: Rect, rad: Radii) -> [Size; 4] {
    let mut v = [
        rad.top_left,
        rad.top_right,
        rad.bottom_right,
        rad.bottom_left,
    ]
    .map(|s| {
        // A square corner contributes neither radius to its neighbours' sums.
        if s.width == 0. || s.height == 0. {
            Size::default()
        } else {
            s
        }
    });
    let mut factor = 1f32;
    for (side, sum) in [
        (r.width, v[0].width + v[1].width),
        (r.height, v[1].height + v[2].height),
        (r.width, v[2].width + v[3].width),
        (r.height, v[3].height + v[0].height),
    ] {
        if sum > side {
            factor = factor.min(side / sum);
        }
    }
    for p in &mut v {
        p.width *= factor;
        p.height *= factor;
    }
    v
}

#[test]
fn radii_shrink_only_for_overlapping_ellipses() {
    let size = |width, height| Size { width, height };
    let rect = Rect::new(1., 1., 18., 16.);
    let mut r = Radii {
        top_left: size(6., 6.),
        top_right: size(6., 4.),
        bottom_right: size(5., 6.),
        bottom_left: size(5., 4.),
    };
    assert_eq!(scaled(rect, r)[0], r.top_left);
    r.top_right = size(30., 0.);
    assert_eq!(scaled(rect, r)[0], r.top_left);
    r.top_right.height = 4.;
    assert_eq!(scaled(rect, r)[0], size(3., 3.));
}

fn outline(r: Rect, v: [Size; 4]) -> Vec<Point> {
    let mut path = Vec::new();
    for (i, ([x, y], s)) in corners(r).into_iter().zip(v).enumerate() {
        if s.width <= 0. || s.height <= 0. {
            path.push([x, y]);
            continue;
        }
        let cx = x + if i == 0 || i == 3 { s.width } else { -s.width };
        let cy = y + if i < 2 { s.height } else { -s.height };
        // The largest radius in these fixtures is 12 px; sixteen chords per quadrant
        // differ from the ellipse by under 0.02 px.
        for n in 0..=16 {
            let angle = (2. + i as f32 + n as f32 / 16.) * std::f32::consts::FRAC_PI_2;
            path.push([cx + s.width * angle.cos(), cy + s.height * angle.sin()]);
        }
    }
    path
}

/// Visit the inside and the one-pixel margin around any contour, including hole contours.
fn visit(paths: &[Vec<Point>], m: Matrix, size: [u32; 2], mut f: impl FnMut(usize, bool, bool)) {
    let edges: Vec<_> = paths
        .iter()
        .flat_map(|path| {
            path.iter()
                .zip(path.iter().cycle().skip(1))
                .map(|(a, b)| (map(m, *a), map(m, *b)))
        })
        .collect();
    let mut low = [f32::INFINITY; 2];
    let mut high = [f32::NEG_INFINITY; 2];
    for (p, _) in &edges {
        for axis in 0..2 {
            low[axis] = low[axis].min(p[axis]);
            high[axis] = high[axis].max(p[axis]);
        }
    }
    for row in (low[1] - 1.).floor() as u32..((high[1] + 1.).ceil() as u32).min(size[1]) {
        for col in (low[0] - 1.).floor() as u32..((high[0] + 1.).ceil() as u32).min(size[0]) {
            let (x, y) = (col as f32 + 0.5, row as f32 + 0.5);
            let (mut inside, mut near) = (false, false);
            for &([ax, ay], [bx, by]) in &edges {
                let (dx, dy) = (bx - ax, by - ay);
                if (ay > y) != (by > y) && x < ax + (y - ay) * dx / dy {
                    inside = !inside;
                }
                let length = dx * dx + dy * dy;
                if length > 0. {
                    let t = (((x - ax) * dx + (y - ay) * dy) / length).clamp(0., 1.);
                    let (ex, ey) = (x - ax - t * dx, y - ay - t * dy);
                    near |= ex * ex + ey * ey <= 1.;
                }
            }
            if inside || near {
                f((row * size[0] + col) as usize, inside, near);
            }
        }
    }
}

pub(super) fn mask(list: &DisplayList, width: u32, height: u32) -> Vec<u8> {
    let mut out =
        vec![u8::from(list.background.a > 0 && list.background.a < 255); (width * height) as usize];
    let mut clips = vec![vec![true; out.len()]];
    let mut transforms = vec![IDENTITY];
    let mut layers = vec![false];
    for item in &list.items {
        let m = *transforms.last().unwrap();
        let clip = clips.last().unwrap();
        let layer = *layers.last().unwrap();
        let mut paint = |paths: Vec<Vec<Point>>, matrix: Matrix, relaxed: bool| {
            visit(&paths, matrix, [width, height], |i, inside, near| {
                if !clip[i] {
                    return;
                }
                if near {
                    out[i] = EDGE;
                } else if inside && out[i] != EDGE {
                    out[i] = u8::from(layer || relaxed);
                }
            });
        };
        // A newer lhtml-display-list can have one more item, which draws nothing here.
        #[allow(unreachable_patterns)]
        match item {
            Item::Rect { rect, color, radii } => paint(
                vec![outline(*rect, scaled(*rect, radii.unwrap_or_default()))],
                m,
                color.a < 255,
            ),
            Item::Image {
                rect, rendering, ..
            } => paint(
                vec![corners(*rect).to_vec()],
                m,
                !matches!(
                    rendering,
                    ImageRendering::CrispEdges | ImageRendering::Pixelated
                ),
            ),
            Item::Text(run) => {
                let size = run.size * (m[0] * m[3] - m[1] * m[2]).abs().sqrt();
                for glyph in &run.glyphs {
                    if char::from_u32(glyph.id).is_none_or(|c| c.is_whitespace() || c.is_control() ||
                        matches!(c,'\u{200b}'..='\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2060}'..='\u{2064}'|'\u{2066}'..='\u{2069}'|'\u{feff}')) { continue; }
                    let [x, y] = map(m, [run.origin.x + glyph.x, run.origin.y + glyph.y]);
                    let r = Rect::new(
                        x.floor(),
                        y.round() - (0.8 * size).round(),
                        size.round(),
                        size.round(),
                    );
                    paint(vec![corners(r).to_vec()], IDENTITY, run.color.a < 255);
                }
            }
            Item::Border {
                rect,
                widths,
                styles,
                colors,
                radii,
            } => {
                let inner = Rect::new(
                    rect.x + widths.left.min(rect.width),
                    rect.y + widths.top.min(rect.height),
                    (rect.width - widths.left - widths.right).max(0.),
                    (rect.height - widths.top - widths.bottom).max(0.),
                );
                let draws = [0, 1, 2, 3].map(|i| {
                    widths.to_array()[i] > 0.
                        && !matches!(
                            styles.to_array()[i],
                            BorderStyle::None | BorderStyle::Hidden
                        )
                });
                if radii.is_some_and(|r| !r.is_zero())
                    && draws == [true; 4]
                    && colors.to_array().iter().all(|c| *c == colors.top)
                {
                    let outer = scaled(*rect, radii.unwrap());
                    let mut inset = outer;
                    for (i, s) in inset.iter_mut().enumerate() {
                        s.width = (s.width
                            - if i == 0 || i == 3 {
                                widths.left
                            } else {
                                widths.right
                            })
                        .max(0.);
                        s.height =
                            (s.height - if i < 2 { widths.top } else { widths.bottom }).max(0.);
                    }
                    paint(
                        vec![outline(*rect, outer), outline(inner, inset)],
                        m,
                        colors.top.a < 255,
                    );
                } else {
                    let (o, i) = (corners(*rect), corners(inner));
                    for (side, drawn) in draws.iter().enumerate() {
                        if *drawn {
                            let next = (side + 1) % 4;
                            paint(
                                vec![vec![o[side], o[next], i[next], i[side]]],
                                m,
                                colors.to_array()[side].a < 255,
                            );
                        }
                    }
                }
            }
            Item::PushTransform { matrix } => transforms.push(compose(m, *matrix)),
            Item::PopTransform => {
                transforms.pop();
            }
            Item::PushStackingContext { opacity, .. } => layers.push(layer || *opacity < 1.),
            Item::PopStackingContext => {
                layers.pop();
            }
            Item::PushClip { rect, radii } => {
                let mut next = vec![false; out.len()];
                visit(
                    &[outline(*rect, scaled(*rect, radii.unwrap_or_default()))],
                    m,
                    [width, height],
                    |i, inside, near| {
                        next[i] = clip[i] && inside;
                        if near && clip[i] {
                            out[i] = EDGE;
                        }
                    },
                );
                clips.push(next);
            }
            Item::PopClip => {
                clips.pop();
            }
            _ => {}
        }
    }
    out
}
