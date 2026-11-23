#![no_std]
//! `tessera-export`: Native `.vir` Output and Kinodynamic Print Estimation.
//!
//! Provides production export pipelines for the TesseraSlice engine:
//! 1. `estimator`: Kinodynamic trapezoid print duration and volumetric material/cost estimator.
//! 2. `vir_container`: Indexed binary container for `VectraIrQuinticSplinePacket` streams enabling PLR seek.

extern crate alloc;

// Test-only shims: `estimator_coverage` addresses the crate by its public name
// (`tessera_export::...`) and uses the `vec!` macro, which needs std's macros
// linked for the test build. Firmware builds stay pure `no_std`.
#[cfg(test)]
#[macro_use]
extern crate std;

#[cfg(test)]
extern crate self as tessera_export;

pub mod estimator;
pub mod layer_cert;
pub mod layer_proof;
pub mod vir_container;

pub use estimator::{LayerBeads, PrintEstimate, PrintEstimator, PrintEstimatorConfig};
pub use vir_container::{
    decode_packet_block, encode_packet_block, encode_packet_payload, VirCompactPacket,
    VirCompactPacket64, VirError, VirFileHeader64, VirHeader, VirLayerEntry, VirLayerIndex,
    VirLayerIndexEntry64, VirReader, VirSegmentPacket128, VirSplinePacket, VirStreamContainerReader,
    VirStreamContainerWriter, VirWriter, VIR_FOOTER_MAGIC, VIR_FOOTER_SIZE, VIR_HEADER_SIZE,
    VIR_LAYER_ENTRY_SIZE, VIR_MAGIC, VIR_PACKET_BLOCK_HEADER_SIZE, VIR_PACKET_BLOCK_MAGIC,
    VIR_PACKET_CODEC_BYTE_PLANES, VIR_PACKET_PAYLOAD_SIZE, VIR_VERSION,
};

