use super::super::{
    common,
    passage::{Passage, Unit},
    tree::{Action, Area, Node, RangeOp},
};
use super::{
    map::View,
    wire::{Message, bad},
};
use std::io::Result;
use xiu_core::scene::Point;

impl View<'_> {
    fn offset(&self, n: &Node, coords: u32) -> Option<Point> {
        match coords {
            0 => self.origin.map(|(x, y)| (x as f64, y as f64)),
            1 => Some((0., 0.)),
            2 => {
                let (x, y) =
                    common::parent(self.tree, n).map_or(Some((0., 0.)), |p| Some(p.area?.0))?;
                Some((-x, -y))
            }
            _ => None,
        }
    }
    pub fn point(&self, n: &Node, x: i32, y: i32, coords: u32) -> Option<Point> {
        let (dx, dy) = self.offset(n, coords)?;
        Some((x as f64 - dx, y as f64 - dy))
    }
    pub fn rect(&self, n: &Node, area: Option<Area>, coords: u32) -> [i32; 4] {
        let Some(((l, t), (r, b))) = area else {
            return [i32::MIN, i32::MIN, 0, 0];
        };
        let (x, y) = self
            .offset(n, coords)
            .map_or((i32::MIN, i32::MIN), |(dx, dy)| {
                ((l + dx).floor() as i32, (t + dy).floor() as i32)
            });
        [
            x,
            y,
            (r.ceil() - l.floor()) as i32,
            (b.ceil() - t.floor()) as i32,
        ]
    }
    pub fn text(&self, q: &Message, n: &Node) -> Result<Message> {
        let p = Passage::of(n).ok_or_else(bad)?;
        let mut c = q.cursor();
        let mut m = q.answer("");
        let b = &mut m.body;
        let end = |i: i32| if i < 0 { p.len } else { i as usize };
        let method = q.member.as_str();
        let selections = || p.selection().into_iter().filter(|r| !r.is_empty());
        m.signature = match (method, q.signature.as_str()) {
            ("GetText", "ii") => {
                b.string(p.slice(&(c.i()?.max(0) as usize..end(c.i()?))));
                "s"
            }
            ("GetCharacterAtOffset", "i") => {
                let at = c.i()? as usize;
                b.i(if at < p.len {
                    p.slice(&(at..at + 1))
                        .chars()
                        .next()
                        .map_or(-1, |v| v as i32)
                } else {
                    -1
                });
                "i"
            }
            (
                "GetStringAtOffset"
                | "GetTextAtOffset"
                | "GetTextBeforeOffset"
                | "GetTextAfterOffset",
                "iu",
            ) => {
                let mut at = end(c.i()?).min(p.len);
                let unit = match (method == "GetStringAtOffset", c.u()?) {
                    (_, 0) => Unit::Character,
                    (_, 1) | (false, 2) => Unit::Word,
                    (true, 3) | (false, 5 | 6) => Unit::Line,
                    (true, 2 | 4) | (false, 3 | 4) => Unit::Paragraph,
                    _ => return Ok(q.failure("InvalidArgs")),
                };
                let mut range = p.expand(&(at..at), unit);
                if method == "GetTextBeforeOffset" {
                    at = range.start.saturating_sub(1);
                    range = if range.start == 0 {
                        0..0
                    } else {
                        p.expand(&(at..at), unit)
                    };
                } else if method == "GetTextAfterOffset" {
                    at = range.end;
                    range = if at == p.len {
                        at..at
                    } else {
                        p.expand(&(at..at), unit)
                    };
                }
                b.string(p.slice(&range));
                b.i(range.start as i32);
                b.i(range.end as i32);
                "sii"
            }
            ("GetCharacterExtents", "iu") | ("GetRangeExtents", "iiu") => {
                let start = c.i()? as usize;
                let stop = if method == "GetCharacterExtents" {
                    start.saturating_add(1)
                } else {
                    end(c.i()?)
                };
                let area = p.areas(&p.clamp(&(start..stop))).into_iter().reduce(
                    |((l, t), (r, b)), ((x, y), (u, v))| {
                        ((l.min(x), t.min(y)), (r.max(u), b.max(v)))
                    },
                );
                for i in self.rect(n, area, c.u()?) {
                    b.i(i)
                }
                "iiii"
            }
            ("GetOffsetAtPoint", "iiu") => {
                b.i(self
                    .point(n, c.i()?, c.i()?, c.u()?)
                    .map_or(-1, |pt| p.at(pt) as i32));
                "i"
            }
            ("GetNSelections", "") => {
                b.i(selections().count() as i32);
                "i"
            }
            ("GetSelection", "i") => {
                let r = selections().nth(c.i()? as usize);
                b.i(r.as_ref().map_or(-1, |r| r.start as i32));
                b.i(r.map_or(-1, |r| r.end as i32));
                "ii"
            }
            ("GetDefaultAttributes" | "GetDefaultAttributeSet", "") => {
                b.array(8, |_| {});
                "a{ss}"
            }
            ("GetAttributes", "i") | ("GetAttributeRun", "ib") => {
                b.array(8, |_| {});
                b.i(0);
                b.i(p.len as i32);
                "a{ss}ii"
            }
            ("GetAttributeValue", "is") => {
                b.string("");
                "s"
            }
            ("SetCaretOffset" | "RemoveSelection", "i")
            | ("SetSelection", "iii")
            | ("AddSelection", "ii")
            | ("ScrollSubstringTo", "iiu") => {
                let ask = |range, op| {
                    p.request(range, op).is_some_and(|request| {
                        self.link.ask(n.id, Action::TextRange(request)).is_ok()
                    })
                };
                let ok = match method {
                    "SetCaretOffset" => {
                        let at = c.i()? as usize;
                        n.line.is_some() && ask(at..at, RangeOp::Select)
                    }
                    "RemoveSelection" => {
                        c.i()? == 0 && selections().next().is_some_and(|r| ask(r, RangeOp::Remove))
                    }
                    _ => {
                        let index = if method == "SetSelection" { c.i()? } else { 0 };
                        let start = c.i()? as usize;
                        let stop = match c.i()? {
                            -1 => p.len,
                            i => i as usize,
                        };
                        let op = match method {
                            "SetSelection" => Some(RangeOp::Replace),
                            "AddSelection" => Some(RangeOp::Add),
                            _ => match c.u()? {
                                0 | 2 | 4..=6 => Some(RangeOp::Reveal { top: true }),
                                1 | 3 => Some(RangeOp::Reveal { top: false }),
                                _ => None,
                            },
                        };
                        index == 0 && op.is_some_and(|op| ask(start..stop, op))
                    }
                };
                b.u(ok.into());
                "b"
            }
            _ => return Ok(q.failure("UnknownMethod")),
        }
        .into();
        Ok(m)
    }
}
