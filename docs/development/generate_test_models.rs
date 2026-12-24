//! Test Model Generator
//!
//! Generates various STL test models programmatically to stress-test the slicer.
//! Models are designed to expose specific slicer behaviors:
//! - Thin walls, overhangs, bridges, holes, thin features, etc.

use std::fs::File;
use std::io::Write;
use std::path::Path;

/// Writes a binary STL file from triangles
fn write_binary_stl(path: &Path, triangles: &[[[f32; 3]; 3]]) -> std::io::Result<()> {
    let mut file = File::create(path)?;
    
    // 80-byte header
    let header = [0u8; 80];
    file.write_all(&header)?;
    
    // Triangle count (little-endian)
    let count = triangles.len() as u32;
    file.write_all(&count.to_le_bytes())?;
    
    for tri in triangles {
        // Compute normal
        let v0 = tri[0];
        let v1 = tri[1];
        let v2 = tri[2];
        
        let u = [v1[0] - v0[0], v1[1] - v0[1], v1[2] - v0[2]];
        let v = [v2[0] - v0[0], v2[1] - v0[1], v2[2] - v0[2]];
        
        let normal = [
            u[1] * v[2] - u[2] * v[1],
            u[2] * v[0] - u[0] * v[2],
            u[0] * v[1] - u[1] * v[0],
        ];
        
        let len = (normal[0]*normal[0] + normal[1]*normal[1] + normal[2]*normal[2]).sqrt();
        let normal = if len > 0.0 {
            [normal[0]/len, normal[1]/len, normal[2]/len]
        } else {
            [0.0, 0.0, 1.0]
        };
        
        // Normal
        file.write_all(&normal[0].to_le_bytes())?;
        file.write_all(&normal[1].to_le_bytes())?;
        file.write_all(&normal[2].to_le_bytes())?;
        
        // Vertices
        for v in tri {
            file.write_all(&v[0].to_le_bytes())?;
            file.write_all(&v[1].to_le_bytes())?;
            file.write_all(&v[2].to_le_bytes())?;
        }
        
        // Attribute byte count (2 bytes)
        file.write_all(&[0u8, 0u8])?;
    }
    
    Ok(())
}

/// Generate a cube
fn cube(center: [f32; 3], size: f32) -> Vec<[[f32; 3]; 3]> {
    let half = size / 2.0;
    let (cx, cy, cz) = (center[0], center[1], center[2]);
    
    let vertices = [
        [cx - half, cy - half, cz - half],
        [cx + half, cy - half, cz - half],
        [cx + half, cy + half, cz - half],
        [cx - half, cy + half, cz - half],
        [cx - half, cy - half, cz + half],
        [cx + half, cy - half, cz + half],
        [cx + half, cy + half, cz + half],
        [cx - half, cy + half, cz + half],
    ];
    
    // 12 triangles (2 per face)
    vec![
        // Bottom
        [vertices[0], vertices[3], vertices[1]],
        [vertices[1], vertices[3], vertices[2]],
        // Top
        [vertices[4], vertices[5], vertices[7]],
        [vertices[5], vertices[6], vertices[7]],
        // Front
        [vertices[0], vertices[1], vertices[4]],
        [vertices[1], vertices[5], vertices[4]],
        // Back
        [vertices[3], vertices[7], vertices[2]],
        [vertices[2], vertices[7], vertices[6]],
        // Left
        [vertices[0], vertices[4], vertices[3]],
        [vertices[3], vertices[4], vertices[7]],
        // Right
        [vertices[1], vertices[2], vertices[5]],
        [vertices[2], vertices[6], vertices[5]],
    ]
}

