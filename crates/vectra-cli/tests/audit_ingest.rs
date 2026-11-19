//! High-severity mesh-ingest regressions for NEW-05 and NEW-06.
//!
//! The ZIP fixture is constructed entirely in this test. Its model part uses
//! precomputed fixed-Huffman raw DEFLATE bytes (Python/zlib, development only);
//! no decompressor, external tool, network resource, or new dependency is used
//! at test runtime. ZIP checksums are IEEE CRC32, not the firmware's CRC32C.

use tessera_slicer::ingest_vault::QuantizedTriangleMicron;
use vectra_cli::{ingest_and_autocenter_mesh, ingest_ascii_stl_bytes};

const VALID_TRIANGLE: [[f32; 3]; 3] = [[10.0, 20.0, 2.0], [14.0, 20.0, 2.0], [10.0, 26.0, 7.0]];
const VALID_TRIANGLE_ATTRIBUTE: u16 = 0x005a;

const VALID_ASCII_STL: &str = concat!(
    "solid audit_control\n",
    "  facet normal 0 0 1\n",
    "    outer loop\n",
    "      vertex 10 20 2\n",
    "      vertex 14 20 2\n",
    "      vertex 10 26 7\n",
    "    endloop\n",
    "  endfacet\n",
    "endsolid audit_control\n",
);

const CONTENT_TYPES_XML: &str = concat!(
    r#"<?xml version="1.0" encoding="UTF-8"?>"#,
    r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">"#,
    r#"<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>"#,
    r#"<Default Extension="model" ContentType="application/vnd.ms-package.3dmanufacturing-3dmodel+xml"/>"#,
    "</Types>",
);

const ROOT_RELS_XML: &str = concat!(
    r#"<?xml version="1.0" encoding="UTF-8"?>"#,
    r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#,
    r#"<Relationship Target="/3D/3dmodel.model" Id="rel0" Type="http://schemas.microsoft.com/3dmanufacturing/2013/01/3dmodel"/>"#,
    "</Relationships>",
);

const MODEL_XML: &str = concat!(
    r#"<?xml version="1.0" encoding="UTF-8"?>"#,
    r#"<model unit="millimeter" xml:lang="en-US" xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02">"#,
    r#"<resources><object id="1" type="model"><mesh><vertices>"#,
    r#"<vertex x="0" y="0" z="0"/>"#,
    r#"<vertex x="10" y="0" z="0"/>"#,
    r#"<vertex x="0" y="20" z="5"/>"#,
    r#"</vertices><triangles><triangle v1="0" v2="1" v3="2"/></triangles>"#,
    "</mesh></object></resources><build><item objectid=\"1\"/></build></model>",
);

