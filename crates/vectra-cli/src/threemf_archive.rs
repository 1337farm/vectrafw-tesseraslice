//! Bounded OPC/ZIP extraction for host-side 3MF ingestion.
//!
//! This module deliberately lives in `vectra-cli`: archive and DEFLATE support
//! must not become firmware or `no_std` slicer dependencies.

const EOCD_SIGNATURE: u32 = 0x0605_4b50;
const CENTRAL_SIGNATURE: u32 = 0x0201_4b50;
const LOCAL_SIGNATURE: u32 = 0x0403_4b50;
const MAX_XML_BYTES: usize = 256 * 1024 * 1024;
const DEFAULT_MODEL_PART: &str = "3D/3dmodel.model";

#[derive(Clone, Copy)]
struct Entry<'a> {
    name: &'a str,
    flags: u16,
    method: u16,
    crc32: u32,
    compressed_size: usize,
    uncompressed_size: usize,
    local_offset: usize,
}

fn u16_at(bytes: &[u8], offset: usize) -> Result<u16, &'static str> {
    let raw = bytes
        .get(offset..offset + 2)
        .ok_or("Truncated 3MF ZIP record")?;
    Ok(u16::from_le_bytes([raw[0], raw[1]]))
}

fn u32_at(bytes: &[u8], offset: usize) -> Result<u32, &'static str> {
    let raw = bytes
        .get(offset..offset + 4)
        .ok_or("Truncated 3MF ZIP record")?;
    Ok(u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]))
}

fn usize_field(bytes: &[u8], offset: usize) -> Result<usize, &'static str> {
    let value = u32_at(bytes, offset)?;
    if value == u32::MAX {
        return Err("ZIP64 3MF archives are unsupported");
    }
    Ok(value as usize)
}

fn entries(bytes: &[u8]) -> Result<Vec<Entry<'_>>, &'static str> {
    if bytes.len() < 22 {
        return Err("Truncated 3MF ZIP directory");
    }
    let search_start = bytes.len().saturating_sub(22 + 65_535);
    let eocd = (search_start..=bytes.len() - 22)
        .rev()
        .find(|&offset| u32_at(bytes, offset) == Ok(EOCD_SIGNATURE))
        .ok_or("Missing 3MF ZIP end record")?;
    if u16_at(bytes, eocd + 4)? != 0
        || u16_at(bytes, eocd + 6)? != 0
        || u16_at(bytes, eocd + 20)? as usize != bytes.len() - eocd - 22
    {
        return Err("Multi-disk or trailing-data 3MF ZIP is unsupported");
    }
    let count = u16_at(bytes, eocd + 10)? as usize;
    if count == u16::MAX as usize || u16_at(bytes, eocd + 8)? as usize != count {
        return Err("Multi-disk or ZIP64 3MF archives are unsupported");
    }
    let directory_size = usize_field(bytes, eocd + 12)?;
    let mut cursor = usize_field(bytes, eocd + 16)?;
    if cursor.checked_add(directory_size) != Some(eocd) {
        return Err("Invalid 3MF ZIP central-directory bounds");
    }

    let mut entries = Vec::with_capacity(count);
    for _ in 0..count {
        if u32_at(bytes, cursor)? != CENTRAL_SIGNATURE {
            return Err("Invalid 3MF ZIP central entry");
        }
        let name_len = u16_at(bytes, cursor + 28)? as usize;
        let extra_len = u16_at(bytes, cursor + 30)? as usize;
        let comment_len = u16_at(bytes, cursor + 32)? as usize;
        let record_len = 46usize
            .checked_add(name_len)
            .and_then(|n| n.checked_add(extra_len))
            .and_then(|n| n.checked_add(comment_len))
            .ok_or("3MF ZIP entry length overflow")?;
        let end = cursor
            .checked_add(record_len)
            .filter(|&end| end <= bytes.len())
            .ok_or("Truncated 3MF ZIP central entry")?;
        if u16_at(bytes, cursor + 34)? != 0 {
            return Err("Multi-disk 3MF archives are unsupported");
        }
        let name_bytes = &bytes[cursor + 46..cursor + 46 + name_len];
        let name = std::str::from_utf8(name_bytes).map_err(|_| "Non-UTF8 3MF part name")?;
        validate_part_name(name)?;
        entries.push(Entry {
            name,
            flags: u16_at(bytes, cursor + 8)?,
            method: u16_at(bytes, cursor + 10)?,
            crc32: u32_at(bytes, cursor + 16)?,
            compressed_size: usize_field(bytes, cursor + 20)?,
            uncompressed_size: usize_field(bytes, cursor + 24)?,
            local_offset: usize_field(bytes, cursor + 42)?,
        });
        cursor = end;
    }
    if cursor != eocd {
        return Err("Unexpected 3MF ZIP central-directory data");
    }
    Ok(entries)
}

fn validate_part_name(name: &str) -> Result<(), &'static str> {
    if name.is_empty()
        || name.len() > 4096
        || name.starts_with('/')
        || name.starts_with('\\')
        || name.contains('\\')
        || name.split('/').any(|part| part == "..")
    {
        return Err("Unsafe 3MF part name");
    }
    Ok(())
}

