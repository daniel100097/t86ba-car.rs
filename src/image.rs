//! System image format, shared with os/loader/slot.h and os/board/image.
//! A slot starts with this header, then kernel, device tree and root filesystem.
pub const SLOT_SIZE: usize = 0x75_0000;
pub const HEADER: usize = 64;
const KERNEL: usize = 0x1000;
const ROOTFS: usize = 0x30_0000;
const MAGIC: u32 = 0x5352_4143;

#[expect(clippy::indexing_slicing, reason = "the compiler evaluates it")]
const TABLE: [u32; 256] = {
    let mut table = [0; 256];
    let (mut i, mut value) = (0, 0u32);
    while i < table.len() {
        let mut crc = value;
        let mut bit = 0;
        while bit < 8 {
            let odd = crc & 1 == 1;
            crc >>= 1;
            if odd {
                crc ^= 0xedb8_8320;
            }
            bit += 1;
        }
        table[i] = crc;
        i += 1;
        value += 1;
    }
    table
};

pub fn crc32(data: &[u8]) -> u32 {
    !data.iter().fold(!0, |crc, &byte| {
        let [low, ..] = crc.to_le_bytes();
        // A byte is always a valid index.
        let entry = TABLE.get(usize::from(low ^ byte)).copied();
        (crc >> 8) ^ entry.unwrap_or(0)
    })
}

/// The fields of an intact header, without its checksum.
fn fields(image: &[u8]) -> Option<[u32; 15]> {
    let (content, crc) = image.first_chunk::<HEADER>()?.split_last_chunk::<4>()?;
    let mut fields = [0; 15];
    for (field, bytes) in fields.iter_mut().zip(content.as_chunks().0) {
        *field = u32::from_le_bytes(*bytes);
    }
    let [magic, ..] = fields;
    (magic == MAGIC && u32::from_le_bytes(*crc) == crc32(content)).then_some(fields)
}

/// The sequence number of an intact header.
pub fn sequence(header: &[u8]) -> Option<u32> {
    let [_, sequence, ..] = fields(header)?;
    Some(sequence)
}

/// Check every part of an image before any flash is erased.
pub fn check(image: &[u8]) -> Result<(), &'static [u8]> {
    let [
        _,
        _,
        kernel,
        kernel_crc,
        tree_at,
        tree,
        tree_crc,
        root,
        root_crc,
        ..,
    ] = fields(image).ok_or(&b"not a car.rs system image\n"[..])?;
    // Where an intact part ends.
    let part = |start: usize, length: u32, crc: u32, limit: usize| {
        let end = start.checked_add(usize::try_from(length).ok()?)?;
        let data = image.get(start..end).filter(|d| !d.is_empty())?;
        (end <= limit && crc32(data) == crc).then_some(end)
    };
    let kernel = part(KERNEL, kernel, kernel_crc, ROOTFS).ok_or(&b"kernel is damaged\n"[..])?;
    usize::try_from(tree_at)
        .ok()
        .filter(|&start| start >= kernel)
        .and_then(|start| part(start, tree, tree_crc, ROOTFS))
        .ok_or(&b"device tree is damaged\n"[..])?;
    part(ROOTFS, root, root_crc, SLOT_SIZE)
        .filter(|&end| end == image.len())
        .ok_or(&b"root filesystem is damaged\n"[..])?;
    Ok(())
}

pub fn set_sequence(header: &mut [u8; HEADER], sequence: u32) {
    if let Some((content, crc)) = header.split_last_chunk_mut::<4>() {
        if let Some(field) = content.as_chunks_mut().0.get_mut(1) {
            *field = sequence.to_le_bytes();
        }
        *crc = crc32(content).to_le_bytes();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image() -> Vec<u8> {
        let mut v = vec![0xff; ROOTFS + 5000];
        let parts = [(KERNEL, 3000), (0x2000, 100), (ROOTFS, 5000)];
        let mut fields = vec![MAGIC, 7];
        for (i, (offset, len)) in parts.into_iter().enumerate() {
            v[offset..offset + len].fill(b'a' + u8::try_from(i).unwrap());
            if i == 1 {
                fields.push(u32::try_from(offset).unwrap());
            }
            fields.push(u32::try_from(len).unwrap());
            fields.push(crc32(&v[offset..offset + len]));
        }
        for (i, f) in fields.into_iter().enumerate() {
            v[i * 4..i * 4 + 4].copy_from_slice(&f.to_le_bytes());
        }
        let mut header = v[..HEADER].try_into().unwrap();
        set_sequence(&mut header, 7);
        v[..HEADER].copy_from_slice(&header);
        v
    }

    #[test]
    fn crc_matches_zlib() {
        assert_eq!(crc32(b"123456789"), 0xcbf4_3926);
    }

    #[test]
    fn accepts_an_intact_image_and_a_new_sequence() {
        let mut v = image();
        assert_eq!(check(&v), Ok(()));
        let mut header = v[..HEADER].try_into().unwrap();
        set_sequence(&mut header, 8);
        v[..HEADER].copy_from_slice(&header);
        assert_eq!((check(&v), sequence(&v)), (Ok(()), Some(8)));
    }

    #[test]
    fn rejects_damage_anywhere_and_bad_lengths() {
        let good = image();
        for i in [
            0,
            5,
            40,
            KERNEL,
            KERNEL + 2999,
            0x2050,
            ROOTFS,
            good.len() - 1,
        ] {
            let mut v = good.clone();
            v[i] ^= 1;
            assert!(check(&v).is_err(), "{i:#x}");
        }
        assert!(check(&good[..good.len() - 1]).is_err());
        assert!(check(&good[..10]).is_err());
        assert!(check(&[]).is_err());
        for field in [2, 4, 5, 7] {
            for value in [0, 0x30_0001, u32::MAX] {
                let mut v = good.clone();
                v[field * 4..field * 4 + 4].copy_from_slice(&value.to_le_bytes());
                let mut header = v[..HEADER].try_into().unwrap();
                set_sequence(&mut header, 7);
                v[..HEADER].copy_from_slice(&header);
                assert!(check(&v).is_err(), "field {field} = {value:#x}");
            }
        }
    }
}
