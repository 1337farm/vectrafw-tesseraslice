//! Strict, dependency-free VIRC decoding (VPB1 byte planes and VPB3 columnar
//! blocks) for standalone Rust audit tools. Every decode returns the canonical
//! 108-byte packet payloads, so downstream audits do not care which codec the
//! container stored.

const HEADER_SIZE: usize = 24;
const LAYER_ENTRY_SIZE: usize = 32;
const BLOCK_HEADER_SIZE: usize = 16;
const PAYLOAD_SIZE: usize = 108;
const FOOTER_SIZE: usize = 8;
const VPB3_WORD_COUNT: usize = 27;
const VPB3_MODE_CONST_WORD: u8 = 0x00;
const VPB3_MODE_PALETTE_U8: u8 = 0x10;
const VPB3_MODE_RUNSPAN_PAL_U16: u8 = 0x20;
const VPB3_MODE_RUNSPAN_PAL_U32: u8 = 0x21;
const VPB3_MODE_BYTE_RUNSPAN_U16: u8 = 0x30;
const VPB3_MODE_BYTE_RUNSPAN_U32: u8 = 0x31;
const VPB3_MODE_OMITTED_CRC: u8 = 0x40;
/// Hard cap on declared packets for codec 3 (its blocks are variable length, so
/// the fixed-size bound used for VPB1 cannot apply).
const VPB3_MAX_PACKETS: usize = 16_000_000;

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
    Ok(u16::from_le_bytes([bytes[0], bytes[1]]))
}

