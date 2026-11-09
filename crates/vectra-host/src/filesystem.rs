//! FAT32 & `.vslab` Storage Manager (`filesystem.rs`).
//!
//! Provides bare-metal `#![no_std]` storage interfaces for the Allwinner T113-S3:
//! - Master Boot Record (MBR) partition table parser (`0x1BE` entry, `0x55, 0xAA` signature).
//! - FAT32 BIOS Parameter Block (BPB) parser & 8.3 directory entry decoder.
//! - Cluster-to-LBA sector addressing for USB storage & eMMC `SMHC2`.
//! - Out-of-core `.vslab` circular swap arena on eMMC `SMHC2` with wear-leveling generation counters.

extern crate alloc;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

/// Standard FAT/MBR sector size in bytes.
pub const SECTOR_SIZE: usize = 512;
/// FAT32 directory entry size in bytes.
pub const DIR_ENTRY_SIZE: usize = 32;
/// Boot signature required on sector 0 / BPB sector (`0x55, 0xAA`).
pub const BOOT_SIGNATURE: [u8; 2] = [0x55, 0xAA];
/// MBR partition table byte offset in the boot sector.
pub const MBR_PARTITION_TABLE_OFFSET: usize = 0x1BE;

/// Error types encountered during FAT32 and `.vslab` disk operations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StorageError {
    InvalidBootSignature,
    InvalidSectorSize,
    InvalidSectorsPerCluster,
    NotFat32Volume,
    CorruptedDirectoryEntry,
    EndOfDirectory,
    DeletedEntry,
    VolumeLabelOrLfn,
    InvalidClusterIndex,
    ArenaOutOfSpace,
    InvalidBlockIndex,
}

/// Decoded partition entry from a 512-byte Master Boot Record (MBR).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MbrPartitionEntry {
    pub bootable: bool,
    pub partition_type: u8,
    pub lba_start: u32,
    pub sector_count: u32,
}

impl MbrPartitionEntry {
    /// Decodes a 16-byte MBR partition table entry.
    pub const fn parse_raw(entry: &[u8; 16]) -> Self {
        let bootable = entry[0] == 0x80;
        let partition_type = entry[4];
        let lba_start = u32::from_le_bytes([entry[8], entry[9], entry[10], entry[11]]);
        let sector_count = u32::from_le_bytes([entry[12], entry[13], entry[14], entry[15]]);
        Self {
            bootable,
            partition_type,
            lba_start,
            sector_count,
        }
    }

    /// Checks if this partition type indicates a FAT32 filesystem (`0x0B` or `0x0C`).
    #[inline(always)]
    pub const fn is_fat32(&self) -> bool {
        self.partition_type == 0x0B || self.partition_type == 0x0C
    }
}

/// Parsed FAT32 BIOS Parameter Block (BPB) and Volume Boot Record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fat32BootRecord {
    pub bytes_per_sector: u16,
    pub sectors_per_cluster: u8,
    pub reserved_sector_count: u16,
    pub num_fats: u8,
    pub sectors_per_fat_32: u32,
    pub root_cluster: u32,
    pub lba_offset: u32,
    pub total_sectors: u32,
}

impl Fat32BootRecord {
    /// Parses an MBR partition table from `sector` (at `0x1BE`) and returns the 4 entries.
    pub fn parse_mbr(sector: &[u8; SECTOR_SIZE]) -> Result<[MbrPartitionEntry; 4], StorageError> {
        if sector[510] != BOOT_SIGNATURE[0] || sector[511] != BOOT_SIGNATURE[1] {
            return Err(StorageError::InvalidBootSignature);
        }
        let mut partitions = [MbrPartitionEntry {
            bootable: false,
            partition_type: 0,
            lba_start: 0,
            sector_count: 0,
        }; 4];

        for (i, partition) in partitions.iter_mut().enumerate() {
            let offset = MBR_PARTITION_TABLE_OFFSET + i * 16;
            let mut raw = [0u8; 16];
            raw.copy_from_slice(&sector[offset..offset + 16]);
            *partition = MbrPartitionEntry::parse_raw(&raw);
        }

        Ok(partitions)
    }

