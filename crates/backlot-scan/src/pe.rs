use crate::ScanError;

pub const IMAGE_SCN_CNT_CODE: u32 = 0x0000_0020;
pub const IMAGE_SCN_MEM_EXECUTE: u32 = 0x2000_0000;
pub const IMAGE_SCN_MEM_READ: u32 = 0x4000_0000;
pub const IMAGE_SCN_MEM_WRITE: u32 = 0x8000_0000;

/// Parsed PE32+ section header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeSection {
    pub name: String,
    pub virtual_address: u32,
    pub virtual_size: u32,
    pub raw_offset: u32,
    pub raw_size: u32,
    pub characteristics: u32,
}

impl PeSection {
    pub const fn is_executable(&self) -> bool {
        (self.characteristics & (IMAGE_SCN_MEM_EXECUTE | IMAGE_SCN_CNT_CODE)) != 0
    }

    pub const fn is_readable(&self) -> bool {
        (self.characteristics & IMAGE_SCN_MEM_READ) != 0
    }

    pub const fn is_writable(&self) -> bool {
        (self.characteristics & IMAGE_SCN_MEM_WRITE) != 0
    }

    pub const fn mapped_len(&self) -> u32 {
        if self.virtual_size > 0 {
            self.virtual_size
        } else {
            self.raw_size
        }
    }
}

/// Zero-copy view over an on-disk or memory-mapped PE32+ image.
#[derive(Debug, Clone)]
pub struct PeImageView<'a> {
    pub bytes: &'a [u8],
    pub is_mapped: bool,
    pub image_base: u64,
    pub entry_point_rva: u32,
    pub time_date_stamp: u32,
    pub size_of_image: u32,
    pub size_of_headers: u32,
    pub sections: Vec<PeSection>,
}

impl<'a> PeImageView<'a> {
    pub fn parse(image: &'a [u8], is_mapped: bool) -> Result<Self, ScanError> {
        if image.len() < 0x40 || &image[0..2] != b"MZ" {
            return Err(ScanError::InvalidPe("missing MZ header"));
        }
        let e_lfanew = u32::from_le_bytes([image[0x3c], image[0x3d], image[0x3e], image[0x3f]]) as usize;
        let coff = e_lfanew
            .checked_add(4)
            .ok_or(ScanError::InvalidPe("e_lfanew overflow"))?;
        let opt = coff
            .checked_add(20)
            .ok_or(ScanError::InvalidPe("COFF header overflow"))?;
        let opt_min_end = opt
            .checked_add(0x40)
            .ok_or(ScanError::InvalidPe("optional header overflow"))?;
        if opt_min_end > image.len() {
            return Err(ScanError::InvalidPe("truncated NT headers"));
        }
        if &image[e_lfanew..coff] != b"PE\0\0" {
            return Err(ScanError::InvalidPe("missing PE\\0\\0 signature"));
        }

        let num_sections = u16::from_le_bytes([image[coff + 2], image[coff + 3]]) as usize;
        let time_date_stamp =
            u32::from_le_bytes([image[coff + 4], image[coff + 5], image[coff + 6], image[coff + 7]]);
        let size_of_optional_header =
            u16::from_le_bytes([image[coff + 16], image[coff + 17]]) as usize;
        if size_of_optional_header < 0x40 {
            return Err(ScanError::InvalidPe("SizeOfOptionalHeader too small"));
        }
        let magic = u16::from_le_bytes([image[opt], image[opt + 1]]);
        if magic != 0x020b {
            return Err(ScanError::InvalidPe("not a PE32+ image (Magic != 0x20b)"));
        }

        let entry_point_rva =
            u32::from_le_bytes([image[opt + 16], image[opt + 17], image[opt + 18], image[opt + 19]]);
        let image_base = u64::from_le_bytes([
            image[opt + 24],
            image[opt + 25],
            image[opt + 26],
            image[opt + 27],
            image[opt + 28],
            image[opt + 29],
            image[opt + 30],
            image[opt + 31],
        ]);
        let size_of_image = u32::from_le_bytes([
            image[opt + 0x38],
            image[opt + 0x39],
            image[opt + 0x3a],
            image[opt + 0x3b],
        ]);
        let size_of_headers = u32::from_le_bytes([
            image[opt + 0x3c],
            image[opt + 0x3d],
            image[opt + 0x3e],
            image[opt + 0x3f],
        ]);

        let sec_table_start = opt
            .checked_add(size_of_optional_header)
            .ok_or(ScanError::InvalidPe("section table overflow"))?;
        let sec_table_bytes = num_sections
            .checked_mul(40)
            .ok_or(ScanError::InvalidPe("section count overflow"))?;
        let sec_table_end = sec_table_start
            .checked_add(sec_table_bytes)
            .ok_or(ScanError::InvalidPe("section table end overflow"))?;
        if sec_table_end > image.len() {
            return Err(ScanError::InvalidPe("truncated section headers"));
        }

        let mut sections = Vec::with_capacity(num_sections);
        for i in 0..num_sections {
            let off = sec_table_start + i * 40;
            let raw_name = &image[off..off + 8];
            let end_nul = raw_name.iter().position(|&b| b == 0).unwrap_or(8);
            let name = String::from_utf8_lossy(&raw_name[..end_nul]).into_owned();
            let virtual_size = u32::from_le_bytes([
                image[off + 8],
                image[off + 9],
                image[off + 10],
                image[off + 11],
            ]);
            let virtual_address = u32::from_le_bytes([
                image[off + 12],
                image[off + 13],
                image[off + 14],
                image[off + 15],
            ]);
            let raw_size = u32::from_le_bytes([
                image[off + 16],
                image[off + 17],
                image[off + 18],
                image[off + 19],
            ]);
            let raw_offset = u32::from_le_bytes([
                image[off + 20],
                image[off + 21],
                image[off + 22],
                image[off + 23],
            ]);
            let characteristics = u32::from_le_bytes([
                image[off + 36],
                image[off + 37],
                image[off + 38],
                image[off + 39],
            ]);
            sections.push(PeSection {
                name,
                virtual_address,
                virtual_size,
                raw_offset,
                raw_size,
                characteristics,
            });
        }

        Ok(Self {
            bytes: image,
            is_mapped,
            image_base,
            entry_point_rva,
            time_date_stamp,
            size_of_image,
            size_of_headers,
            sections,
        })
    }

