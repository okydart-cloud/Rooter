//! Progressive GPU Compute Path Tracer: parallel binned-SAH BVH builder and GPU upload cache.

use bytemuck::{Pod, Zeroable};
use glam::{Mat3, Mat4, Vec3};
use rooter_core::draw::{self, fold};
use rooter_core::{MeshData, mesh};
use std::sync::Arc;
use wgpu::util::DeviceExt;

/// A node in the flat GPU BVH (32 bytes, 16-byte aligned).
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct PtNode {
    pub bmin: [f32; 3],
    /// When `tri_count > 0`: first triangle index. Otherwise: left child node index (right = left + 1).
    pub left_first: u32,
    pub bmax: [f32; 3],
    /// 0 = internal node, > 0 = leaf node containing `tri_count` triangles.
    pub tri_count: u32,
}

/// A world-space triangle for GPU path tracing (96 bytes, 16-byte aligned).
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct PtTri {
    pub v0: [f32; 3],
    pub mat: u32,
    pub e1: [f32; 3],
    pub n0: u32,
    pub e2: [f32; 3],
    pub n1: u32,
    pub uv0: [f32; 2],
    pub uv1: [f32; 2],
    pub uv2: [f32; 2],
    pub n2: u32,
    pub paint0: u32,
    pub paint1: u32,
    pub paint2: u32,
    pub _pad0: u32,
    pub _pad1: u32,
}

/// Uniform parameters for one path-tracing pass (48 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct PtParams {
    /// width, height, pass_index, tri_count
    pub size: [u32; 4],
    /// light_count, node_count, max_bounces, show_hdri
    pub info: [u32; 4],
    /// sky_strength, hdri_rot_turns, jitter_x, jitter_y
    pub sky: [f32; 4],
}

/// Cached GPU BVH buffers, rebuilt only when scene contents change (`state`).
pub struct PtCache {
    pub state: u64,
    pub nodes_buf: wgpu::Buffer,
    pub tris_buf: wgpu::Buffer,
    pub node_count: u32,
    pub tri_count: u32,
}

/// Source mesh instance to bake into the path-tracing BVH.
pub struct PtSource {
    pub mesh: Arc<MeshData>,
    pub world: Mat4,
    pub materials: Vec<u32>,
}

fn pack_normal(n: Vec3) -> u32 {
    let [x, y] = fold(n.normalize_or(Vec3::Z));
    u32::from(x as u16) | (u32::from(y as u16) << 16)
}

fn pack_rgba(c: [u8; 4]) -> u32 {
    u32::from_le_bytes(c)
}

