//! Ethernet, IPv4, ICMP & Flashforge Legacy TCP `:8899` Protocol Server (`network_stack.rs`).
//!
//! Provides bare-metal `#![no_std]` network packet processing for the Allwinner T113-S3 EMAC
//! (10/100M Ethernet at `0x0450_0000`) and Realtek SDIO Wi-Fi (`SMHC1` at `0x0402_1000`):
//! - Ethernet II header framing (`0x0806` ARP, `0x0800` IPv4).
//! - Deterministic ARP request handling and reply generation.
//! - ICMP Echo Request (`ping`) processing and Echo Reply generation with RFC 1071 16-bit checksum.
//! - Flashforge Legacy TCP Port 8899 Control Protocol Server (used by OrcaSlicer and FlashPrint
//!   for direct Wi-Fi/LAN discovery, streaming native `.vir` uploads, and live machine telemetry).

extern crate alloc;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write;

/// EtherType constants for Ethernet II frames.
pub const ETHERTYPE_IPV4: u16 = 0x0800;
pub const ETHERTYPE_ARP: u16 = 0x0806;

/// IP Protocol numbers.
pub const IP_PROTO_ICMP: u8 = 1;
pub const IP_PROTO_TCP: u8 = 6;
pub const IP_PROTO_UDP: u8 = 17;

/// Flashforge ASCII Control TCP Port.
pub const FLASHFORGE_TCP_PORT_8899: u16 = 8899;

/// Computes the standard RFC 1071 16-bit ones'-complement checksum over a byte slice.
pub fn compute_ipv4_checksum(data: &[u8]) -> u16 {
    let mut sum = 0u32;
    let mut i = 0;
    while i + 1 < data.len() {
        let word = u16::from_be_bytes([data[i], data[i + 1]]) as u32;
        sum = sum.wrapping_add(word);
        i += 2;
    }
    if i < data.len() {
        let word = u16::from_be_bytes([data[i], 0]) as u32;
        sum = sum.wrapping_add(word);
    }
    while (sum >> 16) != 0 {
        sum = (sum & 0xFFFF) + (sum >> 16);
    }
    !(sum as u16)
}

/// Result of processing a raw ingress Ethernet frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FrameProcessingResult {
    /// Packet was filtered or not directed to this device.
    Ignored,
    /// Packet was too short or malformed.
    Malformed,
    /// An ARP reply was written to the output buffer.
    ArpReplyGenerated,
    /// An ICMP Echo Reply (ping reply) was written to the output buffer.
    IcmpEchoReplyGenerated,
    /// TCP packet received destined for the Flashforge :8899 port.
    TcpPort8899Payload {
        src_ip: [u8; 4],
        src_port: u16,
        payload_offset: usize,
        payload_len: usize,
    },
}

/// Bare-metal `#![no_std]` Ethernet II and IPv4 engine.
#[derive(Clone, Copy, Debug)]
pub struct EthernetIpv4Engine {
    pub printer_mac: [u8; 6],
    pub printer_ip: [u8; 4],
}

impl EthernetIpv4Engine {
    pub const fn new(printer_mac: [u8; 6], printer_ip: [u8; 4]) -> Self {
        Self {
            printer_mac,
            printer_ip,
        }
    }

    /// Processes an incoming Ethernet frame (`min 14 bytes`).
    ///
    /// Generates ARP replies and ICMP Echo Replies directly into `reply_out`.
    pub fn process_frame(&self, frame: &[u8], reply_out: &mut Vec<u8>) -> FrameProcessingResult {
        if frame.len() < 14 {
            return FrameProcessingResult::Malformed;
        }

        let dst_mac = [frame[0], frame[1], frame[2], frame[3], frame[4], frame[5]];
        let src_mac = [frame[6], frame[7], frame[8], frame[9], frame[10], frame[11]];
        let ethertype = u16::from_be_bytes([frame[12], frame[13]]);

        let is_broadcast = dst_mac == [0xFF; 6];
        let is_unicast_to_me = dst_mac == self.printer_mac;

        if !is_broadcast && !is_unicast_to_me {
            return FrameProcessingResult::Ignored;
        }

        match ethertype {
            ETHERTYPE_ARP => self.process_arp(&src_mac, &frame[14..], reply_out),
            ETHERTYPE_IPV4 => self.process_ipv4(&src_mac, &frame[14..], reply_out),
            _ => FrameProcessingResult::Ignored,
        }
    }

