//! Strict, dependency-free VPB1 VIRC decoding for standalone Rust audit tools.

use std::convert::TryInto;

const HEADER_SIZE: usize = 24;
const LAYER_ENTRY_SIZE: usize = 32;
const BLOCK_HEADER_SIZE: usize = 16;
const PAYLOAD_SIZE: usize = 108;
const FOOTER_SIZE: usize = 8;

fn crc32c(bytes: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &byte in bytes {
        crc ^= byte as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0x82f6_3b78 & mask);
        }
    }
    !crc
}

fn read_u16(data: &[u8], offset: usize) -> Result<u16, String> {
    let bytes = data
        .get(offset..offset + 2)
        .ok_or_else(|| "truncated VIRC u16".to_string())?;
    Ok(u16::from_le_bytes(bytes.try_into().unwrap()))
}

fn read_u32(data: &[u8], offset: usize) -> Result<u32, String> {
    let bytes = data
        .get(offset..offset + 4)
        .ok_or_else(|| "truncated VIRC u32".to_string())?;
    Ok(u32::from_le_bytes(bytes.try_into().unwrap()))
}

/// Validates one complete codec-1 VIRC and reconstructs every 108-byte packet.
/// Empty layers have table entries but no VPB1 block. No other codec is accepted.
pub fn decode_vpb1_container(data: &[u8]) -> Result<Vec<[u8; PAYLOAD_SIZE]>, String> {
    if data.len() < HEADER_SIZE + FOOTER_SIZE {
        return Err("truncated VIRC header/footer".to_string());
    }
    if &data[..4] != b"VIRC" {
        return Err("invalid VIRC magic".to_string());
    }
    if read_u16(data, 4)? != 1 {
        return Err("unsupported VIRC version".to_string());
    }
    let codec = read_u16(data, 6)?;
    if codec != 1 {
        return Err(format!("unsupported VIRC packet codec {codec}; expected VPB1 codec 1"));
    }
    if read_u32(data, 16)? != crc32c(&data[..16]) {
        return Err("VIRC header CRC32C mismatch".to_string());
    }

    let footer_offset = data.len() - FOOTER_SIZE;
    if &data[footer_offset..footer_offset + 4] != b"VEND" {
        return Err("invalid VIRC footer magic".to_string());
    }
    if read_u32(data, footer_offset + 4)? != crc32c(&data[..footer_offset + 4]) {
        return Err("VIRC footer CRC32C mismatch".to_string());
    }

    let layer_count = read_u32(data, 8)? as usize;
    let packet_count = read_u32(data, 12)? as usize;
    let table_bytes = layer_count
        .checked_mul(LAYER_ENTRY_SIZE)
        .ok_or_else(|| "VIRC layer-table length overflow".to_string())?;
    let table_end = HEADER_SIZE
        .checked_add(table_bytes)
        .ok_or_else(|| "VIRC layer-table offset overflow".to_string())?;
    if table_end > footer_offset {
        return Err("truncated VIRC layer table".to_string());
    }
    // Reject impossible declarations before allocating from an untrusted count.
    if packet_count > (footer_offset - table_end) / PAYLOAD_SIZE {
        return Err("VIRC packet count exceeds the packet area".to_string());
    }

    let mut packets = Vec::with_capacity(packet_count);
    let mut cursor = table_end;
    let mut next_packet = 0usize;
    for layer in 0..layer_count {
        let entry = HEADER_SIZE + layer * LAYER_ENTRY_SIZE;
        let first_packet = read_u32(data, entry + 4)? as usize;
        let count = read_u32(data, entry + 8)? as usize;
        let layer_end = first_packet
            .checked_add(count)
            .ok_or_else(|| "VIRC layer packet range overflow".to_string())?;
        if first_packet != next_packet || layer_end > packet_count {
            return Err(format!("invalid packet range for VIRC layer {layer}"));
        }
        next_packet = layer_end;
        if count == 0 {
            continue;
        }

        let payload_offset = cursor
            .checked_add(BLOCK_HEADER_SIZE)
            .ok_or_else(|| "VPB1 header offset overflow".to_string())?;
        if payload_offset > footer_offset {
            return Err("truncated VPB1 header".to_string());
        }
        if &data[cursor..cursor + 4] != b"VPB1" {
            return Err(format!("invalid VPB1 magic for layer {layer}"));
        }
        if read_u32(data, cursor + 4)? as usize != count {
            return Err(format!("VPB1 count mismatch for layer {layer}"));
        }
        let encoded_len = count
            .checked_mul(PAYLOAD_SIZE)
            .ok_or_else(|| "VPB1 payload length overflow".to_string())?;
        if read_u32(data, cursor + 8)? as usize != encoded_len {
            return Err(format!("VPB1 length mismatch for layer {layer}"));
        }
        let payload_end = payload_offset
            .checked_add(encoded_len)
            .ok_or_else(|| "VPB1 payload offset overflow".to_string())?;
        if payload_end > footer_offset {
            return Err("truncated VPB1 payload".to_string());
        }
        if read_u32(data, cursor + 12)? != crc32c(&data[payload_offset..payload_end]) {
            return Err(format!("VPB1 payload CRC32C mismatch for layer {layer}"));
        }

        for packet_index in 0..count {
            let mut packet = [0u8; PAYLOAD_SIZE];
            for (byte_index, output) in packet.iter_mut().enumerate() {
                *output = data[payload_offset + byte_index * count + packet_index];
            }
            let stored_packet_crc = u32::from_le_bytes(packet[104..108].try_into().unwrap());
            if crc32c(&packet[..104]) != stored_packet_crc {
                return Err(format!(
                    "packet CRC32C mismatch at global packet {}",
                    first_packet + packet_index
                ));
            }
            packets.push(packet);
        }
        cursor = payload_end;
    }
    if next_packet != packet_count {
        return Err("VIRC layer table does not cover the declared packets".to_string());
    }
    if cursor != footer_offset {
        return Err("trailing data in VIRC packet area".to_string());
    }
    Ok(packets)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn impossible_packet_count_is_rejected_before_allocation() {
        let mut data = Vec::new();
        data.extend_from_slice(b"VIRC");
        data.extend_from_slice(&1u16.to_le_bytes());
        data.extend_from_slice(&1u16.to_le_bytes());
        data.extend_from_slice(&0u32.to_le_bytes());
        data.extend_from_slice(&u32::MAX.to_le_bytes());
        let header_crc = crc32c(&data[..16]);
        data.extend_from_slice(&header_crc.to_le_bytes());
        data.extend_from_slice(&[0; 4]);
        data.extend_from_slice(b"VEND");
        let footer_crc = crc32c(&data);
        data.extend_from_slice(&footer_crc.to_le_bytes());

        let error = decode_vpb1_container(&data).unwrap_err();
        assert!(error.contains("packet count exceeds"), "{}", error);
    }
}
