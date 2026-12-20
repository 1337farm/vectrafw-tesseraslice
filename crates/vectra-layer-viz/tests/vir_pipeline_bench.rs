use std::time::Instant;
use tessera_render::bvh::{build_bead_bvh, BvhNode, PtBead};
use tessera_render::v2::PRINTED_ROLE_MASK;
use vectra_layer_viz::model::load_vir;
use vectra_layer_viz::viz::{append_layer_instances, collect_model_pt_beads, HeatSpec, Prefix};

#[test]
#[ignore]
fn bench_vir_end_to_end_stages() {
    let vir_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/benchy.vir");
    let bytes = std::fs::read(&vir_path).expect("target/benchy.vir must exist");

    // Warmup + 5 timed runs of load_vir
    let mut parse_ms = Vec::new();
    let mut model = None;
    for _ in 0..5 {
        let t0 = Instant::now();
        let m = load_vir("benchy.vir", &bytes).expect("load_vir");
        parse_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
        model = Some(m);
    }
    let model = model.unwrap();
    let li = model.layers.len() - 1;

    // Legacy bead extraction: append_layer_instances + collect_pt_beads
    let mut old_extract_ms = Vec::new();
    let mut old_beads = Vec::new();
    for _ in 0..5 {
        let t0 = Instant::now();
        let role = HeatSpec::role();
        let mut tmp = Prefix::default();
        let mut raw = Vec::new();
        for layer in &model.layers {
            tmp.lod.clear();
            tmp.hero.clear();
            append_layer_instances(&mut tmp, core::slice::from_ref(layer), &role);
            tessera_render::sweep::collect_pt_beads(&tmp.lod, PRINTED_ROLE_MASK, &mut raw);
            tessera_render::sweep::collect_pt_beads(&tmp.hero, PRINTED_ROLE_MASK, &mut raw);
        }
        old_extract_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
        old_beads = raw;
    }

    // New direct bead extraction: collect_model_pt_beads
    let mut new_extract_ms = Vec::new();
    let mut new_beads = Vec::new();
    for _ in 0..5 {
        let t0 = Instant::now();
        let raw = collect_model_pt_beads(&model, li, 1.0, PRINTED_ROLE_MASK, 0.0, 0.0);
        new_extract_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
        new_beads = raw;
    }
    assert_eq!(old_beads.len(), new_beads.len(), "exact bead count parity");

    // 1-pass 3-axis SAH BVH build
    let mut bvh_ms = Vec::new();
    let mut nodes_len = 0usize;
    let mut beads_len = 0usize;
    for _ in 0..5 {
        let t0 = Instant::now();
        let (nodes, beads) = build_bead_bvh(&new_beads, 4);
        bvh_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
        nodes_len = nodes.len();
        beads_len = beads.len();
    }

    let med = |v: &mut Vec<f64>| {
        v.sort_by(|a, b| a.partial_cmp(b).unwrap());
        v[v.len() / 2]
    };
    let p = med(&mut parse_ms);
    let oe = med(&mut old_extract_ms);
    let ne = med(&mut new_extract_ms);
    let b = med(&mut bvh_ms);
    let nodes_bytes = nodes_len * std::mem::size_of::<BvhNode>();
    let beads_bytes = beads_len * std::mem::size_of::<PtBead>();

    println!(
        "BENCH_STAGES | vir_bytes={} | layers={} | beads={} | parse={:.2}ms | extract_old={:.2}ms | extract_new={:.2}ms ({:.2}x) | bvh_1pass={:.2}ms | worker_total={:.2}ms | nodes_bytes={} | beads_bytes={}",
        bytes.len(),
        model.layers.len(),
        beads_len,
        p,
        oe,
        ne,
        oe / ne,
        b,
        p + ne + b,
        nodes_bytes,
        beads_bytes,
    );
}
