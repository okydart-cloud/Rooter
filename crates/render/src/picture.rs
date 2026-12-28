//! All that is needed to draw a picture again from the same place.

use crate::gpu::{GpuMaterial, GpuObject, Globals, Layer, MAX_LAYERS, STEP};
use crate::light::{self, Ball, Lamp, Plan};
use crate::meshes::{Counted, Strands, Triangles, Wanted, upload};
use crate::pathtrace::PtSource;
use crate::{Frame, Renderer, Shading, helpers, middle};
use glam::{Mat4, Vec3, Vec4};
use rooter_core::camera::View;
use rooter_core::command::to_srgb;
use rooter_core::draw::DrawEdge;
use rooter_core::scene::{Light, Material, SelectMode, World};
use rooter_core::texture::HdriData;
use rooter_core::{Editor, MeshData, ObjectKind, mesh};
use std::collections::HashMap;
use std::sync::Arc;
use wgpu::util::DeviceExt;

/// One mesh to draw, with its number in the list of objects.
pub struct Item {
    pub at: u32,
    pub triangles: Option<Triangles>,
    pub strands: Option<Strands>,
    /// Whether its strands shine as hair does.
    pub hair: bool,
    /// Its edges, when they are to be seen.
    pub edges: Counted,
    pub selected: bool,
    pub bounds: Option<(Vec3, Vec3)>,
}

/// The mesh being edited.
pub struct Cage {
    pub at: u32,
    pub edges: Counted,
    pub dots: Counted,
    pub on_top: bool,
}

/// All that makes a difference to the light of a scene, wherever one looks from.
#[derive(Clone, PartialEq)]
pub struct Contents {
    objects: Vec<(u32, Mat4, Vec<String>, u32)>,
    meshes: Vec<Same>,
    lamps: Vec<(Mat4, Light)>,
    materials: Vec<Material>,
    images: Vec<SameBytes>,
    hdri: Option<SameHdri>,
    world: World,
}

/// A mesh that is equal only to itself.
#[derive(Clone)]
struct Same(Arc<MeshData>);

impl PartialEq for Same {
    fn eq(&self, o: &Self) -> bool {
        Arc::ptr_eq(&self.0, &o.0)
    }
}

#[derive(Clone)]
struct SameBytes(Arc<Vec<u8>>);

impl PartialEq for SameBytes {
    fn eq(&self, o: &Self) -> bool {
        Arc::ptr_eq(&self.0, &o.0)
    }
}

#[derive(Clone)]
struct SameHdri(Arc<HdriData>);

impl PartialEq for SameHdri {
    fn eq(&self, o: &Self) -> bool {
        Arc::ptr_eq(&self.0, &o.0)
    }
}

/// A view for the shaders: its matrix, how to get a depth in it, and the eye, or with 0 the way towards it.
pub type SeenFrom = (Mat4, [f32; 4], [f32; 4]);

/// Where everything was in a picture.
pub struct Last {
    seen: SeenFrom,
    objects: HashMap<u32, Mat4>,
    pub contents: Contents,
}

pub struct Picture {
    pub shading: Shading,
    pub grid: bool,
    /// Where the scene is seen from, without a pass's own changes.
    pub globals: Globals,
    pub globals_buffer: wgpu::Buffer,
    pub lights_buffer: wgpu::Buffer,
    pub group: wgpu::BindGroup,
    /// The same, for shadow maps with thicker strands.
    pub thick_buffer: wgpu::Buffer,
    pub thick_group: wgpu::BindGroup,
    pub numbers: wgpu::BindGroup,
    pub items: Vec<Item>,
    pub cage: Option<Cage>,
    pub helpers: Counted,
    pub extra: Counted,
    pub lamps: Vec<Lamp>,
    pub plan: Plan,
    pub ball: Option<Ball>,
    pub hdri: Option<Arc<HdriData>>,
    pub pt_sources: Vec<PtSource>,
    pub contents: Contents,
    /// The number of its contents: another one has the same shadows when this is the same.
    pub state: u64,
    /// Another one has the same light in the same places when this is the same.
    pub key: (View, [u32; 2], Contents),
}