/// Generate a thin wall
fn thin_wall(center: [f32; 3], length: f32, height: f32, thickness: f32) -> Vec<[[f32; 3]; 3]> {
    let half_l = length / 2.0;
    let half_h = height / 2.0;
    let half_t = thickness / 2.0;
    let (cx, cy, cz) = (center[0], center[1], center[2]);
    
    let vertices = [
        [cx - half_l, cy - half_t, cz - half_h],
        [cx + half_l, cy - half_t, cz - half_h],
        [cx + half_l, cy + half_t, cz - half_h],
        [cx - half_l, cy + half_t, cz - half_h],
        [cx - half_l, cy - half_t, cz + half_h],
        [cx + half_l, cy - half_t, cz + half_h],
        [cx + half_l, cy + half_t, cz + half_h],
        [cx - half_l, cy + half_t, cz + half_h],
    ];
    
    vec![
        [vertices[0], vertices[3], vertices[1]],
        [vertices[1], vertices[3], vertices[2]],
        [vertices[4], vertices[5], vertices[7]],
        [vertices[5], vertices[6], vertices[7]],
        [vertices[0], vertices[1], vertices[4]],
        [vertices[1], vertices[5], vertices[4]],
        [vertices[3], vertices[7], vertices[2]],
        [vertices[2], vertices[7], vertices[6]],
        [vertices[0], vertices[4], vertices[3]],
        [vertices[3], vertices[4], vertices[7]],
        [vertices[1], vertices[2], vertices[5]],
        [vertices[2], vertices[6], vertices[5]],
    ]
}

/// Generate a cylinder (approximated with polygons)
fn cylinder(center: [f32; 3], radius: f32, height: f32, segments: usize) -> Vec<[[f32; 3]; 3]> {
    let mut triangles = Vec::new();
    let (cx, cy, cz) = (center[0], center[1], center[2]);
    let half_h = height / 2.0;
    
    let mut bottom_verts = Vec::new();
    let mut top_verts = Vec::new();
    
    for i in 0..segments {
        let angle = 2.0 * std::f32::consts::PI * i as f32 / segments as f32;
        let x = cx + radius * angle.cos();
        let y = cy + radius * angle.sin();
        bottom_verts.push([x, y, cz - half_h]);
        top_verts.push([x, y, cz + half_h]);
    }
    
    // Bottom cap
    for i in 1..segments-1 {
        triangles.push([bottom_verts[0], bottom_verts[i+1], bottom_verts[i]]);
    }
    
    // Top cap
    for i in 1..segments-1 {
        triangles.push([top_verts[0], top_verts[i], top_verts[i+1]]);
    }
    
    // Side walls
    for i in 0..segments {
        let next = (i + 1) % segments;
        triangles.push([bottom_verts[i], bottom_verts[next], top_verts[i]]);
        triangles.push([top_verts[i], bottom_verts[next], top_verts[next]]);
    }
    
    triangles
}

/// Generate a cone
fn cone(center: [f32; 3], radius: f32, height: f32, segments: usize) -> Vec<[[f32; 3]; 3]> {
    let mut triangles = Vec::new();
    let (cx, cy, cz) = (center[0], center[1], center[2]);
    let half_h = height / 2.0;
    
    let mut bottom_verts = Vec::new();
    let apex = [cx, cy, cz + half_h];
    
    for i in 0..segments {
        let angle = 2.0 * std::f32::consts::PI * i as f32 / segments as f32;
        let x = cx + radius * angle.cos();
        let y = cy + radius * angle.sin();
        bottom_verts.push([x, y, cz - half_h]);
    }
    
    // Bottom cap
    for i in 1..segments-1 {
        triangles.push([bottom_verts[0], bottom_verts[i+1], bottom_verts[i]]);
    }
    
    // Side walls
    for i in 0..segments {
        let next = (i + 1) % segments;
        triangles.push([bottom_verts[i], bottom_verts[next], apex]);
    }
    
    triangles
}

/// Generate a pyramid
fn pyramid(center: [f32; 3], base_size: f32, height: f32) -> Vec<[[f32; 3]; 3]> {
    let mut triangles = Vec::new();
    let half = base_size / 2.0;
    let (cx, cy, cz) = (center[0], center[1], center[2]);
    let half_h = height / 2.0;
    
    let base = [
        [cx - half, cy - half, cz - half_h],
        [cx + half, cy - half, cz - half_h],
        [cx + half, cy + half, cz - half_h],
        [cx - half, cy + half, cz - half_h],
    ];
    let apex = [cx, cy, cz + half_h];
    
    // Base
    triangles.push([base[0], base[3], base[1]]);
    triangles.push([base[1], base[3], base[2]]);
    
    // Sides
    triangles.push([base[0], base[1], apex]);
    triangles.push([base[1], base[2], apex]);
    triangles.push([base[2], base[3], apex]);
    triangles.push([base[3], base[0], apex]);
    
    triangles
}

