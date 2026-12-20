//! Exercise the real binaries with a disposable dataset.
use autocrop::RgbImage;
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

struct Dataset(PathBuf);
impl Dataset {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("autocrop-{name}-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        fs::create_dir(dir.join("originals")).unwrap();
        Self(dir)
    }
}
impl Drop for Dataset {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}
fn image() -> RgbImage {
    let mut img = RgbImage::solid(120, 200, [0; 3]);
    for (idx, p) in img.pixels[120 * 30..120 * 170].iter_mut().enumerate() {
        *p = [230, u8::try_from(idx % 120).unwrap(), 35];
    }
    img
}

#[test]
fn pipeline_matches_serial_with_small_queues_and_failures() {
    let dir = Dataset::new("batch");
    let inputs = dir.0.join("originals");
    let img = image();
    for i in 0..18 {
        img.save(inputs.join(format!("{i:02}.png"))).unwrap();
    }
    RgbImage::solid(20, 20, [0; 3])
        .save(inputs.join("blank.png"))
        .unwrap();
    fs::write(inputs.join("bad.jpg"), b"broken").unwrap();
    let mut stdout = None;
    for depth in ["0", "1", "3"] {
        let dest = dir.0.join(depth);
        fs::create_dir(&dest).unwrap();
        fs::create_dir(dest.join("01.png")).unwrap(); // force a write failure
        let result = Command::new(env!("CARGO_BIN_EXE_autocrop"))
            .arg(&inputs)
            .arg("--out")
            .arg(&dest)
            .args(["--load-ahead", depth, "--all"])
            .output()
            .unwrap();
        assert_eq!(result.status.code(), Some(1));
        assert!(String::from_utf8_lossy(&result.stderr).contains("2 files failed"));
        assert_eq!(
            stdout.get_or_insert_with(|| result.stdout.clone()),
            &result.stdout
        );
        assert!(dest.join("blank.png").exists());
        for i in 2..18 {
            let file = format!("{i:02}.png");
            assert_eq!(
                fs::read(dest.join(&file)).unwrap(),
                fs::read(dir.0.join("0").join(file)).unwrap()
            );
        }
    }
}

#[test]
fn report_and_strict_validation() {
    let dir = Dataset::new("eval");
    let labels = dir.0.join("ground_truth");
    fs::create_dir(&labels).unwrap();
    image().save(dir.0.join("originals/one.png")).unwrap();
    let blank = RgbImage::solid(20, 20, [0; 3]);
    blank.save(dir.0.join("originals/two.png")).unwrap();
    fs::write(
        labels.join("ground_truth.json"),
        r#"{"one.png":{"box":[0,31,120,170]},"two.png":{"box":[0,0,20,20],"should_crop":false}}"#,
    )
    .unwrap();
    let out = dir.0.join("evaluation");
    let run = |px: &str| {
        Command::new(env!("CARGO_BIN_EXE_autocrop-eval"))
            .arg("--samples")
            .arg(&dir.0)
            .arg("--out")
            .arg(&out)
            .args(["--max-error", px])
            .output()
            .unwrap()
    };
    assert!(run("1").status.success());
    assert_eq!(run("0").status.code(), Some(1));
    let report: serde_json::Value =
        serde_json::from_slice(&fs::read(out.join("results.json")).unwrap()).unwrap();
    assert_eq!(
        report["samples"][0]["delta"],
        serde_json::json!([0, -1, 0, 0])
    );
    assert_eq!(report["samples"][1]["grade"], "unchanged");
    for file in [
        "report.html",
        "debug/0.png",
        "comparison/0.jpg",
        "actual/0.png",
    ] {
        assert!(out.join(file).is_file());
    }
}

#[test]
fn local_ground_truth() {
    // The local screenshots are private and are absent in CI.
    if !Path::new("test/ground_truth/ground_truth.json").exists() {
        return;
    }
    let result = Command::new(env!("CARGO_BIN_EXE_autocrop-eval"))
        .args(["--samples", "test", "--max-error", "2"])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
}