    fn process_arp(
        &self,
        eth_src_mac: &[u8; 6],
        arp_payload: &[u8],
        reply_out: &mut Vec<u8>,
    ) -> FrameProcessingResult {
        if arp_payload.len() < 28 {
            return FrameProcessingResult::Malformed;
        }

        let hw_type = u16::from_be_bytes([arp_payload[0], arp_payload[1]]);
        let proto_type = u16::from_be_bytes([arp_payload[2], arp_payload[3]]);
        let hw_size = arp_payload[4];
        let proto_size = arp_payload[5];
        let opcode = u16::from_be_bytes([arp_payload[6], arp_payload[7]]);

        if hw_type != 1 || proto_type != ETHERTYPE_IPV4 || hw_size != 6 || proto_size != 4 {
            return FrameProcessingResult::Ignored;
        }

        // Only handle ARP Requests (opcode == 1)
        if opcode != 1 {
            return FrameProcessingResult::Ignored;
        }

        let sender_mac = [
            arp_payload[8],
            arp_payload[9],
            arp_payload[10],
            arp_payload[11],
            arp_payload[12],
            arp_payload[13],
        ];
        let sender_ip = [
            arp_payload[14],
            arp_payload[15],
            arp_payload[16],
            arp_payload[17],
        ];
        let target_ip = [
            arp_payload[24],
            arp_payload[25],
            arp_payload[26],
            arp_payload[27],
        ];

        // Is the ARP request asking for our IP?
        if target_ip != self.printer_ip {
            return FrameProcessingResult::Ignored;
        }

        // Construct 42-byte ARP Reply (14 Eth + 28 ARP)
        reply_out.clear();
        reply_out.reserve(42);

        // Ethernet Header (14 bytes)
        reply_out.extend_from_slice(&sender_mac); // Dest MAC
        reply_out.extend_from_slice(&self.printer_mac); // Source MAC
        reply_out.extend_from_slice(&ETHERTYPE_ARP.to_be_bytes());

        // ARP Payload (28 bytes)
        reply_out.extend_from_slice(&1u16.to_be_bytes()); // HW Type: Ethernet
        reply_out.extend_from_slice(&ETHERTYPE_IPV4.to_be_bytes()); // Proto: IPv4
        reply_out.push(6); // HW Addr Size
        reply_out.push(4); // Proto Addr Size
        reply_out.extend_from_slice(&2u16.to_be_bytes()); // Opcode: ARP Reply (2)
        reply_out.extend_from_slice(&self.printer_mac); // Sender MAC
        reply_out.extend_from_slice(&self.printer_ip); // Sender IP
        reply_out.extend_from_slice(&sender_mac); // Target MAC
        reply_out.extend_from_slice(&sender_ip); // Target IP

        let _ = eth_src_mac;
        FrameProcessingResult::ArpReplyGenerated
    }

