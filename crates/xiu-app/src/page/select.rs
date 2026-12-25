//! Text on a page that is selected with the mouse or whole, and copied. The engine knows of no
//! selection. Its display list has the text of each run, and where each glyph starts, in
//! painting order. It does not tell the end of a run's last glyph, the height of a line, which
//! runs belong to one paragraph, or that a run is a shadow; what is done instead is said below.
use lhtml_engine::display_list::{
    Color, DisplayItem, DisplayList, FontDescriptor, MAX_ITEMS, Point, Rect, TextRun,
};
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use xiu_render::page::Stuck;

const MARK: Color = Color {
    r: 40,
    g: 120,
    b: 230,
    a: 90,
};

/// A run in painting order and a byte of its text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Place {
    run: usize,
    byte: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Selection {
    anchor: Place,
    head: Place,
    /// Of every run's text: a page that was laid out differently has other runs.
    texts: u64,
}

type Matrix = [f32; 6];

/// `inner` first, then `outer`.
fn join(outer: Matrix, inner: Matrix) -> Matrix {
    let [a, b, c, d, e, f] = outer;
    let [g, h, i, j, k, l] = inner;
    [
        a * g + c * h,
        b * g + d * h,
        a * i + c * j,
        b * i + d * j,
        a * k + c * l + e,
        b * k + d * l + f,
    ]
}

fn apply([a, b, c, d, e, f]: Matrix, [x, y]: [f32; 2]) -> [f32; 2] {
    [a * x + c * y + e, b * x + d * y + f]
}

/// The point that the matrix brings here.
fn back([a, b, c, d, e, f]: Matrix, [x, y]: [f32; 2]) -> Option<[f32; 2]> {
    let area = a * d - b * c;
    let (x, y) = (x - e, y - f);
    let at = [(d * x - c * y) / area, (a * y - b * x) / area];
    at.iter().all(|v| v.is_finite()).then_some(at)
}

/// The smallest box with the points in it: text beside a polygon cannot be pointed at, but text in
/// a corner that the polygon leaves out can.
fn around(points: &[Point]) -> Rect {
    let [mut left, mut top] = [f32::INFINITY; 2];
    let [mut right, mut bottom] = [f32::NEG_INFINITY; 2];
    for p in points {
        (left, right) = (left.min(p.x), right.max(p.x));
        (top, bottom) = (top.min(p.y), bottom.max(p.y));
    }
    Rect::new(left, top, right - left, bottom - top)
}

/// The glyphs of one cluster: where they are from the run's origin, and their text.
struct Cluster {
    left: f32,
    right: f32,
    start: usize,
    end: usize,
}

/// How wide the last cluster of each run is, which the list does not tell: the font is asked.
/// By font, size and text.
#[derive(Default)]
pub(super) struct Widths(HashMap<(u32, u32, Box<str>), f32>);

/// The one furthest to the right. In text from right to left that is the first of the text.
fn last_cluster(run: &TextRun) -> &str {
    let glyphs = run.glyphs.iter().zip(&run.clusters);
    let last = glyphs.max_by(|a, b| a.0.x.total_cmp(&b.0.x));
    let start = last.map_or(0, |(_, &c)| c);
    let end = run.clusters.iter().filter(|&&c| c > start).min();
    let end = end.map_or(run.text.len(), |&c| c as usize);
    run.text.get(start as usize..end).unwrap_or_default()
}

impl Widths {
    pub(super) fn clear(&mut self) {
        self.0.clear();
    }

    pub(super) fn measure(
        &mut self,
        list: &DisplayList,
        mut width: impl FnMut(&FontDescriptor, f32, &str) -> f32,
    ) {
        for item in &list.items {
            if let DisplayItem::Text(run) = item
                && let Some(face) = list.fonts.get(run.font.0 as usize)
            {
                let text = last_cluster(run);
                self.0
                    .entry((run.font.0, run.size.to_bits(), text.into()))
                    .or_insert_with(|| width(face, run.size, text));
            }
        }
    }

