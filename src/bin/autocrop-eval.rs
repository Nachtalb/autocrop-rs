//! Evaluate labelled originals and optionally generate an offline visual report.
mod report;
use report::Sample;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

use autocrop::chrome::{Scores, explain_rect, line_candidates};
use autocrop::{Params, Rect, RgbImage, analyze};
use serde::Deserialize;

const POSITIVE_DIR: &str = "screenshots";
const NEGATIVE_DIR: &str = "not screenshots";
type Error = Box<dyn std::error::Error>;

#[derive(Deserialize)]
struct GroundTruth {
    #[serde(rename = "box")]
    rect: (usize, usize, usize, usize),
    should_crop: Option<bool>,
}

struct Args {
    samples: PathBuf,
    ground_truth: PathBuf,
    explain: Vec<String>,
    out: Option<PathBuf>,
    max_error: Option<usize>,
}

fn parse_args() -> Result<Args, lexopt::Error> {
    use lexopt::prelude::*;
    let mut samples: Option<PathBuf> = None;
    let mut ground_truth: Option<PathBuf> = None;
    let mut out = None;
    let mut max_error = None;
    let mut explain = Vec::new();
    let mut parser = lexopt::Parser::from_env();
    while let Some(arg) = parser.next()? {
        match arg {
            Long("out") => out = Some(PathBuf::from(parser.value()?)),
            Long("max-error") => max_error = Some(parser.value()?.parse()?),
            Long("samples") => samples = Some(PathBuf::from(parser.value()?)),
            Long("ground-truth") => ground_truth = Some(PathBuf::from(parser.value()?)),
            Long("explain") => explain.push(parser.value()?.to_string_lossy().into_owned()),
            Short('h') | Long("help") => {
                println!(
                    "usage: autocrop-eval --samples DIR [--ground-truth FILE] [--explain NAME]... [--out DIR] [--max-error PX]"
                );
                println!(
                    "  --samples DIR        folder with originals/ or screenshots/ and not screenshots/"
                );
                println!(
                    "  --ground-truth FILE  defaults to DIR/ground_truth/ground_truth.json or DIR/ground_truth.json"
                );
                println!("  --explain NAME       print every measurement for one sample");
                println!("  --out DIR            write HTML, JSON and visual comparisons");
                println!("  --max-error PX       fail on a wrong decision or larger edge error");
                std::process::exit(0);
            }
            _ => return Err(arg.unexpected()),
        }
    }
    let Some(samples) = samples else {
        return Err("--samples DIR is required".into());
    };
    let ground_truth = ground_truth.unwrap_or_else(|| {
        let nested = samples.join("ground_truth/ground_truth.json");
        if nested.is_file() {
            nested
        } else {
            samples.join("ground_truth.json")
        }
    });
    Ok(Args {
        samples,
        ground_truth,
        explain,
        out,
        max_error,
    })
}

fn jobs(
    args: &Args,
    truths: &BTreeMap<String, GroundTruth>,
) -> Result<BTreeMap<String, (PathBuf, bool)>, Error> {
    let mut jobs = BTreeMap::new();
    let originals = args.samples.join("originals");
    if originals.is_dir() {
        for (name, t) in truths {
            if Path::new(name).file_name().and_then(|n| n.to_str()) != Some(name.as_str()) {
                return Err(format!("invalid sample name {name}").into());
            }
            jobs.insert(
                name.clone(),
                (originals.join(name), t.should_crop.unwrap_or(true)),
            );
        }
    } else {
        for (dir, positive) in [(POSITIVE_DIR, true), (NEGATIVE_DIR, false)] {
            let folder = args.samples.join(dir);
            if !folder.exists() {
                continue;
            }
            for entry in std::fs::read_dir(folder)? {
                let path = entry?.path();
                if !autocrop::cli::is_image(&path) || !path.is_file() {
                    continue;
                }
                let name = path.file_name().unwrap().to_string_lossy().into_owned();
                if positive && !truths.contains_key(&name) {
                    return Err(format!("missing label for {name}").into());
                }
                if jobs.insert(name.clone(), (path, positive)).is_some() {
                    return Err(format!("duplicate label {name}").into());
                }
            }
        }
        for name in truths.keys() {
            if !jobs.contains_key(name) {
                return Err(format!("missing sample {name}").into());
            }
        }
    }
    if jobs.is_empty() {
        return Err("no labelled samples found".into());
    }
    Ok(jobs)
}