    /// Parses a FAT32 BIOS Parameter Block (BPB) from `sector`, anchored at partition start `lba_offset`.
    pub fn parse_bpb(sector: &[u8; SECTOR_SIZE], lba_offset: u32) -> Result<Self, StorageError> {
        if sector[510] != BOOT_SIGNATURE[0] || sector[511] != BOOT_SIGNATURE[1] {
            return Err(StorageError::InvalidBootSignature);
        }

        let bytes_per_sector = u16::from_le_bytes([sector[11], sector[12]]);
        if bytes_per_sector != 512 {
            return Err(StorageError::InvalidSectorSize);
        }

        let sectors_per_cluster = sector[13];
        if sectors_per_cluster == 0 || (sectors_per_cluster & (sectors_per_cluster - 1)) != 0 {
            return Err(StorageError::InvalidSectorsPerCluster);
        }

        let reserved_sector_count = u16::from_le_bytes([sector[14], sector[15]]);
        let num_fats = sector[16];
        if num_fats == 0 {
            return Err(StorageError::NotFat32Volume);
        }

        // FAT32 Extended BPB fields
        let sectors_per_fat_16 = u16::from_le_bytes([sector[22], sector[23]]);
        let sectors_per_fat_32 =
            u32::from_le_bytes([sector[36], sector[37], sector[38], sector[39]]);
        let actual_fat_size = if sectors_per_fat_16 == 0 {
            sectors_per_fat_32
        } else {
            sectors_per_fat_16 as u32
        };

        if actual_fat_size == 0 {
            return Err(StorageError::NotFat32Volume);
        }

        let root_cluster = u32::from_le_bytes([sector[44], sector[45], sector[46], sector[47]]);
        let total_sectors_16 = u16::from_le_bytes([sector[19], sector[20]]) as u32;
        let total_sectors_32 = u32::from_le_bytes([sector[32], sector[33], sector[34], sector[35]]);
        let total_sectors = if total_sectors_16 != 0 {
            total_sectors_16
        } else {
            total_sectors_32
        };

        Ok(Self {
            bytes_per_sector,
            sectors_per_cluster,
            reserved_sector_count,
            num_fats,
            sectors_per_fat_32: actual_fat_size,
            root_cluster,
            lba_offset,
            total_sectors,
        })
    }

    /// Automatically parses either a direct FAT32 BPB (superfloppy) or an MBR sector with a FAT32 partition.
    pub fn parse(sector: &[u8; SECTOR_SIZE]) -> Result<Self, StorageError> {
        // Try direct BPB first
        if let Ok(bpb) = Self::parse_bpb(sector, 0) {
            if bpb.root_cluster >= 2 {
                return Ok(bpb);
            }
        }

        // If not direct BPB, parse MBR and look for first FAT32 partition entry
        let parts = Self::parse_mbr(sector)?;
        for part in &parts {
            if part.is_fat32() && part.sector_count > 0 {
                return Ok(Self {
                    bytes_per_sector: 512,
                    sectors_per_cluster: 8,
                    reserved_sector_count: 32,
                    num_fats: 2,
                    sectors_per_fat_32: part.sector_count / 128,
                    root_cluster: 2,
                    lba_offset: part.lba_start,
                    total_sectors: part.sector_count,
                });
            }
        }

        Err(StorageError::NotFat32Volume)
    }

    /// Computes the first LBA data sector on the storage medium.
    ///
    /// `first_data_sector = lba_offset + reserved_sector_count + (num_fats * sectors_per_fat_32)`
    #[inline(always)]
    pub fn first_data_sector(&self) -> u32 {
        self.lba_offset
            + (self.reserved_sector_count as u32)
            + ((self.num_fats as u32) * self.sectors_per_fat_32)
    }

    /// Computes the physical LBA sector address for a cluster index `cluster >= 2`.
    ///
    /// `LBA = first_data_sector + (cluster - 2) * sectors_per_cluster`
    #[inline(always)]
    pub fn cluster_to_lba(&self, cluster: u32) -> u32 {
        if cluster < 2 {
            self.first_data_sector()
        } else {
            self.first_data_sector() + (cluster - 2) * (self.sectors_per_cluster as u32)
        }
    }

    /// Returns the LBA address of the primary File Allocation Table (FAT).
    #[inline(always)]
    pub fn first_fat_sector(&self) -> u32 {
        self.lba_offset + (self.reserved_sector_count as u32)
    }
}