    fn of(&self, run: &TextRun) -> f32 {
        let key = (run.font.0, run.size.to_bits(), last_cluster(run).into());
        self.0.get(&key).copied().unwrap_or_default()
    }
}

struct Line<'a> {
    item: usize,
    run: &'a TextRun,
    /// Of its last cluster.
    width: f32,
    matrix: Matrix,
    /// The clips around it, each in its own space.
    clips: Vec<(Matrix, Rect)>,
}

impl Line<'_> {
    fn height(&self) -> (f32, f32) {
        let r = self.run;
        (r.origin.y - r.size * 0.95, r.origin.y + r.size * 0.25)
    }

    /// In visual order.
    fn clusters(&self) -> Vec<Cluster> {
        let run = self.run;
        let mut starts = run.clusters.clone();
        starts.sort_unstable();
        starts.dedup();
        let mut found: Vec<Cluster> = Vec::new();
        for (glyph, &start) in run.glyphs.iter().zip(&run.clusters) {
            let start = start as usize;
            if let Some(last) = found.last_mut()
                && last.start == start
            {
                last.left = last.left.min(glyph.x);
                continue;
            }
            let next = starts.partition_point(|&s| s as usize <= start);
            found.push(Cluster {
                left: glyph.x,
                right: glyph.x,
                start,
                end: starts.get(next).map_or(run.text.len(), |&s| s as usize),
            });
        }
        // The engine keeps some text from right to left in the order of its letters.
        found.sort_by(|a, b| a.left.total_cmp(&b.left));
        let lefts: Vec<_> = found.iter().map(|c| c.left).collect();
        for (c, next) in found.iter_mut().zip(lefts.iter().skip(1)) {
            c.right = next.max(c.left);
        }
        if let Some(last) = found.last_mut() {
            last.right = last.left + self.width;
        }
        found
    }

    fn sees(&self, at: [f32; 2]) -> bool {
        self.clips.iter().all(|&(m, r)| {
            back(m, at).is_some_and(|[x, y]| {
                x >= r.x && x < r.x + r.width && y >= r.y && y < r.y + r.height
            })
        })
    }

    /// How far a point is above or below the line and beside it, and the nearest byte.
    fn near(&self, at: [f32; 2]) -> Option<([f32; 2], usize)> {
        let [x, y] = back(self.matrix, at)?;
        let x = x - self.run.origin.x;
        let (top, bottom) = self.height();
        let clusters = self.clusters();
        let (first, last) = (clusters.first()?, clusters.last()?);
        let reversed = first.start > last.start;
        let c = clusters.iter().find(|c| x < c.right).unwrap_or(last);
        let ahead = x < c.left.midpoint(c.right);
        let away = [
            (top - y).max(y - bottom).max(0.),
            (first.left - x).max(x - last.right).max(0.),
        ];
        Some((away, if ahead == reversed { c.end } else { c.start }))
    }

    fn marks(&self, from: usize, to: usize) -> Vec<Rect> {
        let (top, bottom) = self.height();
        let mut found: Vec<Rect> = Vec::new();
        for c in self.clusters() {
            if c.start < from || c.end > to || c.right <= c.left {
                continue;
            }
            let left = self.run.origin.x + c.left;
            let width = c.right - c.left;
            match found.last_mut() {
                Some(r) if (r.x + r.width - left).abs() < 0.01 => r.width += width,
                _ => found.push(Rect::new(left, top, width, bottom - top)),
            }
        }
        found
    }

    /// Where the text starts and ends in the document, on its baseline.
    fn ends(&self) -> [[f32; 2]; 2] {
        let clusters = self.clusters();
        let left = clusters.first().map_or(0., |c| c.left);
        let right = clusters.last().map_or(0., |c| c.right);
        let o = self.run.origin;
        [left, right].map(|x| apply(self.matrix, [o.x + x, o.y]))
    }
}

/// A shadow is painted before its text, as a run like any other. Text never covers its like.
fn shadow(run: &TextRun, later: &TextRun) -> bool {
    let width = run.glyphs.last().map_or(0., |g| g.x).max(run.size);
    run.text == later.text
        && run.glyphs == later.glyphs
        && (run.origin.x - later.origin.x).abs() < width / 2.
        && (run.origin.y - later.origin.y).abs() < run.size / 2.
}