// Raw DEFLATE of MODEL_XML, generated with zlib level=9 and Z_FIXED. This is
// method-8 data without a zlib wrapper; ZIP supplies sizes and CRC separately.
const MODEL_XML_DEFLATE: &[u8] = &[
    0xb3, 0xb1, 0xaf, 0xc8, 0xcd, 0x51, 0x28, 0x4b, 0x2d, 0x2a, 0xce, 0xcc, 0xcf, 0xb3, 0x55, 0x32,
    0xd4, 0x33, 0x50, 0x52, 0x48, 0xcd, 0x4b, 0xce, 0x4f, 0xc9, 0xcc, 0x4b, 0xb7, 0x55, 0x0a, 0x0d,
    0x71, 0xd3, 0xb5, 0x50, 0xb2, 0xb7, 0xb3, 0xc9, 0xcd, 0x4f, 0x49, 0xcd, 0x51, 0x28, 0xcd, 0xcb,
    0x2c, 0xb1, 0x55, 0xca, 0xcd, 0xcc, 0xc9, 0xc9, 0xcc, 0x4d, 0x2d, 0x49, 0x2d, 0x52, 0x52, 0x00,
    0x6a, 0xb6, 0xca, 0x49, 0x04, 0x29, 0x4d, 0xcd, 0xd3, 0x0d, 0x0d, 0x06, 0x0b, 0xe4, 0x15, 0xdb,
    0x2a, 0x65, 0x94, 0x94, 0x14, 0x58, 0xe9, 0xeb, 0x17, 0x27, 0x67, 0xa4, 0xe6, 0x26, 0x16, 0xeb,
    0xe5, 0x66, 0x26, 0x17, 0xe5, 0x17, 0xe7, 0xa7, 0x95, 0xe8, 0x25, 0xe7, 0xe7, 0xea, 0x1b, 0xa7,
    0xe4, 0x26, 0xe6, 0x95, 0xa6, 0x25, 0x26, 0x97, 0x94, 0x16, 0x01, 0xad, 0xd1, 0x4f, 0xce, 0x2f,
    0x4a, 0xd5, 0x37, 0x32, 0x30, 0x34, 0xd5, 0x37, 0x30, 0x52, 0xb2, 0xb3, 0x29, 0x4a, 0x2d, 0xce,
    0x2f, 0x2d, 0x4a, 0x4e, 0x2d, 0xb6, 0xb3, 0xc9, 0x4f, 0xca, 0x4a, 0x4d, 0x2e, 0x51, 0xc8, 0x4c,
    0x01, 0xba, 0x4c, 0x49, 0xa1, 0xa4, 0xb2, 0x20, 0x15, 0x68, 0x3d, 0xc8, 0x29, 0x40, 0x65, 0xb9,
    0xa9, 0xc5, 0x19, 0x76, 0x36, 0x40, 0x97, 0x97, 0x64, 0x82, 0xd5, 0x82, 0x58, 0xa9, 0x15, 0x0a,
    0x15, 0xb6, 0x4a, 0x40, 0x2f, 0x54, 0x82, 0xc9, 0x2a, 0x10, 0xa9, 0x8f, 0x2c, 0x65, 0x88, 0x47,
    0x0e, 0x22, 0x65, 0x04, 0x91, 0x33, 0x05, 0xc9, 0xe9, 0x23, 0x4c, 0x2f, 0x29, 0xca, 0x04, 0x7a,
    0x33, 0x07, 0x99, 0xa9, 0x50, 0x66, 0x08, 0xd6, 0x54, 0x66, 0x04, 0x76, 0x5d, 0x99, 0x31, 0x50,
    0x33, 0x58, 0x17, 0x92, 0x5a, 0x7d, 0x88, 0x2b, 0xf5, 0x21, 0x1e, 0x01, 0x32, 0x90, 0x3c, 0x97,
    0x54, 0x9a, 0x99, 0x93, 0x62, 0x67, 0x93, 0x59, 0x92, 0x9a, 0xab, 0x00, 0x91, 0x87, 0xf8, 0x13,
    0x64, 0x04, 0x54, 0x4e, 0x1f, 0xec, 0x59, 0x3b, 0x00,
];

fn push_u16(out: &mut Vec<u8>, value: u16) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn push_u32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn zip_crc32_ieee(bytes: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let low_bit_mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xedb8_8320 & low_bit_mask);
        }
    }
    !crc
}

struct ZipPart {
    name: &'static str,
    plain: &'static [u8],
    compressed: &'static [u8],
    method: u16,
}

