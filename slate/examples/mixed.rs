use std::fs;
use std::io;
use std::path::Path;
use std::time::{Duration, Instant};

use risq_store::Store;

fn sizes(path: &Path) -> io::Result<(u64, u64)> {
    let (mut tables, mut bytes) = (0, 0);
    for file in fs::read_dir(path)? {
        let file = file?;
        if file.path().extension().is_some_and(|ext| ext == "sst") {
            tables += 1;
            bytes += file.metadata()?.len();
        }
    }
    Ok((tables, bytes))
}

fn report(store: &Store, path: &Path) -> io::Result<(u64, u64, u128, u128, u64)> {
    let mut times = Vec::new();
    let mut checksum = 0_u64;
    let snapshot = store.snapshot();
    for i in 0..8192_u32 {
        let key = ((i * 877) % 768).to_be_bytes();
        let start = Instant::now();
        let value = store.get(snapshot, &key)?;
        times.push(start.elapsed().as_nanos());
        checksum = checksum.rotate_left(1)
            ^ value.map_or(0, |v| u64::from_le_bytes(v[..8].try_into().unwrap()));
    }
    times.sort_unstable();
    let (count, bytes) = sizes(path)?;
    Ok((
        count,
        bytes,
        times[times.len() / 2],
        times[times.len() * 99 / 100],
        checksum,
    ))
}

fn run(path: &Path) -> io::Result<()> {
    let mut store = Store::open(path)?;
    let mut commit_time = Duration::default();
    for batch in 0..512_u32 {
        let mut tx = store.begin();
        for i in 0..4 {
            let key = ((batch * 751 + i * 61) % 512).to_be_bytes();
            tx.put(&key, &(u64::from(batch) + 1).to_le_bytes().repeat(8))?;
        }
        let start = Instant::now();
        store.commit(tx)?;
        commit_time += start.elapsed();
        if batch % 32 == 31 {
            store.flush()?;
        }
    }
    let before_rows = store.scan(store.snapshot(), &[0; 4], &[255; 4])?;
    let before = report(&store, path)?;
    let start = Instant::now();
    store.compact()?;
    let compact_ns = start.elapsed().as_nanos();
    let after = report(&store, path)?;
    assert_eq!(before.4, after.4);
    drop(store);
    let start = Instant::now();
    let reopened = Store::open(path)?;
    let reopen_ns = start.elapsed().as_nanos();
    assert_eq!(
        before_rows,
        reopened.scan(reopened.snapshot(), &[0; 4], &[255; 4])?
    );
    let baseline = format!(
        "{{\"tables\":{},\"bytes\":{},\"p50_read_ns\":{},\"p99_read_ns\":{}}}",
        before.0, before.1, before.2, before.3
    );
    let merged = format!(
        "{{\"tables\":{},\"bytes\":{},\"p50_read_ns\":{},\"p99_read_ns\":{}}}",
        after.0, after.1, after.2, after.3
    );
    println!(
        "{{\"committed_batches\":512,\"mutations\":2048,\"queries_per_arm\":8192,\
         \"commit_ns_total\":{},\"compaction_ns\":{},\"reopen_ns\":{},\
         \"uncompacted\":{},\"compacted\":{},\"read_checksum_hex\":\"{:016x}\",\"same_logical_rows\":true}}",
        commit_time.as_nanos(),
        compact_ns,
        reopen_ns,
        baseline,
        merged,
        after.4
    );
    Ok(())
}

fn main() -> io::Result<()> {
    let arg = std::env::args_os()
        .nth(1)
        .ok_or_else(|| io::Error::other("pass an empty scratch directory"))?;
    let directory = Path::new(&arg);
    if fs::read_dir(directory)?.next().is_some() {
        return Err(io::Error::other("benchmark directory must be empty"));
    }
    run(directory)
}
