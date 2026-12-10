//! A single-writer LSM with durable batches and snapshot isolation.

mod format;
mod table;

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Error, ErrorKind, Seek};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use format::{Entry, Frame, MAX_KEY, MAX_VALUE, decode, encode, invalid, read_frame, write_frame};
use table::Table;

static NEXT_ID: AtomicU64 = AtomicU64::new(1);
type Rows = Vec<(Vec<u8>, Vec<u8>)>;
type Memtable = BTreeMap<Vec<u8>, Vec<Entry>>;

#[derive(Clone, Copy)]
pub struct Snapshot {
    store: u64,
    seq: u64,
}

pub struct Transaction {
    snapshot: Snapshot,
    writes: BTreeMap<Vec<u8>, Option<Vec<u8>>>,
}

impl Transaction {
    pub fn put(&mut self, key: &[u8], value: &[u8]) -> io::Result<()> {
        self.write(key, Some(value))
    }

    pub fn delete(&mut self, key: &[u8]) -> io::Result<()> {
        self.write(key, None)
    }

    fn write(&mut self, key: &[u8], value: Option<&[u8]>) -> io::Result<()> {
        if key.is_empty() || key.len() > MAX_KEY || value.is_some_and(|v| v.len() > MAX_VALUE) {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "invalid key or value length",
            ));
        }
        self.writes.insert(key.to_vec(), value.map(<[u8]>::to_vec));
        Ok(())
    }
}

pub struct Store {
    id: u64,
    seq: u64,
    directory: PathBuf,
    _lock: File,
    wal: File,
    mem: Memtable,
    tables: Vec<Table>,
    poisoned: bool,
}

impl Store {
    /// Open an existing directory on a filesystem that supports file locks and directory fsync.
    pub fn open(directory: &Path) -> io::Result<Self> {
        let _lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(directory.join("LOCK"))?;
        _lock.try_lock().map_err(Error::from)?;
        let mut bases = Vec::new();
        let mut runs = Vec::new();
        for entry in fs::read_dir(directory)? {
            let entry = entry?;
            let name = entry.file_name();
            let Some((prefix, generation)) = name
                .to_str()
                .and_then(|s| s.strip_suffix(".sst"))
                .and_then(|s| s.split_once('-'))
            else {
                continue;
            };
            let dest = match prefix {
                "base" => &mut bases,
                "run" => &mut runs,
                _ => continue,
            };
            let seq = generation
                .parse::<u64>()
                .map_err(|_| invalid("invalid SSTable generation"))?;
            dest.push((seq, entry.path()));
        }
        let base = bases.into_iter().max();
        let covered = base.as_ref().map_or(0, |(seq, _)| *seq);
        runs.retain(|(seq, _)| *seq > covered);
        runs.sort_unstable();
        let mut tables = Vec::new();
        let mut seq = 0;
        for (generation, path) in base.into_iter().chain(runs) {
            let table = Table::open(path)?;
            if table.max_seq != generation || table.min_seq != seq + 1 {
                return Err(invalid("inconsistent SSTable sequence range"));
            }
            seq = table.max_seq;
            tables.push(table);
        }
        let mut wal = OpenOptions::new()
            .read(true)
            .append(true)
            .create(true)
            .open(directory.join("active.wal"))?;
        File::open(directory)?.sync_all()?;
        let mut mem: Memtable = BTreeMap::new();
        let mut previous = 0;
        loop {
            let offset = wal.stream_position()?;
            match read_frame(&mut wal)? {
                Frame::End => break,
                Frame::Torn => {
                    wal.set_len(offset)?;
                    wal.sync_all()?;
                    break;
                }
                Frame::Data(payload) => {
                    let entries = decode(&payload)?;
                    let version = entries[0].seq;
                    if version <= previous
                        || entries.iter().any(|e| e.seq != version)
                        || entries.windows(2).any(|w| w[0].key >= w[1].key)
                    {
                        return Err(invalid("inconsistent WAL batch"));
                    }
                    previous = version;
                    if version <= seq {
                        continue;
                    }
                    if version != seq + 1 {
                        return Err(invalid("gap in WAL sequence numbers"));
                    }
                    seq = version;
                    for entry in entries {
                        mem.entry(entry.key.clone()).or_default().push(entry);
                    }
                }
            }
        }
        Ok(Self {
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            seq,
            directory: directory.to_path_buf(),
            _lock,
            wal,
            mem,
            tables,
            poisoned: false,
        })
    }

    pub fn snapshot(&self) -> Snapshot {
        Snapshot {
            store: self.id,
            seq: self.seq,
        }
    }

    pub fn begin(&self) -> Transaction {
        Transaction {
            snapshot: self.snapshot(),
            writes: BTreeMap::new(),
        }
    }

    /// Read the newest committed value visible at a snapshot.
    pub fn get(&self, snapshot: Snapshot, key: &[u8]) -> io::Result<Option<Vec<u8>>> {
        self.check(snapshot)?;
        Ok(self
            .visible(snapshot.seq, key)?
            .and_then(|entry| entry.value))
    }

