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
