use std::io::{self, Error, ErrorKind, Read, Write};

pub const MAX_KEY: usize = 1024;
pub const MAX_VALUE: usize = 64 * 1024;
const MAX_FRAME: usize = 8 * 1024 * 1024;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Entry {
    pub seq: u64,
    pub key: Vec<u8>,
    pub value: Option<Vec<u8>>,
}

pub fn invalid(message: &str) -> Error {
    Error::new(ErrorKind::InvalidData, message)
}

pub fn encode(entries: &[Entry]) -> io::Result<Vec<u8>> {
    let mut bytes = (entries.len() as u32).to_le_bytes().to_vec();
    for entry in entries {
        let size = entry.value.as_ref().map_or(0, Vec::len);
        if bytes.len() + 16 + entry.key.len() + size > MAX_FRAME {
            return Err(Error::new(ErrorKind::InvalidInput, "batch exceeds 8 MiB"));
        }
        bytes.extend(entry.seq.to_le_bytes());
        bytes.extend((entry.key.len() as u32).to_le_bytes());
        bytes.extend(
            entry
                .value
                .as_ref()
                .map_or(u32::MAX, |v| v.len() as u32)
                .to_le_bytes(),
        );
        bytes.extend(&entry.key);
        if let Some(value) = &entry.value {
            bytes.extend(value);
        }
    }
    Ok(bytes)
}

pub fn decode(mut bytes: &[u8]) -> io::Result<Vec<Entry>> {
    fn take<'a>(bytes: &mut &'a [u8], n: usize) -> io::Result<&'a [u8]> {
        let (part, rest) = bytes
            .split_at_checked(n)
            .ok_or_else(|| invalid("truncated entry"))?;
        *bytes = rest;
        Ok(part)
    }
    let count = u32::from_le_bytes(take(&mut bytes, 4)?.try_into().unwrap()) as usize;
    if count == 0 || count > bytes.len() / 17 {
        return Err(invalid("invalid entry count"));
    }
    let mut entries = Vec::with_capacity(count);
    for _ in 0..count {
        let seq = u64::from_le_bytes(take(&mut bytes, 8)?.try_into().unwrap());
        let key = u32::from_le_bytes(take(&mut bytes, 4)?.try_into().unwrap()) as usize;
        let value = u32::from_le_bytes(take(&mut bytes, 4)?.try_into().unwrap());
        if seq == 0
            || key == 0
            || key > MAX_KEY
            || (value != u32::MAX && value as usize > MAX_VALUE)
        {
            return Err(invalid("invalid entry metadata"));
        }
        entries.push(Entry {
            seq,
            key: take(&mut bytes, key)?.to_vec(),
            value: if value == u32::MAX {
                None
            } else {
                Some(take(&mut bytes, value as usize)?.to_vec())
            },
        });
    }
    if !bytes.is_empty() {
        return Err(invalid("trailing bytes in frame"));
    }
    Ok(entries)
}

pub fn write_frame(writer: &mut impl Write, payload: &[u8]) -> io::Result<()> {
    let length = payload.len() as u32;
    writer.write_all(&length.to_le_bytes())?;
    writer.write_all(&(!length).to_le_bytes())?;
    writer.write_all(&crc32fast::hash(payload).to_le_bytes())?;
    writer.write_all(payload)
}

pub enum Frame {
    End,
    Torn,
    Data(Vec<u8>),
}

pub fn read_frame(reader: &mut impl Read) -> io::Result<Frame> {
    let mut header = [0; 12];
    loop {
        match reader.read(&mut header[..1]) {
            Ok(0) => return Ok(Frame::End),
            Ok(_) => break,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    let read = reader.read_exact(&mut header[1..]);
    if read
        .as_ref()
        .is_err_and(|e| e.kind() == ErrorKind::UnexpectedEof)
    {
        return Ok(Frame::Torn);
    }
    read?;
    let length = u32::from_le_bytes(header[..4].try_into().unwrap());
    let inverse = u32::from_le_bytes(header[4..8].try_into().unwrap());
    if length != !inverse {
        return Err(invalid("frame length checksum mismatch"));
    }
    let length = length as usize;
    let checksum = u32::from_le_bytes(header[8..].try_into().unwrap());
    if !(4..=MAX_FRAME).contains(&length) {
        return Err(invalid("invalid frame length"));
    }
    let mut payload = vec![0; length];
    let read = reader.read_exact(&mut payload);
    if read
        .as_ref()
        .is_err_and(|e| e.kind() == ErrorKind::UnexpectedEof)
    {
        return Ok(Frame::Torn);
    }
    read?;
    if crc32fast::hash(&payload) != checksum {
        return Err(invalid("frame checksum mismatch"));
    }
    Ok(Frame::Data(payload))
}
