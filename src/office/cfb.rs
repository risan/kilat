//! Reads the compound files (OLE2) that hold .xls and .doc: a small file system in sectors.

use super::file::SharedFile;
use anyhow::{Result, bail};
use std::io::{self, Read, Seek, SeekFrom};

pub const SIGNATURE: [u8; 8] = [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];

const MINI_SECTOR: u64 = 64;
const ENTRY: usize = 128;

pub struct Container {
    file: SharedFile,
    sector_size: u64,
    /// The sector after each sector.
    fat: Vec<u32>,
    mini_fat: Vec<u32>,
    /// The sectors that hold the small streams.
    mini_sectors: Vec<u32>,
    mini_limit: u64,
    entries: Vec<Entry>,
}

struct Entry {
    name: String,
    is_stream: bool,
    start: u32,
    size: u64,
    left: u32,
    right: u32,
    child: u32,
}

/// One stream of the container. It reads from the file when asked, so it is cheap to keep.
#[derive(Clone)]
pub struct Stream {
    file: SharedFile,
    /// Where each block of the stream is in the file.
    blocks: Vec<u64>,
    block_size: u64,
    len: u64,
    pos: u64,
}

pub fn u16_at(data: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(data.get(at..at + 2)?.try_into().ok()?))
}

pub fn u32_at(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(data.get(at..at + 4)?.try_into().ok()?))
}

impl Container {
    pub fn open(mut file: SharedFile) -> Result<Container> {
        let mut header = Vec::new();
        file.seek(SeekFrom::Start(0))?;
        file.by_ref().take(512).read_to_end(&mut header)?;
        if header.len() < 512 || header[..8] != SIGNATURE {
            bail!("the file is damaged or incomplete");
        }

        let field = |at: usize| u32_at(&header, at).unwrap_or(0);
        let sector_size = match u16_at(&header, 0x1E) {
            Some(9) => 512,
            Some(12) => 4096,
            _ => bail!("the file is damaged"),
        };

        let mut container = Container {
            file,
            sector_size,
            fat: Vec::new(),
            mini_fat: Vec::new(),
            mini_sectors: Vec::new(),
            mini_limit: u64::from(field(0x38)),
            entries: Vec::new(),
        };
        let table: Vec<u32> = (0..109).map(|index| field(0x4C + index * 4)).collect();
        container.read_fat(table, field(0x44))?;

        let mini_fat = container.sectors(field(0x3C), u64::MAX);
        container.mini_fat = container.read_numbers(&mini_fat)?;
        let directory = container.sectors(field(0x30), u64::MAX);
        container.read_directory(&directory)?;
        if let Some(root) = container.entries.first() {
            container.mini_sectors = container.sectors(root.start, root.size);
        }

        Ok(container)
    }

    fn read_fat(&mut self, mut table: Vec<u32>, mut next_table: u32) -> Result<()> {
        let sector_count = (self.file.len() / self.sector_size) as usize;
        let numbers_per_sector = self.sector_size as usize / 4;
        // Each turn reads another sector, so this many are enough for any honest file.
        let most_tables = sector_count / numbers_per_sector + 1;
        for _ in 0..most_tables {
            if next_table as usize >= sector_count {
                break;
            }

            let mut numbers = self.read_numbers(&[next_table])?;
            next_table = numbers.pop().unwrap_or(u32::MAX);
            table.extend(numbers);
        }

        table.retain(|sector| (*sector as usize) < sector_count);
        table.truncate(most_tables);
        self.fat = self.read_numbers(&table)?;

        Ok(())
    }

    fn read_numbers(&mut self, sectors: &[u32]) -> Result<Vec<u32>> {
        let bytes = self.read_sectors(sectors)?;
        Ok(bytes
            .as_chunks()
            .0
            .iter()
            .map(|bytes| u32::from_le_bytes(*bytes))
            .collect())
    }

    /// Reads whole sectors. What lies behind the end of the file is left out.
    fn read_sectors(&mut self, sectors: &[u32]) -> Result<Vec<u8>> {
        let mut bytes = Vec::new();
        for sector in sectors {
            self.file.seek(SeekFrom::Start(self.offset(*sector)))?;
            self.file
                .by_ref()
                .take(self.sector_size)
                .read_to_end(&mut bytes)?;
        }

        Ok(bytes)
    }

