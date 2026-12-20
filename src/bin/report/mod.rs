use super::Error;
use autocrop::{Rect, RgbImage, iou};
use serde::Serialize;
use std::{fmt::Write as _, fs, path::Path};

type Bounds = (usize, usize, usize, usize);
#[derive(Serialize)]
pub(super) struct Sample {
    pub name: String,
    pub predicted: Option<Bounds>,
    pub expected: Option<Bounds>,
    pub delta: [i64; 4],
    pub max_error: usize,
    pub grade: &'static str,
    pub iou: f64,
    reason: String,
    detect_ms: f64,
}

impl Sample {
    pub fn new(
        name: String,
        predicted: Option<Rect>,
        expected: Option<Rect>,
        full: Rect,
        reason: String,
        detect_ms: f64,
    ) -> Self {
        let a = predicted.unwrap_or(full);
        let b = expected.unwrap_or(full);
        let delta = [
            a.x0 as i64 - b.x0 as i64,
            a.y0 as i64 - b.y0 as i64,
            a.x1 as i64 - b.x1 as i64,
            a.y1 as i64 - b.y1 as i64,
        ];
        let max_error = delta
            .iter()
            .map(|n| n.unsigned_abs() as usize)
            .max()
            .unwrap();
        let grade = match (predicted, expected, max_error) {
            (None, None, _) => "unchanged",
            (None, Some(_), _) => "false negative",
            (Some(_), None, _) => "false positive",
            (_, _, 0) => "perfect",
            (_, _, 1..=2) => "excellent",
            (_, _, 3..=5) => "good",
            (_, _, 6..=10) => "minor",
            _ => "failed",
        };
        Self {
            name,
            predicted: predicted.map(|r| r.as_tuple()),
            expected: expected.map(|r| r.as_tuple()),
            delta,
            max_error,
            grade,
            iou: iou(&a, &b),
            reason,
            detect_ms,
        }
    }
}

fn outline(img: &mut RgbImage, rect: Rect, color: [u8; 3]) {
    for y in rect.y0..rect.y1 {
        let start = y * img.width;
        if y == rect.y0 || y + 1 == rect.y1 {
            img.pixels[start + rect.x0..start + rect.x1].fill(color);
        } else {
            img.pixels[start + rect.x0] = color;
            img.pixels[start + rect.x1 - 1] = color;
        }
    }
}

pub(super) fn images(out: &Path, id: usize, img: &RgbImage, a: Rect, b: Rect) -> Result<(), Error> {
    if id == 0 {
        for sub in ["actual", "comparison", "debug"] {
            fs::create_dir_all(out.join(sub))?;
        }
    }
    let actual = img.crop(&a);
    actual.save(out.join(format!("actual/{id}.png")))?;
    let mut overlay = img.clone();
    outline(&mut overlay, b, [0, 235, 150]);
    outline(&mut overlay, a, [255, 70, 80]);
    overlay.save(out.join(format!("debug/{id}.png")))?;
    let thumb = |image: &RgbImage| autocrop::image::downscale(image, 480).0;
    let panels = [thumb(img), thumb(&img.crop(&b)), thumb(&actual)];
    let w = panels.iter().map(|p| p.width).max().unwrap() + 12;
    let h = panels.iter().map(|p| p.height).max().unwrap() + 12;
    let mut strip = RgbImage::solid(3 * w, h, [24, 31, 42]);
    for (i, p) in panels.iter().enumerate() {
        for y in 0..p.height {
            let start = (y + (h - p.height) / 2) * strip.width + i * w + (w - p.width) / 2;
            strip.pixels[start..start + p.width].copy_from_slice(p.row(y));
        }
    }
    strip.save(out.join(format!("comparison/{id}.jpg")))?;
    Ok(())
}

