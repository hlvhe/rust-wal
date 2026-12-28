use std::io::{Error, Seek, Write};

// Record: length (u32 LE), CRC-32 of length and data (u32 LE), data.
pub const HEADER_LEN: usize = 8;
pub const MAX_RECORD: u32 = 1 << 20;

#[derive(Debug, PartialEq)]
pub enum EncodeError {
    TooLarge,
}

/// Rejects oversize data: `decode` would treat it as damage and the next `open` would drop it.
pub fn encode(data: &[u8]) -> Result<Vec<u8>, EncodeError> {
    if data.len() > MAX_RECORD as usize {
        return Err(EncodeError::TooLarge);
    }

    let length_bytes = (data.len() as u32).to_le_bytes();
    let mut hasher = crc32fast::Hasher::new();
    // Covering the length stops a run of zeros from decoding as an empty record.
    hasher.update(&length_bytes);
    hasher.update(data);
    let crc_bytes = hasher.finalize().to_le_bytes();
    let mut output = Vec::with_capacity(HEADER_LEN + data.len());
    output.extend_from_slice(&length_bytes);
    output.extend_from_slice(&crc_bytes);
    output.extend_from_slice(data);
    Ok(output)
}

#[derive(Debug, PartialEq)]
pub enum DecodeResult {
    Valid { data: Vec<u8>, next_pos: usize },
    TornTail,
    Corrupt,
}

/// Decodes the record at `pos`. The caller handles a clean end (`pos == buf.len()`).
pub fn decode(buf: &[u8], pos: usize) -> DecodeResult {
    let Some(rest) = buf.get(pos..) else {
        return DecodeResult::TornTail;
    };

    let Some(header) = rest.get(..HEADER_LEN) else {
        return DecodeResult::TornTail;
    };

    let slice = &header[0..4];
    let len = u32::from_le_bytes(slice.try_into().unwrap());

    if len > MAX_RECORD {
        return DecodeResult::Corrupt;
    }

    let Some(data) = rest.get(HEADER_LEN..HEADER_LEN + len as usize) else {
        return DecodeResult::TornTail;
    };

    let stored_crc = u32::from_le_bytes(header[4..8].try_into().unwrap());
    let mut hasher = crc32fast::Hasher::new();
    hasher.update(&header[0..4]);
    hasher.update(data);

    let computed_crc = hasher.finalize();
    if stored_crc != computed_crc {
        return DecodeResult::Corrupt;
    }

    DecodeResult::Valid {
        data: data.to_vec(),
        next_pos: pos + HEADER_LEN + len as usize,
    }
}

pub struct Wal {
    file: std::fs::File,
    end: u64,
    failed: bool,
}

#[derive(Clone, Copy, Debug)]
pub enum SyncMode {
    Fsync,
    Fdatasync,
    NoSync,
}

impl Wal {
    fn write_and_sync(&mut self, bytes: &[u8], mode: SyncMode) -> std::io::Result<()> {
        self.file.seek(std::io::SeekFrom::Start(self.end))?;
        self.file.write_all(bytes)?;
        match mode {
            SyncMode::Fsync => self.file.sync_all()?,
            SyncMode::Fdatasync => self.file.sync_data()?,
            SyncMode::NoSync => {}
        }
        Ok(())
    }

    /// One `write` and one `fsync` for all records. A crash mid-write can keep a prefix of them.
    pub fn append_batch(&mut self, records: &[&[u8]]) -> Result<(), Error> {
        if records.is_empty() {
            return Ok(());
        }

        let mut encoded_records = Vec::new();
        for record in records {
            encoded_records.push(encode(record).map_err(|_| {
                std::io::Error::new(std::io::ErrorKind::InvalidInput, "record too large")
            })?);
        }

        if self.failed {
            return Err(std::io::Error::other("previous write or sync failed"));
        }
        let result = self.write_and_sync(&encoded_records.concat(), SyncMode::Fsync);
        // After a failed write or sync the file contents are unknown: refuse later appends.
        if result.is_err() {
            self.failed = true;
        } else {
            self.end += encoded_records.iter().map(|r| r.len()).sum::<usize>() as u64;
        }

        result
    }

    pub fn append(&mut self, data: &[u8]) -> std::io::Result<()> {
        self.append_with(data, SyncMode::Fsync)
    }