#[cfg(test)]
mod estimator_coverage;

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;
    use alloc::vec::Vec;
    use tessera_slicer::ecs_world::{BeadVertex, ExtrusionBeadComponent};
    use vectra_core::math::{abs_f64, crc32c};
    use vectra_core::vectra_ir::{FeedforwardEventFlags, VectraIrQuinticSplinePacket};

    fn make_test_spline_packet(z: f32, target_e: f32) -> VectraIrQuinticSplinePacket {
        let mut pkt = VectraIrQuinticSplinePacket {
            poly_x: [10.0, 20.0, 0.0, 0.0, 0.0, 0.0],
            poly_y: [10.0, 15.0, 0.0, 0.0, 0.0, 0.0],
            poly_z: [z, 0.0, 0.0, 0.0, 0.0, 0.0],
            area_poly: [0.084, 0.0, 0.0, 0.0],
            duration_ticks: 400,
            target_extruder_mm: target_e,
            target_hotend_temp_c: 215.0,
            part_fan_pwm: 200,
            reserved_pad: 0,
            feedforward_flags: FeedforwardEventFlags::BRICK_STACKED_PERIMETER,
            crc32c: 0,
        };
        pkt.seal();
        pkt
    }

    #[test]
    fn test_estimator_analytic_move_and_kinematics() {
        // Analytic Case: Single long move (d = 100mm, v = 50mm/s, a = 1000mm/s2)
        // d_ramp = v^2 / a = 2500 / 1000 = 2.5mm <= 100mm
        // Theoretical exact time = d/v + v/a = 100/50 + 50/1000 = 2.05s
        let d = 100.0;
        let v = 50.0;
        let a = 1000.0;
        let theoretical_time = PrintEstimator::calculate_analytic_isolated_move_time(d, v, a);
        assert!(
            abs_f64(theoretical_time - 2.05) < 1e-6,
            "Analytic move time must exactly equal d/v + v/a = 2.05s"
        );

        let config = PrintEstimatorConfig {
            accel_limit_mms2: a,
            max_feedrate_mms: v,
            default_print_mms: v,
            ..Default::default()
        };
        let estimator = PrintEstimator::with_config(config);

        let bead = ExtrusionBeadComponent {
            vertices: vec![
                BeadVertex {
                    x: 0.0,
                    y: 0.0,
                    z: 0.0,
                    width_mm: 0.60,
                    height_mm: 0.25,
                },
                BeadVertex {
                    x: 100.0,
                    y: 0.0,
                    z: 0.0,
                    width_mm: 0.60,
                    height_mm: 0.25,
                },
            ],
            is_closed_loop: false,
            role_tag: "Perimeter::Outer",
        };

        let layers = [LayerBeads {
            layer_index: 0,
            z_mm: 0.0,
            beads: vec![bead],
        }];

        let estimate = estimator.estimate_beads(&layers);
        assert!(
            abs_f64(estimate.total_time_s - 2.05) < 1e-4,
            "Kinematics solver must match analytic formula, got {}",
            estimate.total_time_s
        );
        assert!(estimate.filament_length_mm > 4.9);
        assert!(estimate.filament_mass_g > 0.0);
        assert!(estimate.filament_cost > 0.0);
    }

    #[test]
    fn test_b4_vir_container_push_seek_and_corruption_detection() {
        let mut writer = VirWriter::new();

        let l0_pkts = vec![
            make_test_spline_packet(0.2, 1.0),
            make_test_spline_packet(0.2, 2.0),
        ];
        let l1_pkts = vec![
            make_test_spline_packet(0.4, 3.0),
            make_test_spline_packet(0.4, 4.0),
            make_test_spline_packet(0.4, 5.0),
        ];

        writer.push_layer(200_000, 1_500_000, &l0_pkts);
        writer.push_layer(400_000, 3_800_000, &l1_pkts);

        let vir_data = writer.finish();
        assert!(vir_data.len() > VIR_HEADER_SIZE + VIR_FOOTER_SIZE);

        // 1. Clean read and layer seek
        let reader = VirReader::open(&vir_data).expect("Clean VIR container must open");
        assert_eq!(reader.layer_count(), 2);
        assert_eq!(reader.packet_count(), 5);
        assert!(reader.verify());

        assert_eq!(reader.seek_layer(0), Some(0));
        assert_eq!(reader.seek_layer(1), Some(2));
        assert_eq!(reader.seek_layer(2), None);

        let l1_read = reader.packets_from(1).expect("Layer 1 packets must load");
        assert_eq!(l1_read.len(), 3);
        assert_eq!(l1_read[0].target_extruder_mm, 3.0);
        assert_eq!(l1_read[2].target_extruder_mm, 5.0);

        // 2. Truncation detection
        let truncated = &vir_data[..VIR_HEADER_SIZE + VIR_FOOTER_SIZE - 1];
        assert_eq!(VirReader::open(truncated), Err(VirError::Truncated));

        // 3. Header magic corruption
        let mut corrupted_magic = vir_data.clone();
        corrupted_magic[0] = b'X';
        assert_eq!(
            VirReader::open(&corrupted_magic),
            Err(VirError::InvalidMagic)
        );

        // 4. Header CRC corruption
        let mut corrupted_header_crc = vir_data.clone();
        corrupted_header_crc[16] ^= 0x55;
        assert_eq!(
            VirReader::open(&corrupted_header_crc),
            Err(VirError::InvalidHeaderCrc)
        );

        // 5. Footer CRC corruption
        let mut corrupted_footer_crc = vir_data.clone();
        let last_idx = corrupted_footer_crc.len() - 1;
        corrupted_footer_crc[last_idx] ^= 0xAA;
        assert_eq!(
            VirReader::open(&corrupted_footer_crc),
            Err(VirError::InvalidFooterCrc)
        );

        // 6. Packet payload corruption detected via verify() and packet_at().
        // Keep the VPB1 payload CRC valid so decoding reaches the packet CRC.
        let mut corrupted_packet = vir_data.clone();
        let block_offset = VIR_HEADER_SIZE + 2 * VIR_LAYER_ENTRY_SIZE;
        let packet_payload_byte = block_offset + VIR_PACKET_BLOCK_HEADER_SIZE + 10;
        corrupted_packet[packet_payload_byte] ^= 0xFF;
        let block_payload_end = block_offset + VIR_PACKET_BLOCK_HEADER_SIZE + 2 * 108;
        let block_crc = crc32c(
            &corrupted_packet[block_offset + VIR_PACKET_BLOCK_HEADER_SIZE..block_payload_end],
        );
        corrupted_packet[block_offset + 12..block_offset + 16]
            .copy_from_slice(&block_crc.to_le_bytes());
        // Re-seal container footer CRC so container opens but packet CRC fails.
        let footer_off = corrupted_packet.len() - VIR_FOOTER_SIZE;
        let new_crc = crc32c(&corrupted_packet[..footer_off + 4]);
        corrupted_packet[footer_off + 4..footer_off + 8].copy_from_slice(&new_crc.to_le_bytes());

        let reader_corrupt =
            VirReader::open(&corrupted_packet).expect("Container opens with valid footer");
        assert!(!reader_corrupt.verify());
        assert_eq!(
            reader_corrupt.packet_at(0),
            Err(VirError::PacketCorrupted(0))
        );
    }

    #[test]
    fn test_estimator_triangular_move_and_corners() {
        // Triangular move analytic test:
        // Distance d = 1.0mm, v = 50mm/s, a = 1000mm/s2
        // d_ramp = 50^2 / 1000 = 2.5mm > 1.0mm (short move)
        // Peak velocity = sqrt(a * d) = sqrt(1000) = 31.6227766 mm/s
        // Theoretical time = 2 * sqrt(d / a) = 2 * sqrt(0.001) = 0.06324555 s
        let d = 1.0;
        let v = 50.0;
        let a = 1000.0;
        let t_tri = PrintEstimator::calculate_analytic_isolated_move_time(d, v, a);
        let expected_tri = 2.0 * vectra_core::math::sqrt_f64(1.0 / 1000.0);
        assert!(abs_f64(t_tri - expected_tri) < 1e-6);

        // Test with different material density (PETG: 1.27 g/cm3)
        let config = PrintEstimatorConfig {
            filament_density_g_cm3: 1.27,
            filament_cost_per_kg: 25.0,
            ..Default::default()
        };
        let estimator = PrintEstimator::with_config(config);

        let bead = ExtrusionBeadComponent {
            vertices: vec![
                BeadVertex {
                    x: 0.0,
                    y: 0.0,
                    z: 0.20,
                    width_mm: 0.42,
                    height_mm: 0.20,
                },
                BeadVertex {
                    x: 100.0,
                    y: 0.0,
                    z: 0.20,
                    width_mm: 0.42,
                    height_mm: 0.20,
                },
            ],
            is_closed_loop: false,
            role_tag: "Perimeter::Outer",
        };

        let est = estimator.estimate_bead_components(&[bead]);
        assert!(est.total_time_s > 0.0);
        assert!(est.filament_length_mm > 0.0);
        assert!(est.filament_mass_g > 0.0);
        assert!(est.filament_cost > 0.0);
    }

    #[test]
    fn test_vir_container_edge_cases_and_multi_layer() {
        let mut writer = VirWriter::new();
        for layer in 0..10 {
            let pkts = vec![
                make_test_spline_packet((layer as f32 + 1.0) * 0.2, layer as f32 * 2.0),
                make_test_spline_packet((layer as f32 + 1.0) * 0.2, layer as f32 * 2.0 + 1.0),
            ];
            writer.push_layer((layer as u64 + 1) * 200_000, layer as u64 * 500_000, &pkts);
        }

        let container_data = writer.finish();
        let reader = VirReader::open(&container_data).expect("Multi-layer container must open");

        assert_eq!(reader.layer_count(), 10);
        assert_eq!(reader.packet_count(), 20);
        assert!(reader.verify());

        // Check seeking every layer
        for layer in 0..10 {
            assert_eq!(reader.seek_layer(layer), Some(layer * 2));
            let pkts = reader.packets_from(layer).expect("Must get layer packets");
            assert_eq!(pkts.len(), 2);
        }

        // Out of bounds checks
        assert_eq!(reader.seek_layer(10), None);
        assert_eq!(reader.packets_from(10), Err(VirError::InvalidLayerIndex));
        assert_eq!(reader.packet_at(20), Err(VirError::PacketIndexOutOfBounds));
    }

    #[test]
    fn test_vir_stream_container_128_and_o1_plr_seek() {
        assert_eq!(core::mem::size_of::<VirSegmentPacket128>(), 128);
        assert_eq!(core::mem::align_of::<VirSegmentPacket128>(), 64);
        assert_eq!(core::mem::size_of::<VirCompactPacket64>(), 64);
        assert_eq!(core::mem::align_of::<VirCompactPacket64>(), 64);
        assert_eq!(core::mem::size_of::<VirLayerIndexEntry64>(), 64);
        assert_eq!(core::mem::align_of::<VirLayerIndexEntry64>(), 64);

        let mut writer = VirStreamContainerWriter::new();
        let mut global_seg_id = 0u32;

        for layer in 0..5 {
            let mut pkts = Vec::new();
            for seg in 0..10 {
                let mut p = VirSegmentPacket128 {
                    segment_id: global_seg_id,
                    ..Default::default()
                };
                p.x_c[0] = (layer as f32) * 10.0 + (seg as f32);
                p.y_c[0] = 50.0;
                p.z_c[0] = (layer as f32 + 1.0) * 0.20;
                p.seal();
                pkts.push(p);
                global_seg_id += 1;
            }

            writer.push_layer(
                (layer as f32 + 1.0) * 0.20,
                (layer as f32 + 1.0) * 0.20,
                (layer as f64 + 1.0) * 15.0,
                (layer as f64 + 1.0) * 2.5,
                [0.0, 0.0, 220.0, 220.0],
                &pkts,
            );
        }

        let container_bytes = writer.finish();
        let reader = VirStreamContainerReader::open(&container_bytes)
            .expect("Stream container must open successfully");

        assert_eq!(reader.layer_count(), 5);
        assert_eq!(reader.total_segment_count(), 50);

        // O(1) random-access seeking for Power-Loss Recovery across layers
        for layer in 0..5 {
            let entry = reader.layer_entry(layer).expect("Layer entry must exist");
            assert_eq!(entry.layer_index(), layer);
            assert_eq!(entry.first_segment_id(), layer * 10);
            assert_eq!(entry.segment_count(), 10);

            for seg in 0..10 {
                let seg_id = layer * 10 + seg;
                let pkt = reader
                    .seek_segment(layer, seg_id)
                    .expect("Seek must succeed");
                assert_eq!(pkt.segment_id, seg_id);
                assert!((pkt.x_c[0] - ((layer as f32) * 10.0 + (seg as f32))).abs() < 1e-4);
                assert!(pkt.verify());
            }
        }

        // Out of bounds seeking
        assert!(matches!(
            reader.seek_segment(5, 50),
            Err(VirError::InvalidLayerIndex)
        ));

        // Tamper detection
        let mut corrupted_bytes = container_bytes.clone();
        // Mutate a byte in layer 2 segment 23
        let layer2_entry = reader.layer_entry(2).unwrap();
        let offset = layer2_entry.seek_segment_offset(23, 128) as usize;
        corrupted_bytes[offset + 25] ^= 0xAA;

        let corrupted_reader = VirStreamContainerReader::open(&corrupted_bytes)
            .expect("Corrupted container with intact header can open");
        assert!(matches!(
            corrupted_reader.seek_segment(2, 23),
            Err(VirError::PacketCorrupted(23))
        ));
    }
}