/// Generate overhang test (90° overhang)
fn overhang_test() -> Vec<[[f32; 3]; 3]> {
    // A horizontal shelf with 90° overhang
    let mut triangles = Vec::new();
    
    // Vertical wall
    let wall = thin_wall([50.0, 50.0, 5.0], 20.0, 10.0, 2.0);
    triangles.extend(wall);
    
    // Horizontal overhang shelf
    let shelf = thin_wall([60.0, 50.0, 10.0], 10.0, 2.0, 20.0);
    triangles.extend(shelf);
    
    triangles
}

/// Generate bridge test
fn bridge_test() -> Vec<[[f32; 3]; 3]> {
    let mut triangles = Vec::new();
    
    // Two pillars
    let pillar1 = thin_wall([45.0, 50.0, 5.0], 5.0, 10.0, 5.0);
    let pillar2 = thin_wall([75.0, 50.0, 5.0], 5.0, 10.0, 5.0);
    triangles.extend(pillar1);
    triangles.extend(pillar2);
    
    // Bridge span between them
    let bridge = thin_wall([60.0, 50.0, 15.0], 25.0, 2.0, 5.0);
    triangles.extend(bridge);
    
    triangles
}

/// Generate hole test
fn hole_test() -> Vec<[[f32; 3]; 3]> {
    let mut triangles = Vec::new();
    
    // Cube with cylindrical hole
    let cube_tri = cube([50.0, 50.0, 10.0], 20.0);
    let hole = cylinder([50.0, 50.0, 10.0], 5.0, 20.0, 32);
    
    triangles.extend(cube_tri);
    triangles.extend(hole); // This creates overlapping geometry - in reality you'd need boolean ops
    
    triangles
}

/// Generate thin feature test (narrow spikes)
fn thin_feature_test() -> Vec<[[f32; 3]; 3]> {
    let mut triangles = Vec::new();
    
    // Base plate
    let base = thin_wall([50.0, 50.0, 1.0], 30.0, 2.0, 30.0);
    triangles.extend(base);
    
    // Thin spikes of decreasing thickness
    for i in 0..5 {
        let thickness = 1.0 - i as f32 * 0.15;
        let spike = thin_wall(
            [50.0 + i as f32 * 5.0, 50.0, 2.0 + thickness / 2.0],
            10.0, thickness, thickness
        );
        triangles.extend(spike);
    }
    
    triangles
}

/// Generate spiral vase test
fn spiral_vase() -> Vec<[[f32; 3]; 3]> {
    let mut triangles = Vec::new();
    let segments = 64;
    let height = 50.0;
    let base_radius = 20.0;
    let top_radius = 15.0;
    
    let mut prev_bottom = Vec::with_capacity(segments);
    let mut bottom_verts = Vec::with_capacity(segments);
    
    for layer in 0..50 {
        let z = layer as f32 * 1.0;
        let t = layer as f32 / 50.0;
        let radius = base_radius + (top_radius - base_radius) * t;
        let angle_offset = t * 4.0 * std::f32::consts::PI; // Twist
        
        bottom_verts.clear();
        for i in 0..segments {
            let angle = 2.0 * std::f32::consts::PI * i as f32 / segments as f32 + angle_offset;
            let x = 50.0 + radius * angle.cos();
            let y = 50.0 + radius * angle.sin();
            bottom_verts.push([x, y, z as f32]);
        }
        
        if !prev_bottom.is_empty() {
            for i in 0..segments {
                let next = (i + 1) % segments;
                triangles.push([prev_bottom[i], prev_bottom[next], bottom_verts[i]]);
                triangles.push([bottom_verts[i], prev_bottom[next], bottom_verts[next]]);
            }
        }
        
        std::mem::swap(&mut prev_bottom, &mut bottom_verts);
    }
    
    // Bottom cap
    if !prev_bottom.is_empty() {
        for i in 1..segments-1 {
            triangles.push([prev_bottom[0], prev_bottom[i+1], prev_bottom[i]]);
        }
    }
    
    triangles
}

/// Generate multi-island test
fn multi_island_test() -> Vec<[[f32; 3]; 3]> {
    let mut triangles = Vec::new();
    
    // Four separated cubes
    for i in 0..2 {
        for j in 0..2 {
            let x = 30.0 + i as f32 * 40.0;
            let y = 30.0 + j as f32 * 40.0;
            triangles.extend(cube([x, y, 10.0], 15.0));
        }
    }
    
    triangles
}

