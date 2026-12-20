//! Bound decoded images on both sides of detection. Only small summaries
//! may accumulate out of order. Serial runs use the same three operations.
use super::Args;
use crate::{CropResult, Params, RgbImage, find_crop};
use std::path::{Path, PathBuf};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
    mpsc::{self, Receiver, SyncSender, TrySendError},
};
use std::thread;
use std::time::{Duration, Instant};

struct Loaded {
    image: RgbImage,
    decode: Duration,
}
struct Output {
    image: Option<RgbImage>,
    stats: Stats,
}
struct Stats {
    result: CropResult,
    size: (usize, usize),
    decode: Duration,
    detect: Duration,
    save: Duration,
}

fn load(path: &Path) -> Result<Loaded, image::ImageError> {
    let start = Instant::now();
    let image = RgbImage::load(path)?;
    Ok(Loaded {
        image,
        decode: start.elapsed(),
    })
}

fn process(input: Loaded, all: bool) -> Output {
    let start = Instant::now();
    let img = input.image;
    let size = (img.width, img.height);
    let result = find_crop(&img, &Params::default());
    let image = match result.rect {
        Some(rect) => Some(img.crop(&rect)),
        None if all => Some(img),
        None => None,
    };
    Output {
        image,
        stats: Stats {
            result,
            size,
            decode: input.decode,
            detect: start.elapsed(),
            save: Duration::ZERO,
        },
    }
}

fn save(args: &Args, path: &Path, mut output: Output) -> Result<Stats, image::ImageError> {
    if let Some(img) = output.image {
        let start = Instant::now();
        img.save(args.out.join(path.file_name().unwrap()))?;
        output.stats.save = start.elapsed();
    }
    Ok(output.stats)
}

type Job<T> = (usize, Result<T, image::ImageError>);

// One receiver per queue. Release the lock before running any image work.
fn workers<'s, T: Send + 's>(
    scope: &'s thread::Scope<'s, '_>,
    count: usize,
    rx: Receiver<Job<T>>,
    work: impl Fn(Job<T>) + Sync + Send + 's,
) {
    let rx = Arc::new(Mutex::new(rx));
    let work = Arc::new(work);
    for _ in 0..count {
        let (rx, work) = (rx.clone(), work.clone());
        scope.spawn(move || {
            loop {
                let next = rx.lock().unwrap().recv();
                let Ok(job) = next else {
                    break;
                };
                work(job);
            }
        });
    }
}

fn send<T>(tx: &SyncSender<T>, value: T, full: &AtomicUsize) -> bool {
    match tx.try_send(value) {
        Ok(()) => true,
        Err(TrySendError::Disconnected(_)) => false,
        Err(TrySendError::Full(value)) => {
            full.fetch_add(1, Ordering::Relaxed);
            tx.send(value).is_ok()
        }
    }
}

#[derive(Default)]
struct Totals {
    cropped: usize,
    errors: usize,
    decode: Duration,
    detect: Duration,
    save: Duration,
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

impl Totals {
    fn record(&mut self, path: &Path, result: Result<Stats, image::ImageError>, time: bool) {
        let name = path.file_name().unwrap().to_string_lossy();
        let stats = match result {
            Ok(s) => s,
            Err(e) => {
                eprintln!("{}: {e}", path.display());
                self.errors += 1;
                return;
            }
        };
        self.cropped += usize::from(stats.result.rect.is_some());
        self.decode += stats.decode;
        self.detect += stats.detect;
        self.save += stats.save;
        let boxed = stats.result.rect.map(|r| r.as_tuple());
        println!(
            "{name}: {} score={:.2} box={boxed:?}",
            stats.result.reason, stats.result.score
        );
        if time {
            println!(
                "  decode {:.1} ms, detect {:.1} ms, save {:.1} ms ({}x{})",
                ms(stats.decode),
                ms(stats.detect),
                ms(stats.save),
                stats.size.0,
                stats.size.1
            );
        }
    }
}

fn parallel(args: &Args, files: &[PathBuf], totals: &mut Totals) {
    let depth = args.load_ahead.min(files.len());
    let cpus = thread::available_parallelism().map_or(1, usize::from);
    // Keep active full-size buffers bounded even on very large machines.
    let count = (cpus / 3).clamp(1, 4).min(depth + 1).min(files.len());
    let next = AtomicUsize::new(0);
    let load_full = AtomicUsize::new(0);
    let save_full = AtomicUsize::new(0);
    thread::scope(|scope| {
        let (loaded, rx) = mpsc::sync_channel(depth);
        let (ready, outputs) = mpsc::sync_channel(depth);
        let (done, completed) = mpsc::channel();
        workers(scope, count, outputs, move |(id, item): Job<Output>| {
            let result = item.and_then(|out| save(args, &files[id], out));
            let _ = done.send((id, result));
        });
        let stalls = &save_full;
        workers(scope, count, rx, move |(id, item): Job<Loaded>| {
            let value = item.map(|input| process(input, args.all));
            send(&ready, (id, value), stalls);
        });
        for _ in 0..count {
            let (loaded, next, full) = (loaded.clone(), &next, &load_full);
            scope.spawn(move || {
                loop {
                    let id = next.fetch_add(1, Ordering::Relaxed);
                    let Some(path) = files.get(id) else {
                        break;
                    };
                    if !send(&loaded, (id, load(path)), full) {
                        break;
                    }
                }
            });
        }
        drop(loaded);
        // Print in input order without holding completed image buffers.
        let mut pending = std::collections::BTreeMap::new();
        let mut index = 0;
        for (id, result) in completed {
            pending.insert(id, result);
            while let Some(stats) = pending.remove(&index) {
                totals.record(&files[index], stats, args.time);
                index += 1;
            }
        }
        assert_eq!(index, files.len());
    });
    if args.time {
        eprintln!(
            "{count} workers per stage, queue capacity {depth} each, full queue waits: load {}, save {}",
            load_full.into_inner(),
            save_full.into_inner()
        );
    }
}

pub(super) fn run(args: &Args, files: &[PathBuf]) -> Result<(), Box<dyn std::error::Error>> {
    let start = Instant::now();
    let mut totals = Totals::default();
    if args.load_ahead == 0 || files.len() < 2 {
        for path in files {
            let result = load(path).and_then(|input| save(args, path, process(input, args.all)));
            totals.record(path, result, args.time);
        }
    } else {
        parallel(args, files, &mut totals);
    }
    let elapsed = start.elapsed().as_secs_f64();
    let count = files.len();
    eprintln!(
        "{}/{count} images cropped -> {}",
        totals.cropped,
        args.out.display()
    );
    if args.time {
        let n = (count - totals.errors).max(1) as f64;
        eprintln!(
            "{elapsed:.3}s wall, {:.1} images/s, mean decode {:.2} ms, detect {:.2} ms, save {:.2} ms",
            (count - totals.errors) as f64 / elapsed.max(1e-9),
            ms(totals.decode) / n,
            ms(totals.detect) / n,
            ms(totals.save) / n
        );
    }
    if totals.errors > 0 {
        return Err(format!("{} files failed", totals.errors).into());
    }
    Ok(())
}