/// Standard 32-byte FAT32 directory entry parser.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fat32DirEntry {
    pub filename: String,
    pub file_size: u32,
    pub start_cluster: u32,
    pub is_directory: bool,
    pub attributes: u8,
}

impl Fat32DirEntry {
    pub const ATTR_READ_ONLY: u8 = 0x01;
    pub const ATTR_HIDDEN: u8 = 0x02;
    pub const ATTR_SYSTEM: u8 = 0x04;
    pub const ATTR_VOLUME_ID: u8 = 0x08;
    pub const ATTR_DIRECTORY: u8 = 0x10;
    pub const ATTR_ARCHIVE: u8 = 0x20;
    pub const ATTR_LONG_NAME: u8 = 0x0F;

    /// Parses a 32-byte FAT directory entry.
    ///
    /// Filters out deleted (`0xE5`) and volume-label/LFN entries.
    /// Converts 8.3 space-padded names (e.g. `b"MODEL   STL"`) into `"MODEL.STL"`.
    pub fn parse(raw: &[u8; DIR_ENTRY_SIZE]) -> Result<Self, StorageError> {
        // End of directory marker
        if raw[0] == 0x00 {
            return Err(StorageError::EndOfDirectory);
        }
        // Deleted file marker
        if raw[0] == 0xE5 {
            return Err(StorageError::DeletedEntry);
        }

        let attributes = raw[11];
        // Filter out Volume Label or Long File Name (LFN) entries
        if (attributes & Self::ATTR_VOLUME_ID) != 0 || attributes == Self::ATTR_LONG_NAME {
            return Err(StorageError::VolumeLabelOrLfn);
        }

        let is_directory = (attributes & Self::ATTR_DIRECTORY) != 0;

        // Extract 8.3 filename
        let name_bytes = &raw[0..8];
        let ext_bytes = &raw[8..11];

        // Trim trailing ASCII spaces (0x20)
        let name_end = name_bytes
            .iter()
            .rposition(|&b| b != b' ')
            .map(|idx| idx + 1)
            .unwrap_or(0);
        let ext_end = ext_bytes
            .iter()
            .rposition(|&b| b != b' ')
            .map(|idx| idx + 1)
            .unwrap_or(0);

        if name_end == 0 {
            return Err(StorageError::CorruptedDirectoryEntry);
        }

        let mut filename = String::with_capacity(12);
        for &b in &name_bytes[..name_end] {
            // First byte 0x05 replaces 0xE5 in Kanji systems
            let ch = if filename.is_empty() && b == 0x05 {
                0xE5
            } else {
                b
            };
            filename.push(ch as char);
        }

        if ext_end > 0 {
            filename.push('.');
            for &b in &ext_bytes[..ext_end] {
                filename.push(b as char);
            }
        }

        // Starting cluster = (high_16 << 16) | low_16
        let cluster_high = u16::from_le_bytes([raw[20], raw[21]]) as u32;
        let cluster_low = u16::from_le_bytes([raw[26], raw[27]]) as u32;
        let start_cluster = (cluster_high << 16) | cluster_low;

        // File size in bytes (32-bit LE)
        let file_size = u32::from_le_bytes([raw[28], raw[29], raw[30], raw[31]]);

        Ok(Self {
            filename,
            file_size,
            start_cluster,
            is_directory,
            attributes,
        })
    }

    /// Computes the starting physical LBA sector for this file or directory entry.
    #[inline(always)]
    pub fn lba_sector(&self, boot_record: &Fat32BootRecord) -> u32 {
        boot_record.cluster_to_lba(self.start_cluster)
    }

    /// Computes the LBA sector address for an arbitrary cluster given FAT32 layout parameters.
    #[inline(always)]
    pub fn compute_cluster_lba(
        first_data_sector: u32,
        sectors_per_cluster: u8,
        cluster: u32,
    ) -> u32 {
        if cluster < 2 {
            first_data_sector
        } else {
            first_data_sector + (cluster - 2) * (sectors_per_cluster as u32)
        }
    }
}

/// Out-of-Core `.vslab` Swap Arena on eMMC `SMHC2` across a circular ring of LBA blocks.
///
/// Implements wear-leveling generation counters to ensure high-speed slicing and triangle
/// streaming does not prematurely exhaust individual eMMC flash write cycles.
pub struct VslabDiskRing {
    pub base_lba: u32,
    pub ring_capacity_blocks: u32,
    pub head_block_idx: u32,
    pub tail_block_idx: u32,
    pub used_blocks: u32,
    pub total_allocations: u64,
    pub generation_counters: Vec<u32>,
}

