//! Synthesize only high-level variants requested by CSS. A low-level
//! feature setting on its own never changes the size or case of text.
use crate::{Direction, ShapeRequest, ShapedRun};
use unicode_segmentation::UnicodeSegmentation;

pub(crate) fn shape(
    r: &ShapeRequest<'_>,
    has_feature: impl Fn(&[u8; 4]) -> bool,
    mut shape: impl FnMut(&ShapeRequest<'_>) -> ShapedRun,
) -> ShapedRun {
    let options = r.font.synthesis;
    if !options.small_caps && !options.position {
        return shape(r);
    }
    let enabled = |tag: &[u8; 4]| r.features.iter().any(|f| f.tag == *tag && f.value != 0);
    if options.position && (enabled(b"subs") || enabled(b"sups")) {
        let raised = enabled(b"sups");
        let tag = if raised { b"sups" } else { b"subs" };
        let mut features = r.features.to_vec();
        for f in &mut features {
            if f.tag == *tag {
                f.value = 0;
            }
        }
        let plain = ShapeRequest {
            features: &features,
            ..*r
        };
        if has_feature(tag) {
            let applied = shape(r);
            let normal = shape(&plain);
            // Position forms are all-or-nothing: if even one cluster has
            // no substitution, synthesize the entire run at a common size.
            let mut unchanged = std::collections::HashSet::new();
            unchanged.extend(normal.glyphs.iter().map(|g| (g.cluster, g.glyph_id)));
            if !applied
                .glyphs
                .iter()
                .any(|g| unchanged.contains(&(g.cluster, g.glyph_id)))
            {
                return applied;
            }
        }
        let mut run = shape_caps(
            &ShapeRequest {
                size: r.size * 0.75,
                size_adjust: r.size_adjust.map(|a| crate::SizeAdjust {
                    size: a.size * 0.75,
                    ..a
                }),
                ..plain
            },
            has_feature,
            shape,
        );
        let shift = r.size * if raised { -0.34 } else { 0.2 };
        for g in &mut run.glyphs {
            g.y += shift;
        }
        run.ascent /= 0.75;
        run.descent /= 0.75;
        return run;
    }
    shape_caps(r, has_feature, shape)
}

fn shape_caps(
    r: &ShapeRequest<'_>,
    has_feature: impl Fn(&[u8; 4]) -> bool,
    mut shape: impl FnMut(&ShapeRequest<'_>) -> ShapedRun,
) -> ShapedRun {
    if !r.font.synthesis.small_caps {
        return shape(r);
    }
    let enabled = |tag: &[u8; 4]| r.features.iter().any(|f| f.tag == *tag && f.value != 0);
    let petite = enabled(b"pcap");
    let tag = if petite { b"pcap" } else { b"smcp" };
    let caps_tag = if petite { b"c2pc" } else { b"c2sc" };
    let lower = enabled(tag) && !has_feature(tag);
    let upper = enabled(caps_tag) && !has_feature(caps_tag);
    if !lower && !upper {
        return shape(r);
    }
    if petite && lower && has_feature(b"smcp") {
        let mut features = r.features.to_vec();
        for f in &mut features {
            if f.tag == *b"pcap" {
                f.tag = *b"smcp";
            }
            if f.tag == *b"c2pc" {
                f.tag = *b"c2sc";
            }
        }
        return shape(&ShapeRequest {
            features: &features,
            ..*r
        });
    }
    // A font may have just one of smcp and c2sc. Never apply the
    // uppercase substitution again to a synthesized, already scaled span.
    let mut synthetic = r.features.to_vec();
    for feature in &mut synthetic {
        if feature.tag == *caps_tag {
            feature.value = 0;
        }
    }
    // Split only at changes of scale. Map uppercase expansions back to
    // source byte offsets while keeping letter spacing between their glyphs.
    let mut spans: Vec<(usize, usize, bool)> = Vec::new();
    for (offset, cluster) in r.text.grapheme_indices(true) {
        let small = cluster
            .chars()
            .any(|c| lower && c.is_lowercase() || upper && c.is_uppercase());
        match spans.last_mut() {
            Some((_, end, prev)) if *prev == small => *end = offset + cluster.len(),
            _ => spans.push((offset, offset + cluster.len(), small)),
        }
    }
    if r.direction == Direction::Rtl {
        spans.reverse();
    }
    let mut run = ShapedRun {
        direction: r.direction,
        ..Default::default()
    };
    for (start, end, small) in spans {
        let text = &r.text[start..end];
        let mut upper = String::new();
        let mut source = Vec::new();
        if small {
            for (i, c) in text.char_indices() {
                for letter in c.to_uppercase() {
                    upper.push(letter);
                    source.resize(upper.len(), i);
                }
            }
        }
        let scale = if small { 0.8 } else { 1. };
        let piece = r.part(start..end);
        let part = shape(&ShapeRequest {
            text: if small { &upper } else { text },
            size: r.size * scale,
            size_adjust: r.size_adjust.map(|a| crate::SizeAdjust {
                size: a.size * scale,
                ..a
            }),
            features: if small { &synthetic } else { r.features },
            ..piece
        });
        for mut g in part.glyphs {
            let offset = g.cluster as usize;
            g.cluster = (start + source.get(offset).copied().unwrap_or(offset)) as u32;
            g.x += run.width;
            run.glyphs.push(g);
        }
        run.width += part.width;
        run.ascent = run.ascent.max(part.ascent / scale);
        run.descent = run.descent.max(part.descent / scale);
    }
    run
}