/// Collects world-space triangles from all visible meshes (and tessellated strands) and builds an SAH BVH.
pub fn build_cache(device: &wgpu::Device, state: u64, sources: &[PtSource]) -> PtCache {
    let mut tris = Vec::new();
    for src in sources {
        let world = src.world;
        let nm = Mat3::from_mat4(world);
        let nm = if nm.determinant().abs() > 1e-20 { nm.inverse().transpose() } else { nm };
        let flipped = world.determinant() < 0.0;
        let mat_of = |slot: u16| -> u32 {
            src.materials
                .get(usize::from(slot))
                .or_else(|| src.materials.first())
                .copied()
                .unwrap_or(0)
        };

        if src.mesh.faces_num() > 0 {
            let surf = draw::surface(&src.mesh, false);
            tris.reserve(surf.triangles.len() / 3);
            for tri in surf.triangles.chunks_exact(3) {
                let (i0, i1, i2) = if flipped {
                    (tri[0] as usize, tri[2] as usize, tri[1] as usize)
                } else {
                    (tri[0] as usize, tri[1] as usize, tri[2] as usize)
                };
                let c0 = surf.corners[i0];
                let c1 = surf.corners[i1];
                let c2 = surf.corners[i2];
                let p0 = world.transform_point3(c0.pos.into());
                let p1 = world.transform_point3(c1.pos.into());
                let p2 = world.transform_point3(c2.pos.into());
                let e1 = p1 - p0;
                let e2 = p2 - p0;
                if e1.cross(e2).length_squared() < 1e-18 {
                    continue;
                }
                let n0 = (nm * draw::unfold(c0.normal)).normalize_or(Vec3::Z);
                let n1 = (nm * draw::unfold(c1.normal)).normalize_or(Vec3::Z);
                let n2 = (nm * draw::unfold(c2.normal)).normalize_or(Vec3::Z);
                tris.push(PtTri {
                    v0: p0.to_array(),
                    mat: mat_of(c0.slot),
                    e1: e1.to_array(),
                    n0: pack_normal(n0),
                    e2: e2.to_array(),
                    n1: pack_normal(n1),
                    uv0: c0.uv,
                    uv1: c1.uv,
                    uv2: c2.uv,
                    n2: pack_normal(n2),
                    paint0: pack_rgba(c0.paint),
                    paint1: pack_rgba(c1.paint),
                    paint2: pack_rgba(c2.paint),
                    _pad0: 0,
                    _pad1: 0,
                });
            }
        } else if let Some(radii) = mesh::radii(&src.mesh) {
            // Tessellate hair/grass strands into 3-sided tubes so strands appear in path-traced renders.
            let paints = mesh::colors(&src.mesh);
            let mat = mat_of(0);
            let scale = world.x_axis.truncate().length().max(1e-4);
            for &[a, b] in &src.mesh.edges {
                let (ia, ib) = (mesh::ix(a), mesh::ix(b));
                let pa = world.transform_point3(src.mesh.positions[ia].into());
                let pb = world.transform_point3(src.mesh.positions[ib].into());
                let dir = pb - pa;
                let len = dir.length();
                if len < 1e-6 {
                    continue;
                }
                let fwd = dir / len;
                let up = if fwd.z.abs() < 0.9 { Vec3::Z } else { Vec3::X };
                let u = fwd.cross(up).normalize();
                let v = fwd.cross(u);
                let ra = (radii[ia] * scale).max(1e-4);
                let rb = (radii[ib] * scale).max(1e-4);
                let ca = paints.as_ref().map_or([0; 4], |p| p[ia]);
                let cb = paints.as_ref().map_or([0; 4], |p| p[ib]);
                let ring_a: [Vec3; 3] = std::array::from_fn(|k| {
                    let ang = k as f32 * std::f32::consts::TAU / 3.0;
                    pa + (u * ang.cos() + v * ang.sin()) * ra
                });
                let ring_b: [Vec3; 3] = std::array::from_fn(|k| {
                    let ang = k as f32 * std::f32::consts::TAU / 3.0;
                    pb + (u * ang.cos() + v * ang.sin()) * rb
                });
                let norms: [Vec3; 3] = std::array::from_fn(|k| {
                    let ang = k as f32 * std::f32::consts::TAU / 3.0;
                    (u * ang.cos() + v * ang.sin()).normalize()
                });
                for k in 0..3 {
                    let kn = (k + 1) % 3;
                    let q = [
                        (ring_a[k], norms[k], ca),
                        (ring_a[kn], norms[kn], ca),
                        (ring_b[kn], norms[kn], cb),
                        (ring_b[k], norms[k], cb),
                    ];
                    for (t0, t1, t2) in [(0, 1, 2), (0, 2, 3)] {
                        let p0 = q[t0].0;
                        let e1 = q[t1].0 - p0;
                        let e2 = q[t2].0 - p0;
                        tris.push(PtTri {
                            v0: p0.to_array(),
                            mat,
                            e1: e1.to_array(),
                            n0: pack_normal(q[t0].1),
                            e2: e2.to_array(),
                            n1: pack_normal(q[t1].1),
                            uv0: [0.0, 0.0],
                            uv1: [1.0, 0.0],
                            uv2: [1.0, 1.0],
                            n2: pack_normal(q[t2].1),
                            paint0: pack_rgba(q[t0].2),
                            paint1: pack_rgba(q[t1].2),
                            paint2: pack_rgba(q[t2].2),
                            _pad0: 0,
                            _pad1: 0,
                        });
                    }
                }
            }
        }
    }

    let tri_count = tris.len() as u32;
    let (nodes, ordered_tris) = build_bvh(tris);
    let node_count = nodes.len() as u32;

    let nodes_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("pt_bvh_nodes"),
        contents: bytemuck::cast_slice(&nodes),
        usage: wgpu::BufferUsages::STORAGE,
    });
    let tris_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("pt_bvh_tris"),
        contents: bytemuck::cast_slice(&ordered_tris),
        usage: wgpu::BufferUsages::STORAGE,
    });

    PtCache { state, nodes_buf, tris_buf, node_count, tri_count }
}