impl VslabDiskRing {
    pub const VSLAB_MAGIC: u32 = 0x5653_4C42; // "VSLB"

    /// Initializes a circular `.vslab` swap arena at `base_lba` with `ring_capacity_blocks` storage units.
    pub fn new(base_lba: u32, ring_capacity_blocks: u32) -> Self {
        let cap = ring_capacity_blocks.max(16) as usize;
        let generation_counters = vec![0u32; cap];

        Self {
            base_lba,
            ring_capacity_blocks: cap as u32,
            head_block_idx: 0,
            tail_block_idx: 0,
            used_blocks: 0,
            total_allocations: 0,
            generation_counters,
        }
    }

    /// Allocates `count` contiguous LBA blocks from the circular ring.
    ///
    /// Advances `head_block_idx` and increments the wear-leveling generation counter
    /// for every allocated block.
    pub fn allocate_blocks(&mut self, count: u32) -> Result<u32, StorageError> {
        if count == 0 {
            return Ok(self.base_lba + self.head_block_idx);
        }
        // SECURITY (FW-13): count is media/caller-supplied; wrapping u32 math
        // here would bypass the capacity check and index out of bounds below.
        let used_after = self
            .used_blocks
            .checked_add(count)
            .ok_or(StorageError::ArenaOutOfSpace)?;
        if used_after > self.ring_capacity_blocks {
            return Err(StorageError::ArenaOutOfSpace);
        }

        let start_lba = self
            .base_lba
            .checked_add(self.head_block_idx)
            .ok_or(StorageError::ArenaOutOfSpace)?;

        for _ in 0..count {
            let idx = self.head_block_idx as usize;
            self.generation_counters[idx] = self.generation_counters[idx].wrapping_add(1);
            self.head_block_idx = (self.head_block_idx + 1) % self.ring_capacity_blocks;
        }

        self.used_blocks += count;
        self.total_allocations = self.total_allocations.wrapping_add(count as u64);

        Ok(start_lba)
    }

    /// Releases `count` blocks from `tail_block_idx`.
    pub fn free_blocks(&mut self, count: u32) -> Result<(), StorageError> {
        if count > self.used_blocks {
            return Err(StorageError::InvalidBlockIndex);
        }

        self.tail_block_idx = (self.tail_block_idx + count) % self.ring_capacity_blocks;
        self.used_blocks -= count;
        Ok(())
    }

    /// Returns wear-leveling statistics `(min_generation, max_generation, total_writes)`.
    pub fn wear_statistics(&self) -> (u32, u32, u64) {
        let mut min_gen = u32::MAX;
        let mut max_gen = 0u32;
        for &gen in &self.generation_counters {
            if gen < min_gen {
                min_gen = gen;
            }
            if gen > max_gen {
                max_gen = gen;
            }
        }
        if self.generation_counters.is_empty() {
            min_gen = 0;
        }
        (min_gen, max_gen, self.total_allocations)
    }

    /// Returns the generation count for a specific block relative to `base_lba`.
    pub fn get_block_generation(&self, block_offset: u32) -> Result<u32, StorageError> {
        if block_offset >= self.ring_capacity_blocks {
            return Err(StorageError::InvalidBlockIndex);
        }
        Ok(self.generation_counters[block_offset as usize])
    }

    /// Formats a 512-byte `.vslab` metadata sector header stamped with the wear-leveling generation.
    pub fn create_vslab_header(
        &self,
        slab_id: u32,
        triangle_count: u32,
        crc32c: u32,
        block_offset: u32,
    ) -> [u8; SECTOR_SIZE] {
        let gen = self.get_block_generation(block_offset).unwrap_or(0);
        let mut hdr = [0u8; SECTOR_SIZE];
        hdr[0..4].copy_from_slice(&Self::VSLAB_MAGIC.to_le_bytes());
        hdr[4..8].copy_from_slice(&slab_id.to_le_bytes());
        hdr[8..12].copy_from_slice(&triangle_count.to_le_bytes());
        hdr[12..16].copy_from_slice(&crc32c.to_le_bytes());
        hdr[16..20].copy_from_slice(&gen.to_le_bytes());
        hdr
    }
}
