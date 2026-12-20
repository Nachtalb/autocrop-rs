//! Conservative second pass inside an already accepted full-width media region.
//! Sample across each original row so thin controls survive downscaling.
use crate::{
    Rect, RgbImage,
    image::{chroma, dist},
};

#[derive(Default, Clone, Copy)]
struct Row {
    flat: f32,
    texture: f32,
    edge: f32,
    jump: f32,
    bright: f32,
    saturated: f32,
    range: u8,
    peak: u8,
}

fn profile(img: &RgbImage, y: usize) -> Row {
    let line = img.row(y);
    let above = img.row(y.saturating_sub(1));
    let mut median = [0; 3];
    for (c, v) in median.iter_mut().enumerate() {
        let mut sample: [u8; 9] = std::array::from_fn(|i| line[(2 * i + 1) * line.len() / 18][c]);
        *v = *sample.select_nth_unstable(4).1;
    }
    let stride = (line.len() / 128).max(1);
    let mut p = Row::default();
    let mut low = 255;
    let mut count = 0.0;
    for x in (0..line.len() - 1).step_by(stride) {
        let color = line[x];
        let delta = dist(color, above[x]);
        p.edge += f32::from(delta > 14);
        p.jump += f32::from(delta);
        p.flat += f32::from(dist(color, median) < 12);
        p.texture += f32::from(dist(color, line[x + 1]) > 6);
        p.bright += f32::from(color.iter().all(|&v| v > 150));
        p.saturated += f32::from(chroma(color) > 48);
        low = low.min(color[1]);
        p.peak = p.peak.max(color[1]);
        count += 1.0;
    }
    p.range = p.peak - low;
    p.edge /= count;
    p.jump /= count;
    p.texture /= count;
    p.flat /= count;
    p.bright /= count;
    p.saturated /= count;
    p
}

fn mean(rows: &[Row], f: impl Fn(&Row) -> f32) -> f32 {
    rows.iter().map(f).sum::<f32>() / rows.len().max(1) as f32
}

// A ribbon of controls has several separate, evenly spaced islands on
// a plain background. Check the gaps too, to avoid cutting a line of text.
fn buttons(line: &[[u8; 3]], bg: [u8; 3]) -> bool {
    let w = line.len();
    let mut centres = Vec::new();
    let mut start = 0;
    let mut last = 0;
    for (x, &c) in line.iter().enumerate() {
        if dist(c, bg) > 20 {
            if x - last > w / 60 {
                if last - start > w / 18 {
                    centres.push(usize::midpoint(start, last));
                }
                start = x;
            }
            last = x;
        }
    }
    if last - start > w / 18 {
        centres.push(usize::midpoint(start, last));
    }
    let n = centres.len();
    (4..=8).contains(&n)
        && centres
            .iter()
            .enumerate()
            .all(|(i, &x)| x.abs_diff((2 * i + 1) * w / (2 * n)) < w / (3 * n))
}

fn controls(img: &RgbImage, rows: &[Row], top: usize) -> Option<usize> {
    let w = img.width;
    let mut gap = 0;
    for i in rows.len() * 2 / 3..rows.len() {
        if rows[i].range < 13 {
            gap += 1;
            continue;
        }
        if (w / 35..=w / 8).contains(&gap) && i + w / 9 < rows.len() {
            let bg = img.get(w / 2, top + i - gap / 2);
            if [w / 16, w / 12, w / 10]
                .iter()
                .filter(|&&d| buttons(img.row(top + i + d), bg))
                .count()
                >= 2
            {
                return Some(i - gap + (gap / 2).min(w / 45));
            }
        }
        gap = 0;
    }
    None
}

fn gallery(rows: &[Row], w: usize) -> usize {
    // Segmented, bright line with a dark surround near the top of a card.
    for i in 0..w / 15 {
        if rows[i].bright < 0.8 || rows[i].jump < 40.0 {
            continue;
        }
        let len = rows[i..].iter().take_while(|r| r.bright > 0.8).count();
        if (2..=w / 65).contains(&len) && rows[i + len].jump > 40.0 {
            let end = i + len;
            return (end..=end + len + 2)
                .rev()
                .find(|&y| rows[y].jump > 6.0)
                .unwrap_or(end);
        }
    }
    0
}

// Within an accepted trailer panel, look for a dark letterbox above the
// picture and a fade into a second dark gap above the caption.
fn inset_video(rows: &[Row], w: usize) -> Option<(usize, usize)> {
    let dark = |r: &Row| r.peak < 32 && r.range < 14;
    let start = rows.iter().take_while(|r| dark(r)).count();
    if !(w / 30..=rows.len() / 4).contains(&start) {
        return None;
    }
    let top = (start..start + w / 100).find(|&i| rows[i].jump > 8.0)?;
    let mut run = 0;
    for i in rows.len() / 2..rows.len() {
        if dark(&rows[i]) {
            run += 1;
        } else {
            run = 0;
        }
        if run >= w / 15 {
            let end = i + 1 - run;
            if end - top > w / 3
                && rows.len() - end > w / 8
                && rows[i..].iter().any(|r| r.peak > 160)
            {
                return Some((top, end));
            }
        }
    }
    None
}

