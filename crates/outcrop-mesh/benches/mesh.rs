//! Meshing one section among its neighbours, and what ambient occlusion and light cost in quads.

#[path = "../tests/common/mod.rs"]
mod common;

use std::collections::HashMap;
use std::hint::black_box;
use std::io::Write;

use common::World;
use criterion::{BenchmarkId, Criterion, criterion_group, criterion_main};
use outcrop_content::BlockRegistry;
use outcrop_mesh::{Neighbourhood, Quad, QuadFields, Scratch, SectionMesh, layout, mesh_section};
use outcrop_world::Light;

/// How many different landscapes to measure of each kind.
const SEEDS: u32 = 16;

/// The quads that would be left if `simplify` took something out of what must be equal to merge.
/// Splits the mesh into single faces and merges them again, along `u` first.
fn remerged(mesh: &SectionMesh, simplify: impl Fn(&mut QuadFields)) -> usize {
    let layers = [&mesh.opaque, &mesh.cutout, &mesh.translucent];
    let mut slices = HashMap::<_, Vec<Option<Quad>>>::new();
    for (layer, quads) in layers.into_iter().enumerate() {
        for quad in quads.iter().flatten() {
            let mut fields = quad.fields().expect("a direction");
            let [u, v] = layout::AXES[fields.face.index()].map(|axis| axis as usize);
            let slice = (
                layer,
                fields.face,
                fields.block[fields.face.axis() as usize],
            );
            let first = fields.block[v] as usize * 32 + fields.block[u] as usize;
            let (width, height) = (fields.width as usize, fields.height as usize);
            simplify(&mut fields);
            (fields.block, fields.width, fields.height) = ([0; 3], 1, 1);
            let faces = slices.entry(slice).or_insert_with(|| vec![None; 32 * 32]);
            for i in 0..height {
                faces[first + i * 32..][..width].fill(Some(Quad::new(&fields)));
            }
        }
    }
    let mut count = 0;
    for faces in slices.values_mut() {
        for i in 0..faces.len() {
            let Some(face) = faces[i] else { continue };
            count += 1;
            let row_end = (i / 32 + 1) * 32;
            let same = |f: &&Option<Quad>| **f == Some(face);
            let width = faces[i..row_end].iter().take_while(same).count();
            let mut start = i;
            while start < faces.len() && faces[start..][..width].iter().all(|f| *f == Some(face)) {
                faces[start..][..width].fill(None);
                start += 32;
            }
        }
    }
    count
}

fn report(registry: &BlockRegistry, name: &str, sections: &[Neighbourhood]) {
    let no_ao = |fields: &mut QuadFields| fields.ao = [3; 4];
    let no_light = |fields: &mut QuadFields| fields.light = [Light::DARK; 4];
    let mut scratch = Scratch::default();
    let mut mesh = SectionMesh::default();
    let mut sums = [0; 5];
    for around in sections {
        mesh_section(around, registry, &mut scratch, &mut mesh);
        let counts = [
            mesh.quad_count(),
            remerged(&mesh, |_| ()),
            remerged(&mesh, no_light),
            remerged(&mesh, no_ao),
            remerged(&mesh, |fields| {
                no_ao(fields);
                no_light(fields);
            }),
        ];
        for (sum, count) in sums.iter_mut().zip(counts) {
            *sum += count;
        }
    }
    if sums[0] == 0 {
        return;
    }
    let [meshed, full, ao, light, neither] = sums.map(|sum| sum as f64 / sections.len() as f64);
    // The result of the bench rather than a log.
    let _ = writeln!(
        std::io::stderr(),
        "{name}: {meshed:.0} quads per section. Merged again: {full:.0} with AO and light, \
         {ao:.0} with AO only, {light:.0} with light only, {neither:.0} with neither \
         (ratio {:.2})",
        full / neither,
    );
}

fn mesh(c: &mut Criterion) {
    let content = common::base_content();
    let registry = &content.blocks;
    let stone = registry.state("stone").expect("in the base pack");
    let many = |scene: &dyn Fn(u32) -> World| -> Vec<Neighbourhood> {
        (0..SEEDS).map(|seed| scene(seed).neighbourhood()).collect()
    };
    let scenes = [
        ("hills", many(&|seed| common::hills(registry, seed))),
        (
            "wooded_hills",
            many(&|seed| common::wooded_hills(registry, seed)),
        ),
        ("caves", many(&|seed| common::caves(registry, seed))),
        ("sea", many(&|seed| common::sea(registry, seed))),
        ("harbour", many(&|seed| common::harbour(registry, seed))),
        (
            "checkerboard",
            vec![common::checkerboard(registry).neighbourhood()],
        ),
        ("buried", vec![World::new(|_| stone).neighbourhood()]),
        ("air", vec![World::empty().neighbourhood()]),
    ];
    for (name, sections) in &scenes {
        report(registry, name, sections);
    }

    let mut group = c.benchmark_group("mesh_section");
    let mut scratch = Scratch::default();
    let mut mesh = SectionMesh::default();
    for (name, sections) in &scenes {
        // A different section each time, as in a real world: one alone would soon be learnt by
        // the branch predictor.
        let mut next = sections.iter().cycle();
        group.bench_function(BenchmarkId::from_parameter(name), |b| {
            b.iter(|| {
                let around = next.next().expect("it goes round");
                mesh_section(black_box(around), registry, &mut scratch, &mut mesh);
                black_box(&mut mesh);
            });
        });
    }
}

criterion_group!(benches, mesh);
criterion_main!(benches);