/// Builds a small, conventional ZIP/OPC package with local headers, a central
/// directory, and an EOCD record. The model is genuinely DEFLATE-compressed;
/// the two tiny OPC metadata parts use the standard stored method.
fn deflated_opc_3mf() -> Vec<u8> {
    let parts = [
        ZipPart {
            name: "[Content_Types].xml",
            plain: CONTENT_TYPES_XML.as_bytes(),
            compressed: CONTENT_TYPES_XML.as_bytes(),
            method: 0,
        },
        ZipPart {
            name: "_rels/.rels",
            plain: ROOT_RELS_XML.as_bytes(),
            compressed: ROOT_RELS_XML.as_bytes(),
            method: 0,
        },
        ZipPart {
            name: "3D/3dmodel.model",
            plain: MODEL_XML.as_bytes(),
            compressed: MODEL_XML_DEFLATE,
            method: 8,
        },
    ];

    let mut zip = Vec::new();
    let mut central_parts = Vec::new();
    for part in &parts {
        let local_offset = zip.len() as u32;
        let crc = zip_crc32_ieee(part.plain);
        push_u32(&mut zip, 0x0403_4b50);
        push_u16(&mut zip, 20); // version needed: 2.0 (DEFLATE)
        push_u16(&mut zip, 0); // general-purpose flags
        push_u16(&mut zip, part.method);
        push_u16(&mut zip, 0); // DOS modification time
        push_u16(&mut zip, 0x0021); // 1980-01-01
        push_u32(&mut zip, crc);
        push_u32(&mut zip, part.compressed.len() as u32);
        push_u32(&mut zip, part.plain.len() as u32);
        push_u16(&mut zip, part.name.len() as u16);
        push_u16(&mut zip, 0); // extra-field length
        zip.extend_from_slice(part.name.as_bytes());
        zip.extend_from_slice(part.compressed);
        central_parts.push((local_offset, crc, part));
    }

    let central_offset = zip.len() as u32;
    for (local_offset, crc, part) in central_parts {
        push_u32(&mut zip, 0x0201_4b50);
        push_u16(&mut zip, 20); // version made by
        push_u16(&mut zip, 20); // version needed
        push_u16(&mut zip, 0);
        push_u16(&mut zip, part.method);
        push_u16(&mut zip, 0);
        push_u16(&mut zip, 0x0021);
        push_u32(&mut zip, crc);
        push_u32(&mut zip, part.compressed.len() as u32);
        push_u32(&mut zip, part.plain.len() as u32);
        push_u16(&mut zip, part.name.len() as u16);
        push_u16(&mut zip, 0); // extra-field length
        push_u16(&mut zip, 0); // comment length
        push_u16(&mut zip, 0); // starting disk
        push_u16(&mut zip, 0); // internal attributes
        push_u32(&mut zip, 0); // external attributes
        push_u32(&mut zip, local_offset);
        zip.extend_from_slice(part.name.as_bytes());
    }
    let central_size = zip.len() as u32 - central_offset;

    push_u32(&mut zip, 0x0605_4b50);
    push_u16(&mut zip, 0); // current disk
    push_u16(&mut zip, 0); // central-directory disk
    push_u16(&mut zip, parts.len() as u16);
    push_u16(&mut zip, parts.len() as u16);
    push_u32(&mut zip, central_size);
    push_u32(&mut zip, central_offset);
    push_u16(&mut zip, 0); // comment length
    zip
}

/// Emits exactly one complete facet while allowing the declared facet count to
/// disagree with the payload. All allocations have a fixed, tiny upper bound.
fn one_facet_binary_stl(declared_facets: u32) -> Vec<u8> {
    let mut stl = Vec::with_capacity(134);
    stl.resize(80, 0);
    let header = b"vectra audit binary STL";
    stl[..header.len()].copy_from_slice(header);
    stl.extend_from_slice(&declared_facets.to_le_bytes());
    for coordinate in [0.0f32; 3] {
        stl.extend_from_slice(&coordinate.to_le_bytes());
    }
    for vertex in VALID_TRIANGLE {
        for coordinate in vertex {
            stl.extend_from_slice(&coordinate.to_le_bytes());
        }
    }
    stl.extend_from_slice(&VALID_TRIANGLE_ATTRIBUTE.to_le_bytes());
    stl
}

fn vertices_mm(triangle: &QuantizedTriangleMicron) -> [[f32; 3]; 3] {
    // Copy packed fields before creating references to their contents.
    let v0 = triangle.v0;
    let v1 = triangle.v1;
    let v2 = triangle.v2;
    [v0, v1, v2].map(|vertex| vertex.map(|quantized| f32::from(quantized) * 0.004))
}