fn margins(img: &RgbImage, r: &mut Rect) {
    // Re-estimate the background on the *inside* of the crop. Both
    // side margins must be uniform, symmetric and end in a straight edge.
    let w = img.width;
    let edge = |right: bool| {
        let column = |x: usize| if right { w - 1 - x } else { x };
        let score = |x: usize| {
            let mut jump = 0;
            let mut white = 0;
            let mut n = 0;
            for y in (r.y0..r.y1).step_by((r.height() / 120).max(1)) {
                let a = img.get(column(x - 1), y);
                let b = img.get(column(x), y);
                white += usize::from(a.iter().all(|&v| v >= 225));
                jump += usize::from(dist(a, b) > 20);
                n += 1;
            }
            (white * 10 >= n * 9, jump * 4 > n)
        };
        for x in 1..w / 5 {
            let (blank, transition) = score(x);
            if !blank {
                return None;
            }
            if transition {
                return Some(x);
            }
        }
        None
    };
    if let (Some(a), Some(b)) = (edge(false), edge(true)) {
        if a >= w / 25 && a.abs_diff(b) <= w / 100 {
            r.x0 = a;
            r.x1 = w - b;
        }
    }
}

fn bounds(img: &RgbImage, r: Rect, rows: &[Row]) -> (usize, usize) {
    let (w, h) = (img.width, rows.len());
    if let Some((a, b)) = inset_video(rows, w) {
        return (a, b);
    }
    if let Some(end) = controls(img, rows, r.y0) {
        return (gallery(rows, w), end);
    }

    let mut top = 0;
    let mut bottom = h;
    // Look for a strong step into a locally flat, saturated action button
    // (possibly separated by a small gap), or a blurred video surround.
    let band = w / 10;
    for i in (h * 2 / 3).max(band)..h - band / 2 {
        let p = rows[i];
        if p.edge < 0.60 || p.jump < 15.0 {
            continue;
        }
        let footer = &rows[i..];
        if footer.len() <= w / 5
            && p.jump > 50.0
            && mean(&footer[..band / 3], |v| v.texture) < 0.05
            && mean(footer, |v| v.saturated) > 0.45
            && mean(footer, |v| v.flat) > 0.65
        {
            bottom = i;
            break;
        }
        if footer.len() > band * 2
            && mean(&rows[i + 2..i + band], |v| v.jump) < 6.0
            && mean(&footer[..band], |v| v.texture) < 0.03
            && mean(&rows[i - band..i], |v| v.texture) > 0.07
            && mean(&footer[..band], |v| v.flat) > 0.35
        {
            bottom = i;
            // A second transition can separate the top toolbar from the video.
            for j in (band..h / 4).rev() {
                if (rows[j].edge > 0.55 && rows[j].jump > 12.0
                    || rows[j].jump > 8.0 && rows[j - 1].jump > 8.0 && rows[j + 1].jump < 8.0)
                    && mean(&rows[..j], |v| v.flat) > 0.8
                    && mean(&rows[j..j + band], |v| v.flat) < 0.8
                {
                    top = j;
                    break;
                }
            }
            break;
        }
    }
    if bottom == h {
        // Thin progress track between image and navigation bar.
        for i in (h - w / 80..h - 2).rev() {
            if rows[i].edge > 0.6
                && rows[i].jump > 16.0
                && rows[i + 1..].iter().all(|v| v.jump < 35.0)
                && (rows[i - 1].jump < 12.0 || rows[i - 1].texture > 0.5)
                && mean(&rows[i..], |v| v.flat) > 0.5
            {
                bottom = i;
                break;
            }
        }
    }
    // A resampled separator can span three rows with a slight halo
    // on the content side. Do not retain the transition or its halo.
    let ramp = |a: Row, b: Row, c: Row| a.jump > 30.0 && b.jump > 30.0 && c.jump > 10.0;
    if top == 0 && ramp(rows[0], rows[1], rows[2]) && rows[3].jump < 6.0 {
        top = 2;
    }
    if bottom == h
        && r.y1 < img.height
        && ramp(profile(img, r.y1), rows[h - 1], rows[h - 2])
        && rows[h - 3].jump < 6.0
    {
        bottom = h - 2;
    }
    (top, bottom)
}

pub fn trim(img: &RgbImage, mut r: Rect) -> Rect {
    if r.width() != img.width
        || img.width < 160
        || img.height <= img.width
        || r.height() < img.width / 2
    {
        return r;
    }
    let rows: Vec<_> = (r.y0..r.y1).map(|y| profile(img, y)).collect();
    let (top, bottom) = bounds(img, r, &rows);
    if bottom <= top || bottom - top < r.height() / 2 {
        return r;
    }
    r.y1 = r.y0 + bottom;
    r.y0 += top;
    margins(img, &mut r);
    r
}