    fn process_ipv4(
        &self,
        eth_src_mac: &[u8; 6],
        ipv4_payload: &[u8],
        reply_out: &mut Vec<u8>,
    ) -> FrameProcessingResult {
        if ipv4_payload.len() < 20 {
            return FrameProcessingResult::Malformed;
        }

        let ver_ihl = ipv4_payload[0];
        let version = ver_ihl >> 4;
        let ihl = (ver_ihl & 0x0F) as usize * 4;
        if version != 4 || ihl < 20 || ipv4_payload.len() < ihl {
            return FrameProcessingResult::Malformed;
        }

        let total_len = u16::from_be_bytes([ipv4_payload[2], ipv4_payload[3]]) as usize;
        // SECURITY (FW-01): total_len is wire-supplied. Without this check a
        // packet with total_len < ihl reaches `&ipv4_payload[ihl..total_len]`
        // below with start > end -> slice panic (panic=abort -> remote DoS).
        if total_len < ihl || total_len < 20 || ipv4_payload.len() < total_len {
            return FrameProcessingResult::Malformed;
        }

        let protocol = ipv4_payload[9];
        let src_ip = [
            ipv4_payload[12],
            ipv4_payload[13],
            ipv4_payload[14],
            ipv4_payload[15],
        ];
        let dst_ip = [
            ipv4_payload[16],
            ipv4_payload[17],
            ipv4_payload[18],
            ipv4_payload[19],
        ];

        if dst_ip != self.printer_ip {
            return FrameProcessingResult::Ignored;
        }

        // 1. ICMP Echo Request (ping)
        if protocol == IP_PROTO_ICMP {
            let icmp_data = &ipv4_payload[ihl..total_len];
            if icmp_data.len() < 8 {
                return FrameProcessingResult::Malformed;
            }

            let icmp_type = icmp_data[0];
            let icmp_code = icmp_data[1];

            // Type 8 is Echo Request
            if icmp_type == 8 && icmp_code == 0 {
                return self.generate_icmp_echo_reply(eth_src_mac, &src_ip, icmp_data, reply_out);
            }
        }

        // 2. TCP Port 8899 Inspection
        if protocol == IP_PROTO_TCP {
            let tcp_data = &ipv4_payload[ihl..total_len];
            if tcp_data.len() < 20 {
                return FrameProcessingResult::Malformed;
            }

            let src_port = u16::from_be_bytes([tcp_data[0], tcp_data[1]]);
            let dst_port = u16::from_be_bytes([tcp_data[2], tcp_data[3]]);
            let tcp_offset = ((tcp_data[12] >> 4) as usize) * 4;

            if dst_port == FLASHFORGE_TCP_PORT_8899 && tcp_data.len() >= tcp_offset {
                let payload_len = tcp_data.len() - tcp_offset;
                // Absolute offset inside the initial full ethernet frame
                let payload_offset = 14 + ihl + tcp_offset;
                return FrameProcessingResult::TcpPort8899Payload {
                    src_ip,
                    src_port,
                    payload_offset,
                    payload_len,
                };
            }
        }

        FrameProcessingResult::Ignored
    }