/// The runs that can be selected, in painting order. With the boxes that scrolling `moved` they
/// are where they are seen, and without where the engine wrote them.
fn lines<'a>(list: &'a DisplayList, widths: &Widths, moved: &[Stuck]) -> Vec<Line<'a>> {
    let mut found: Vec<Line> = Vec::new();
    // The space as it is written, and how far the box around it was moved.
    let page = ([1., 0., 0., 1., 0., 0.], [0.; 2]);
    let mut spaces: Vec<(Matrix, [f32; 2])> = vec![page];
    let mut clips = Vec::new();
    for (item, it) in list.items.iter().enumerate() {
        let (written, by) = *spaces.last().unwrap_or(&page);
        let matrix = join([1., 0., 0., 1., by[0], by[1]], written);
        match it {
            DisplayItem::PushTransform { matrix: inner } => {
                spaces.push((join(written, *inner), by));
            }
            DisplayItem::PushSticky { .. } | DisplayItem::PushFixed { .. } => {
                let own = moved.iter().find(|s| s.item == item);
                spaces.push((written, own.map_or([0.; 2], |s| s.by)));
            }
            DisplayItem::PopTransform | DisplayItem::PopSticky | DisplayItem::PopFixed => {
                spaces.pop();
            }
            DisplayItem::PushClip { rect, .. } => clips.push((matrix, *rect)),
            DisplayItem::PushScrollFrame { clip, .. } => clips.push((matrix, *clip)),
            DisplayItem::PushPolygonClip { points, .. } => clips.push((matrix, around(points))),
            DisplayItem::PopClip | DisplayItem::PopScrollFrame | DisplayItem::PopPolygonClip => {
                clips.pop();
            }
            DisplayItem::Text(run) => {
                let down = |g: &lhtml_engine::display_list::Glyph| g.y.abs() > run.size;
                if run.text.is_empty() || run.glyphs.is_empty() || run.glyphs.iter().any(down) {
                    continue;
                }
                let recent = found.len().saturating_sub(16);
                if let Some(i) = found[recent..].iter().position(|l| shadow(l.run, run)) {
                    found.remove(recent + i);
                }
                found.push(Line {
                    item,
                    run,
                    width: widths.of(run),
                    matrix,
                    clips: clips.clone(),
                });
            }
            _ => {}
        }
    }
    found
}

fn texts(lines: &[Line]) -> u64 {
    let mut all = DefaultHasher::new();
    for line in lines {
        line.run.text.hash(&mut all);
    }
    all.finish()
}

fn hit(lines: &[Line], at: [f32; 2]) -> Option<Place> {
    let mut best: Option<([f32; 2], Place)> = None;
    for (run, line) in lines.iter().enumerate().filter(|(_, l)| l.sees(at)) {
        if let Some((away, byte)) = line.near(at)
            && best.is_none_or(|(least, _)| away <= least)
        {
            best = Some((away, Place { run, byte }));
        }
    }
    best.map(|(_, place)| place)
}

impl Selection {
    pub(super) fn start(
        list: &DisplayList,
        widths: &Widths,
        moved: &[Stuck],
        at: [f32; 2],
    ) -> Option<Self> {
        let lines = lines(list, widths, moved);
        let anchor = hit(&lines, at)?;
        Some(Self {
            anchor,
            head: anchor,
            texts: texts(&lines),
        })
    }

    pub(super) fn all(list: &DisplayList, widths: &Widths) -> Option<Self> {
        let lines = lines(list, widths, &[]);
        let byte = lines.last()?.run.text.len();
        Some(Self {
            anchor: Place { run: 0, byte: 0 },
            head: Place {
                run: lines.len() - 1,
                byte,
            },
            texts: texts(&lines),
        })
    }