impl Picture {
    pub fn now(&self) -> SeenFrom {
        let g = &self.globals;
        (g.matrix, depth_row(&self.key.0).into(), if g.size[3] > 0.5 { g.back } else { g.eye })
    }

    pub fn last(&self) -> Last {
        Last {
            seen: self.now(),
            objects: self.contents.objects.iter().map(|o| (o.0, o.1)).collect(),
            contents: self.contents.clone(),
        }
    }
}

/// How deep a place is before the eye, as a sum over its numbers.
fn depth_row(v: &View) -> Vec4 {
    -v.view_matrix().row(2)
}

/// A number in half as many bits.
pub fn half(x: f32) -> u16 {
    let bits = x.to_bits();
    let sign = (bits >> 16 & 0x8000) as u16;
    let e = (bits >> 23 & 255).cast_signed() - 112;
    if e <= 0 {
        return sign;
    }
    if e >= 31 {
        return sign | 0x7bff;
    }
    // Rounded; a full mantissa goes over into the exponent, as it should.
    (sign | ((e as u16) << 10) | (bits >> 13 & 0x3ff) as u16) + (bits >> 12 & 1) as u16
}

impl Renderer {
    /// Puts all that a picture shows on the GPU.
    #[allow(clippy::too_many_lines)]
    pub(crate) fn prepare(&mut self, editor: &mut Editor, frame: &Frame, size: [u32; 2], last: Option<&Last>) -> Picture {
        let scene = editor.scene().clone();
        let editing = if frame.overlays { scene.editing().map(|o| o.id) } else { None };

        // Texture array for all scene images.
        let tex_view = self.ensure_textures(&scene.images);
        let img_idx = |name: &Option<String>| -> i32 {
            name.as_deref()
                .and_then(|n| scene.images.iter().position(|img| img.name == n))
                .map_or(-1, |i| i as i32)
        };

        // Materials: 0 is for faces without one.
        let mut materials = vec![GpuMaterial {
            color: [0.8, 0.8, 0.8, 0.0],
            emission: [0.0, 0.0, 0.0, 0.5],
            soft: [0.0; 4],
            relief: [1.0, 1.0, 1.0, 1.0],
            coat: [0.0, 0.06, 0.0, 1.5],
            uv_xform: [1.0, 1.0, 0.0, 0.0],
            maps0: [-1; 4],
            maps1: [-1, -1, -1, 0],
            extra: [1.0, 0.0, 0.0, 0.0],
        }];
        let mut by_name = HashMap::new();
        for m in &scene.materials {
            by_name.insert(m.name.as_str(), materials.len() as u32);
            let ([r, g, b], e) = (m.color, m.emission.map(|x| x * m.emission_strength));
            let [x, y, z] = m.bump_size.map(|s| 1.0 / s.max(1e-6));
            let c_idx = img_idx(&m.color_map);
            let c_srgb = i32::from(
                c_idx >= 0 && scene.images.get(c_idx as usize).is_none_or(|img| img.srgb),
            );
            materials.push(GpuMaterial {
                color: [r, g, b, m.metallic],
                emission: [e[0], e[1], e[2], m.roughness],
                soft: [m.subsurface, m.subsurface_radius, m.bump, f32::from(u8::from(m.hair))],
                relief: [x, y, z, m.normal_strength],
                coat: [m.clearcoat, m.clearcoat_roughness, m.transmission, m.ior],
                uv_xform: [m.uv_scale[0], m.uv_scale[1], m.uv_offset[0], m.uv_offset[1]],
                maps0: [c_idx, img_idx(&m.normal_map), img_idx(&m.roughness_map), img_idx(&m.metallic_map)],
                maps1: [img_idx(&m.ao_map), img_idx(&m.alpha_map), img_idx(&m.emission_map), c_srgb],
                extra: [m.alpha, 0.0, 0.0, 0.0],
            });
        }

        // Object 0 is for lines that are in world space already.
        let nothing = GpuObject {
            world: Mat4::IDENTITY,
            before: Mat4::IDENTITY,
            normal: [[0.0; 4]; 3],
            info: [0, 1, 0, 0],
        };
        let mut objects = vec![nothing];
        let mut slots = vec![0u32];
        let mut items: Vec<Item> = Vec::new();
        let mut pt_sources: Vec<PtSource> = Vec::new();
        let mut cage = None;
        let mut contents = Contents {
            objects: Vec::new(),
            meshes: Vec::new(),
            lamps: Vec::new(),
            materials: scene.materials.clone(),
            images: scene.images.iter().map(|i| SameBytes(Arc::clone(&i.pixels))).collect(),
            hdri: scene.hdri.as_ref().map(|h| SameHdri(Arc::clone(h))),
            world: scene.world.clone(),
        };
        let (mut lo, mut hi) = (Vec3::MAX, Vec3::MIN);
        self.meshes.keep(|id| scene.by_id(id).is_some());
        for o in &scene.objects {
            if !scene.is_shown(o) {
                continue;
            }
            let world = scene.world(o);
            if let ObjectKind::Light(l) = &o.kind {
                contents.lamps.push((world, l.clone()));
            }
            let Some(base) = o.mesh() else { continue };
            let Some(done) = editor.evaluated(o.id).map(|e| Arc::clone(&e.mesh)) else { continue };
            let is_editing = editing == Some(o.id);
            let as_is = Arc::ptr_eq(&done, base);
            // What has neither faces nor thickness is seen by its edges.
            let bare = done.faces_num() == 0 && mesh::radii(&done).is_none();
            let edges = frame.wires || frame.shading == Shading::Wire || bare;
            let at = objects.len() as u32;
            let caged = is_editing && as_is;
            let want = Wanted { selection: caged, edges: edges || caged, dots: caged };
            let g = self.meshes.get(&self.device, &self.layouts, (o.id, false), &done, want, self.pictures);
            let (triangles, strands) = (g.triangles.clone(), g.strands.clone());
            let bounds = g.bounds.map(|b| light::moved(b, world));
            let lines = if edges && !caged { g.edges.clone().flatten() } else { None };
            if is_editing {
                let all = Wanted { selection: true, edges: true, dots: true };
                let g = if as_is {
                    g
                } else {
                    self.meshes.get(&self.device, &self.layouts, (o.id, true), base, all, self.pictures)
                };
                cage = Some(Cage {
                    at,
                    edges: g.edges.clone().flatten(),
                    dots: if scene.select_mode == SelectMode::Vertex { g.dots.clone().flatten() } else { None },
                    // The mesh under its modifiers is often inside the result, so it is drawn over it.
                    on_top: !as_is,
                });
            }
            if let Some((a, b)) = bounds {
                lo = lo.min(a);
                hi = hi.max(b);
            }
            let first = slots.len() as u32;
            let obj_mats: Vec<u32> = if o.materials.is_empty() {
                vec![0]
            } else {
                o.materials.iter().map(|m| by_name.get(m.as_str()).copied().unwrap_or(0)).collect()
            };
            slots.extend_from_slice(&obj_mats);
            if frame.shading == Shading::PathTraced {
                pt_sources.push(PtSource { mesh: Arc::clone(&done), world, materials: obj_mats });
            }
            let hair = o.materials.first().and_then(|m| scene.material(m)).is_some_and(|m| m.hair);
            let n = glam::Mat3::from_mat4(world);
            let n = if n.determinant().abs() > 1e-20 { n.inverse().transpose() } else { n };
            let selected = frame.overlays && o.selected && !is_editing;
            let flags = u32::from(caged)
                | u32::from(selected) << 1
                | u32::from(scene.active == Some(o.id)) << 2
                | u32::from(world.determinant() < 0.0) << 3;
            objects.push(GpuObject {
                world,
                before: last.and_then(|l| l.objects.get(&o.id)).copied().unwrap_or(world),
                normal: [n.x_axis, n.y_axis, n.z_axis].map(|c| c.extend(0.0).into()),
                info: [first, slots.len() as u32 - first, flags, 0],
            });
            contents.objects.push((o.id, world, o.materials.clone(), flags & 9));
            contents.meshes.push(Same(done));
            items.push(Item { at, triangles, strands, hair, edges: lines, selected, bounds });
        }

        let lit = matches!(frame.shading, Shading::Rendered | Shading::PathTraced);
        let ball = (lit && lo.x <= hi.x).then(|| Ball {
            middle: middle((lo, hi)),
            radius: ((hi - lo).length() / 2.0).max(1e-3) * 1.02,
            lo,
            hi,
        });
        let (lamps, own) = light::lamps(&scene, middle((lo, hi)));
        let plan = Plan::of(&lamps, ball);

        if self.contents.as_ref() != Some(&contents) {
            self.contents = Some(contents.clone());
            self.state += 1;
        }
        let init = |contents: &[u8], usage| {
            self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents, usage })
        };
        let storage = wgpu::BufferUsages::STORAGE;
        let mut globals = seen_from(frame, size);
        globals.mode[1] = lamps.len() as f32;
        globals.mode[2] = scene.world.light * if own { 0.45 } else { 0.7 };
        globals.tone = [
            scene.world.exposure,
            f32::from(u8::from(scene.world.show_hdri && scene.hdri.is_some())),
            scene.world.rotation.rem_euclid(360.0) / 360.0,
            0.0,
        ];
        globals.sky[2] = globals.tone[2];
        let behind = |k: f32| scene.world.background.map(|c| to_srgb((c * k).clamp(0.0, 1.0)));
        for (at, c) in [(&mut globals.low, behind(0.5)), (&mut globals.high, behind(1.6))] {
            at[..3].copy_from_slice(&c);
        }
        if let Some(l) = last {
            (globals.before, globals.depth_before, globals.eye_before) = l.seen;
        }
        let lights = light::shine(&lamps, &plan, 0);
        let changing = wgpu::BufferUsages::COPY_DST;
        let globals_buffer = init(bytemuck::bytes_of(&globals), wgpu::BufferUsages::UNIFORM | changing);
        let thick_buffer = init(bytemuck::bytes_of(&globals), wgpu::BufferUsages::UNIFORM | changing);
        let lights_buffer = init(bytemuck::cast_slice(&lights), storage | changing);
        let others = [
            init(bytemuck::cast_slice(&objects), storage),
            init(bytemuck::cast_slice(&materials), storage),
            init(bytemuck::cast_slice(&slots), storage),
        ];
        let group = |globals: &wgpu::Buffer| {
            use wgpu::BindingResource::{Sampler, TextureView};
            let entries = [
                (0, globals.as_entire_binding()),
                (1, others[0].as_entire_binding()),
                (2, others[1].as_entire_binding()),
                (3, others[2].as_entire_binding()),
                (4, lights_buffer.as_entire_binding()),
                (5, TextureView(&tex_view)),
                (6, Sampler(&self.tex_sampler)),
            ];
            self.group(&self.layouts.globals, &entries)
        };
        let mut bytes = vec![0u8; objects.len() * STEP];
        for (i, at) in bytes.chunks_exact_mut(STEP).enumerate() {
            at[..4].copy_from_slice(&(i as u32).to_le_bytes());
        }
        let bytes = init(&bytes, wgpu::BufferUsages::UNIFORM);
        let numbers = self.group(
            &self.layouts.number,
            &[(
                0,
                wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: &bytes,
                    offset: 0,
                    size: wgpu::BufferSize::new(16),
                }),
            )],
        );
        let vertex = wgpu::BufferUsages::VERTEX;
        let helpers = if frame.overlays && frame.helpers && scene.editing().is_none() {
            upload(&self.device, &helpers::lines(&scene, &frame.view, size[1] as f32 / frame.scale), vertex)
        } else {
            None
        };
        let extra: Vec<DrawEdge> = frame.lines.iter().map(|&(a, b, kind)| DrawEdge { a, flags: kind << 4, b }).collect();
        Picture {
            state: self.state,
            shading: frame.shading,
            grid: frame.grid,
            globals,
            group: group(&globals_buffer),
            thick_group: group(&thick_buffer),
            globals_buffer,
            thick_buffer,
            lights_buffer,
            numbers,
            items,
            cage,
            helpers,
            extra: upload(&self.device, &extra, vertex),
            lamps,
            plan,
            ball,
            hdri: scene.hdri.clone(),
            pt_sources,
            key: (frame.view, size, contents.clone()),
            contents,
        }
    }
}