    fn offset(&self, sector: u32) -> u64 {
        (u64::from(sector) + 1) * self.sector_size
    }

    fn sectors(&self, start: u32, size: u64) -> Vec<u32> {
        chain(&self.fat, start, size.div_ceil(self.sector_size))
    }

    fn read_directory(&mut self, sectors: &[u32]) -> Result<()> {
        for entry in self.read_sectors(sectors)?.as_chunks::<ENTRY>().0 {
            let field = |at: usize| u32_at(entry, at).unwrap_or(0);
            let units = usize::from(u16_at(entry, 64).unwrap_or(0)).min(64) / 2;
            let name = (0..units)
                .filter_map(|unit| u16_at(entry, unit * 2))
                .filter(|unit| *unit != 0);
            self.entries.push(Entry {
                name: char::decode_utf16(name).flatten().collect(),
                is_stream: entry[66] == 2,
                start: field(116),
                size: u64::from(field(120)),
                left: field(68),
                right: field(72),
                child: field(76),
            });
        }

        Ok(())
    }

    /// Finds a stream at the top level. Embedded documents have streams of the same name below it.
    pub fn stream(&self, name: &str) -> Option<Stream> {
        let mut seen = vec![false; self.entries.len()];
        let mut open = vec![self.entries.first()?.child];
        while let Some(index) = open.pop() {
            let index = index as usize;
            let Some(entry) = self.entries.get(index).filter(|_| !seen[index]) else {
                continue;
            };

            seen[index] = true;
            if entry.is_stream && entry.name.eq_ignore_ascii_case(name) {
                return Some(self.open_stream(entry));
            }

            open.extend([entry.left, entry.right]);
        }

        None
    }

    fn open_stream(&self, entry: &Entry) -> Stream {
        let (blocks, block_size): (Vec<u64>, u64) = if entry.size < self.mini_limit {
            let per_sector = self.sector_size / MINI_SECTOR;
            let blocks = chain(&self.mini_fat, entry.start, entry.size.div_ceil(MINI_SECTOR));
            let place = |block: u32| {
                let sector = self.mini_sectors.get((u64::from(block) / per_sector) as usize)?;
                Some(self.offset(*sector) + u64::from(block) % per_sector * MINI_SECTOR)
            };
            (blocks.into_iter().map_while(place).collect(), MINI_SECTOR)
        } else {
            let blocks = self.sectors(entry.start, entry.size).into_iter();
            (
                blocks.map(|sector| self.offset(sector)).collect(),
                self.sector_size,
            )
        };

        Stream {
            file: self.file.clone(),
            len: entry.size.min(blocks.len() as u64 * block_size),
            blocks,
            block_size,
            pos: 0,
        }
    }
}

fn chain(table: &[u32], start: u32, most: u64) -> Vec<u32> {
    let mut chain = Vec::new();
    let mut next = start;
    // A chain that visits more sectors than there are goes in circles.
    while (chain.len() as u64) < most.min(table.len() as u64) {
        let Some(following) = table.get(next as usize) else {
            break;
        };

        chain.push(next);
        next = *following;
    }

    chain
}

impl Read for Stream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let index = (self.pos / self.block_size) as usize;
        let Some(&block) = self.blocks.get(index).filter(|_| self.pos < self.len) else {
            return Ok(0);
        };

        let inside = self.pos % self.block_size;
        let mut available = self.block_size - inside;
        // Neighbouring blocks are read at once.
        for pair in self.blocks[index..].windows(2) {
            if available >= buf.len() as u64 || pair[1] != pair[0] + self.block_size {
                break;
            }

            available += self.block_size;
        }

        let len = available.min(self.len - self.pos).min(buf.len() as u64) as usize;
        self.file.seek(SeekFrom::Start(block + inside))?;
        let read = self.file.read(&mut buf[..len])?;
        self.pos += read as u64;

        Ok(read)
    }
}

impl Seek for Stream {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let target = match to {
            SeekFrom::Start(offset) => Some(offset),
            SeekFrom::End(offset) => self.len.checked_add_signed(offset),
            SeekFrom::Current(offset) => self.pos.checked_add_signed(offset),
        };

        self.pos = target.ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
        Ok(self.pos)
    }
}
