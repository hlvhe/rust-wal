# rust-wal

An append-only write-ahead log in Rust that recovers every complete record after a cut at any byte offset.

## Results

100-byte records, Samsung 970 EVO Plus 1TB (NVMe), btrfs, median of 3 runs per row, 2026-11-19.

| Records per `fsync` | p50 per call | Appends per second |
| --- | --- | --- |
| 1 | 3.688 ms | 268 |
| 10 | 3.841 ms | 2,507 |
| 100 | 4.210 ms | 23,260 |

`results/` holds the raw output of every run in the table. `scripts/fit_batch_cost.py` uses the same runs to fit a fixed cost plus a cost per record.

## Run it

```bash
cargo test
cargo run --release --bin wal_bench -- bench.wal
cargo run --release --bin wal_bench -- bench.wal 10000 100 fsync 10
cargo run --release --bin wal_bench -- bench.wal 100000 100 fsync 100
python3 -I scripts/fit_batch_cost.py
```

## Format

Each record is an 8-byte header (length, then CRC-32 of length and data, both little endian) followed by the data. Maximum record: 1 MiB. `open` keeps every record before the first invalid one, cuts off the rest and calls `fsync` before it returns the records.

## Limits

- Measured on a single drive and filesystem (btrfs), with 100-byte records.
- The crash test covers truncation only. No test cuts the power or uses a failing drive.
- A damaged record in the middle of the log drops every record after it, without a warning.
- After a failed `fsync`, reopening the log can return records that never reached the drive.