fn entry_data<'a>(bytes: &'a [u8], entry: Entry<'_>) -> Result<&'a [u8], &'static str> {
    if entry.flags & 1 != 0 {
        return Err("Encrypted 3MF entries are unsupported");
    }
    let offset = entry.local_offset;
    if u32_at(bytes, offset)? != LOCAL_SIGNATURE {
        return Err("Invalid 3MF ZIP local entry");
    }
    let name_len = u16_at(bytes, offset + 26)? as usize;
    let extra_len = u16_at(bytes, offset + 28)? as usize;
    if u16_at(bytes, offset + 6)? != entry.flags
        || u16_at(bytes, offset + 8)? != entry.method
        || bytes.get(offset + 30..offset + 30 + name_len) != Some(entry.name.as_bytes())
    {
        return Err("3MF ZIP local/central entry mismatch");
    }
    let start = offset
        .checked_add(30)
        .and_then(|n| n.checked_add(name_len))
        .and_then(|n| n.checked_add(extra_len))
        .ok_or("3MF entry offset overflow")?;
    let end = start
        .checked_add(entry.compressed_size)
        .filter(|&end| end <= bytes.len())
        .ok_or("Truncated 3MF compressed entry")?;
    Ok(&bytes[start..end])
}

fn crc32_ieee(bytes: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    for &byte in bytes {
        crc ^= byte as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xedb8_8320 & mask);
        }
    }
    !crc
}

fn extract_entry(bytes: &[u8], entry: Entry<'_>) -> Result<Vec<u8>, &'static str> {
    if entry.uncompressed_size == 0 || entry.uncompressed_size > MAX_XML_BYTES {
        return Err("3MF XML part is empty or too large");
    }
    let compressed = entry_data(bytes, entry)?;
    let output = match entry.method {
        0 => {
            if entry.compressed_size != entry.uncompressed_size {
                return Err("Invalid stored 3MF entry size");
            }
            compressed.to_vec()
        }
        8 => {
            miniz_oxide::inflate::decompress_to_vec_with_limit(compressed, entry.uncompressed_size)
                .map_err(|_| "Invalid DEFLATE stream in 3MF entry")?
        }
        _ => return Err("Unsupported 3MF compression method"),
    };
    if output.len() != entry.uncompressed_size || crc32_ieee(&output) != entry.crc32 {
        return Err("3MF entry size or CRC32 mismatch");
    }
    Ok(output)
}

fn relationship_target(xml: &[u8]) -> Result<String, &'static str> {
    let text = std::str::from_utf8(xml).map_err(|_| "Invalid OPC relationships XML")?;
    let mut found: Option<&str> = None;
    for tag in text.split('<').skip(1) {
        if !tag.starts_with("Relationship ") {
            continue;
        }
        let is_model = attribute(tag, "Type")
            .map(|value| value.ends_with("/3dmodel"))
            .unwrap_or(false);
        if !is_model {
            continue;
        }
        if attribute(tag, "TargetMode") == Some("External") {
            return Err("External 3MF model relationships are unsupported");
        }
        let target = attribute(tag, "Target").ok_or("Missing 3MF relationship target")?;
        let target = target.trim_start_matches('/');
        validate_part_name(target)?;
        found = Some(target);
        break;
    }
    found
        .map(str::to_string)
        .ok_or("No 3MF model relationship found")
}

fn attribute<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    for (start, _) in tag.match_indices(name) {
        if !tag[..start]
            .chars()
            .next_back()
            .map(char::is_whitespace)
            .unwrap_or(false)
        {
            continue;
        }
        let rest = tag[start + name.len()..].trim_start();
        let rest = rest.strip_prefix('=')?.trim_start();
        let quote = rest.chars().next()?;
        if quote != '\'' && quote != '"' {
            continue;
        }
        let rest = &rest[1..];
        let end = rest.find(quote)?;
        return Some(&rest[..end]);
    }
    None
}

/// Extracts and authenticates the OPC root 3D model XML from a 3MF archive.
pub fn extract_model_xml(bytes: &[u8]) -> Result<Vec<u8>, &'static str> {
    let entries = entries(bytes)?;
    let model_name = if entries.iter().any(|entry| entry.name == DEFAULT_MODEL_PART) {
        DEFAULT_MODEL_PART.to_string()
    } else {
        let relationships = entries
            .iter()
            .find(|entry| entry.name == "_rels/.rels")
            .ok_or("Missing OPC root relationships")?;
        let xml = extract_entry(bytes, *relationships)?;
        relationship_target(&xml)?
    };
    let model = entries
        .iter()
        .find(|entry| entry.name == model_name)
        .ok_or("Missing 3MF model part")?;
    extract_entry(bytes, *model)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ieee_crc32_matches_standard_check_value() {
        assert_eq!(crc32_ieee(b"123456789"), 0xcbf4_3926);
    }

    #[test]
    fn relationship_rejects_external_model() {
        let xml = br#"<Relationships><Relationship Type="http://schemas.microsoft.com/3dmanufacturing/2013/01/3dmodel" Target="3D/3dmodel.model" TargetMode="External"/></Relationships>"#;
        assert!(relationship_target(xml).is_err());
    }

    #[test]
    fn part_names_reject_traversal() {
        assert!(validate_part_name("../3D/3dmodel.model").is_err());
        assert!(validate_part_name("3D/3dmodel.model").is_ok());
    }
}