pub(super) fn summary(out: Option<&Path>, results: &[Sample]) -> Result<(), Error> {
    let pos: Vec<_> = results.iter().filter(|s| s.expected.is_some()).collect();
    let n = pos.len();
    let neg = results.len() - n;
    let within = |px| {
        pos.iter()
            .filter(|s| s.predicted.is_some() && s.max_error <= px)
            .count()
    };
    let hits = pos
        .iter()
        .filter(|s| s.predicted.is_some() && s.iou >= 0.85)
        .count();
    let fp = results
        .iter()
        .filter(|s| s.grade == "false positive")
        .count();
    let missed = pos.iter().filter(|s| s.predicted.is_none()).count();
    let mean = pos.iter().map(|s| s.iou).sum::<f64>() / n.max(1) as f64;
    let time = results.iter().map(|s| s.detect_ms).sum::<f64>() / results.len() as f64;
    let text = format!(
        "{n} crops | {} exact | {} within 2 px | {} within 5 px | {} within 10 px | {hits} at IoU >= 0.85 | mean IoU {mean:.4} | {missed} missed | {fp}/{neg} false crops | {time:.2} ms detection",
        within(0),
        within(2),
        within(5),
        within(10)
    );
    println!("{text}");
    let Some(out) = out else {
        return Ok(());
    };
    let json = serde_json::json!({
        "summary": {
            "crops":n, "unchanged":neg, "exact":within(0), "within_2":within(2),
            "within_5":within(5), "within_10":within(10), "iou_85":hits,
            "mean_iou":mean, "false_positives":fp, "false_negatives":missed,
            "mean_detect_ms":time
        },
        "samples":results
    });
    fs::write(out.join("results.json"), serde_json::to_vec_pretty(&json)?)?;
    let mut page = String::from(include_str!("header.html"));
    write!(
        page,
        r#"<section>
        <span><b>{}/{n}</b>Exact crops</span>
        <span><b>{}/{n}</b>Within 2 px</span>
        <span><b>{}/{n}</b>Within 5 px</span>
        <span><b>{mean:.4}</b>Mean IoU</span>
        <span><b>{fp}/{neg}</b>False crops</span>
        <span><b>{missed}</b>Missed crops</span>
        </section><p>Mean detection time {time:.2} ms &middot; <a href="results.json">JSON results</a></p>
        <p>Largest errors first. Deltas are actual minus expected in pixels, ordered left, top, right, bottom.
        The overlay shows expected edges in green and actual edges in red.</p>
        <input type=checkbox id=errors><label for=errors> Show only wrong decisions and errors over 5 px</label>"#,
        within(0),
        within(2),
        within(5)
    )?;
    let mut order: Vec<_> = results.iter().enumerate().collect();
    order.sort_by_key(|(_, s)| std::cmp::Reverse(s.max_error));
    for (i, s) in order {
        let name = s
            .name
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        let (class, tag) = if s.max_error > 5 || s.predicted.is_some() != s.expected.is_some() {
            ("fail", "strong")
        } else {
            ("pass", "b")
        };
        let bounds =
            |b: Option<Bounds>| b.map_or_else(|| "unchanged".to_string(), |r| format!("{r:?}"));
        write!(
            page,
            r#"<article class="{class}">
            <h2>{name}</h2>
            <{tag}>{} &middot; {} px</{tag}> &middot; IoU {:.4} &middot; Delta {:?}
            <code>Expected {} &middot; Actual {}</code>
            <nav><span>Original</span><span>Expected</span><span>Actual</span></nav>
            <img loading="lazy" src="comparison/{i}.jpg" alt="Original, expected and actual">
            <a href="actual/{i}.png">Full result</a> &middot; <a href="debug/{i}.png">Edge overlay</a>
            </article>"#,
            s.grade,
            s.max_error,
            s.iou,
            s.delta,
            bounds(s.expected),
            bounds(s.predicted)
        )?;
    }
    page.push_str("</html>");
    fs::write(out.join("report.html"), page)?;
    Ok(())
}
