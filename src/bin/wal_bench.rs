//! Measures `Wal` append latency and throughput.
//!
//! Usage: `wal_bench <path> [n=10000] [size=100] [mode=fsync|fdatasync|none] [batch=1]`
//!
//! `size` is the data size without the 8-byte header. Use a path on a real disk: tmpfs has no flush to wait for.

use rust_wal::wal::{SyncMode, Wal};
use std::{path::Path, time::Duration};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let path = args.get(1).map(|s| s.as_str()).unwrap_or("bench.wal");
    let n: usize = args.get(2).map(|s| s.parse().unwrap()).unwrap_or(10_000);
    let size: usize = args.get(3).map(|s| s.parse().unwrap()).unwrap_or(100);
    let mode: SyncMode = match args.get(4).map(|s| s.as_str()).unwrap_or("fsync") {
        "fsync" => SyncMode::Fsync,
        "fdatasync" => SyncMode::Fdatasync,
        "none" => SyncMode::NoSync,
        other => {
            eprintln!("unknown mode {other}");
            std::process::exit(2);
        }
    };
    let batch: usize = args.get(5).map(|s| s.parse().unwrap()).unwrap_or(1);

    if batch == 0 {
        eprintln!("batch must be > 0");
        std::process::exit(2);
    }

    if batch > 1 && !matches!(mode, SyncMode::Fsync) {
        eprintln!("batch > 1 only valid with fsync mode");
        std::process::exit(2);
    }

    fn do_call(wal: &mut Wal, payload: &[u8], refs: &[&[u8]], batch: usize, mode: SyncMode) {
        if batch == 1 {
            wal.append_with(payload, mode)
                .expect("Failed to append during warm-up");
        } else {
            wal.append_batch(refs)
                .expect("Failed to append batch during warm-up");
        }
    }

    let _ = std::fs::remove_file(path);
    let payload = vec![0u8; size];
    let (mut wal, _) = Wal::open(Path::new(path)).expect("Failed to open WAL");
    let refs: Vec<&[u8]> = vec![&payload[..]; batch];

    for _ in 0..(100 / batch).max(1) {
        do_call(&mut wal, &payload, &refs, batch, mode);
    }

    let mut omitted = Vec::with_capacity(n);

    let mut durations = Vec::with_capacity(n);
    // One timer per call for latency, one wall clock for throughput.
    // Samples above `interval` are filled in to correct for coordinated omission.
    let start = std::time::Instant::now();
    let interval = Duration::from_millis(4);
    let calls = n / batch;

    for _ in 0..calls {
        let t = std::time::Instant::now();
        do_call(&mut wal, &payload, &refs, batch, mode);

        let time_taken = t.elapsed();
        durations.push(time_taken);
        if time_taken > interval {
            let mut extra = time_taken - interval;
            while extra > interval {
                omitted.push(extra);
                extra -= interval;
            }
        }
    }
    let total_wall_time = start.elapsed();

    durations.sort();
    let mut corrected = durations.clone();
    corrected.extend(&omitted);
    corrected.sort();
    let corrected_p99 = pct(&corrected, 99.0);

    let p50 = pct(&durations, 50.0);
    let p95 = pct(&durations, 95.0);
    let p99 = pct(&durations, 99.0);

    println!("mode: {:?}", mode);
    println!("path: {}, n: {}, size: {}, batch: {}", path, n, size, batch);
    println!("p50 per call: {:.3} ms", p50.as_secs_f64() * 1000.0);
    println!(
        "p50 per record: {:.3} ms",
        p50.as_secs_f64() * 1000.0 / batch as f64
    );
    println!("p95 per call: {:.3} ms", p95.as_secs_f64() * 1000.0);
    println!(
        "p95 per record: {:.3} ms",
        p95.as_secs_f64() * 1000.0 / batch as f64
    );
    println!("p99 per call: {:.3} ms", p99.as_secs_f64() * 1000.0);
    println!(
        "p99 per record: {:.3} ms",
        p99.as_secs_f64() * 1000.0 / batch as f64
    );
    println!(
        "corrected p99: {:.3} ms ({} omitted samples)",
        corrected_p99.as_secs_f64() * 1000.0,
        omitted.len()
    );

    println!(
        "throughput (calls * batch / wall time): {:.3}",
        (calls * batch) as f64 / total_wall_time.as_secs_f64()
    );

    println!("total calls: {}", calls);
    println!("total records: {}", calls * batch);
    println!("total omitted samples: {}", omitted.len());
    println!("total durations recorded: {}", durations.len());
    println!("total corrected durations recorded: {}", corrected.len());
    let _ = std::fs::remove_file(path);
}

fn pct(sorted_dur: &[Duration], p: f64) -> std::time::Duration {
    let idx = ((sorted_dur.len() as f64 * p / 100.0).min(sorted_dur.len() as f64 - 1.0)) as usize;
    sorted_dur[idx]
}