    fn generate_icmp_echo_reply(
        &self,
        dest_mac: &[u8; 6],
        dest_ip: &[u8; 4],
        icmp_request_data: &[u8],
        reply_out: &mut Vec<u8>,
    ) -> FrameProcessingResult {
        let icmp_len = icmp_request_data.len();
        let ip_total_len = (20 + icmp_len) as u16;
        let total_frame_len = 14 + 20 + icmp_len;

        reply_out.clear();
        reply_out.reserve(total_frame_len);

        // 1. Ethernet Header (14 bytes)
        reply_out.extend_from_slice(dest_mac);
        reply_out.extend_from_slice(&self.printer_mac);
        reply_out.extend_from_slice(&ETHERTYPE_IPV4.to_be_bytes());

        // 2. IPv4 Header (20 bytes)
        let mut ip_hdr = [0u8; 20];
        ip_hdr[0] = 0x45; // Version 4, IHL 5 (20 bytes)
        ip_hdr[1] = 0x00; // DSCP / ECN
        ip_hdr[2..4].copy_from_slice(&ip_total_len.to_be_bytes());
        ip_hdr[4..6].copy_from_slice(&0x4321u16.to_be_bytes()); // Identification
        ip_hdr[6..8].copy_from_slice(&0x4000u16.to_be_bytes()); // Flags: Don't Fragment
        ip_hdr[8] = 64; // TTL
        ip_hdr[9] = IP_PROTO_ICMP; // Protocol: ICMP
        ip_hdr[10..12].copy_from_slice(&0u16.to_be_bytes()); // Checksum placeholder
        ip_hdr[12..16].copy_from_slice(&self.printer_ip); // Source IP
        ip_hdr[16..20].copy_from_slice(dest_ip); // Dest IP

        let ip_chk = compute_ipv4_checksum(&ip_hdr);
        ip_hdr[10..12].copy_from_slice(&ip_chk.to_be_bytes());
        reply_out.extend_from_slice(&ip_hdr);

        // 3. ICMP Echo Reply Payload
        let mut icmp_reply = Vec::with_capacity(icmp_len);
        icmp_reply.extend_from_slice(icmp_request_data);
        icmp_reply[0] = 0; // Type: 0 (Echo Reply)
        icmp_reply[1] = 0; // Code: 0
        icmp_reply[2] = 0; // Checksum placeholder
        icmp_reply[3] = 0;

        let icmp_chk = compute_ipv4_checksum(&icmp_reply);
        icmp_reply[2..4].copy_from_slice(&icmp_chk.to_be_bytes());

        reply_out.extend_from_slice(&icmp_reply);
        FrameProcessingResult::IcmpEchoReplyGenerated
    }
}

/// Action generated by the Flashforge Legacy TCP Server for Core 0.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FlashforgeAction {
    None,
    ControlAcquired,
    ControlReleased,
    UploadStarted {
        filename: String,
        size: usize,
    },
    UploadDataReceived {
        bytes_written: usize,
        total_received: usize,
    },
    UploadFinished {
        filename: String,
        size: usize,
    },
    StartPrint {
        filename: String,
    },
    CancelPrint,
}

/// Official Flashforge Legacy TCP Port 8899 ASCII Protocol Server.
///
/// Implements full protocol compatibility with OrcaSlicer and FlashPrint:
/// - `~M601 S1`: Take control lock (returns `Control Success V2.1.`; a second
///   login while a session is active is refused with `Control Failed`)
/// - `~M602`: Release the control lock (returns `Control Release.`)
/// - `~M115`: Machine capabilities and firmware identity
/// - `~M105`: Live nozzle and bed temperatures
/// - `~M114`: Live XYZ toolhead coordinates
/// - `~M27`: SD / eMMC byte & layer printing progress
/// - `~M28 <size> 0:/user/<file>` & `~M29`: Streaming file uploads over TCP
/// - `~M23 0:/user/<file>`: Select file and begin printing/slicing
/// - `~M26`: Abort active print
pub struct FlashforgePort8899Server {
    pub control_locked: bool,
    pub in_upload_session: bool,
    pub upload_filename: String,
    pub upload_expected_size: usize,
    pub upload_received_bytes: usize,
    pub is_printing: bool,
    pub print_filename: String,
    pub print_current_byte: usize,
    pub print_total_bytes: usize,
    pub print_current_layer: u32,
    pub print_total_layers: u32,
    pub hotend_temp_actual: f32,
    pub hotend_temp_target: f32,
    pub bed_temp_actual: f32,
    pub bed_temp_target: f32,
    pub pos_x: f32,
    pub pos_y: f32,
    pub pos_z: f32,
}

impl Default for FlashforgePort8899Server {
    fn default() -> Self {
        Self::new()
    }
}

/// Live telemetry values pushed into the port-8899 status frame.
#[derive(Clone, Copy, Debug, Default)]
pub struct TelemetryUpdate {
    pub hotend_act: f32,
    pub hotend_tgt: f32,
    pub bed_act: f32,
    pub bed_tgt: f32,
    pub pos: [f32; 3],
}

