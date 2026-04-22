use db_common::{DbError, Result, simple_checksum};

pub const PAGE_SIZE: usize = 4096;
pub(crate) const PAGE_DATA_SIZE: usize = PAGE_SIZE - 4;
const SLOTTED_MAGIC: [u8; 4] = *b"SLT1";
const SLOTTED_HEADER_SIZE: usize = 16;
pub(crate) const SLOT_SIZE: usize = 4;
const CHECKSUM_OFFSET: usize = 12;

#[derive(Debug, Clone, Copy)]
pub(crate) struct SlottedLayout {
    pub(crate) slot_count: usize,
    pub(crate) free_start: usize,
    pub(crate) free_end: usize,
}

pub(crate) fn slotted_layout(page: &[u8]) -> Result<Option<SlottedLayout>> {
    if page[..4] != SLOTTED_MAGIC {
        if page.iter().all(|byte| *byte == 0) {
            return Ok(Some(SlottedLayout {
                slot_count: 0,
                free_start: SLOTTED_HEADER_SIZE,
                free_end: PAGE_SIZE,
            }));
        }
        return Ok(None);
    }

    let slot_count = u16::from_be_bytes([page[4], page[5]]) as usize;
    let free_start = u16::from_be_bytes([page[6], page[7]]) as usize;
    let free_end = u16::from_be_bytes([page[8], page[9]]) as usize;
    let slot_bytes = SLOTTED_HEADER_SIZE + slot_count * SLOT_SIZE;
    if free_start < SLOTTED_HEADER_SIZE
        || free_start != slot_bytes
        || free_end > PAGE_SIZE
        || free_start > free_end
    {
        return Err(DbError::protocol("invalid slotted page header"));
    }
    validate_page_checksum(page)?;
    Ok(Some(SlottedLayout { slot_count, free_start, free_end }))
}

pub(crate) fn empty_slotted_page() -> Vec<u8> {
    let mut page = vec![0_u8; PAGE_SIZE];
    page[..4].copy_from_slice(&SLOTTED_MAGIC);
    write_u16(&mut page[4..6], 0);
    write_u16(&mut page[6..8], SLOTTED_HEADER_SIZE as u16);
    write_u16(&mut page[8..10], PAGE_SIZE as u16);
    write_page_checksum(&mut page);
    page
}

pub(crate) fn write_page_checksum(page: &mut [u8]) {
    page[CHECKSUM_OFFSET..CHECKSUM_OFFSET + 4].fill(0);
    let checksum = simple_checksum(page);
    page[CHECKSUM_OFFSET..CHECKSUM_OFFSET + 4].copy_from_slice(&checksum.to_be_bytes());
}

fn validate_page_checksum(page: &[u8]) -> Result<()> {
    let expected = u32::from_be_bytes([
        page[CHECKSUM_OFFSET],
        page[CHECKSUM_OFFSET + 1],
        page[CHECKSUM_OFFSET + 2],
        page[CHECKSUM_OFFSET + 3],
    ]);
    let mut copy = page.to_vec();
    copy[CHECKSUM_OFFSET..CHECKSUM_OFFSET + 4].fill(0);
    let actual = simple_checksum(&copy);
    if expected != actual {
        return Err(DbError::protocol("slotted page checksum mismatch"));
    }
    Ok(())
}

pub(crate) fn write_u16(target: &mut [u8], value: u16) {
    target.copy_from_slice(&value.to_be_bytes());
}

pub(crate) fn used_bytes(page: &[u8]) -> Result<usize> {
    let mut offset = 0;
    while offset + 4 <= PAGE_DATA_SIZE {
        let len = u32::from_be_bytes([
            page[offset],
            page[offset + 1],
            page[offset + 2],
            page[offset + 3],
        ]) as usize;
        if len == 0 {
            return Ok(offset);
        }
        offset += 4 + len;
        if offset > PAGE_DATA_SIZE {
            return Err(DbError::protocol("page contents exceed page size"));
        }
    }
    Ok(offset)
}
