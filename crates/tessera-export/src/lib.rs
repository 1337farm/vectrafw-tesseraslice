#![no_std]
//! `tessera-export`: Output Formats, Kinodynamic Print Estimation, and Container Packaging.
//!
//! Provides production export pipelines for the TesseraSlice engine:
//! 1. `gcode_writer`: Flashforge / Orca-compatible G-code emitter from bead streams.
//! 2. `gx_header`: Flashforge `.gx` container builder with 80x60 RGB565 preview thumbnail.
//! 3. `estimator`: Kinodynamic trapezoid print duration and volumetric material/cost estimator.
//! 4. `vir_container`: Indexed binary container for `VectraIrQuinticSplinePacket` streams enabling PLR seek.

extern crate alloc;

pub mod estimator;
pub mod gcode;
pub mod gcode_writer;
pub mod gx;
pub mod gx_header;
pub mod vir;
pub mod vir_container;

pub use estimator::{PrintEstimate, PrintEstimator, PrintEstimatorConfig};
pub use gcode_writer::{BeadRole, GcodeWriter, GcodeWriterConfig, LayerBeads};
pub use gx_header::{
    GxError, GxHeader, GX_MAGIC_SIGNATURE, GX_RGB565_THUMBNAIL_SIZE, GX_THUMBNAIL_HEIGHT,
    GX_THUMBNAIL_WIDTH,
};
pub use vir_container::{
    VirCompactPacket, VirCompactPacket64, VirError, VirFileHeader64, VirHeader, VirLayerEntry,
    VirLayerIndex, VirLayerIndexEntry64, VirReader, VirSegmentPacket128, VirSplinePacket,
    VirStreamContainerReader, VirStreamContainerWriter, VirWriter, VIR_FOOTER_MAGIC,
    VIR_FOOTER_SIZE, VIR_HEADER_SIZE, VIR_LAYER_ENTRY_SIZE, VIR_MAGIC, VIR_PACKET_RECORD_SIZE,
    VIR_VERSION,
};

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;
    use alloc::vec::Vec;
    use tessera_slicer::ecs_world::{BeadVertex, ExtrusionBeadComponent};
    use tessera_slicer::gcode_parser::{GcodeAction, GcodeStreamInterpreter};
    use vectra_core::math::{abs_f32, abs_f64, crc32c};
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
    fn test_b1_gcode_writer_generation_and_roles() {
        let mut writer = GcodeWriter::new();
        writer.config.hotend_temp_c = 220.0;
        writer.config.bed_temp_c = 65.0;

        let layer0_beads = vec![
            ExtrusionBeadComponent {
                vertices: vec![
                    BeadVertex {
                        x: 50.0,
                        y: 50.0,
                        z: 0.20,
                        width_mm: 0.42,
                        height_mm: 0.20,
                    },
                    BeadVertex {
                        x: 100.0,
                        y: 50.0,
                        z: 0.20,
                        width_mm: 0.42,
                        height_mm: 0.20,
                    },
                    BeadVertex {
                        x: 100.0,
                        y: 100.0,
                        z: 0.20,
                        width_mm: 0.42,
                        height_mm: 0.20,
                    },
                ],
                is_closed_loop: true,
                role_tag: "Perimeter::Outer",
            },
            ExtrusionBeadComponent {
                vertices: vec![
                    BeadVertex {
                        x: 60.0,
                        y: 60.0,
                        z: 0.20,
                        width_mm: 0.45,
                        height_mm: 0.20,
                    },
                    BeadVertex {
                        x: 90.0,
                        y: 90.0,
                        z: 0.20,
                        width_mm: 0.45,
                        height_mm: 0.20,
                    },
                ],
                is_closed_loop: false,
                role_tag: "Infill::Gyroid",
            },
        ];

        let layers = [LayerBeads {
            layer_index: 0,
            z_mm: 0.20,
            beads: layer0_beads,
        }];

        let gcode = writer.generate(&layers);
        assert!(gcode.contains("M140 S65"));
        assert!(gcode.contains("M104 S220"));
        assert!(gcode.contains("M190 S65"));
        assert!(gcode.contains("M109 S220"));
        assert!(gcode.contains("G28"));
        assert!(gcode.contains(";LAYER:0"));
        assert!(gcode.contains(";TYPE:Outer wall"));
        assert!(gcode.contains(";TYPE:Sparse infill"));
        assert!(gcode.contains("M107")); // Fan off on layer 0
        assert!(gcode.contains("M84"));  // Disable steppers at end
    }

    #[test]
    fn test_b2_gx_header_build_and_parse_roundtrip() {
        let mut header = GxHeader::new(125, 1.75, 215, 60, 3600, 15420.5);
        let test_thumb = GxHeader::make_solid_test_thumbnail(0x33, 0x88, 0xDD);
        header.set_thumbnail(&test_thumb);

        let gcode_content = "G28\nG1 Z0.2 F3000\nG1 X50 Y50 E1.5 F6000\nM84\n";
        let gx_bytes = header.build_gx(gcode_content);

        let (parsed_header, parsed_gcode) =
            GxHeader::parse(&gx_bytes).expect("GX parsing must succeed");

        assert_eq!(parsed_header.total_layers, 125);
        assert!((parsed_header.filament_diameter_mm - 1.75).abs() < 1e-4);
        assert_eq!(parsed_header.nozzle_temperature_c, 215);
        assert_eq!(parsed_header.bed_temperature_c, 60);
        assert_eq!(parsed_header.print_time_s, 3600);
        assert!((parsed_header.filament_used_mm - 15420.5).abs() < 0.5);
        assert_eq!(parsed_header.thumbnail_rgb565.len(), GX_RGB565_THUMBNAIL_SIZE);
        assert_eq!(parsed_header.thumbnail_rgb565, test_thumb);
        assert_eq!(parsed_gcode, gcode_content);
    }

    #[test]
    fn test_b3_estimator_analytic_move_and_kinematics() {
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

        // Verify that PrintEstimator kinematics solver matches the analytic result
        let mut config = PrintEstimatorConfig::default();
        config.accel_limit_mms2 = a;
        config.max_feedrate_mms = v;
        let estimator = PrintEstimator::with_config(config);

        let actions = [GcodeAction::LinearMove {
            x_mm: 100.0,
            y_mm: 0.0,
            z_mm: 0.2,
            e_mm: 5.0,
            feedrate_mms: 50.0,
            is_extruding: true,
        }];

        let estimate = estimator.estimate_gcode_actions(&actions);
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
        let truncated = &vir_data[..vir_data.len() - 10];
        assert_eq!(VirReader::open(truncated), Err(VirError::Truncated));

        // 3. Header magic corruption
        let mut corrupted_magic = vir_data.clone();
        corrupted_magic[0] = b'X';
        assert_eq!(VirReader::open(&corrupted_magic), Err(VirError::InvalidMagic));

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

        // 6. Packet payload corruption detected via verify() and packet_at()
        let mut corrupted_packet = vir_data.clone();
        let packet_payload_byte = VIR_HEADER_SIZE + 2 * VIR_LAYER_ENTRY_SIZE + 10;
        corrupted_packet[packet_payload_byte] ^= 0xFF;
        // Re-seal container footer CRC so container opens but packet CRC fails
        let footer_off = corrupted_packet.len() - VIR_FOOTER_SIZE;
        let new_crc = crc32c(&corrupted_packet[..footer_off + 4]);
        corrupted_packet[footer_off + 4..footer_off + 8].copy_from_slice(&new_crc.to_le_bytes());

        let reader_corrupt = VirReader::open(&corrupted_packet).expect("Container opens with valid footer");
        assert!(!reader_corrupt.verify());
        assert_eq!(reader_corrupt.packet_at(0), Err(VirError::PacketCorrupted(0)));
    }

    #[test]
    fn test_b5_gcode_writer_to_interpreter_roundtrip() {
        let mut writer = GcodeWriter::new();
        writer.config.relative_e = true;
        writer.config.outer_wall_speed_mms = 120.0; // 7200 mm/min

        // 20mm x 20mm square perimeter loop
        let perimeter = ExtrusionBeadComponent {
            vertices: vec![
                BeadVertex {
                    x: 100.0,
                    y: 100.0,
                    z: 0.20,
                    width_mm: 0.42,
                    height_mm: 0.20,
                },
                BeadVertex {
                    x: 120.0,
                    y: 100.0,
                    z: 0.20,
                    width_mm: 0.42,
                    height_mm: 0.20,
                },
                BeadVertex {
                    x: 120.0,
                    y: 120.0,
                    z: 0.20,
                    width_mm: 0.42,
                    height_mm: 0.20,
                },
                BeadVertex {
                    x: 100.0,
                    y: 120.0,
                    z: 0.20,
                    width_mm: 0.42,
                    height_mm: 0.20,
                },
            ],
            is_closed_loop: true,
            role_tag: "Perimeter::Outer",
        };

        let layers = [LayerBeads {
            layer_index: 1,
            z_mm: 0.20,
            beads: vec![perimeter],
        }];

        let gcode_text = writer.generate(&layers);
        let mut interpreter = GcodeStreamInterpreter::new();

        let mut linear_moves = Vec::new();
        for line in gcode_text.lines() {
            let action = interpreter.parse_line(line);
            if let GcodeAction::LinearMove { .. } = action {
                linear_moves.push(action);
            }
        }

        assert!(!linear_moves.is_empty(), "Interpreter must parse emitted linear moves");

        // Filter moves that correspond to the perimeter loop extrusion moves (x in [100..120], y in [100..120])
        // Exclude stationary unretractions (dx == 0 && dy == 0)
        let mut prev_x = 0.0f32;
        let mut prev_y = 0.0f32;
        let mut extrusion_moves = Vec::new();
        for act in linear_moves {
            if let GcodeAction::LinearMove {
                x_mm,
                y_mm,
                is_extruding,
                ..
            } = act
            {
                let translated = abs_f32(x_mm - prev_x) > 0.1 || abs_f32(y_mm - prev_y) > 0.1;
                if is_extruding && x_mm >= 99.0 && y_mm >= 99.0 && translated {
                    extrusion_moves.push(act);
                }
                prev_x = x_mm;
                prev_y = y_mm;
            }
        }

        assert_eq!(
            extrusion_moves.len(),
            4,
            "Perimeter square with closure must produce 4 extruding moves"
        );

        match &extrusion_moves[0] {
            GcodeAction::LinearMove {
                x_mm,
                y_mm,
                feedrate_mms,
                is_extruding,
                ..
            } => {
                assert!(abs_f32(*x_mm - 120.0) < 0.01);
                assert!(abs_f32(*y_mm - 100.0) < 0.01);
                assert!(abs_f32(*feedrate_mms - 120.0) < 0.1);
                assert!(is_extruding);
            }
            _ => panic!("Expected linear move"),
        }

        match &extrusion_moves[1] {
            GcodeAction::LinearMove { x_mm, y_mm, .. } => {
                assert!(abs_f32(*x_mm - 120.0) < 0.01);
                assert!(abs_f32(*y_mm - 120.0) < 0.01);
            }
            _ => panic!("Expected linear move"),
        }

        match &extrusion_moves[2] {
            GcodeAction::LinearMove { x_mm, y_mm, .. } => {
                assert!(abs_f32(*x_mm - 100.0) < 0.01);
                assert!(abs_f32(*y_mm - 120.0) < 0.01);
            }
            _ => panic!("Expected linear move"),
        }

        // Loop closure back to [100.0, 100.0]
        match &extrusion_moves[3] {
            GcodeAction::LinearMove { x_mm, y_mm, .. } => {
                assert!(abs_f32(*x_mm - 100.0) < 0.01);
                assert!(abs_f32(*y_mm - 100.0) < 0.01);
            }
            _ => panic!("Expected linear move"),
        }
    }

    #[test]
    fn test_gcode_writer_firmware_retract_and_absolute_e() {
        let mut writer = GcodeWriter::new();
        writer.config.firmware_retraction = true;
        writer.config.relative_e = false;
        writer.config.emit_purge_line = false;

        let bead = ExtrusionBeadComponent {
            vertices: vec![
                BeadVertex {
                    x: 10.0,
                    y: 10.0,
                    z: 0.20,
                    width_mm: 0.42,
                    height_mm: 0.20,
                },
                BeadVertex {
                    x: 20.0,
                    y: 10.0,
                    z: 0.20,
                    width_mm: 0.42,
                    height_mm: 0.20,
                },
            ],
            is_closed_loop: false,
            role_tag: "Perimeter::Inner",
        };

        let layers = [LayerBeads {
            layer_index: 0,
            z_mm: 0.20,
            beads: vec![bead],
        }];

        let gcode = writer.generate(&layers);
        assert!(gcode.contains("M82 ; absolute extrusion mode"));
        assert!(gcode.contains("G10 ; firmware retract"));
        assert!(!gcode.contains("Purge / Priming Line"));
    }

    #[test]
    fn test_gcode_writer_all_roles() {
        let tags = [
            ("Perimeter::Outer", BeadRole::OuterPerimeter, ";TYPE:Outer wall"),
            ("Perimeter::Inner", BeadRole::InnerPerimeter, ";TYPE:Inner wall"),
            ("Perimeter::BrickStaggeredFull", BeadRole::InnerPerimeter, ";TYPE:Inner wall"),
            ("Infill::Gyroid", BeadRole::Infill, ";TYPE:Sparse infill"),
            ("Infill::Grid", BeadRole::Infill, ";TYPE:Sparse infill"),
            ("Skin::Monotonic", BeadRole::SkinSolid, ";TYPE:Solid infill"),
            ("Support::OverhangPillar", BeadRole::Support, ";TYPE:Support"),
            ("Bridge::Overhang", BeadRole::Bridge, ";TYPE:Bridge"),
            ("Ironing::Top", BeadRole::Ironing, ";TYPE:Ironing"),
            ("Adhesion::Brim", BeadRole::Brim, ";TYPE:Brim"),
            ("Adhesion::Skirt", BeadRole::Skirt, ";TYPE:Skirt"),
            ("Purge::Ooze", BeadRole::Purge, ";TYPE:Custom"),
        ];

        for (tag, expected_role, expected_comment) in tags {
            let role = BeadRole::from_tag(tag);
            assert_eq!(role, expected_role, "Tag {} must map to {:?}", tag, expected_role);
            assert_eq!(role.gcode_comment(), expected_comment);
        }
    }

    #[test]
    fn test_gx_header_malformed_inputs_and_errors() {
        // 1. Truncated input
        assert_eq!(GxHeader::parse(&[0u8; 10]), Err(GxError::Truncated));

        // 2. Invalid magic signature
        let mut bad_magic = [0u8; 64];
        bad_magic[..10].copy_from_slice(b"badcode1.0");
        assert_eq!(GxHeader::parse(&bad_magic), Err(GxError::InvalidMagic));

        // 3. Missing fields in header
        let text_missing = "xgcode 1.0\n; total layer: 10\n";
        let mut missing_buf = text_missing.as_bytes().to_vec();
        missing_buf.extend_from_slice(&0x58473031u32.to_le_bytes());
        missing_buf.extend_from_slice(&[0u8; 32]);
        assert_eq!(
            GxHeader::parse(&missing_buf),
            Err(GxError::MissingField("filament_diameter"))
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
        let mut config = PrintEstimatorConfig::default();
        config.filament_density_g_cm3 = 1.27;
        config.filament_cost_per_kg = 25.0;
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
                let mut p = VirSegmentPacket128::default();
                p.segment_id = global_seg_id;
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
                let pkt = reader.seek_segment(layer, seg_id).expect("Seek must succeed");
                assert_eq!(pkt.segment_id, seg_id);
                assert!((pkt.x_c[0] - ((layer as f32) * 10.0 + (seg as f32))).abs() < 1e-4);
                assert!(pkt.verify());
            }
        }

        // Out of bounds seeking
        assert!(matches!(reader.seek_segment(5, 50), Err(VirError::InvalidLayerIndex)));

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
