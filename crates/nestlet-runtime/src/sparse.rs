//! The contents of a raw disk, read without its holes.

use std::{fs::File, io};

use nestlet_vmm::sys;
use sha2::{Digest, Sha256};

const BLOCK: u64 = 64 * 1024;

/// Add to `hash` each 64 KiB block of `disk` that is not all zeros: its index, little endian, and
/// its bytes. The rest of a mostly empty disk is not read. `scripts/lib/hash.ts` does the same.
pub(crate) fn hash_blocks(hash: &mut Sha256, disk: &File) -> io::Result<()> {
    let size = disk.metadata()?.len();
    let mut buffer = vec![0; BLOCK as usize];
    let mut offset = 0;
    while let Some(data) = next_data(disk, offset, size)? {
        let index = data / BLOCK;
        offset = index * BLOCK;
        let block = &mut buffer[..BLOCK.min(size - offset) as usize];
        sys::read_exact_at(disk, block, offset)?;
        if block.iter().any(|byte| *byte != 0) {
            hash.update(index.to_le_bytes());
            hash.update(block);
        }
        offset += BLOCK;
    }
    Ok(())
}

/// The first byte at or after `offset` that is in no hole, if there is one.
#[cfg(unix)]
fn next_data(disk: &File, offset: u64, size: u64) -> io::Result<Option<u64>> {
    if offset >= size {
        return Ok(None);
    }
    match rustix::fs::seek(disk, rustix::fs::SeekFrom::Data(offset)) {
        Ok(data) => Ok(Some(data)),
        Err(rustix::io::Errno::NXIO) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

/// Windows lists holes in another way: read them too.
#[cfg(windows)]
fn next_data(_: &File, offset: u64, size: u64) -> io::Result<Option<u64>> {
    Ok((offset < size).then_some(offset))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Seek, SeekFrom, Write};

    fn digest(disk: &File) -> String {
        let mut hash = Sha256::new();
        hash_blocks(&mut hash, disk).unwrap();
        format!("{:x}", hash.finalize())
    }

    /// The same bytes give the same digest with holes, without them, and in `hash.ts`.
    #[test]
    fn a_hole_and_written_zeros_are_the_same() {
        const EXPECTED: &str = "7c426ab1e659c5a4cb5b01b7232173e15c9c8e539063164a434332d1158a8e62";
        let mut bytes = vec![0; 200_000];
        (bytes[70_000], bytes[199_999]) = (1, 0xff);
        let mut full = tempfile::tempfile().unwrap();
        full.write_all(&bytes).unwrap();
        assert_eq!(digest(&full), EXPECTED);

        let mut holes = tempfile::tempfile().unwrap();
        holes.set_len(200_000).unwrap();
        for (offset, byte) in [(70_000, 1), (199_999, 0xff)] {
            holes.seek(SeekFrom::Start(offset)).unwrap();
            holes.write_all(&[byte]).unwrap();
        }
        assert_eq!(digest(&holes), EXPECTED);
    }

    /// Not on Windows, where a hole this large would take the space.
    #[cfg(unix)]
    #[test]
    fn data_that_ends_before_a_large_hole_is_found() {
        let mut disk = tempfile::tempfile().unwrap();
        disk.write_all(b"start").unwrap();
        disk.set_len(1 << 40).unwrap();
        let mut hash = Sha256::new();
        hash.update(0u64.to_le_bytes());
        hash.update(b"start");
        hash.update(vec![0; BLOCK as usize - 5]);
        assert_eq!(digest(&disk), format!("{:x}", hash.finalize()));
    }
}
