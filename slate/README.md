# Slate (`risq-store`)

An embedded, ordered key-value store. Nothing in the storage engine
depends on the pricing executable.

```rust
let mut store = risq_store::Store::open(std::path::Path::new("existing-scratch"))?;
let before = store.snapshot();
let mut tx = store.begin();
tx.put(b"market/underlying", b"103.00")?;
tx.put(b"model/volatility", b"0.24")?;
store.commit(tx)?;
assert!(store.get(before, b"model/volatility")?.is_none());
assert_eq!(store.get(store.snapshot(), b"model/volatility")?.as_deref(), Some(b"0.24".as_slice()));
```

The caller supplies an existing directory dedicated to this store. A file
lock serializes opens. Snapshots are local to one open handle; a transaction
sees its own writes and otherwise reads from its start sequence. A commit
fails if a written key changed after that sequence, even if its new value
is a tombstone. Write skew across disjoint keys is possible. Range scans
use committed snapshots over a half-open byte-key interval.

## Recovery protocol

1. Append a complete WAL frame, sync the file, then publish its sequence in
   memory. A read cannot observe a proper subset of that batch. Recovery
   discards only an incomplete tail; a bad length guard or CRC fails closed.
2. To flush, write and sync a staged sorted run, rename it into the
   directory, then sync the directory. Only then can the WAL be truncated.
   Recovery skips any complete WAL batches already covered by the runs.
3. Compaction writes and publishes a full base before removing its input
   runs. Recovery opens the newest base and ignores older generations,
   even if those files are still present. It verifies block framing and
   the footer before using a run. A write-side I/O failure with uncertain
   outcome requires reopening the store.

The tests model abrupt process exit, truncated writes and interrupted
maintenance. They do not test power loss against a storage controller.
The reader rebuilds its sparse index and Bloom filters on open. Scans
and compaction use ordered maps in memory; maintenance is explicit and
synchronous. Retaining every version is simple and preserves snapshots,
but means compaction does not reclaim obsolete values.

## External trace

With [LevelDB 1.23](https://github.com/google/leveldb/tree/99b3c03b3284f5886f9ef9a4ef703d57373e61be)
installed, compile the independent C++ driver and compare its fingerprint
with `make -s storage-study SCRATCH="$(mktemp -d)"`:

```sh
c++ -std=c++20 -O3 slate/examples/leveldb.cpp -lleveldb -o /tmp/leveldb-trace
/tmp/leveldb-trace "$(mktemp -d)"
```

The driver uses uncompressed LevelDB with an eight-bit-per-key Bloom filter
and synchronous writes; it reads after manual compaction. Slate preserves
all historical versions and has no block cache. The report compares end-to-end
reads, not the isolated cost of a single data structure.