impl FlashforgePort8899Server {
    pub fn new() -> Self {
        Self {
            control_locked: false,
            in_upload_session: false,
            upload_filename: String::new(),
            upload_expected_size: 0,
            upload_received_bytes: 0,
            is_printing: false,
            print_filename: String::new(),
            print_current_byte: 0,
            print_total_bytes: 0,
            print_current_layer: 0,
            print_total_layers: 0,
            hotend_temp_actual: 215.0,
            hotend_temp_target: 215.0,
            bed_temp_actual: 60.0,
            bed_temp_target: 60.0,
            pos_x: 110.0,
            pos_y: 110.0,
            pos_z: 0.20,
        }
    }

    /// Updates live telemetry values.
    pub fn update_telemetry(&mut self, update: TelemetryUpdate) {
        let TelemetryUpdate {
            hotend_act,
            hotend_tgt,
            bed_act,
            bed_tgt,
            pos: [x, y, z],
        } = update;
        self.hotend_temp_actual = hotend_act;
        self.hotend_temp_target = hotend_tgt;
        self.bed_temp_actual = bed_act;
        self.bed_temp_target = bed_tgt;
        self.pos_x = x;
        self.pos_y = y;
        self.pos_z = z;
    }

    /// Updates print progress values.
    pub fn update_progress(
        &mut self,
        current_byte: usize,
        total_bytes: usize,
        layer: u32,
        total_layers: u32,
    ) {
        self.print_current_byte = current_byte;
        self.print_total_bytes = total_bytes;
        self.print_current_layer = layer;
        self.print_total_layers = total_layers;
    }

    /// Feeds streaming native `.vir` upload bytes during an active `~M28` upload session.
    pub fn feed_upload_chunk(&mut self, chunk: &[u8]) -> FlashforgeAction {
        if !self.in_upload_session {
            return FlashforgeAction::None;
        }

        self.upload_received_bytes += chunk.len();
        FlashforgeAction::UploadDataReceived {
            bytes_written: chunk.len(),
            total_received: self.upload_received_bytes,
        }
    }

