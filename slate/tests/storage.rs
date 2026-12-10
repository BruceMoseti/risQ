use std::collections::BTreeMap;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use risq_store::Store;

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        static ID: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "slate-test-{}-{}",
            std::process::id(),
            ID.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn put(store: &mut Store, key: &[u8], value: &[u8]) {
    let mut tx = store.begin();
    tx.put(key, value).unwrap();
    store.commit(tx).unwrap();
}

#[test]
fn crash_worker() {
    if let Some(path) = std::env::var_os("RISQ_TEST_CRASH_PATH") {
        let mut store = Store::open(Path::new(&path)).unwrap();
        let mut tx = store.begin();
        tx.put(b"market/quote", b"103").unwrap();
        tx.put(b"model/vol", b".24").unwrap();
        store.commit(tx).unwrap();
        std::process::exit(75);
    }
}

#[test]
fn acknowledged_batch_survives_abrupt_process_exit() {
    let f = Fixture::new();
    let status = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "crash_worker"])
        .env("RISQ_TEST_CRASH_PATH", &f.0)
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(75));
    let recovered = Store::open(&f.0).unwrap();
    assert_eq!(
        recovered.scan(recovered.snapshot(), b"a", b"z").unwrap(),
        vec![
            (b"market/quote".to_vec(), b"103".to_vec()),
            (b"model/vol".to_vec(), b".24".to_vec())
        ]
    );
}

#[test]
fn each_torn_final_frame_boundary_preserves_the_previous_batch() {
    let f = Fixture::new();
    let path = f.0.join("active.wal");
    let mut store = Store::open(&f.0).unwrap();
    put(&mut store, b"a", b"stable");
    let before = fs::metadata(&path).unwrap().len() as usize;
    let mut tx = store.begin();
    tx.put(b"a", b"would replace").unwrap();
    tx.put(b"b", b"would insert").unwrap();
    store.commit(tx).unwrap();
    drop(store);
    let full = fs::read(&path).unwrap();

    for cut in before..full.len() {
        fs::write(&path, &full[..cut]).unwrap();
        let mut recovered = Store::open(&f.0).unwrap();
        assert_eq!(
            recovered
                .get(recovered.snapshot(), b"a")
                .unwrap()
                .as_deref(),
            Some(b"stable".as_slice())
        );
        assert_eq!(recovered.get(recovered.snapshot(), b"b").unwrap(), None);
        assert_eq!(fs::metadata(&path).unwrap().len(), before as u64);
        put(&mut recovered, b"c", b"new durable commit");
        drop(recovered);
        let reopened = Store::open(&f.0).unwrap();
        assert_eq!(
            reopened.get(reopened.snapshot(), b"c").unwrap().as_deref(),
            Some(b"new durable commit".as_slice())
        );
    }
    eprintln!(
        "verified {} final-frame truncation boundaries",
        full.len() - before
    );
}

#[test]
fn corrupted_lengths_and_payloads_are_not_repaired_as_torn_writes() {
    let f = Fixture::new();
    let path = f.0.join("active.wal");
    let mut store = Store::open(&f.0).unwrap();
    put(&mut store, b"a", b"value");
    drop(store);
    let original = fs::read(&path).unwrap();
    for i in [0, original.len() - 1] {
        let mut corrupted = original.clone();
        corrupted[i] ^= 0x80;
        fs::write(&path, &corrupted).unwrap();
        let error = Store::open(&f.0).err().expect("corruption was accepted");
        assert_eq!(error.kind(), ErrorKind::InvalidData);
        assert_eq!(fs::read(&path).unwrap(), corrupted);
    }
}

#[test]
fn sstable_truncated_at_a_complete_block_is_not_accepted() {
    let f = Fixture::new();
    let mut store = Store::open(&f.0).unwrap();
    for key in (b'a'..=b'z').rev() {
        put(&mut store, &[key], b"value");
    }
    store.flush().unwrap();
    drop(store);
    let path = f.0.join("run-00000000000000000026.sst");
    let bytes = fs::read(&path).unwrap();
    let first_block = u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize;
    fs::write(&path, &bytes[..8 + 12 + first_block]).unwrap();
    let error = Store::open(&f.0)
        .err()
        .expect("truncated table was accepted");
    assert_eq!(error.kind(), ErrorKind::InvalidData);
}

