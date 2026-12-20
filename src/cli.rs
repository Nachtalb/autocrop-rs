//! Command line front end, shared by the `autocrop` binary and the Python
//! bindings (`uvx autocrop-rs`).

use std::path::{Path, PathBuf};
mod pipeline;

const IMAGE_SUFFIXES: &[&str] = &["jpg", "jpeg", "png", "webp", "bmp", "gif"];

const USAGE: &str = "\
usage: autocrop <files or folders>... [--out DIR] [--all] [--time] [--load-ahead N]
  --out DIR   folder for cropped images (default out/crops)
  --all       also write images that were not cropped
  --load-ahead N  capacity of each image queue (default 3, 0 for serial)
  --time      print decode, detect, save and queue statistics";

struct Args {
    inputs: Vec<PathBuf>,
    out: PathBuf,
    all: bool,
    time: bool,
    load_ahead: usize,
}

enum Parsed {
    Run(Args),
    Help,
}

fn parse_args(args: impl IntoIterator<Item = String>) -> Result<Parsed, lexopt::Error> {
    use lexopt::prelude::*;
    let mut inputs = Vec::new();
    let mut out = PathBuf::from("out/crops");
    let mut all = false;
    let mut time = false;
    let mut load_ahead = 3;
    let mut parser = lexopt::Parser::from_args(args);
    while let Some(arg) = parser.next()? {
        match arg {
            Short('o') | Long("out") => out = PathBuf::from(parser.value()?),
            Long("all") => all = true,
            Long("load-ahead") => load_ahead = parser.value()?.parse()?,
            Long("time") => time = true,
            Short('h') | Long("help") => return Ok(Parsed::Help),
            Value(v) => inputs.push(PathBuf::from(v)),
            _ => return Err(arg.unexpected()),
        }
    }
    if inputs.is_empty() {
        return Err("at least one input file or folder is required".into());
    }
    Ok(Parsed::Run(Args {
        inputs,
        out,
        all,
        time,
        load_ahead,
    }))
}

/// Whether the file extension is supported by the CLI.
#[must_use]
pub fn is_image(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| IMAGE_SUFFIXES.contains(&e.to_ascii_lowercase().as_str()))
}

/// Image files from a mix of files and directories (directories are not recursed).
fn iter_images(inputs: &[PathBuf]) -> std::io::Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    for item in inputs {
        if item.is_dir() {
            let from = files.len();
            for entry in std::fs::read_dir(item)? {
                let p = entry?.path();
                if is_image(&p) && p.is_file() {
                    files.push(p);
                }
            }
            files[from..].sort();
        } else if is_image(item) {
            files.push(item.clone());
        }
    }
    Ok(files)
}

fn run_args(args: &Args) -> Result<(), Box<dyn std::error::Error>> {
    let files = iter_images(&args.inputs)?;
    std::fs::create_dir_all(&args.out)?;
    let mut names = std::collections::HashSet::new();
    for path in &files {
        let name = path.file_name().ok_or("missing filename")?;
        if !names.insert(name.to_string_lossy().to_lowercase()) {
            return Err(format!(
                "multiple inputs would write {}",
                args.out.join(name).display()
            )
            .into());
        }
        let dest = args.out.join(name);
        if dest.exists() && path.canonicalize()? == dest.canonicalize()? {
            return Err(format!("output would overwrite input {}", path.display()).into());
        }
    }
    pipeline::run(args, &files)
}

/// Run the command line with the given arguments (without the program name).
///
/// Prints results to stdout and errors to stderr; returns the process exit
/// code: 0 on success, 1 on a runtime error, 2 on a usage error.
#[must_use]
pub fn run(args: impl IntoIterator<Item = String>) -> i32 {
    let parsed = match parse_args(args) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("error: {e}\n{USAGE}");
            return 2;
        }
    };
    let args = match parsed {
        Parsed::Help => {
            println!("{USAGE}");
            return 0;
        }
        Parsed::Run(a) => a,
    };
    match run_args(&args) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("error: {e}");
            1
        }
    }
}