    /// Parses and responds to a Flashforge ASCII control protocol command line.
    ///
    /// Returns `(action, response_string)`.
    pub fn handle_command(&mut self, line: &str) -> (FlashforgeAction, String) {
        let trimmed = line.trim();
        // SECURITY (FW-09 mitigation): the firmware bump allocators never free, so
        // every command allocates a bounded `String` response and path buffer. Cap
        // the accepted command length so a hostile peer cannot grow the arena
        // without bound (arena exhaustion previously aborted the host).
        const MAX_CMD_LEN: usize = 512;
        if trimmed.len() > MAX_CMD_LEN {
            return (
                FlashforgeAction::None,
                String::from("CMD Received.\r\nError: command too long.\r\n"),
            );
        }
        let cmd = if let Some(stripped) = trimmed.strip_prefix('~') {
            stripped.trim()
        } else {
            trimmed
        };

        // 1. ~M601 S1: Control Lock Handshake.
        // Single control session per Flashforge TCP protocol: a second
        // M601 while a session is active is refused with `Control Failed`
        // (real firmware refuses while the previous connection is open);
        // the previous session must release first via ~M602.
        if cmd.starts_with("M601") {
            if self.control_locked {
                return (
                    FlashforgeAction::None,
                    String::from("CMD M601 Received.\r\nControl Failed.\r\n"),
                );
            }
            self.control_locked = true;
            return (
                FlashforgeAction::ControlAcquired,
                String::from("CMD M601 Received.\r\nControl Success V2.1.\r\nok\r\n"),
            );
        }

        // 1b. ~M602: Release Control Lock.
        // Session logout — clears the control lock and returns the printer
        // to the unlocked state. Missing this arm previously left
        // `control_locked` stuck true forever (login could never be undone).
        if cmd.starts_with("M602") {
            self.control_locked = false;
            return (
                FlashforgeAction::ControlReleased,
                String::from("CMD M602 Received.\r\nControl Release.\r\nok\r\n"),
            );
        }

        // 2. ~M115: Machine Identity & Capabilities
        if cmd.starts_with("M115") {
            return (
                FlashforgeAction::None,
                String::from(
                    "CMD M115 Received.\r\nMachine Type: Flashforge Adventurer 5M\r\nMachine Name: VectraFW-AD5M\r\nFirmware: v1.0.0-VectraFW\r\nSN: AD5M-VECTRA-0001\r\nX: 220 Y: 220 Z: 220\r\nTool Count: 1\r\nok\r\n",
                ),
            );
        }

        // 3. ~M105: Live Temperature Query
        if cmd.starts_with("M105") {
            let mut resp = String::with_capacity(96);
            let _ = write!(
                resp,
                "CMD M105 Received.\r\nT0:{:.1}/{:.1} B:{:.1}/{:.1}\r\nok\r\n",
                self.hotend_temp_actual,
                self.hotend_temp_target,
                self.bed_temp_actual,
                self.bed_temp_target
            );
            return (FlashforgeAction::None, resp);
        }

        // 4. ~M114: Live Coordinates Query
        if cmd.starts_with("M114") {
            let mut resp = String::with_capacity(96);
            let _ = write!(
                resp,
                "CMD M114 Received.\r\nX:{:.2} Y:{:.2} Z:{:.2} A:0.00 B:0.00\r\nok\r\n",
                self.pos_x, self.pos_y, self.pos_z
            );
            return (FlashforgeAction::None, resp);
        }

        // 5. ~M27: SD/eMMC Byte & Layer Progress
        if cmd.starts_with("M27") {
            let mut resp = String::with_capacity(96);
            let _ = write!(
                resp,
                "CMD M27 Received.\r\nSD printing byte {}/{}\r\nLayer: {}/{}\r\nok\r\n",
                self.print_current_byte,
                self.print_total_bytes,
                self.print_current_layer,
                self.print_total_layers
            );
            return (FlashforgeAction::None, resp);
        }

        // SECURITY (FW-05/FW-06): state-changing commands require an active
        // ~M601 control session, use exact command-token matching (a prefix
        // match would let "M280..." alias "M28"), and the wire-supplied path
        // must stay inside 0:/user/ (no "..", absolute paths, or NULs).
        let cmd_token = cmd.split_ascii_whitespace().next().unwrap_or("");
        let lock_required = matches!(cmd_token, "M28" | "M29" | "M23" | "M26");
        if lock_required && !self.control_locked {
            return (
                FlashforgeAction::None,
                String::from("Control Failed: send ~M601 S1 first.\r\n"),
            );
        }
        if lock_required && !Self::wire_path_is_safe(cmd) {
            return (
                FlashforgeAction::None,
                String::from("CMD Received.\r\nInvalid file path.\r\n"),
            );
        }

        // 6. ~M28 <size> 0:/user/<filename>: Start File Upload
        if cmd_token == "M28" {
            let parts: Vec<&str> = cmd.split_ascii_whitespace().collect();
            let size = if parts.len() > 1 {
                parts[1].parse::<usize>().unwrap_or(0)
            } else {
                0
            };
            let filename = if parts.len() > 2 {
                String::from(parts[2])
            } else {
                String::from("0:/user/upload.vir")
            };

            self.in_upload_session = true;
            self.upload_expected_size = size;
            self.upload_received_bytes = 0;
            self.upload_filename = filename.clone();

            let resp = format!(
                "CMD M28 Received.\r\nWriting to file: {}\r\nok\r\n",
                filename
            );
            return (FlashforgeAction::UploadStarted { filename, size }, resp);
        }

        // 7. ~M29: End File Upload
        if cmd_token == "M29" {
            self.in_upload_session = false;
            let filename = self.upload_filename.clone();
            let size = self.upload_received_bytes;
            return (
                FlashforgeAction::UploadFinished { filename, size },
                String::from("CMD M29 Received.\r\nDone saving file.\r\nok\r\n"),
            );
        }

        // 8. ~M23 0:/user/<filename>: Select & Print File
        if cmd_token == "M23" {
            let parts: Vec<&str> = cmd.split_ascii_whitespace().collect();
            let filename = if parts.len() > 1 {
                String::from(parts[1])
            } else if !self.upload_filename.is_empty() {
                self.upload_filename.clone()
            } else {
                String::from("0:/user/print.vir")
            };

            self.is_printing = true;
            self.print_filename = filename.clone();

            let resp = format!(
                "CMD M23 Received.\r\nFile opened: {} Size: {}\r\nFile selected\r\nok\r\n",
                filename, self.upload_received_bytes
            );
            return (FlashforgeAction::StartPrint { filename }, resp);
        }

        // 9. ~M26: Cancel Print
        if cmd_token == "M26" {
            self.is_printing = false;
            return (
                FlashforgeAction::CancelPrint,
                String::from("CMD M26 Received.\r\nPrint cancelled.\r\nok\r\n"),
            );
        }

        // 10. ~M486 / EXCLUDE_OBJECT: Exclude Object Support
        if cmd.starts_with("M486") || cmd.starts_with("EXCLUDE_OBJECT") {
            return (
                FlashforgeAction::None,
                String::from("CMD M486 Received.\r\nok\r\n"),
            );
        }

        // Default OK for unrecognized M-codes
        (
            FlashforgeAction::None,
            String::from("CMD Received.\r\nok\r\n"),
        )
    }
    /// SECURITY (FW-06): a wire-supplied path is safe only if it stays inside
    /// `0:/user/` — reject absolute paths, `..` segments, backslashes and NULs.
    fn wire_path_is_safe(cmd: &str) -> bool {
        // Validate every argument that looks like a path (M28 carries a size
        // first, M23 carries the path first) — anything containing '/' must
        // stay inside 0:/user/ (no "..", absolute paths, backslashes, NULs).
        for tok in cmd.split_ascii_whitespace().skip(1) {
            if !tok.contains('/') {
                continue;
            }
            if tok.is_empty()
                || !tok.starts_with("0:/user/")
                || tok.contains("..")
                || tok.contains('\\')
                || tok.contains('\0')
                || tok.len() > 128
            {
                return false;
            }
        }
        true
    }
}