#[test]
fn snapshots_cover_older_blocks_and_tombstones_through_compaction() {
    let f = Fixture::new();
    let mut store = Store::open(&f.0).unwrap();
    put(&mut store, b"a", b"original");
    let old = store.snapshot();
    let mut conflicting = store.begin();
    conflicting.put(b"a", b"must not win").unwrap();
    for i in 0..40 {
        put(&mut store, b"a", &[i]);
    }
    store.flush().unwrap();
    let mut remove = store.begin();
    remove.delete(b"a").unwrap();
    remove.put(b"b", b"new").unwrap();
    assert_eq!(store.read(&remove, b"a").unwrap(), None);
    store.commit(remove).unwrap();
    assert_eq!(
        store.commit(conflicting).unwrap_err().kind(),
        ErrorKind::WouldBlock
    );
    store.compact().unwrap();
    assert_eq!(
        store.get(old, b"a").unwrap().as_deref(),
        Some(b"original".as_slice())
    );
    assert!(store.get(store.snapshot(), b"a").unwrap().is_none());
    assert_eq!(
        store.scan(old, b"a", b"b").unwrap(),
        vec![(b"a".to_vec(), b"original".to_vec())]
    );
    drop(store);
    let reopened = Store::open(&f.0).unwrap();
    assert!(reopened.get(reopened.snapshot(), b"a").unwrap().is_none());
    assert_eq!(
        reopened.get(old, b"a").unwrap_err().kind(),
        ErrorKind::InvalidInput
    );
}

#[test]
fn interrupted_maintenance_keeps_one_visible_history() {
    let f = Fixture::new();
    let mut store = Store::open(&f.0).unwrap();
    assert!(Store::open(&f.0).is_err());
    put(&mut store, b"a", b"1");
    let wal = fs::read(f.0.join("active.wal")).unwrap();
    store.flush().unwrap();
    drop(store);
    // Restore a pre-truncation WAL, as if the process exited after publishing the run.
    fs::write(f.0.join("active.wal"), wal).unwrap();
    let mut store = Store::open(&f.0).unwrap();
    put(&mut store, b"a", b"2");
    store.flush().unwrap();
    let mut old_runs = Vec::new();
    for entry in fs::read_dir(&f.0).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|ext| ext == "sst") {
            old_runs.push((path.clone(), fs::read(path).unwrap()));
        }
    }
    store.compact().unwrap();
    drop(store);
    // Restore old runs, as if compaction stopped just after making the base durable.
    for (path, bytes) in old_runs {
        fs::write(path, bytes).unwrap();
    }
    let mut store = Store::open(&f.0).unwrap();
    assert_eq!(
        store.get(store.snapshot(), b"a").unwrap().as_deref(),
        Some(b"2".as_slice())
    );
    put(&mut store, b"a", b"3");
    store.flush().unwrap();
    drop(store);
    let store = Store::open(&f.0).unwrap();
    assert_eq!(
        store.get(store.snapshot(), b"a").unwrap().as_deref(),
        Some(b"3".as_slice())
    );
}

#[test]
fn mixed_trace_matches_independent_ordered_map_after_reopen() {
    let f = Fixture::new();
    let mut store = Store::open(&f.0).unwrap();
    let mut model = BTreeMap::new();
    let mut state = 37_u64;
    for batch in 0..128 {
        let mut tx = store.begin();
        for i in 0..5 {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
            let key = [(state >> 32) as u8 % 61];
            if state >> 60 == 0 {
                tx.delete(&key).unwrap();
                model.remove(key.as_slice());
            } else {
                let value = vec![batch, i];
                tx.put(&key, &value).unwrap();
                model.insert(key.to_vec(), value);
            }
        }
        store.commit(tx).unwrap();
        if batch % 11 == 0 {
            store.flush().unwrap();
        }
        if batch % 29 == 0 {
            store.compact().unwrap();
            drop(store);
            store = Store::open(&f.0).unwrap();
        }
        let expected = model
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect::<Vec<_>>();
        assert_eq!(store.scan(store.snapshot(), &[0], &[61]).unwrap(), expected);
    }
}