    pub fn section_by_name(&self, name: &str) -> Option<&PeSection> {
        self.sections.iter().find(|s| s.name == name)
    }

    /// Override `image_base` with the live ASLR-relocated module base address when scanning
    /// an in-memory mapped process image.
    pub const fn with_runtime_image_base(mut self, runtime_base: u64) -> Self {
        if runtime_base != 0 {
            self.image_base = runtime_base;
        }
        self
    }

    /// Translate an RVA to an index into `self.bytes`.
    pub fn rva_to_offset(&self, rva: u32) -> Option<usize> {
        if self.is_mapped {
            let idx = rva as usize;
            return (idx < self.bytes.len()).then_some(idx);
        }
        if rva < self.size_of_headers {
            let idx = rva as usize;
            return (idx < self.bytes.len()).then_some(idx);
        }
        for sec in &self.sections {
            let span = sec.mapped_len().max(sec.raw_size);
            if rva >= sec.virtual_address && rva < sec.virtual_address.saturating_add(span) {
                let delta = rva - sec.virtual_address;
                if delta < sec.raw_size {
                    let off = (sec.raw_offset as usize).checked_add(delta as usize)?;
                    if off < self.bytes.len() {
                        return Some(off);
                    }
                }
            }
        }
        None
    }

    /// Translate an index in `self.bytes` back to its RVA.
    pub fn offset_to_rva(&self, offset: usize) -> Option<u32> {
        if self.is_mapped {
            return u32::try_from(offset).ok();
        }
        let off_u32 = u32::try_from(offset).ok()?;
        if off_u32 < self.size_of_headers {
            return Some(off_u32);
        }
        for sec in &self.sections {
            if off_u32 >= sec.raw_offset && off_u32 < sec.raw_offset.saturating_add(sec.raw_size)
            {
                return Some(sec.virtual_address + (off_u32 - sec.raw_offset));
            }
        }
        None
    }

    /// Return the byte slice and starting RVA for `sec`.
    pub fn section_slice(&self, sec: &PeSection) -> Option<(u32, &'a [u8])> {
        if self.is_mapped {
            let start = sec.virtual_address as usize;
            let len = sec.mapped_len() as usize;
            let end = start.checked_add(len)?.min(self.bytes.len());
            if start < end {
                return Some((sec.virtual_address, &self.bytes[start..end]));
            }
            return None;
        }
        let start = sec.raw_offset as usize;
        let len = sec.raw_size as usize;
        let end = start.checked_add(len)?.min(self.bytes.len());
        if start < end {
            Some((sec.virtual_address, &self.bytes[start..end]))
        } else {
            None
        }
    }

    pub fn read_u32_at_rva(&self, rva: u32) -> Option<u32> {
        let off = self.rva_to_offset(rva)?;
        let end = off.checked_add(4)?;
        if end > self.bytes.len() {
            return None;
        }
        Some(u32::from_le_bytes([
            self.bytes[off],
            self.bytes[off + 1],
            self.bytes[off + 2],
            self.bytes[off + 3],
        ]))
    }

    pub fn read_i32_at_rva(&self, rva: u32) -> Option<i32> {
        self.read_u32_at_rva(rva).map(|u| u as i32)
    }

    pub fn read_u64_at_rva(&self, rva: u32) -> Option<u64> {
        let off = self.rva_to_offset(rva)?;
        let end = off.checked_add(8)?;
        if end > self.bytes.len() {
            return None;
        }
        Some(u64::from_le_bytes([
            self.bytes[off],
            self.bytes[off + 1],
            self.bytes[off + 2],
            self.bytes[off + 3],
            self.bytes[off + 4],
            self.bytes[off + 5],
            self.bytes[off + 6],
            self.bytes[off + 7],
        ]))
    }

    pub fn read_cstr_at_rva(&self, rva: u32, max_len: usize) -> Option<String> {
        let off = self.rva_to_offset(rva)?;
        let end = off.saturating_add(max_len).min(self.bytes.len());
        let slice = &self.bytes[off..end];
        let nul = slice.iter().position(|&b| b == 0)?;
        Some(String::from_utf8_lossy(&slice[..nul]).into_owned())
    }
}
