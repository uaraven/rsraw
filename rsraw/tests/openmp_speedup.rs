//! Manual benchmark: does `OMP_NUM_THREADS` change how fast `process()` runs,
//! without changing its output?
//!
//! OpenMP reads `OMP_NUM_THREADS` once, when its runtime starts. So the test
//! runs itself twice as child processes, once with 1 thread and once with
//! several, and compares the results.
//!
//! ```sh
//! cargo test -p rsraw --features openmp --release --test openmp_speedup -- --ignored --nocapture
//! ```
//!
//! Without `--features openmp` the output check still runs. The speedup check
//! is skipped, because the code is single-threaded.
//!
//! Environment variables:
//! - `RSRAW_BENCH_FILE`: raw file to process (default: `tests/assets/test-a7rm4.ARW`)
//! - `RSRAW_BENCH_THREADS`: thread count for the parallel run (default: available cores)

use std::{
    collections::hash_map::DefaultHasher,
    hash::{Hash, Hasher},
    path::PathBuf,
    process::Command,
    time::{Duration, Instant},
};

use rsraw::{RawImage, BIT_DEPTH_16};

const CHILD_ENV: &str = "RSRAW_OMP_BENCH_CHILD";
const RESULT_PREFIX: &str = "BENCH_RESULT";
const TEST_NAME: &str = "openmp_speedup";
const MIN_SPEEDUP: f64 = 1.2;

fn bench_file() -> PathBuf {
    std::env::var_os("RSRAW_BENCH_FILE")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/assets/test-a7rm4.ARW")
        })
}

/// Decodes and processes the file, returning the time spent in `process()`
/// (the demosaic step OpenMP parallelises) and a hash of the pixels.
fn run_workload() -> (Duration, u64) {
    let buf = std::fs::read(bench_file()).expect("cannot read benchmark file");
    let mut raw = RawImage::open(&buf).expect("open");
    raw.unpack().expect("unpack");

    let start = Instant::now();
    let image = raw.process::<BIT_DEPTH_16>().expect("process");
    let elapsed = start.elapsed();

    let mut hasher = DefaultHasher::new();
    image[..].hash(&mut hasher);
    (elapsed, hasher.finish())
}

/// Re-runs this test in a child process with the given thread count.
fn run_child(threads: usize) -> (Duration, u64) {
    let output = Command::new(std::env::current_exe().unwrap())
        .args([TEST_NAME, "--exact", "--ignored", "--nocapture"])
        .env(CHILD_ENV, "1")
        .env("OMP_NUM_THREADS", threads.to_string())
        .output()
        .expect("failed to spawn child test process");
    assert!(
        output.status.success(),
        "child with {threads} thread(s) failed:\n{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );

    let stdout = String::from_utf8_lossy(&output.stdout);
    let line = stdout
        .lines()
        .find_map(|l| l.strip_prefix(RESULT_PREFIX))
        .unwrap_or_else(|| panic!("child printed no result line:\n{stdout}"));
    let mut fields = line.split_whitespace();
    let micros: u64 = fields.next().unwrap().parse().unwrap();
    let hash: u64 = fields.next().unwrap().parse().unwrap();
    (Duration::from_micros(micros), hash)
}

#[test]
#[ignore = "benchmark: slow, run manually (see module docs)"]
fn openmp_speedup() {
    // Child mode: do the work, print the result, and stop.
    if std::env::var_os(CHILD_ENV).is_some() {
        let (elapsed, hash) = run_workload();
        println!("{RESULT_PREFIX} {} {hash}", elapsed.as_micros());
        return;
    }

    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    let threads: usize = std::env::var("RSRAW_BENCH_THREADS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(cores);

    // One warm-up run so the page cache and the allocator don't skew the
    // single-thread baseline.
    run_child(1);

    let (t_single, hash_single) = run_child(1);
    let (t_multi, hash_multi) = run_child(threads);
    let speedup = t_single.as_secs_f64() / t_multi.as_secs_f64();

    println!("file:       {}", bench_file().display());
    println!("1 thread:   {t_single:?}");
    println!("{threads} threads:  {t_multi:?}");
    println!("speedup:    {speedup:.2}x");

    assert_eq!(
        hash_single, hash_multi,
        "output differs between 1 and {threads} threads"
    );

    if cfg!(feature = "openmp") && threads >= 2 {
        assert!(
            speedup >= MIN_SPEEDUP,
            "expected at least {MIN_SPEEDUP}x speedup with {threads} threads, got {speedup:.2}x"
        );
    } else {
        println!("speedup check skipped (needs --features openmp and 2+ threads)");
    }
}