pub const NO_LAYER: Layer = Layer { matrix: Mat4::IDENTITY, eye: [0.0; 4], info: [0.0; 4], light: [0.0; 4] };

/// What the shaders know of the view. The rest is for others to fill in.
fn seen_from(frame: &Frame, size: [u32; 2]) -> Globals {
    let v = &frame.view;
    let ortho = v.ortho && v.through.is_none();
    let aspect = size[0] as f32 / size[1] as f32;
    let matrix = v.matrix(aspect);
    let projection = v.projection(aspect);
    let far = projection.z_axis.z;
    // Seen flat from a side, the grid stands up.
    let look = v.forward().abs();
    let axis = if ortho && look.y > 0.999 {
        1.0
    } else if ortho && look.x > 0.999 {
        0.0
    } else {
        2.0
    };
    let distance = if v.through.is_some() { v.eye().length().max(5.0) } else { v.distance };
    let (z, add) = (projection.z_axis.z, projection.w_axis.z);
    Globals {
        matrix,
        inverse: matrix.inverse(),
        before: matrix,
        depth_before: depth_row(v).into(),
        eye_before: if ortho { -v.forward() } else { v.eye() }.extend(f32::from(u8::from(!ortho))).into(),
        eye: if ortho { v.target } else { v.eye() }.extend(1.0).into(),
        right: v.right().extend(0.0).into(),
        up: v.up().extend(0.0).into(),
        back: (-v.forward()).extend(0.0).into(),
        size: [size[0] as f32, size[1] as f32, frame.scale, f32::from(u8::from(ortho))],
        overlay: [
            if ortho { 1.0 } else { 1.0015 },
            if ortho { far * distance * 0.002 } else { 0.0 },
            10f32.powf((distance / 5.0).log10().floor()),
            axis,
        ],
        mode: [
            match frame.shading {
                Shading::Solid => 0.0,
                Shading::Rendered => 1.0,
                Shading::Wire => 2.0,
                Shading::PathTraced => 3.0,
            },
            0.0,
            0.0,
            (distance * 9.0).max(1.0),
        ],
        sky: [0.0; 4],
        scatter: [1.0, 0.0, 0.0, 0.0],
        reach: [0.0; 4],
        low: [0.0, 0.0, 0.0, 2.0 / (projection.y_axis.y * size[1] as f32)],
        high: [0.0, 0.0, 0.0, 1.0],
        chance: [0.0, 0.0, 0.0, 1.0],
        flow: [1.0, 0.0, 1.0, 0.0],
        to_depth: if ortho { [-1.0 / z, add / z, 0.0, 0.0] } else { [add, z, 1.0, 0.0] },
        tone: [1.0, 0.0, 0.0, 0.0],
        layers: [NO_LAYER; MAX_LAYERS],
    }
}

#[cfg(test)]
mod tests {
    use super::half;

    #[test]
    fn numbers_in_half_the_bits() {
        for (x, want) in [(0.0, 0), (1.0, 0x3c00), (-2.0, 0xc000), (0.5, 0x3800), (65504.0, 0x7bff), (1e9, 0x7bff)] {
            assert_eq!(half(x), want, "{x}");
        }
    }
}