fn read_u32(data: &[u8], offset: usize) -> Result<u32, String> {
    let bytes = data
        .get(offset..offset + 4)
        .ok_or_else(|| "truncated VIRC u32".to_string())?;
    Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

fn read_u32_payload(payload: &[u8], cursor: &mut usize) -> Result<u32, String> {
    let v = read_u32(payload, *cursor)?;
    *cursor += 4;
    Ok(v)
}

fn read_run_start(
    starts: &[u8],
    run: usize,
    is_u16: bool,
    _what: &str,
) -> Result<usize, String> {
    if is_u16 {
        let off = run * 2;
        Ok(u16::from_le_bytes([starts[off], starts[off + 1]]) as usize)
    } else {
        let off = run * 4;
        Ok(u32::from_le_bytes([
            starts[off],
            starts[off + 1],
            starts[off + 2],
            starts[off + 3],
        ]) as usize)
    }
}

/// Decodes one VPB3 block payload into `count` canonical 108-byte packets.
fn decode_vpb3_payload(payload: &[u8], count: usize) -> Result<Vec<[u8; PAYLOAD_SIZE]>, String> {
    if count == 0 {
        return if payload.is_empty() {
            Ok(Vec::new())
        } else {
            Err("VPB3 payload for an empty block".to_string())
        };
    }
    if payload.len() < VPB3_WORD_COUNT {
        return Err("truncated VPB3 payload modes".to_string());
    }
    let modes = &payload[..VPB3_WORD_COUNT];
    let mut raws = vec![[0u8; PAYLOAD_SIZE]; count];
    let mut cursor = VPB3_WORD_COUNT;
    let mut omitted_crc = false;

    for w in 0..VPB3_WORD_COUNT {
        let base = w * 4;
        let mode = modes[w];
        match mode {
            VPB3_MODE_OMITTED_CRC => {
                if w != 26 {
                    return Err(format!("VPB3 omitted-CRC mode on word {w}"));
                }
                omitted_crc = true;
            }
            VPB3_MODE_CONST_WORD => {
                let bytes = payload
                    .get(cursor..cursor + 4)
                    .ok_or_else(|| "truncated VPB3 const word".to_string())?;
                for raw in &mut raws {
                    raw[base..base + 4].copy_from_slice(bytes);
                }
                cursor += 4;
            }
            0x01..=0x0F => {
                for b in 0..4 {
                    if (mode & (1u8 << b)) != 0 {
                        let src = payload
                            .get(cursor..cursor + count)
                            .ok_or_else(|| "truncated VPB3 byte plane".to_string())?;
                        for (raw, &v) in raws.iter_mut().zip(src) {
                            raw[base + b] = v;
                        }
                        cursor += count;
                    } else {
                        let v = *payload
                            .get(cursor)
                            .ok_or_else(|| "truncated VPB3 byte const".to_string())?;
                        for raw in &mut raws {
                            raw[base + b] = v;
                        }
                        cursor += 1;
                    }
                }
            }
            VPB3_MODE_PALETTE_U8 => {
                let pal_len = *payload
                    .get(cursor)
                    .ok_or_else(|| "truncated VPB3 palette length".to_string())? as usize
                    + 1;
                cursor += 1;
                let pal_start = cursor;
                let pal_end = pal_start
                    .checked_add(pal_len * 4)
                    .ok_or_else(|| "VPB3 palette overflow".to_string())?;
                if pal_end + count > payload.len() {
                    return Err("truncated VPB3 palette block".to_string());
                }
                let indices = &payload[pal_end..pal_end + count];
                for (raw, &idx) in raws.iter_mut().zip(indices) {
                    let idx = idx as usize;
                    if idx >= pal_len {
                        return Err("VPB3 palette index out of range".to_string());
                    }
                    let e = pal_start + idx * 4;
                    raw[base..base + 4].copy_from_slice(&payload[e..e + 4]);
                }
                cursor = pal_end + count;
            }
            VPB3_MODE_RUNSPAN_PAL_U16 | VPB3_MODE_RUNSPAN_PAL_U32 => {
                let is_u16 = mode == VPB3_MODE_RUNSPAN_PAL_U16;
                let idx_sz = if is_u16 { 2 } else { 4 };
                let pal_len = *payload
                    .get(cursor)
                    .ok_or_else(|| "truncated VPB3 runspan length".to_string())? as usize
                    + 1;
                let run_count = read_u32_payload(payload, &mut (cursor + 1))? as usize;
                cursor += 5;
                let pal_start = cursor;
                let starts_start = pal_start
                    .checked_add(pal_len * 4)
                    .ok_or_else(|| "VPB3 runspan palette overflow".to_string())?;
                let starts_len = run_count
                    .checked_mul(idx_sz)
                    .ok_or_else(|| "VPB3 runspan starts overflow".to_string())?;
                let vals_start = starts_start
                    .checked_add(starts_len)
                    .ok_or_else(|| "VPB3 runspan starts overflow".to_string())?;
                let vals_end = vals_start
                    .checked_add(run_count)
                    .ok_or_else(|| "VPB3 runspan values overflow".to_string())?;
                if vals_end > payload.len() {
                    return Err("truncated VPB3 runspan block".to_string());
                }
                let starts = &payload[starts_start..vals_start];
                let vals = &payload[vals_start..vals_end];
                if run_count == 0 || read_run_start(starts, 0, is_u16, "pal")? != 0 {
                    return Err("VPB3 runspan must start at packet 0".to_string());
                }
                for r in 0..run_count {
                    let s = read_run_start(starts, r, is_u16, "pal")?;
                    let e = if r + 1 < run_count {
                        read_run_start(starts, r + 1, is_u16, "pal")?
                    } else {
                        count
                    };
                    if s > e || e > count {
                        return Err("VPB3 runspan range out of order".to_string());
                    }
                    let pal_idx = vals[r] as usize;
                    if pal_idx >= pal_len {
                        return Err("VPB3 palette index out of range".to_string());
                    }
                    let pe = pal_start + pal_idx * 4;
                    for raw in &mut raws[s..e] {
                        raw[base..base + 4].copy_from_slice(&payload[pe..pe + 4]);
                    }
                }
                cursor = vals_end;
            }
            VPB3_MODE_BYTE_RUNSPAN_U16 | VPB3_MODE_BYTE_RUNSPAN_U32 => {
                let is_u16 = mode == VPB3_MODE_BYTE_RUNSPAN_U16;
                let idx_sz = if is_u16 { 2 } else { 4 };
                let sub = *payload
                    .get(cursor)
                    .ok_or_else(|| "truncated VPB3 byte-runspan submode".to_string())?;
                cursor += 1;
                for b in 0..4 {
                    let is_c = (sub & (1u8 << b)) != 0;
                    let is_r = (sub & (1u8 << (4 + b))) != 0;
                    if is_c && is_r {
                        return Err("VPB3 byte-runspan submode is both const and runs".to_string());
                    }
                    if is_c {
                        let v = *payload
                            .get(cursor)
                            .ok_or_else(|| "truncated VPB3 byte const".to_string())?;
                        for raw in &mut raws {
                            raw[base + b] = v;
                        }
                        cursor += 1;
                    } else if is_r {
                        let run_count = read_u32_payload(payload, &mut cursor)? as usize;
                        let starts_len = run_count
                            .checked_mul(idx_sz)
                            .ok_or_else(|| "VPB3 byte-runspan starts overflow".to_string())?;
                        let starts_end = cursor
                            .checked_add(starts_len)
                            .ok_or_else(|| "VPB3 byte-runspan starts overflow".to_string())?;
                        let vals_end = starts_end
                            .checked_add(run_count)
                            .ok_or_else(|| "VPB3 byte-runspan values overflow".to_string())?;
                        if vals_end > payload.len() {
                            return Err("truncated VPB3 byte-runspan block".to_string());
                        }
                        let starts = &payload[cursor..starts_end];
                        let vals = &payload[starts_end..vals_end];
                        if run_count == 0 || read_run_start(starts, 0, is_u16, "byte")? != 0 {
                            return Err("VPB3 byte-runspan must start at packet 0".to_string());
                        }
                        for r in 0..run_count {
                            let s = read_run_start(starts, r, is_u16, "byte")?;
                            let e = if r + 1 < run_count {
                                read_run_start(starts, r + 1, is_u16, "byte")?
                            } else {
                                count
                            };
                            if s > e || e > count {
                                return Err("VPB3 byte-runspan range out of order".to_string());
                            }
                            let v = vals[r];
                            for raw in &mut raws[s..e] {
                                raw[base + b] = v;
                            }
                        }
                        cursor = vals_end;
                    } else {
                        let src = payload
                            .get(cursor..cursor + count)
                            .ok_or_else(|| "truncated VPB3 byte plane".to_string())?;
                        for (raw, &v) in raws.iter_mut().zip(src) {
                            raw[base + b] = v;
                        }
                        cursor += count;
                    }
                }
            }
            _ => return Err(format!("invalid VPB3 mode 0x{mode:02x} on word {w}")),
        }
        if cursor > payload.len() {
            return Err("truncated VPB3 payload".to_string());
        }
    }
    if cursor != payload.len() {
        return Err("trailing data in VPB3 payload".to_string());
    }
    for raw in &mut raws {
        let stored = u32::from_le_bytes([raw[104], raw[105], raw[106], raw[107]]);
        if omitted_crc {
            let crc = crc32c(&raw[..104]);
            raw[104..108].copy_from_slice(&crc.to_le_bytes());
        } else if crc32c(&raw[..104]) != stored {
            return Err("packet CRC32C mismatch in VPB3 block".to_string());
        }
    }
    Ok(raws)
}

/// Validates one complete VIRC (codec 1 = VPB1 byte planes, codec 3 = VPB3
/// columnar blocks) and reconstructs every 108-byte packet.
/// Empty layers have table entries but no packet block. No other codec is accepted.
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
    if codec != 1 && codec != 3 {
        return Err(format!(
            "unsupported VIRC packet codec {codec}; expected VPB1 codec 1 or VPB3 codec 3"
        ));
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
    if codec == 1 {
        if packet_count > (footer_offset - table_end) / PAYLOAD_SIZE {
            return Err("VIRC packet count exceeds the packet area".to_string());
        }
    } else if packet_count > VPB3_MAX_PACKETS {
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
            .ok_or_else(|| "packet block header offset overflow".to_string())?;
        if payload_offset > footer_offset {
            return Err("truncated packet block header".to_string());
        }
        let magic: &[u8] = if codec == 1 { b"VPB1" } else { b"VPB3" };
        if &data[cursor..cursor + 4] != magic {
            return Err(format!(
                "invalid {} magic for layer {layer}",
                if codec == 1 { "VPB1" } else { "VPB3" }
            ));
        }
        if read_u32(data, cursor + 4)? as usize != count {
            return Err(format!(
                "{} count mismatch for layer {layer}",
                if codec == 1 { "VPB1" } else { "VPB3" }
            ));
        }
        let encoded_len = if codec == 1 {
            count
                .checked_mul(PAYLOAD_SIZE)
                .ok_or_else(|| "VPB1 payload length overflow".to_string())?
        } else {
            read_u32(data, cursor + 8)? as usize
        };
        if codec == 1 && read_u32(data, cursor + 8)? as usize != encoded_len {
            return Err(format!("VPB1 length mismatch for layer {layer}"));
        }
        let payload_end = payload_offset
            .checked_add(encoded_len)
            .ok_or_else(|| "packet payload offset overflow".to_string())?;
        if payload_end > footer_offset {
            return Err("truncated packet payload".to_string());
        }
        if read_u32(data, cursor + 12)? != crc32c(&data[payload_offset..payload_end]) {
            return Err(format!(
                "{} payload CRC32C mismatch for layer {layer}",
                if codec == 1 { "VPB1" } else { "VPB3" }
            ));
        }

        if codec == 1 {
            for packet_index in 0..count {
                let mut packet = [0u8; PAYLOAD_SIZE];
                for (byte_index, output) in packet.iter_mut().enumerate() {
                    *output = data[payload_offset + byte_index * count + packet_index];
                }
                let stored_packet_crc =
                    u32::from_le_bytes([packet[104], packet[105], packet[106], packet[107]]);
                if crc32c(&packet[..104]) != stored_packet_crc {
                    return Err(format!(
                        "packet CRC32C mismatch at global packet {}",
                        first_packet + packet_index
                    ));
                }
                packets.push(packet);
            }
        } else {
            let decoded = decode_vpb3_payload(&data[payload_offset..payload_end], count)
                .map_err(|e| format!("{e} (layer {layer})"))?;
            packets.extend(decoded);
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
