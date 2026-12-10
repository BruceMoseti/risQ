use std::collections::hash_map::DefaultHasher;
use std::fs::File;
use std::hash::{Hash, Hasher};
use std::io::{self, BufRead, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use crate::format::{Entry, Frame, decode, encode, invalid, read_frame, write_frame};

const MAGIC: &[u8; 8] = b"SLATESS1";
const BLOCK_ENTRIES: usize = 16;

fn hash(key: &[u8]) -> u64 {
    let mut state = DefaultHasher::new();
    key.hash(&mut state);
    state.finish()
}

struct Bloom(Vec<u64>);

impl Bloom {
    fn positions(&self, hash: u64) -> [usize; 3] {
        [hash, hash.rotate_left(21), hash.rotate_left(42)].map(|h| h as usize % (64 * self.0.len()))
    }

    fn from_hashes(hashes: Vec<u64>) -> Self {
        let mut bloom = Self(vec![0; hashes.len().div_ceil(8).clamp(1, 16384)]);
        for h in hashes {
            for bit in bloom.positions(h) {
                bloom.0[bit / 64] |= 1 << (bit % 64);
            }
        }
        bloom
    }

    fn may_contain(&self, key: &[u8]) -> bool {
        self.positions(hash(key))
            .iter()
            .all(|&bit| self.0[bit / 64] & (1 << (bit % 64)) != 0)
    }
}

struct Block {
    last_key: Vec<u8>,
    offset: u64,
}

pub struct Table {
    pub path: PathBuf,
    pub min_seq: u64,
    pub max_seq: u64,
    blocks: Vec<Block>,
    filter: Bloom,
}

enum Record {
    Block(Vec<Entry>),
    Footer(u64),
}

fn next_record(reader: &mut BufReader<File>) -> io::Result<Record> {
    match read_frame(reader)? {
        Frame::End => Err(invalid("missing SSTable footer")),
        Frame::Torn => Err(invalid("torn SSTable block")),
        Frame::Data(payload) if payload.len() == 12 && payload[..4] == [0; 4] => {
            if !reader.fill_buf()?.is_empty() {
                return Err(invalid("trailing bytes after SSTable footer"));
            }
            Ok(Record::Footer(u64::from_le_bytes(
                payload[4..].try_into().unwrap(),
            )))
        }
        Frame::Data(payload) => decode(&payload).map(Record::Block),
    }
}

impl Table {
    pub fn write(path: &Path, entries: impl Iterator<Item = Entry>) -> io::Result<()> {
        let file = File::create(path)?;
        let mut writer = BufWriter::new(&file);
        writer.write_all(MAGIC)?;
        let mut block = Vec::with_capacity(BLOCK_ENTRIES);
        let mut blocks = 0_u64;
        for entry in entries {
            block.push(entry);
            if block.len() == BLOCK_ENTRIES {
                write_frame(&mut writer, &encode(&block)?)?;
                block.clear();
                blocks += 1;
            }
        }
        if !block.is_empty() {
            write_frame(&mut writer, &encode(&block)?)?;
            blocks += 1;
        }
        let mut footer = [0; 12];
        footer[4..].copy_from_slice(&blocks.to_le_bytes());
        write_frame(&mut writer, &footer)?;
        writer.flush()?;
        file.sync_all()
    }

    pub fn open(path: PathBuf) -> io::Result<Self> {
        let mut reader = BufReader::new(File::open(&path)?);
        let mut magic = [0; 8];
        reader.read_exact(&mut magic)?;
        if &magic != MAGIC {
            return Err(invalid("invalid SSTable header"));
        }
        let (mut min_seq, mut max_seq) = (u64::MAX, 0);
        let mut previous = None;
        let mut hashes = Vec::new();
        let mut blocks = Vec::new();
        loop {
            let offset = reader.stream_position()?;
            let entries = match next_record(&mut reader)? {
                Record::Block(entries) => entries,
                Record::Footer(count) if count == blocks.len() as u64 => break,
                Record::Footer(_) => return Err(invalid("wrong SSTable block count")),
            };
            for entry in entries {
                let new_key = match &previous {
                    Some((key, seq)) => match entry.key.cmp(key) {
                        std::cmp::Ordering::Less => {
                            return Err(invalid("SSTable keys out of order"));
                        }
                        std::cmp::Ordering::Equal if entry.seq >= *seq => {
                            return Err(invalid("SSTable versions out of order"));
                        }
                        std::cmp::Ordering::Equal => false,
                        std::cmp::Ordering::Greater => true,
                    },
                    None => true,
                };
                if new_key {
                    hashes.push(hash(&entry.key));
                }
                min_seq = min_seq.min(entry.seq);
                max_seq = max_seq.max(entry.seq);
                previous = Some((entry.key, entry.seq));
            }
            blocks.push(Block {
                last_key: previous.as_ref().unwrap().0.clone(),
                offset,
            });
        }
        if max_seq == 0 {
            return Err(invalid("empty SSTable"));
        }
        Ok(Self {
            path,
            min_seq,
            max_seq,
            blocks,
            filter: Bloom::from_hashes(hashes),
        })
    }

    pub fn get(&self, seq: u64, key: &[u8]) -> io::Result<Option<Entry>> {
        if seq < self.min_seq || !self.filter.may_contain(key) {
            return Ok(None);
        }
        let start = self
            .blocks
            .partition_point(|block| block.last_key.as_slice() < key);
        if start == self.blocks.len() {
            return Ok(None);
        }
        let mut reader = BufReader::new(File::open(&self.path)?);
        reader.seek(SeekFrom::Start(self.blocks[start].offset))?;
        for block in &self.blocks[start..] {
            let Record::Block(entries) = next_record(&mut reader)? else {
                return Err(invalid("SSTable block missing"));
            };
            if let Some(entry) = entries.into_iter().find(|e| e.key == key && e.seq <= seq) {
                return Ok(Some(entry));
            }
            if block.last_key.as_slice() > key {
                break;
            }
        }
        Ok(None)
    }

    pub fn visit(
        &self,
        start: &[u8],
        end: Option<&[u8]>,
        mut f: impl FnMut(Entry),
    ) -> io::Result<()> {
        let index = self
            .blocks
            .partition_point(|block| block.last_key.as_slice() < start);
        if index == self.blocks.len() {
            return Ok(());
        }
        let mut reader = BufReader::new(File::open(&self.path)?);
        reader.seek(SeekFrom::Start(self.blocks[index].offset))?;
        for _ in &self.blocks[index..] {
            let Record::Block(entries) = next_record(&mut reader)? else {
                return Err(invalid("SSTable block missing"));
            };
            for entry in entries {
                if end.is_some_and(|end| entry.key.as_slice() >= end) {
                    return Ok(());
                }
                if entry.key.as_slice() >= start {
                    f(entry);
                }
            }
        }
        Ok(())
    }
}
