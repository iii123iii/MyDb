use std::fs::{File, OpenOptions, create_dir_all};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use db_common::{DbError, Result};

use crate::slotted::{
    PAGE_DATA_SIZE, PAGE_SIZE, SLOT_SIZE, SlottedLayout, empty_slotted_page, slotted_layout,
    used_bytes, write_page_checksum, write_u16,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page {
    pub id: u64,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct PageStore {
    path: PathBuf,
}

impl PageStore {
    pub fn open(path: impl Into<PathBuf>) -> Result<Self> {
        let path = path.into();
        if let Some(parent) = path.parent() {
            create_dir_all(parent)?;
        }
        let _ =
            OpenOptions::new().create(true).read(true).write(true).truncate(false).open(&path)?;
        Ok(Self { path })
    }

    pub fn append_record(&self, bytes: &[u8]) -> Result<u64> {
        if bytes.is_empty() {
            return Err(DbError::invalid_input("page store records cannot be empty"));
        }
        let record_len = u32::try_from(bytes.len())
            .map_err(|_| DbError::invalid_input("record too large for page store"))?;
        if bytes.len() + 4 > PAGE_DATA_SIZE {
            return Err(DbError::invalid_input("record exceeds page capacity"));
        }

        let mut file = self.open_file()?;
        let mut page_count = (file.metadata()?.len() as usize) / PAGE_SIZE;
        if page_count == 0 {
            self.write_empty_page(&mut file, 0)?;
            page_count = 1;
        }

        let mut target_page = page_count - 1;
        loop {
            let page = self.read_page_internal(&mut file, target_page as u64)?;
            if let Some(layout) = slotted_layout(&page.bytes)? {
                let required = SLOT_SIZE + bytes.len();
                if layout.free_end.saturating_sub(layout.free_start) >= required {
                    let mut next = page.bytes;
                    write_slotted_record(&mut next, layout, bytes, record_len as u16);
                    self.write_page_internal(&mut file, target_page as u64, &next)?;
                    return Ok(target_page as u64);
                }
            } else {
                let used = used_bytes(&page.bytes)?;
                let required = 4 + bytes.len();
                if used + required <= PAGE_DATA_SIZE {
                    let mut next = page.bytes;
                    next[used..used + 4].copy_from_slice(&record_len.to_be_bytes());
                    next[used + 4..used + 4 + bytes.len()].copy_from_slice(bytes);
                    self.write_page_internal(&mut file, target_page as u64, &next)?;
                    return Ok(target_page as u64);
                }
            }

            self.write_empty_page(&mut file, page_count as u64)?;
            target_page = page_count;
            page_count += 1;
        }
    }

    pub fn read_all_records(&self) -> Result<Vec<Vec<u8>>> {
        let mut file = self.open_file()?;
        let file_len = file.metadata()?.len() as usize;
        if !file_len.is_multiple_of(PAGE_SIZE) {
            return Err(DbError::protocol("page file has a non-page-aligned tail"));
        }
        let page_count = file_len / PAGE_SIZE;
        let mut records = Vec::new();
        for page_id in 0..page_count {
            let page = self.read_page_internal(&mut file, page_id as u64)?;
            if let Some(layout) = slotted_layout(&page.bytes)? {
                read_slotted_records(&page.bytes, layout, &mut records)?;
                continue;
            }

            let used = used_bytes(&page.bytes)?;
            let mut offset = 0;
            while offset < used {
                let len = u32::from_be_bytes([
                    page.bytes[offset],
                    page.bytes[offset + 1],
                    page.bytes[offset + 2],
                    page.bytes[offset + 3],
                ]) as usize;
                offset += 4;
                let end = offset
                    .checked_add(len)
                    .ok_or_else(|| DbError::protocol("page record offset overflow"))?;
                if end > used {
                    return Err(DbError::protocol("page record exceeds used page bytes"));
                }
                records.push(page.bytes[offset..end].to_vec());
                offset = end;
            }
        }
        Ok(records)
    }

    pub fn record_count(&self) -> Result<usize> {
        let mut count = 0;
        self.for_each_record(|_| {
            count += 1;
            Ok(())
        })?;
        Ok(count)
    }

    pub fn for_each_record<F>(&self, mut visit: F) -> Result<()>
    where
        F: FnMut(Vec<u8>) -> Result<()>,
    {
        let mut file = self.open_file()?;
        let file_len = file.metadata()?.len() as usize;
        if !file_len.is_multiple_of(PAGE_SIZE) {
            return Err(DbError::protocol("page file has a non-page-aligned tail"));
        }
        let page_count = file_len / PAGE_SIZE;
        for page_id in 0..page_count {
            let page = self.read_page_internal(&mut file, page_id as u64)?;
            if let Some(layout) = slotted_layout(&page.bytes)? {
                for slot_index in 0..layout.slot_count {
                    let slot_offset = 16 + slot_index * SLOT_SIZE;
                    let record_offset =
                        u16::from_be_bytes([page.bytes[slot_offset], page.bytes[slot_offset + 1]])
                            as usize;
                    let record_len = u16::from_be_bytes([
                        page.bytes[slot_offset + 2],
                        page.bytes[slot_offset + 3],
                    ]) as usize;
                    if record_len == 0 {
                        continue;
                    }
                    let end = record_offset + record_len;
                    if end > PAGE_SIZE {
                        return Err(DbError::protocol("slotted page record exceeds page size"));
                    }
                    visit(page.bytes[record_offset..end].to_vec())?;
                }
                continue;
            }

            let used = used_bytes(&page.bytes)?;
            let mut offset = 0;
            while offset < used {
                let len = u32::from_be_bytes([
                    page.bytes[offset],
                    page.bytes[offset + 1],
                    page.bytes[offset + 2],
                    page.bytes[offset + 3],
                ]) as usize;
                offset += 4;
                let end = offset
                    .checked_add(len)
                    .ok_or_else(|| DbError::protocol("page record offset overflow"))?;
                if end > used {
                    return Err(DbError::protocol("page record exceeds used page bytes"));
                }
                visit(page.bytes[offset..end].to_vec())?;
                offset = end;
            }
        }
        Ok(())
    }

    pub fn truncate(&self) -> Result<()> {
        let file = self.open_file()?;
        file.set_len(0)?;
        Ok(())
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn open_file(&self) -> Result<File> {
        Ok(OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(&self.path)?)
    }

    fn read_page_internal(&self, file: &mut File, page_id: u64) -> Result<Page> {
        let mut bytes = vec![0_u8; PAGE_SIZE];
        file.seek(SeekFrom::Start(page_id * PAGE_SIZE as u64))?;
        file.read_exact(&mut bytes)?;
        Ok(Page { id: page_id, bytes })
    }

    fn write_page_internal(&self, file: &mut File, page_id: u64, bytes: &[u8]) -> Result<()> {
        file.seek(SeekFrom::Start(page_id * PAGE_SIZE as u64))?;
        file.write_all(bytes)?;
        file.flush()?;
        file.sync_data()?;
        Ok(())
    }

    fn write_empty_page(&self, file: &mut File, page_id: u64) -> Result<()> {
        self.write_page_internal(file, page_id, &empty_slotted_page())
    }
}

fn write_slotted_record(page: &mut [u8], layout: SlottedLayout, bytes: &[u8], record_len: u16) {
    let record_offset = layout.free_end - bytes.len();
    page[record_offset..layout.free_end].copy_from_slice(bytes);
    write_u16(&mut page[4..6], (layout.slot_count + 1) as u16);
    write_u16(&mut page[6..8], (layout.free_start + SLOT_SIZE) as u16);
    write_u16(&mut page[8..10], record_offset as u16);
    page[layout.free_start..layout.free_start + 2]
        .copy_from_slice(&(record_offset as u16).to_be_bytes());
    page[layout.free_start + 2..layout.free_start + SLOT_SIZE]
        .copy_from_slice(&record_len.to_be_bytes());
    write_page_checksum(page);
}

fn read_slotted_records(
    page: &[u8],
    layout: SlottedLayout,
    records: &mut Vec<Vec<u8>>,
) -> Result<()> {
    for slot_index in 0..layout.slot_count {
        let slot_offset = 16 + slot_index * SLOT_SIZE;
        let record_offset = u16::from_be_bytes([page[slot_offset], page[slot_offset + 1]]) as usize;
        let record_len =
            u16::from_be_bytes([page[slot_offset + 2], page[slot_offset + 3]]) as usize;
        if record_len == 0 {
            continue;
        }
        let end = record_offset + record_len;
        if end > PAGE_SIZE {
            return Err(DbError::protocol("slotted page record exceeds page size"));
        }
        records.push(page[record_offset..end].to_vec());
    }
    Ok(())
}