#[derive(Clone, Copy)]
struct Aabb {
    min: Vec3,
    max: Vec3,
}

impl Aabb {
    const EMPTY: Self = Self { min: Vec3::splat(f32::INFINITY), max: Vec3::splat(f32::NEG_INFINITY) };

    #[inline]
    fn grow_point(&mut self, p: Vec3) {
        self.min = self.min.min(p);
        self.max = self.max.max(p);
    }

    #[inline]
    fn grow_box(&mut self, o: &Self) {
        self.min = self.min.min(o.min);
        self.max = self.max.max(o.max);
    }

    #[inline]
    fn area(&self) -> f32 {
        let e = self.max - self.min;
        if e.x < 0.0 || e.y < 0.0 || e.z < 0.0 {
            return 0.0;
        }
        e.x * e.y + e.y * e.z + e.z * e.x
    }
}

/// Top-down 8-bin SAH BVH builder. Reorders triangles into leaf-contiguous storage.
fn build_bvh(tris: Vec<PtTri>) -> (Vec<PtNode>, Vec<PtTri>) {
    if tris.is_empty() {
        return (
            vec![PtNode { bmin: [1e30; 3], left_first: 0, bmax: [-1e30; 3], tri_count: 0 }],
            vec![PtTri::zeroed()],
        );
    }
    let n = tris.len();
    let mut tboxes = Vec::with_capacity(n);
    let mut centroids = Vec::with_capacity(n);
    for t in &tris {
        let p0 = Vec3::from(t.v0);
        let p1 = p0 + Vec3::from(t.e1);
        let p2 = p0 + Vec3::from(t.e2);
        let mut b = Aabb::EMPTY;
        b.grow_point(p0);
        b.grow_point(p1);
        b.grow_point(p2);
        // Slightly pad degenerate flat triangles so slab tests never fail.
        let eps = Vec3::splat(1e-5);
        b.min -= eps;
        b.max += eps;
        tboxes.push(b);
        centroids.push((p0 + p1 + p2) * (1.0 / 3.0));
    }

    let mut indices: Vec<u32> = (0..n as u32).collect();
    let mut nodes: Vec<PtNode> = Vec::with_capacity(n * 2);
    nodes.push(PtNode { bmin: [0.0; 3], left_first: 0, bmax: [0.0; 3], tri_count: n as u32 });

    subdivide(0, 0, &mut nodes, &mut indices, &tboxes, &centroids);

    let ordered: Vec<PtTri> = indices.iter().map(|&i| tris[i as usize]).collect();
    (nodes, ordered)
}

const BINS: usize = 8;
const MAX_DEPTH: u32 = 28;

