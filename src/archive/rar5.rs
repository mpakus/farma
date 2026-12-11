//! Older system libarchive versions omit the encryption flag on RAR5 file entries.
//! Check RARLAB's block and extra-record headers without reading compressed payloads.
use super::{MAX_ENTRIES, MAX_INDEX_READ, invalid};
use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom};

fn malformed() -> io::Error {
    invalid("Invalid archive or unsupported archive variant.")
}

fn number(reader: &mut impl Read) -> io::Result<u64> {
    let mut value = 0;
    for shift in (0..64).step_by(7) {
        let mut byte = [0];
        reader.read_exact(&mut byte)?;
        let byte = byte[0];
        if shift == 63 && byte > 1 {
            return Err(malformed());
        }
        value |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Ok(value);
        }
    }
    Err(malformed())
}

pub(super) fn check(file: &File) -> io::Result<()> {
    let mut input = BufReader::new(file);
    let len = file.metadata()?.len();
    input.seek(SeekFrom::Start(8))?;
    let mut budget = MAX_INDEX_READ;
    let mut header = Vec::new();
    for _ in 0..(2 * MAX_ENTRIES + 2) {
        let mut crc = [0; 4];
        input.read_exact(&mut crc)?;
        let size = number(&mut input)?;
        if size > 2 * 1024 * 1024 {
            return Err(malformed());
        }
        budget = budget
            .checked_sub(size)
            .ok_or_else(|| invalid("archive scan exceeds its byte limit"))?;
        header.resize(usize::try_from(size).map_err(|_| malformed())?, 0);
        input.read_exact(&mut header)?;
        let mut fields = header.as_slice();
        let kind = number(&mut fields)?;
        let flags = number(&mut fields)?;
        let extra = if flags & 1 != 0 {
            number(&mut fields)?
        } else {
            0
        };
        let packed = if flags & 2 != 0 {
            number(&mut fields)?
        } else {
            0
        };
        if kind == 4 {
            return Err(invalid("Encrypted archives are not supported."));
        }
        if flags & 0x18 != 0 || (kind == 1 && number(&mut fields)? & 1 != 0) {
            return Err(invalid("Multi-volume archives are not supported."));
        }
        if matches!(kind, 2 | 3) {
            let extra = usize::try_from(extra).map_err(|_| malformed())?;
            let mut records = fields
                .get(fields.len().checked_sub(extra).ok_or_else(malformed)?..)
                .ok_or_else(malformed)?;
            while !records.is_empty() {
                let size = usize::try_from(number(&mut records)?).map_err(|_| malformed())?;
                let (mut record, rest) = records.split_at_checked(size).ok_or_else(malformed)?;
                if number(&mut record)? == 1 {
                    return Err(invalid("Encrypted archives are not supported."));
                }
                records = rest;
            }
        }
        if kind == 5 {
            // The native reader uses the same descriptor and expects the signature at offset zero.
            input.seek(SeekFrom::Start(0))?;
            return Ok(());
        }
        let next = input
            .stream_position()?
            .checked_add(packed)
            .filter(|&pos| pos <= len)
            .ok_or_else(malformed)?;
        input.seek(SeekFrom::Start(next))?;
    }
    Err(invalid("archive has too many entries"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_truncated_and_overflowing_block_lengths() {
        assert_eq!(number(&mut &[0xff, 1][..]).unwrap(), 255);
        assert!(number(&mut &[0x80][..]).is_err());
        assert!(number(&mut &[0xff; 10][..]).is_err());
    }
}
