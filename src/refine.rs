//! Resolve coarse boundaries against the original pixels.
use crate::{Rect, RgbImage, image::dist};

fn snap(pos: usize, limit: usize, radius: usize, score: impl Fn(usize) -> f32) -> usize {
    if pos == 0 || pos == limit || radius == 0 {
        return pos;
    }
    let lo = pos.saturating_sub(radius).max(1);
    let hi = (pos + radius).min(limit - 1);
    let mut best = pos;
    let mut peak = 8.0;
    let mut strong = 0;
    for i in lo..=hi {
        let v = score(i);
        if v > 15.0 {
            strong += 1;
        }
        if v > peak {
            peak = v;
            best = i;
        }
    }
    // A repeating texture is not an isolated boundary.
    if strong >= radius || best.abs_diff(pos) * 4 > radius * 3 {
        pos
    } else {
        best
    }
}

pub fn map_edges(img: &RgbImage, small: &RgbImage, r: Rect) -> Rect {
    let (w, h) = (img.width, img.height);
    if (w, h) == (small.width, small.height) {
        return r;
    }
    // The resized dimensions are rounded independently.
    let x = |i: usize| i * w / small.width;
    let y = |i: usize| i * h / small.height;
    let mut b = Rect::new(
        x(r.x0),
        y(r.y0),
        (r.x1 * w).div_ceil(small.width),
        (r.y1 * h).div_ceil(small.height),
    );
    let before = b;
    let horizontal = |i| {
        (b.x0..b.x1)
            .map(|j| f32::from(dist(img.get(j, i), img.get(j, i - 1))))
            .sum::<f32>()
            / b.width() as f32
    };
    let ry = (2 * h).div_ceil(small.height).min(20);
    let top = snap(b.y0, h, ry, horizontal);
    let bottom = snap(b.y1, h, ry, horizontal);
    let vertical = |i| {
        (b.y0..b.y1)
            .map(|j| f32::from(dist(img.get(i, j), img.get(i - 1, j))))
            .sum::<f32>()
            / b.height() as f32
    };
    let rx = (2 * w).div_ceil(small.width).min(20);
    b = Rect::new(
        snap(b.x0, w, rx, vertical),
        top,
        snap(b.x1, w, rx, vertical),
        bottom,
    );
    if b.x0 >= b.x1 || b.y0 >= b.y1 {
        before
    } else {
        b
    }
}