    /// Whether the other end is somewhere else now.
    pub(super) fn extend(
        &mut self,
        list: &DisplayList,
        widths: &Widths,
        moved: &[Stuck],
        at: [f32; 2],
    ) -> bool {
        let head = hit(&lines(list, widths, moved), at).unwrap_or(self.head);
        std::mem::replace(&mut self.head, head) != head
    }

    /// Whether the page still has the text that this was made in.
    pub(super) fn holds(&self, list: &DisplayList) -> bool {
        texts(&lines(list, &Widths::default(), &[])) == self.texts
    }

    /// What is selected of a run.
    fn part(&self, run: usize, len: usize) -> Option<(usize, usize)> {
        let from = self.anchor.min(self.head);
        let to = self.anchor.max(self.head);
        if !(from.run..=to.run).contains(&run) {
            return None;
        }
        let start = if run == from.run { from.byte } else { 0 };
        let end = if run == to.run { to.byte } else { len };
        (start < end).then_some((start, end))
    }

    /// A line of the page is a line of the text: the list tells no paragraphs.
    pub(super) fn text(&self, list: &DisplayList, widths: &Widths) -> String {
        let mut out = String::new();
        let mut last: Option<([f32; 2], f32)> = None;
        for (i, line) in lines(list, widths, &[]).iter().enumerate() {
            let Some((start, end)) = self.part(i, line.run.text.len()) else {
                continue;
            };
            let part = line.run.text.get(start..end).unwrap_or_default();
            let [left, right] = line.ends();
            let size = line.run.size;
            if let Some((before, other)) = last {
                let size = size.max(other);
                if (left[1] - before[1]).abs() > size / 2. {
                    out.truncate(out.trim_end_matches(' ').len());
                    out.push('\n');
                } else if (left[0] - before[0]).abs() > size * 0.1
                    && !out.ends_with(char::is_whitespace)
                    && !part.starts_with(char::is_whitespace)
                {
                    out.push(' ');
                }
            }
            out.push_str(part);
            last = Some((right, size));
        }
        out
    }