    pub fn append_with(&mut self, data: &[u8], mode: SyncMode) -> std::io::Result<()> {
        let encoded_records = encode(data).map_err(|_| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "record too large")
        })?;
        if self.failed {
            return Err(std::io::Error::other("previous write or sync failed"));
        }
        let result = self.write_and_sync(&encoded_records, mode);
        if result.is_err() {
            self.failed = true;
        } else {
            self.end += encoded_records.len() as u64;
        }

        result
    }

    /// Returns every record before the first invalid one and cuts the file there.
    pub fn open(path: &std::path::Path) -> std::io::Result<(Wal, Vec<Vec<u8>>)> {
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)?;

        let dir = match path.parent() {
            Some(p) if !p.as_os_str().is_empty() => p,
            _ => std::path::Path::new("."), // "a.wal" has the parent ""
        };
        // Syncing a file does not make its directory entry durable.
        std::fs::File::open(dir)?.sync_all()?;

        let buf = std::fs::read(path)?;

        let mut pos = 0usize;
        let mut records = Vec::new();

        loop {
            if pos == buf.len() {
                break;
            }

            match decode(&buf, pos) {
                DecodeResult::Valid { data, next_pos } => {
                    records.push(data);
                    pos = next_pos;
                }
                DecodeResult::TornTail | DecodeResult::Corrupt => {
                    break;
                }
            }
        }

        if pos < buf.len() {
            file.set_len(pos as u64)?;
        }
        // Records read after a process crash can be in the page cache only: sync before returning them.
        file.sync_all()?;

        Ok((
            Wal {
                file,
                end: pos as u64,
                failed: false,
            },
            records,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hello() -> Vec<u8> {
        encode(b"hello").unwrap()
    }

    #[test]
    fn encode_hello_is_13_bytes() {
        let encoded = hello();
        assert_eq!(encoded.len(), 13);
        assert_eq!(&encoded[0..4], &[5, 0, 0, 0]);
        assert_eq!(&encoded[8..], b"hello");
    }

    #[test]
    fn decode_valid_record() {
        let encoded = hello();
        match decode(&encoded, 0) {
            DecodeResult::Valid { data, next_pos } => {
                assert_eq!(data, b"hello");
                assert_eq!(next_pos, 13);
            }
            _ => panic!("expected valid record"),
        }
    }

    #[test]
    fn decode_data_cut_is_torn_tail() {
        let encoded = hello();
        assert!(matches!(decode(&encoded[..12], 0), DecodeResult::TornTail));
    }

    #[test]
    fn decode_header_cut_is_torn_tail() {
        let encoded = hello();
        assert!(matches!(decode(&encoded[..5], 0), DecodeResult::TornTail));
    }

    #[test]
    fn decode_flipped_bit_is_corrupt() {
        let mut encoded = hello();
        encoded[8] ^= 0x01;
        assert!(matches!(decode(&encoded, 0), DecodeResult::Corrupt));
    }

    #[test]
    fn decode_zero_header_is_corrupt() {
        let zeros = vec![0u8; 8];
        assert!(matches!(decode(&zeros, 0), DecodeResult::Corrupt));
    }

    #[test]
    fn decode_oversize_length_is_corrupt() {
        let mut buf = (MAX_RECORD + 1).to_le_bytes().to_vec();
        buf.extend_from_slice(&[0; 4]);
        assert!(matches!(decode(&buf, 0), DecodeResult::Corrupt));
    }

    #[test]
    fn decode_cut_at_header_end_is_torn_tail() {
        let mut encoded = hello();
        encoded.truncate(8);
        assert!(matches!(decode(&encoded, 0), DecodeResult::TornTail));
    }

    #[test]
    fn encode_oversize_is_error() {
        let record = vec![0u8; MAX_RECORD as usize + 1];
        assert_eq!(encode(&record), Err(EncodeError::TooLarge));
    }

    #[test]
    fn encode_max_record_is_ok() {
        let record = vec![0u8; MAX_RECORD as usize];
        assert_eq!(
            encode(&record).map(|v| v.len()),
            Ok(HEADER_LEN + MAX_RECORD as usize)
        );
    }

    #[test]
    fn open_empty_file_has_no_records() {
        let path = std::path::Path::new("test_empty.wal");
        let _ = std::fs::remove_file(path);
        let (wal, records) = Wal::open(path).unwrap();
        assert!(records.is_empty());
        assert_eq!(wal.end, 0);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn open_garbage_tail_is_cut() {
        let path = std::path::Path::new("wal_test_garbage_tail.wal");
        let _ = std::fs::remove_file(path);
        let mut bytes = hello();
        bytes.extend_from_slice(&[0, 1, 2, 3, 4]);
        std::fs::write(path, &bytes).unwrap();
        let (wal, records) = Wal::open(path).unwrap();
        assert_eq!(records, vec![b"hello".to_vec()]);
        assert_eq!(wal.end, 13);
        assert_eq!(std::fs::metadata(path).unwrap().len(), 13);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn open_twice_gives_same_result() {
        let path = std::path::Path::new("open_twice_gives_same_result.wal");
        let _ = std::fs::remove_file(path);
        let mut bytes = hello();
        bytes.extend_from_slice(&[0, 1, 2, 3, 4]);
        std::fs::write(path, &bytes).unwrap();

        let (wal1, records1) = Wal::open(path).unwrap();
        let end1 = wal1.end;
        drop(wal1);

        let (wal2, records2) = Wal::open(path).unwrap();
        let end2 = wal2.end;
        drop(wal2);

        assert_eq!(records1, records2);
        assert_eq!(end1, end2);
        assert_eq!(std::fs::metadata(path).unwrap().len(), 13);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn open_corrupt_tail_is_cut() {
        let path = std::path::Path::new("open_corrupt_tail_is_cut.wal");
        let _ = std::fs::remove_file(path);
        let mut bytes = hello();

        bytes.extend_from_slice(&[0u8; 8]);
        std::fs::write(path, &bytes).unwrap();
        let (wal, records) = Wal::open(path).unwrap();
        assert_eq!(records, vec![b"hello".to_vec()]);
        assert_eq!(wal.end, 13);
        assert_eq!(std::fs::metadata(path).unwrap().len(), 13);
        let _ = std::fs::remove_file(path);
    }

    // `/dev/null` reads as an empty log and refuses `fsync`: `open` fails only if it syncs.
    #[test]
    fn open_syncs_a_log_without_a_cut() {
        let error = Wal::open(std::path::Path::new("/dev/null")).err().unwrap();
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
    }

    #[test]
    fn append_then_open_returns_records_in_order() {
        let path = std::path::Path::new("append_then_open_returns_records_in_order.wal");
        let _ = std::fs::remove_file(path);

        let (mut wal, _) = Wal::open(path).unwrap();
        Wal::append_with(&mut wal, b"one", SyncMode::Fsync).unwrap();
        Wal::append_with(&mut wal, b"two", SyncMode::Fsync).unwrap();
        Wal::append_with(&mut wal, b"three", SyncMode::Fsync).unwrap();
        drop(wal);

        let (wal2, records) = Wal::open(path).unwrap();
        assert_eq!(
            records,
            vec![b"one".to_vec(), b"two".to_vec(), b"three".to_vec()]
        );
        assert_eq!(wal2.end, 35);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn all_sync_modes_write_the_same_log() {
        for mode in [SyncMode::Fsync, SyncMode::Fdatasync, SyncMode::NoSync] {
            let name = format!("all_sync_modes_{mode:?}.wal");
            let path = std::path::Path::new(&name);
            let _ = std::fs::remove_file(path);

            let (mut wal, _) = Wal::open(path).unwrap();
            Wal::append_with(&mut wal, b"one", mode).unwrap();
            Wal::append_with(&mut wal, b"two", mode).unwrap();
            Wal::append_with(&mut wal, b"three", mode).unwrap();
            drop(wal);

            let (wal2, records) = Wal::open(path).unwrap();
            assert_eq!(
                records,
                vec![b"one".to_vec(), b"two".to_vec(), b"three".to_vec()],
                "mode = {mode:?}"
            );
            assert_eq!(wal2.end, 35, "mode = {mode:?}");
        }
    }

    #[test]
    fn cut_every_offset_test() {
        let path = std::path::Path::new("cut_every_offset_test.wal");
        let _ = std::fs::remove_file(path);
        let (mut wal, _) = Wal::open(path).unwrap();

        let payloads: [&[u8]; 3] = [b"one", b"two", b"three"];
        for p in payloads {
            Wal::append_with(&mut wal, p, SyncMode::Fsync).unwrap();
        }

        let bytes = std::fs::read(path).unwrap();

        let mut boundaries = vec![0usize];
        for p in payloads {
            boundaries.push(boundaries.last().unwrap() + 8 + p.len());
        }

        for n in 0..=bytes.len() {
            let name = format!("cut_every_offset_test_{n}.wal");
            let cut_path = std::path::Path::new(&name);
            let _ = std::fs::remove_file(cut_path);
            std::fs::write(cut_path, &bytes[..n]).unwrap();
            let (wal, records) = Wal::open(cut_path).unwrap();

            let expected_count = boundaries.iter().skip(1).filter(|&&b| b <= n).count();
            let expected_end = boundaries
                .iter()
                .skip(1)
                .copied()
                .filter(|&b| b <= n)
                .max()
                .unwrap_or(0);

            assert_eq!(records.len(), expected_count, "n = {}", n);
            assert_eq!(wal.end, expected_end as u64, "n = {}", n);
            assert_eq!(
                std::fs::metadata(cut_path).unwrap().len(),
                expected_end as u64,
                "n = {}",
                n
            );

            let (mut wal2, records2) = Wal::open(cut_path).unwrap();
            assert_eq!(records, records2, "n = {}", n);
            Wal::append_with(&mut wal2, b"x", SyncMode::Fsync).unwrap();
            let (_, records3) = Wal::open(cut_path).unwrap();
            let mut expected_records = records.clone();
            expected_records.push(b"x".to_vec());
            assert_eq!(records3, expected_records, "n = {}", n);
            let _ = std::fs::remove_file(cut_path);
        }
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn wal_append_batch_drop_test() {
        let path = std::path::Path::new("append_batch_drop.wal");
        let _ = std::fs::remove_file(path);
        let (mut wal, _) = Wal::open(path).unwrap();
        let result = wal.append_batch(&[b"one", b"two", b"three"]);
        assert!(result.is_ok());
        assert_eq!(wal.end, 35);
        drop(wal);

        let (wal2, records) = Wal::open(path).unwrap();
        assert_eq!(
            records,
            vec![b"one".to_vec(), b"two".to_vec(), b"three".to_vec()]
        );
        assert_eq!(wal2.end, 35);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn wal_append_batch_oversize_test() {
        let path = std::path::Path::new("append_batch_oversize.wal");
        let _ = std::fs::remove_file(path);
        let (mut wal, _) = Wal::open(path).unwrap();
        let record = vec![0u8; MAX_RECORD as usize + 1];
        let result = wal.append_batch(&[b"ok", &record]);
        assert!(result.is_err());
        assert_eq!(wal.end, 0);
        drop(wal);

        let (wal2, records) = Wal::open(path).unwrap();
        assert!(records.is_empty());
        assert_eq!(wal2.end, 0);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn wal_append_batch_empty_test() {
        let path = std::path::Path::new("append_batch_empty.wal");
        let _ = std::fs::remove_file(path);
        let (mut wal, _) = Wal::open(path).unwrap();
        let result = wal.append_batch(&[]);
        assert!(result.is_ok());
        assert_eq!(wal.end, 0);
        drop(wal);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn failed_write_refuses_next_append() {
        let path = std::path::Path::new("failed_write_refuses_next_append.wal");
        let _ = std::fs::remove_file(path);
        let (mut wal, _) = Wal::open(path).unwrap();

        wal.file = std::fs::File::open(path).unwrap();

        let result1 = wal.append(b"test");
        assert!(
            result1.is_err(),
            "Expected append to fail due to read-only file handle"
        );
        wal.file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(path)
            .unwrap();

        let result2 = wal.append(b"test");
        assert!(
            result2.is_err(),
            "Expected append to fail after previous write failure"
        );
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn failed_sync_refuses_next_append() {
        let path = std::path::Path::new("failed_sync_refuses_next_append.wal");
        let _ = std::fs::remove_file(path);
        let (mut wal, _) = Wal::open(path).unwrap();

        wal.append(b"test").unwrap();

        wal.file = std::fs::OpenOptions::new()
            .write(true)
            .open("/dev/null")
            .unwrap();

        let error = wal.append(b"test2").unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);

        wal.file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(path)
            .unwrap();

        let result2 = wal.append(b"test3");
        assert!(
            result2.is_err(),
            "Expected append to fail after previous sync failure"
        );

        let _ = std::fs::remove_file(path);
    }
}