/// Generate stress test with many features
fn stress_test() -> Vec<[[f32; 3]; 3]> {
    let mut triangles = Vec::new();
    
    // Large base
    triangles.extend(cube([50.0, 50.0, 2.5], 50.0));
    
    // Thin walls around perimeter
    triangles.extend(thin_wall([50.0, 10.0, 10.0], 80.0, 20.0, 1.5));
    triangles.extend(thin_wall([50.0, 90.0, 10.0], 80.0, 20.0, 1.5));
    triangles.extend(thin_wall([10.0, 50.0, 10.0], 20.0, 80.0, 1.5));
    triangles.extend(thin_wall([90.0, 50.0, 10.0], 20.0, 80.0, 1.5));
    
    // Internal thin walls
    triangles.extend(thin_wall([30.0, 50.0, 10.0], 2.0, 40.0, 1.0));
    triangles.extend(thin_wall([70.0, 50.0, 10.0], 2.0, 40.0, 1.0));
    triangles.extend(thin_wall([50.0, 30.0, 10.0], 40.0, 2.0, 1.0));
    triangles.extend(thin_wall([50.0, 70.0, 10.0], 40.0, 2.0, 1.0));
    
    // Holes
    for i in 0..3 {
        for j in 0..3 {
            let x = 25.0 + i as f32 * 20.0;
            let y = 25.0 + j as f32 * 20.0;
            triangles.extend(cylinder([x, y, 10.0], 3.0, 25.0, 16));
        }
    }
    
    // Overhangs
    triangles.extend(overhang_test());
    
    // Bridge
    triangles.extend(bridge_test());
    
    triangles
}

fn main() -> std::io::Result<()> {
    let out_dir = Path::new("tests/fixtures/generated");
    std::fs::create_dir_all(out_dir)?;
    
    // Basic shapes
    write_binary_stl(&out_dir.join("cube_20mm.stl"), &cube([50.0, 50.0, 10.0], 20.0))?;
    write_binary_stl(&out_dir.join("cube_10mm.stl"), &cube([50.0, 50.0, 5.0], 10.0))?;
    write_binary_stl(&out_dir.join("cube_5mm.stl"), &cube([50.0, 50.0, 2.5], 5.0))?;
    
    write_binary_stl(&out_dir.join("cylinder_20mm.stl"), &cylinder([50.0, 50.0, 10.0], 10.0, 20.0, 32))?;
    write_binary_stl(&out_dir.join("cone_20mm.stl"), &cone([50.0, 50.0, 10.0], 10.0, 20.0, 32))?;
    write_binary_stl(&out_dir.join("pyramid_20mm.stl"), &pyramid([50.0, 50.0, 10.0], 20.0, 20.0))?;
    
    // Thin walls
    write_binary_stl(&out_dir.join("thin_wall_1mm.stl"), &thin_wall([50.0, 50.0, 5.0], 30.0, 10.0, 1.0))?;
    write_binary_stl(&out_dir.join("thin_wall_0.5mm.stl"), &thin_wall([50.0, 50.0, 5.0], 30.0, 10.0, 0.5))?;
    write_binary_stl(&out_dir.join("thin_wall_2mm.stl"), &thin_wall([50.0, 50.0, 5.0], 30.0, 10.0, 2.0))?;
    
    // Feature tests
    write_binary_stl(&out_dir.join("overhang_test.stl"), &overhang_test())?;
    write_binary_stl(&out_dir.join("bridge_test.stl"), &bridge_test())?;
    write_binary_stl(&out_dir.join("hole_test.stl"), &hole_test())?;
    write_binary_stl(&out_dir.join("thin_feature_test.stl"), &thin_feature_test())?;
    write_binary_stl(&out_dir.join("spiral_vase.stl"), &spiral_vase())?;
    write_binary_stl(&out_dir.join("multi_island_test.stl"), &multi_island_test())?;
    write_binary_stl(&out_dir.join("stress_test.stl"), &stress_test())?;
    
    println!("Generated test models in {:?}", out_dir);
    
    // List generated files
    for entry in std::fs::read_dir(out_dir)? {
        let entry = entry?;
        println!("  {:?}", entry.path());
    }
    
    Ok(())
}