    /// The page with the selection painted behind its text, or `None` while nothing is selected.
    pub(super) fn painted(&self, list: &DisplayList, widths: &Widths) -> Option<DisplayList> {
        let mut room = MAX_ITEMS.saturating_sub(list.items.len());
        let mut marks = Vec::new();
        for (i, line) in lines(list, widths, &[]).iter().enumerate() {
            if let Some((start, end)) = self.part(i, line.run.text.len()) {
                let rects = line.marks(start, end);
                room = room.checked_sub(rects.len())?;
                marks.push((line.item, rects));
            }
        }
        if marks.is_empty() {
            return None;
        }
        let mut painted = list.clone();
        painted.items = Vec::with_capacity(list.items.len() + marks.len());
        let mut marks = marks.into_iter().peekable();
        for (i, item) in list.items.iter().enumerate() {
            if let Some((_, rects)) = marks.next_if(|(at, _)| *at == i) {
                painted
                    .items
                    .extend(rects.into_iter().map(|rect| DisplayItem::Rect {
                        rect,
                        color: MARK,
                        radii: None,
                    }));
            }
            painted.items.push(item.clone());
        }
        Some(painted)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::page::{tests::Folder, viewport};
    use lhtml_engine::{DocumentInput, Engine};
    use lhtml_resource::MemoryResolver;

    fn list(body: &str) -> DisplayList {
        let html = format!("<meta charset=utf-8><body style='margin:0;font:20px/40px x'>{body}");
        let tmp = Folder::new();
        let url = url::Url::from_file_path(tmp.page("")).unwrap();
        let mut engine = Engine::with_fixed_font();
        let input = DocumentInput::html(html, url);
        let session = engine
            .load(&input, viewport(600., 400., 1.), &MemoryResolver::new())
            .unwrap();
        session.rendered().display_list.clone()
    }

    /// The fixed font has square letters.
    fn square(list: &DisplayList) -> Widths {
        let mut widths = Widths::default();
        widths.measure(list, |_, size, text| size * text.chars().count() as f32);
        widths
    }

    fn drawn(list: &DisplayList, from: [f32; 2], to: [f32; 2]) -> Option<String> {
        let mut selection = Selection::start(list, &square(list), &[], from)?;
        selection.extend(list, &square(list), &[], to);
        Some(selection.text(list, &square(list)))
    }

    fn all(body: &str) -> String {
        let list = list(body);
        let widths = square(&list);
        Selection::all(&list, &widths).unwrap().text(&list, &widths)
    }

    #[test]
    fn a_line_of_the_page_is_a_line_of_the_text() {
        assert_eq!(
            all("<p style='width:170px;margin:0'>one two three</p><b>x</b><i>y</i> z"),
            "one two\nthree\nxy z"
        );
        // Boxes beside each other are apart, and text a little higher is on the line.
        assert_eq!(
            all("<span>a</span><span style='margin-left:3px'>b</span><sup>2</sup>"),
            "a b2"
        );
        assert_eq!(
            all("<div style='width:40px;overflow:hidden'>abcdef</div>"),
            "abcdef"
        );
        assert!(Selection::all(&list("<hr>"), &Widths::default()).is_none());
    }

    #[test]
    fn a_shadow_is_not_text_of_its_own() {
        let body = "<p style='margin:0;text-shadow:2px 2px red,1px 1px blue'>ha<br>ha</p>";
        let runs = |l: &DisplayList| {
            let text = |i: &&DisplayItem| matches!(i, DisplayItem::Text(_));
            l.items.iter().filter(text).count()
        };
        assert_eq!(runs(&list(body)), 6);
        assert_eq!(all(body), "ha\nha");
    }

    #[test]
    fn a_point_is_looked_up_where_the_text_is_painted() {
        let moved = list("<p style='margin:0;transform:translate(100px,80px) scale(2)'>abcdef</p>");
        // The box is 600 by 40 around its middle: its left edge is at 100 + 300 - 600.
        let x = -200.;
        assert_eq!(
            drawn(&moved, [x + 82., 100.], [x + 158., 100.]).unwrap(),
            "cd"
        );
        // What a clip hides cannot be pointed at.
        let cut = "<div style='width:60px;height:40px;overflow:hidden'>abcdef</div><p style='margin:0'>under</p>";
        let cut = list(cut);
        assert_eq!(drawn(&cut, [1., 20.], [59., 20.]).unwrap(), "abc");
        assert_eq!(drawn(&cut, [61., 20.], [1., 60.]).unwrap(), "und");
        // Nor what is beside a polygon.
        let cut =
            "<div style='height:40px;clip-path:polygon(0 0,60px 0,60px 100%,0 90%)'>abcdef</div>
            <p style='margin:0'>under</p>";
        let cut = list(cut);
        let polygon = |i: &DisplayItem| matches!(i, DisplayItem::PushPolygonClip { .. });
        assert!(cut.items.iter().any(polygon));
        assert_eq!(drawn(&cut, [1., 20.], [59., 20.]).unwrap(), "abc");
        assert_eq!(drawn(&cut, [61., 20.], [1., 60.]).unwrap(), "und");
    }

    #[test]
    fn text_from_right_to_left_is_marked_as_one_piece() {
        let hebrew = "\u{5d0}\u{5d1}\u{5d2}\u{5d3}";
        let page = list(&format!("<p style='margin:0'>{hebrew}</p>"));
        // The first letter is the one on the right.
        let got = drawn(&page, [79., 20.], [41., 20.]).unwrap();
        assert_eq!(got, "\u{5d0}\u{5d1}");
        let widths = square(&page);
        let mut selection = Selection::start(&page, &widths, &[], [79., 20.]).unwrap();
        assert!(selection.painted(&page, &widths).is_none());
        selection.extend(&page, &widths, &[], [41., 20.]);
        let painted = selection.painted(&page, &widths).unwrap();
        assert_eq!(painted.items.len(), page.items.len() + 1);
        painted.validate().unwrap();
        let behind = painted.items.windows(2).find_map(|w| match w {
            [DisplayItem::Rect { rect, .. }, DisplayItem::Text(_)] => Some((rect.x, rect.width)),
            _ => None,
        });
        assert_eq!(behind, Some((40., 40.)));
    }
}