#[cfg(test)]
mod security_tests {
    use super::*;
    use alloc::vec;
    use alloc::vec::Vec;

    /// FW-01 regression: a wire packet with total_len < ihl must be rejected
    /// as Malformed, never reach `&ipv4_payload[ihl..total_len]` (start > end
    /// would panic under panic=abort — a one-packet remote DoS).
    #[test]
    fn ipv4_total_len_smaller_than_ihl_is_malformed_not_panic() {
        let engine = EthernetIpv4Engine::new([0; 6], [192, 168, 1, 10]);
        let mut pkt = vec![0u8; 24];
        pkt[0] = 0x45; // version 4, ihl = 5*4 = 20
        pkt[2] = 0;
        pkt[3] = 10; // total_len = 10 < ihl = 20
        pkt[9] = 1; // ICMP
        let mut out = Vec::new();
        let r = engine.process_ipv4(&[0; 6], &pkt, &mut out);
        assert_eq!(r, FrameProcessingResult::Malformed);

        // total_len = 0 must also be rejected (0 < 20).
        pkt[2] = 0;
        pkt[3] = 0;
        let r = engine.process_ipv4(&[0; 6], &pkt, &mut out);
        assert_eq!(r, FrameProcessingResult::Malformed);
    }

    /// Sanity: a well-formed header with total_len == ihl == 20 still parses.
    #[test]
    fn ipv4_total_len_equal_ihl_is_accepted() {
        let engine = EthernetIpv4Engine::new([0; 6], [192, 168, 1, 10]);
        let mut pkt = vec![0u8; 20];
        pkt[0] = 0x45;
        pkt[2] = 0;
        pkt[3] = 20; // total_len = 20 = ihl
        pkt[9] = 1;
        pkt[12] = 192;
        pkt[13] = 168;
        pkt[14] = 1;
        pkt[15] = 99; // src
        pkt[16] = 192;
        pkt[17] = 168;
        pkt[18] = 1;
        pkt[19] = 10; // dst = printer
        let mut out = Vec::new();
        let r = engine.process_ipv4(&[0; 6], &pkt, &mut out);
        // ICMP payload slice is empty -> Malformed (len < 8), but crucially NO panic.
        assert_eq!(r, FrameProcessingResult::Malformed);
    }
}