#[track_caller]
fn assert_dimensions(triangles: &[QuantizedTriangleMicron], expected_mm: [f32; 3]) {
    assert!(!triangles.is_empty(), "dimension check needs geometry");
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    for triangle in triangles {
        for vertex in vertices_mm(triangle) {
            for axis in 0..3 {
                min[axis] = min[axis].min(vertex[axis]);
                max[axis] = max[axis].max(vertex[axis]);
            }
        }
    }
    for axis in 0..3 {
        let actual = max[axis] - min[axis];
        assert!(
            (actual - expected_mm[axis]).abs() <= 0.02,
            "axis {axis} extent changed under auto-centering: expected {} mm, got {actual} mm",
            expected_mm[axis],
        );
    }
}

#[test]
fn valid_tiny_binary_stl_control_ingests() {
    let stl = one_facet_binary_stl(1);
    assert_eq!(stl.len(), 134, "control fixture must be one complete facet");
    let (triangles, _) = ingest_and_autocenter_mesh(&stl).expect("valid binary STL must ingest");
    assert_eq!(triangles.len(), 1);
    let flags = triangles[0].flags;
    assert_eq!(flags, VALID_TRIANGLE_ATTRIBUTE);
    assert_dimensions(&triangles, [4.0, 6.0, 5.0]);
}

#[test]
fn valid_tiny_ascii_stl_control_ingests() {
    let triangles =
        ingest_ascii_stl_bytes(VALID_ASCII_STL.as_bytes()).expect("valid ASCII STL must parse");
    assert_eq!(triangles.len(), 1);
    let vertices = vertices_mm(&triangles[0]);
    for (actual, expected) in vertices
        .iter()
        .flatten()
        .zip(VALID_TRIANGLE.iter().flatten())
    {
        assert!((actual - expected).abs() <= 0.004);
    }
    assert_dimensions(&triangles, [4.0, 6.0, 5.0]);

    let (centered, _) = ingest_and_autocenter_mesh(VALID_ASCII_STL.as_bytes())
        .expect("valid ASCII STL must also pass high-level ingest");
    assert_dimensions(&centered, [4.0, 6.0, 5.0]);
}

#[test]
#[ignore = "AUDIT NEW-05 known defect; unignore after production fix"]
fn new_05_standard_deflated_opc_3mf_ingests_model_part() {
    let archive = deflated_opc_3mf();
    assert!(archive.starts_with(b"PK\x03\x04"));
    // Independently pinned with Python binascii.crc32 during fixture creation.
    assert_eq!(zip_crc32_ieee(MODEL_XML.as_bytes()), 0x15da_d51c);

    let (triangles, _) =
        ingest_and_autocenter_mesh(&archive).expect("standard deflated OPC 3MF must ingest");
    assert_eq!(triangles.len(), 1);
    assert_dimensions(&triangles, [10.0, 20.0, 5.0]);
}

#[test]
#[ignore = "AUDIT NEW-05 known defect; unignore after production fix"]
fn new_05_raw_3mf_inch_units_scale_before_autocentering() {
    let xml = concat!(
        r#"<?xml version="1.0" encoding="UTF-8"?>"#,
        r#"<model unit="inch" xml:lang="en-US" xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02">"#,
        r#"<resources><object id="1" type="model"><mesh><vertices>"#,
        r#"<vertex x="0" y="0" z="0"/><vertex x="1" y="0" z="0"/>"#,
        r#"<vertex x="0" y="1" z="1"/></vertices><triangles>"#,
        r#"<triangle v1="0" v2="1" v3="2"/></triangles></mesh></object></resources>"#,
        r#"<build><item objectid="1"/></build></model>"#,
    );

    let (triangles, _) =
        ingest_and_autocenter_mesh(xml.as_bytes()).expect("raw inch-unit 3MF XML must ingest");
    assert_eq!(triangles.len(), 1);
    // Auto-centering is a translation: each one-inch extent must be 25.4 mm.
    assert_dimensions(&triangles, [25.4, 25.4, 25.4]);
}

