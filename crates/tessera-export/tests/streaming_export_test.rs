use tessera_export::gcode::{BeadRole, GcodeWriter};
use tessera_export::gx::GxHeader;
use tessera_export::vir::{VirReader, VirWriter};
use tessera_export::LayerBeads;
use tessera_slicer::ecs_world::{BeadVertex, ExtrusionBeadComponent};
use vectra_core::vectra_ir::{FeedforwardEventFlags, VectraIrQuinticSplinePacket};

#[test]
fn test_streaming_gcode_export_matches_batch() {
    let mut batch_writer = GcodeWriter::new();
    batch_writer.config.hotend_temp_c = 215.0;
    batch_writer.config.bed_temp_c = 60.0;

    let mut stream_writer = GcodeWriter::new();
    stream_writer.config.hotend_temp_c = 215.0;
    stream_writer.config.bed_temp_c = 60.0;

    let bead = ExtrusionBeadComponent {
        vertices: vec![
            BeadVertex { x: 50.0, y: 50.0, z: 0.20, width_mm: 0.42, height_mm: 0.20 },
            BeadVertex { x: 70.0, y: 50.0, z: 0.20, width_mm: 0.42, height_mm: 0.20 },
            BeadVertex { x: 70.0, y: 70.0, z: 0.20, width_mm: 0.42, height_mm: 0.20 },
            BeadVertex { x: 50.0, y: 70.0, z: 0.20, width_mm: 0.42, height_mm: 0.20 },
            BeadVertex { x: 50.0, y: 50.0, z: 0.20, width_mm: 0.42, height_mm: 0.20 },
        ],
        is_closed_loop: true,
        role_tag: "Perimeter::Outer",
    };

    let layer = LayerBeads {
        layer_index: 0,
        z_mm: 0.20,
        beads: vec![bead],
    };

    let batch_gcode = batch_writer.generate(&[layer.clone()]);

    let mut stream_gcode = String::new();
    stream_writer.write_header_and_start_sequence(&mut stream_gcode, 1);
    stream_writer.write_layer(&mut stream_gcode, layer.layer_index, layer.z_mm, &layer.beads);
    stream_writer.write_end_sequence(&mut stream_gcode);

    assert_eq!(batch_gcode, stream_gcode, "Streaming and batch Gcode output must be identical");
}

#[test]
fn test_reexported_modules_and_gx_vir_containers() {
    // Test vir re-export
    let mut vir_writer = VirWriter::new();
    let mut pkt = VectraIrQuinticSplinePacket {
        poly_x: [10.0, 20.0, 0.0, 0.0, 0.0, 0.0],
        poly_y: [10.0, 15.0, 0.0, 0.0, 0.0, 0.0],
        poly_z: [0.2, 0.0, 0.0, 0.0, 0.0, 0.0],
        area_poly: [0.084, 0.0, 0.0, 0.0],
        duration_ticks: 400,
        target_extruder_mm: 1.0,
        target_hotend_temp_c: 215.0,
        part_fan_pwm: 200,
        reserved_pad: 0,
        feedforward_flags: FeedforwardEventFlags::BRICK_STACKED_PERIMETER,
        crc32c: 0,
    };
    pkt.seal();
    vir_writer.push_layer(200_000, 100_000, &[pkt]);
    let vir_bytes = vir_writer.finish();

    let reader = VirReader::open(&vir_bytes).expect("VIR container must parse");
    assert_eq!(reader.layer_count(), 1);
    assert_eq!(reader.packet_count(), 1);

    // Test gx re-export
    let mut gx_header = GxHeader::new(1, 1.75, 215, 60, 60, 15.0);
    let thumb = GxHeader::make_solid_test_thumbnail(0x40, 0x90, 0xE0);
    gx_header.set_thumbnail(&thumb);
    let gcode_sample = "G28\nG1 Z0.2\nM84\n";
    let gx_bytes = gx_header.build_gx(gcode_sample);

    let (parsed_hdr, parsed_gcode) = GxHeader::parse(&gx_bytes).expect("GX container must parse");
    assert_eq!(parsed_hdr.total_layers, 1);
    assert_eq!(parsed_gcode, gcode_sample);

    // Test gcode role mapping
    assert_eq!(BeadRole::from_tag("Perimeter::Outer"), BeadRole::OuterPerimeter);
}