fn evaluate(args: &Args) -> Result<(), Error> {
    let truths: BTreeMap<String, GroundTruth> = serde_json::from_slice(
        &std::fs::read(&args.ground_truth)
            .map_err(|e| format!("{}: {e}", args.ground_truth.display()))?,
    )?;
    let jobs = jobs(args, &truths)?;
    let params = Params::default();
    for name in &args.explain {
        if !jobs.contains_key(name) {
            return Err(format!("unknown sample {name}").into());
        }
    }
    let mut results = Vec::new();
    for (name, (path, positive)) in jobs {
        if !args.explain.is_empty() && !args.explain.contains(&name) {
            continue;
        }
        let img = RgbImage::load(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let full = Rect::new(0, 0, img.width, img.height);
        let truth = if positive {
            let (l, t, r, b) = truths[&name].rect;
            let rect = Rect::new(l, t, r, b);
            if l >= r || t >= b || r > img.width || b > img.height || rect == full {
                return Err(format!("invalid crop for {name}").into());
            }
            Some(rect)
        } else {
            None
        };
        let start = Instant::now();
        let analysis = analyze(&img, &params);
        let millis = start.elapsed().as_secs_f64() * 1000.0;
        if !args.explain.is_empty() {
            explain(&name, &img, &analysis, truth, &params);
        }
        let predicted = analysis.result.rect;
        let sample = Sample::new(name, predicted, truth, full, analysis.result.reason, millis);
        println!(
            "{}  {:<15} IoU {:.4}  delta {:?}  predicted {:?}  expected {:?}",
            sample.name, sample.grade, sample.iou, sample.delta, sample.predicted, sample.expected
        );
        if let Some(out) = &args.out {
            report::images(
                out,
                results.len(),
                &img,
                predicted.unwrap_or(full),
                truth.unwrap_or(full),
            )?;
        }
        results.push(sample);
    }
    report::summary(args.out.as_deref(), &results)?;
    if let Some(limit) = args.max_error {
        let failed = results
            .iter()
            .filter(|s| s.predicted.is_some() != s.expected.is_some() || s.max_error > limit)
            .count();
        if failed > 0 {
            return Err(format!("{failed} samples failed the {limit}px limit").into());
        }
    }
    Ok(())
}

fn print_scores(s: &Scores) {
    println!(
        "    area_frac={:.3} support=({:.3},{:.3},{:.3},{:.3}) min_support={:.3} inside_nonflat={:.3} outside_flat={:.3} outside_strict_flat={:.3} inside_flat_lines={:.3} centred={} valid={} score={:.3}",
        s.area_frac,
        s.support_top,
        s.support_bottom,
        s.support_left,
        s.support_right,
        s.min_support,
        s.inside_nonflat,
        s.outside_flat,
        s.outside_strict_flat,
        s.inside_flat_lines,
        s.centred,
        s.valid,
        s.score
    );
}

fn explain(
    name: &str,
    img: &RgbImage,
    a: &autocrop::Analysis,
    truth: Option<Rect>,
    params: &Params,
) {
    println!(
        "== {name}: {}x{} -> {}x{} (scale {:.3})",
        img.width, img.height, a.small.width, a.small.height, a.scale
    );
    println!(
        "background {:?} grayscale={}",
        a.background.color, a.grayscale
    );
    println!(
        "bar rect {:?} reasons {:?}",
        a.bar_rect.as_tuple(),
        a.bar_reasons
    );
    let (ys, xs) = line_candidates(&a.profiles, &a.bar_rect, params);
    println!("line candidates rows={ys:?}");
    println!("line candidates cols={xs:?}");
    match &a.candidate {
        Some(c) => {
            println!(
                "best candidate {:?} score={:.3}",
                c.rect.as_tuple(),
                c.score
            );
            print_scores(&explain_rect(&a.profiles, &a.bar_rect, &c.rect, params));
        }
        None => println!("best candidate: none"),
    }
    if let Some(t) = truth {
        let s = a.scale;
        let gt = Rect::new(
            ((t.x0 as f64 * s).round() as usize).min(a.small.width),
            ((t.y0 as f64 * s).round() as usize).min(a.small.height),
            ((t.x1 as f64 * s).round() as usize).min(a.small.width),
            ((t.y1 as f64 * s).round() as usize).min(a.small.height),
        );
        println!("ground truth (small) {:?}", gt.as_tuple());
        if gt.x0 >= a.bar_rect.x0
            && gt.x1 <= a.bar_rect.x1
            && gt.y0 >= a.bar_rect.y0
            && gt.y1 <= a.bar_rect.y1
            && gt.area() > 0
        {
            print_scores(&explain_rect(&a.profiles, &a.bar_rect, &gt, params));
        }
    }
    println!("result {:?}", a.result);
}

fn main() -> ExitCode {
    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(2);
        }
    };
    match evaluate(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}