#[test]
#[ignore = "AUDIT NEW-05 known defect; unignore after production fix"]
fn new_05_raw_3mf_scopes_object_indices_and_applies_build_transforms() {
    let xml = concat!(
        r#"<?xml version="1.0" encoding="UTF-8"?>"#,
        r#"<model unit="millimeter" xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02"><resources>"#,
        r#"<object id="1" type="model"><mesh><vertices>"#,
        r#"<vertex x="0" y="0" z="0"/><vertex x="1" y="0" z="0"/><vertex x="0" y="1" z="0"/>"#,
        r#"</vertices><triangles><triangle v1="0" v2="1" v3="2"/></triangles></mesh></object>"#,
        r#"<object id="2" type="model"><mesh><vertices>"#,
        r#"<vertex x="0" y="0" z="0"/><vertex x="2" y="0" z="0"/><vertex x="0" y="2" z="0"/>"#,
        r#"</vertices><triangles><triangle v1="0" v2="1" v3="2"/></triangles></mesh></object>"#,
        // Resources are not emitted unless referenced by the build.
        r#"<object id="99" type="model"><mesh><vertices>"#,
        r#"<vertex x="100" y="100" z="100"/><vertex x="101" y="100" z="100"/>"#,
        r#"<vertex x="100" y="101" z="100"/></vertices><triangles>"#,
        r#"<triangle v1="0" v2="1" v3="2"/></triangles></mesh></object></resources>"#,
        r#"<build><item objectid="1"/>"#,
        r#"<item objectid="2" transform="2 0 0 0 2 0 0 0 2 3 4 5"/></build></model>"#,
    );

    let (triangles, _) =
        ingest_and_autocenter_mesh(xml.as_bytes()).expect("raw multi-object 3MF XML must ingest");
    assert_eq!(
        triangles.len(),
        2,
        "only the two build items, using object-local vertex indices, belong in the mesh",
    );
    // Object 2's local 2 mm legs become 4 mm under the item transform, then
    // translate to x=3..7, y=4..8, z=5. Object 1 spans x/y=0..1 at z=0.
    assert_dimensions(&triangles, [7.0, 8.0, 5.0]);
    let transformed = triangles
        .iter()
        .filter(|triangle| {
            vertices_mm(triangle)
                .iter()
                .all(|vertex| (vertex[2] - 5.0).abs() <= 0.004)
        })
        .count();
    assert_eq!(transformed, 1, "the second build item must move to z=5");
}

#[test]
#[ignore = "AUDIT NEW-06 known defect; unignore after production fix"]
fn new_06_truncated_binary_stl_is_rejected() {
    // Declares two facets but contains only one complete 50-byte facet record.
    let truncated = one_facet_binary_stl(2);
    assert!(ingest_and_autocenter_mesh(&truncated).is_err());
}

#[test]
#[ignore = "AUDIT NEW-06 known defect; unignore after production fix"]
fn new_06_binary_stl_trailing_bytes_are_rejected() {
    let mut with_trailing_bytes = one_facet_binary_stl(1);
    with_trailing_bytes.extend_from_slice(&[0xde, 0xad, 0xbe, 0xef]);
    assert!(ingest_and_autocenter_mesh(&with_trailing_bytes).is_err());
}

#[test]
#[ignore = "AUDIT NEW-06 known defect; unignore after production fix"]
fn new_06_malformed_ascii_facet_structure_is_rejected() {
    let malformed = [
        concat!(
            "solid orphan_vertices\n",
            "vertex 0 0 0\nvertex 1 0 0\nvertex 0 1 0\n",
            "endsolid orphan_vertices\n",
        ),
        concat!(
            "solid missing_loop\n",
            "facet normal 0 0 1\n",
            "vertex 0 0 0\nvertex 1 0 0\nvertex 0 1 0\n",
            "endfacet\nendsolid missing_loop\n",
        ),
        concat!(
            "solid cross_facet_vertices\n",
            "facet normal 0 0 1\nouter loop\n",
            "vertex 0 0 0\nvertex 1 0 0\nendloop\nendfacet\n",
            "facet normal 0 0 1\nouter loop\n",
            "vertex 0 1 0\nendloop\nendfacet\n",
            "endsolid cross_facet_vertices\n",
        ),
    ];

    for input in malformed {
        assert!(
            ingest_ascii_stl_bytes(input.as_bytes()).is_err(),
            "structurally malformed ASCII STL was accepted:\n{input}",
        );
    }
}