    pub fn read(&self, transaction: &Transaction, key: &[u8]) -> io::Result<Option<Vec<u8>>> {
        self.check(transaction.snapshot)?;
        match transaction.writes.get(key) {
            Some(pending) => Ok(pending.clone()),
            None => self.get(transaction.snapshot, key),
        }
    }

    /// Scan live keys in lexicographic order over [start, end).
    pub fn scan(&self, snapshot: Snapshot, start: &[u8], end: &[u8]) -> io::Result<Rows> {
        self.check(snapshot)?;
        let mut selected: BTreeMap<Vec<u8>, Entry> = BTreeMap::new();
        if start >= end {
            return Ok(Vec::new());
        }
        let mut record = |entry: Entry| {
            if entry.seq <= snapshot.seq
                && selected
                    .get(&entry.key)
                    .is_none_or(|old| old.seq < entry.seq)
            {
                selected.insert(entry.key.clone(), entry);
            }
        };
        for table in &self.tables {
            table.visit(start, Some(end), &mut record)?;
        }
        for (_, versions) in self.mem.range(start.to_vec()..end.to_vec()) {
            if let Some(entry) = versions.iter().rfind(|e| e.seq <= snapshot.seq) {
                record(entry.clone());
            }
        }
        Ok(selected
            .into_iter()
            .filter_map(|(k, e)| e.value.map(|v| (k, v)))
            .collect())
    }

    /// Detect a write/write conflict, then fsync one frame before publishing the batch.
    pub fn commit(&mut self, transaction: Transaction) -> io::Result<()> {
        self.check(transaction.snapshot)?;
        if transaction.writes.is_empty() {
            return Ok(());
        }
        for key in transaction.writes.keys() {
            if self
                .visible(self.seq, key)?
                .is_some_and(|e| e.seq > transaction.snapshot.seq)
            {
                return Err(Error::new(ErrorKind::WouldBlock, "snapshot write conflict"));
            }
        }
        let seq = self
            .seq
            .checked_add(1)
            .ok_or_else(|| Error::other("sequence space exhausted"))?;
        let entries: Vec<_> = transaction
            .writes
            .into_iter()
            .map(|(key, value)| Entry { seq, key, value })
            .collect();
        let payload = encode(&entries)?;
        let result = write_frame(&mut self.wal, &payload).and_then(|_| self.wal.sync_all());
        self.poisoned = result.is_err();
        result?;
        self.seq = seq;
        for entry in entries {
            self.mem.entry(entry.key.clone()).or_default().push(entry);
        }
        Ok(())
    }

    pub fn flush(&mut self) -> io::Result<()> {
        self.check(self.snapshot())?;
        if self.mem.is_empty() {
            return Ok(());
        }
        let entries = self.mem.values().flat_map(|v| v.iter().rev().cloned());
        let result = self.publish("run", entries).and_then(|table| {
            // A crash on either side of truncation is safe once the table's name is durable.
            self.wal.set_len(0)?;
            self.wal.sync_all()?;
            self.tables.push(table);
            self.mem.clear();
            Ok(())
        });
        self.poisoned = result.is_err();
        result
    }

    pub fn compact(&mut self) -> io::Result<()> {
        self.flush()?;
        if self.tables.len() < 2 {
            return Ok(());
        }
        let mut merged: Memtable = BTreeMap::new();
        for table in &self.tables {
            table.visit(b"", None, |e| {
                merged.entry(e.key.clone()).or_default().push(e)
            })?;
        }
        for versions in merged.values_mut() {
            versions.sort_unstable_by_key(|e| std::cmp::Reverse(e.seq));
        }
        let result = self
            .publish("base", merged.into_values().flatten())
            .and_then(|table| {
                // Recovery uses the newest base first, even if old runs survived an interruption.
                for old in &self.tables {
                    fs::remove_file(&old.path)?;
                }
                File::open(&self.directory)?.sync_all()?;
                self.tables = vec![table];
                Ok(())
            });
        self.poisoned = result.is_err();
        result
    }

    fn publish(&self, kind: &str, entries: impl Iterator<Item = Entry>) -> io::Result<Table> {
        let path = self.directory.join(format!("{kind}-{:020}.sst", self.seq));
        let temp = path.with_extension("partial");
        if path.exists() {
            return Err(Error::new(
                ErrorKind::AlreadyExists,
                "SSTable already published",
            ));
        }
        Table::write(&temp, entries)?;
        fs::rename(temp, &path)?;
        File::open(&self.directory)?.sync_all()?;
        Table::open(path)
    }

    fn visible(&self, seq: u64, key: &[u8]) -> io::Result<Option<Entry>> {
        if let Some(entry) = self
            .mem
            .get(key)
            .and_then(|values| values.iter().rfind(|e| e.seq <= seq))
        {
            return Ok(Some(entry.clone()));
        }
        for table in self.tables.iter().rev() {
            if let Some(entry) = table.get(seq, key)? {
                return Ok(Some(entry));
            }
        }
        Ok(None)
    }

    fn check(&self, snapshot: Snapshot) -> io::Result<()> {
        if snapshot.store != self.id {
            Err(Error::new(
                ErrorKind::InvalidInput,
                "snapshot belongs to a different store",
            ))
        } else if self.poisoned {
            Err(Error::other("write outcome uncertain; reopen store"))
        } else {
            Ok(())
        }
    }
}