#[cfg(test)]
mod lock_and_path_tests {
    use super::*;

    fn engine() -> FlashforgePort8899Server {
        FlashforgePort8899Server::new()
    }

    /// FW-05: state-changing commands without an active ~M601 session must be
    /// refused, and exact-token matching must not let "M280..." alias "M28".
    #[test]
    fn state_changing_commands_require_control_lock() {
        let mut srv = engine();
        let (action, resp) = srv.handle_command("M23 0:/user/print.vir");
        assert!(matches!(action, FlashforgeAction::None));
        assert!(resp.contains("Control Failed"), "resp: {resp}");
        assert!(!srv.is_printing);

        let (action, _) = srv.handle_command("M28 100 0:/user/x.vir");
        assert!(matches!(action, FlashforgeAction::None));
        assert!(!srv.in_upload_session);

        // Prefix collision: "M280" must NOT trigger the M28 upload path.
        srv.handle_command("M601 S1");
        assert!(srv.control_locked);
        let (action, _) = srv.handle_command("M280 5 0:/user/x.vir");
        assert!(matches!(action, FlashforgeAction::None), "M280 aliased M28");
        assert!(!srv.in_upload_session);

        // After M601, M28/M23 work again.
        let (action, _) = srv.handle_command("M28 100 0:/user/x.vir");
        assert!(matches!(action, FlashforgeAction::UploadStarted { .. }));
        let (action, _) = srv.handle_command("M23 0:/user/x.vir");
        assert!(matches!(action, FlashforgeAction::StartPrint { .. }));
    }

    /// FW-06: wire paths must stay inside 0:/user/ — traversal rejected.
    #[test]
    fn wire_paths_are_sanitized() {
        let mut srv = engine();
        srv.handle_command("M601 S1");
        for bad in [
            "M28 10 0:/../../etc/passwd",
            "M28 10 /etc/passwd",
            "M28 10 0:/user/../../boot",
            "M23 0:/user/..\\..\\x",
            "M23 0:/user/\0evil",
        ] {
            let (action, resp) = srv.handle_command(bad);
            assert!(matches!(action, FlashforgeAction::None), "accepted {bad}");
            assert!(resp.contains("Invalid file path"), "resp for {bad}: {resp}");
        }
        assert!(!srv.in_upload_session && !srv.is_printing);
        // A clean path is accepted.
        let (action, _) = srv.handle_command("M28 10 0:/user/ok.vir");
        assert!(matches!(action, FlashforgeAction::UploadStarted { .. }));
    }
}

#[cfg(test)]
mod cmd_len_tests {
    use super::*;

    /// FW-09 mitigation pin: over-long commands are rejected with a short error
    /// (bounded allocation); normal commands still work.
    #[test]
    fn overlong_command_rejected_normal_accepted() {
        let mut srv = FlashforgePort8899Server::new();
        let long = alloc::format!("M28 99999999 0:/user/{}", "x".repeat(4096));
        let (action, resp) = srv.handle_command(&long);
        assert!(matches!(action, FlashforgeAction::None));
        assert!(resp.contains("command too long"));
        let (_a2, r2) = srv.handle_command("~M115\r\n");
        assert!(r2.contains("Machine Type"));
    }
}