fn subdivide(
    node_idx: usize,
    depth: u32,
    nodes: &mut Vec<PtNode>,
    indices: &mut [u32],
    tboxes: &[Aabb],
    centroids: &[Vec3],
) {
    let first = nodes[node_idx].left_first as usize;
    let count = nodes[node_idx].tri_count as usize;

    let mut bounds = Aabb::EMPTY;
    let mut cbounds = Aabb::EMPTY;
    for &ti in &indices[first..first + count] {
        bounds.grow_box(&tboxes[ti as usize]);
        cbounds.grow_point(centroids[ti as usize]);
    }
    nodes[node_idx].bmin = bounds.min.to_array();
    nodes[node_idx].bmax = bounds.max.to_array();

    if count <= 4 || depth >= MAX_DEPTH {
        return;
    }

    let parent_cost = count as f32 * bounds.area();
    let mut best_axis = 0usize;
    let mut best_pos = 0.0f32;
    let mut best_cost = f32::INFINITY;

    for axis in 0..3 {
        let cmin = cbounds.min[axis];
        let cmax = cbounds.max[axis];
        let extent = cmax - cmin;
        if extent < 1e-6 {
            continue;
        }
        let scale = BINS as f32 / extent;
        let mut bin_boxes = [Aabb::EMPTY; BINS];
        let mut bin_counts = [0u32; BINS];
        for &ti in &indices[first..first + count] {
            let b = (((centroids[ti as usize][axis] - cmin) * scale) as usize).min(BINS - 1);
            bin_counts[b] += 1;
            bin_boxes[b].grow_box(&tboxes[ti as usize]);
        }
        let mut left_area = [0.0f32; BINS - 1];
        let mut left_count = [0u32; BINS - 1];
        let mut right_area = [0.0f32; BINS - 1];
        let mut right_count = [0u32; BINS - 1];
        let mut lb = Aabb::EMPTY;
        let mut rb = Aabb::EMPTY;
        let mut lc = 0u32;
        let mut rc = 0u32;
        for i in 0..BINS - 1 {
            lc += bin_counts[i];
            left_count[i] = lc;
            lb.grow_box(&bin_boxes[i]);
            left_area[i] = lb.area();

            let j = BINS - 1 - i;
            rc += bin_counts[j];
            right_count[j - 1] = rc;
            rb.grow_box(&bin_boxes[j]);
            right_area[j - 1] = rb.area();
        }
        let step = extent / BINS as f32;
        for i in 0..BINS - 1 {
            if left_count[i] == 0 || right_count[i] == 0 {
                continue;
            }
            let cost = left_count[i] as f32 * left_area[i] + right_count[i] as f32 * right_area[i];
            if cost < best_cost {
                best_cost = cost;
                best_axis = axis;
                best_pos = cmin + (i + 1) as f32 * step;
            }
        }
    }

    if best_cost >= parent_cost {
        return;
    }

    // Partition in-place around best_pos on best_axis.
    let mut i = first;
    let mut j = first + count - 1;
    while i <= j {
        if centroids[indices[i] as usize][best_axis] < best_pos {
            i += 1;
        } else {
            indices.swap(i, j);
            if j == 0 {
                break;
            }
            j -= 1;
        }
    }
    let left_count = i - first;
    if left_count == 0 || left_count == count {
        return;
    }

    let left_idx = nodes.len();
    nodes.push(PtNode { bmin: [0.0; 3], left_first: first as u32, bmax: [0.0; 3], tri_count: left_count as u32 });
    nodes.push(PtNode {
        bmin: [0.0; 3],
        left_first: i as u32,
        bmax: [0.0; 3],
        tri_count: (count - left_count) as u32,
    });
    nodes[node_idx].left_first = left_idx as u32;
    nodes[node_idx].tri_count = 0;

    subdivide(left_idx, depth + 1, nodes, indices, tboxes, centroids);
    subdivide(left_idx + 1, depth + 1, nodes, indices, tboxes, centroids);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bvh_handles_empty_and_cube() {
        let (nodes, tris) = build_bvh(Vec::new());
        assert_eq!(nodes.len(), 1);
        assert_eq!(tris.len(), 1);

        let starter = rooter_core::Scene::starter();
        let m = starter.by_name("Cube").unwrap().mesh().unwrap();
        let surf = draw::surface(m, false);
        let mut pts = Vec::new();
        for tri in surf.triangles.chunks_exact(3) {
            let p0 = Vec3::from(surf.corners[tri[0] as usize].pos);
            let p1 = Vec3::from(surf.corners[tri[1] as usize].pos);
            let p2 = Vec3::from(surf.corners[tri[2] as usize].pos);
            pts.push(PtTri {
                v0: p0.to_array(),
                mat: 0,
                e1: (p1 - p0).to_array(),
                n0: pack_normal(Vec3::Z),
                e2: (p2 - p0).to_array(),
                n1: pack_normal(Vec3::Z),
                uv0: [0.0; 2],
                uv1: [0.0; 2],
                uv2: [0.0; 2],
                n2: pack_normal(Vec3::Z),
                paint0: 0,
                paint1: 0,
                paint2: 0,
                _pad0: 0,
                _pad1: 0,
            });
        }
        let (nodes, ordered) = build_bvh(pts);
        assert_eq!(ordered.len(), 12);
        assert!(nodes.len() >= 3);
        assert!(nodes[0].bmin[0] <= -1.0 && nodes[0].bmax[0] >= 1.0);
    }
}
