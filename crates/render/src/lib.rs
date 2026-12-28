//! Draws a scene into a texture. The window shows that texture; an agent gets it as a PNG. Both see the
//! same light, so an agent sees what a person sees.
//!
//! A rendered picture is made of passes. Each sees the lamps from other points of them, takes the light of
//! the surroundings from another direction, and lets light that goes into skin come out elsewhere. Their
//! average has soft shadows and smooth edges. There is only this one way to light a scene:
//!
//! - While nothing changes, [`Renderer::refine`] adds passes to a sum until there are enough of them. Then
//!   the graphics card rests.
//! - While things move, each picture adds a pass or a few to what was seen before, which it finds at the
//!   place where it is now. So nothing jumps when a movement begins or ends.
//!
//! Depth is reversed: 1 near, 0 far away. In shadow maps it is the usual way round.

mod around;
mod gpu;
mod helpers;
pub mod labels;
mod light;
mod meshes;
mod pathtrace;
mod picture;

use around::Around;
use glam::Vec3;
use gpu::{DEPTH, KNOWN, LIGHT, Layer, Layouts, MASK, Pipelines, SAMPLES, SHADOW, STEP, TILE, WHAT};
use light::{Dice, Plan};
use meshes::{Counted, Meshes};
use picture::{Contents, Item, Last, Picture};
use rooter_core::Editor;
use rooter_core::camera::View;
use rooter_core::texture::{HdriData, ImageData};
use std::sync::Arc;
use wgpu::util::DeviceExt;

pub use gpu::FORMAT;
/// How many passes a rendered picture gets when nothing changes.
pub const PASSES: u32 = 96;
/// How many progressive samples a path-traced picture accumulates at rest.
pub const PT_PASSES: u32 = 128;
/// How many the first picture of all gets at once, and from how many on the sum is seen.
const FIRST: u32 = 8;
/// From here on only the sum is seen.
const ENOUGH: f32 = 32.0;
/// Of how many passes a picture is the average while one turns the view, and while the scene changes.
const TURNING: f32 = 24.0;
const CHANGING: f32 = 12.0;
/// In shadow maps one of so many strands stands for all, and is as much thicker.
const STANDS_FOR: u32 = 4;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Shading {
    /// Plain light that turns with the view.
    #[default]
    Solid,
    /// The scene's lights, materials and shadows.
    Rendered,
    /// Edges only.
    Wire,
    /// Progressive GPU Compute Monte Carlo Path Tracing (GI, reflections, glass refraction, HDRI).
    PathTraced,
}

/// What to draw and how.
#[derive(Clone, Debug, PartialEq)]
pub struct Frame {
    pub view: View,
    /// Pixels.
    pub size: [u32; 2],
    /// Pixels per point: lines and dots get thicker with it.
    pub scale: f32,
    pub shading: Shading,
    pub grid: bool,
    /// Outlines of the selection, lights and cameras, and the elements of the mesh being edited.
    pub overlays: bool,
    /// Of these the signs that stand for lights, cameras and empties.
    pub helpers: bool,
    /// The edges of every mesh over its surface.
    pub wires: bool,
    /// Lines in world space over everything, coloured by `flags >> 4` (see `line_color` in the shader).
    pub lines: Vec<([f32; 3], [f32; 3], u32)>,
}

impl Default for Frame {
    fn default() -> Self {
        Self {
            view: View::default(),
            size: [1280, 720],
            scale: 1.0,
            shading: Shading::Solid,
            grid: true,
            overlays: true,
            helpers: true,
            wires: false,
            lines: Vec::new(),
        }
    }
}

/// The textures one picture is drawn into. The window has one, pictures for agents another.
#[derive(Default)]
pub struct Target {
    size: [u32; 2],
    textures: Option<Textures>,
    /// Only for rendered pictures.
    light: Option<LightTextures>,
    /// What is seen while things move, and one to make the next in.
    seen: Option<Seen>,
    spare: Option<Seen>,
    picture: Option<Picture>,
    /// Where everything was in the last picture.
    last: Option<Last>,
    /// How many passes are in the sum.
    passes: u32,
    /// How many were made while things moved.
    made: u32,
    /// How many passes each picture of something that moves gets. More are smoother and take longer.
    pub at_once: u32,
}

struct Textures {
    output: wgpu::Texture,
    output_view: wgpu::TextureView,
    color: wgpu::TextureView,
    depth: wgpu::TextureView,
    mask: wgpu::TextureView,
    mask_group: wgpu::BindGroup,
}

struct LightTextures {
    /// Of one pass: its light, where everything was before, what is there to be lit, and how deep it is.
    one: wgpu::TextureView,
    moved: wgpu::TextureView,
    what: wgpu::TextureView,
    what_group: wgpu::BindGroup,
    depth: wgpu::TextureView,
    /// The movement of the nearest thing in each square of pixels.
    near: wgpu::TextureView,
    near_group: wgpu::BindGroup,
    sums: wgpu::Buffer,
    adding: wgpu::BindGroup,
}

struct Seen {
    size: [u32; 2],
    light: wgpu::TextureView,
    known: wgpu::TextureView,
}

impl Target {
    /// The finished picture, once something was rendered. It is another one after a change of size.
    #[must_use]
    pub fn view(&self) -> Option<&wgpu::TextureView> {
        self.textures.as_ref().map(|t| &t.output_view)
    }

    /// Whether [`Renderer::refine`] has something left to do.
    #[must_use]
    pub fn can_refine(&self) -> bool {
        self.picture.as_ref().is_some_and(|p| match p.shading {
            Shading::Rendered => self.passes < PASSES,
            Shading::PathTraced => self.passes < PT_PASSES,
            _ => false,
        })
    }

    /// How much of the picture comes from the sum.
    fn share(&self) -> f32 {
        if self.seen.is_none() {
            return 1.0;
        }
        let t = ((self.passes as f32 - FIRST as f32) / (ENOUGH - FIRST as f32)).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    }
}

/// The shadow maps, made anew when a scene needs more or fewer, and what is around the scene.
struct ShadowMaps {
    plan: Plan,
    maps: Vec<wgpu::TextureView>,
    group: wgpu::BindGroup,
    /// What each of them shows, and in which state the scene is there.
    layers: Vec<Layer>,
    state: u64,
    /// How many looks from the lamps and from the surroundings were drawn since the scene is so.
    drawn: u32,
    /// The number of the next look, for its dice.
    next: u32,
}

struct AroundMaps {
    source: Option<Arc<HdriData>>,
    around: Around,
    levels: wgpu::TextureView,
    even: wgpu::TextureView,
}

struct TextureCache {
    keys: Vec<(Arc<Vec<u8>>, u32, u32)>,
    view: wgpu::TextureView,
}

pub struct Renderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    layouts: Layouts,
    pipelines: Pipelines,
    shadows: Option<ShadowMaps>,
    around: Option<AroundMaps>,
    tex_cache: Option<TextureCache>,
    pt_cache: Option<pathtrace::PtCache>,
    smooth: wgpu::Sampler,
    tex_sampler: wgpu::Sampler,
    meshes: Meshes,
    /// How many pictures were drawn.
    pictures: u64,
    /// What the last one showed, and how often that has changed.
    contents: Option<Contents>,
    state: u64,
}

/// A GPU without a window.
pub fn headless() -> Result<(wgpu::Device, wgpu::Queue, String), String> {
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = wgpu::Backends::VULKAN | wgpu::Backends::DX12;
    let instance = wgpu::Instance::new(desc);
    let options = wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        ..Default::default()
    };
    let adapter =
        pollster::block_on(instance.request_adapter(&options)).map_err(|e| format!("no usable graphics card: {e}"))?;
    let info = adapter.get_info();
    let (device, queue) =
        pollster::block_on(adapter.request_device(&device_descriptor(&adapter))).map_err(|e| e.to_string())?;
    Ok((device, queue, format!("{} ({})", info.name, info.backend)))
}

/// What we ask of a graphics card: little, so old ones do; but large meshes where it can.
#[must_use]
pub fn device_descriptor(adapter: &wgpu::Adapter) -> wgpu::DeviceDescriptor<'static> {
    let has = adapter.limits();
    wgpu::DeviceDescriptor {
        label: Some("rooter"),
        required_limits: wgpu::Limits {
            max_buffer_size: has.max_buffer_size.min(1 << 31),
            max_storage_buffer_binding_size: has.max_storage_buffer_binding_size.min(1 << 30),
            max_texture_dimension_2d: has.max_texture_dimension_2d.min(16384),
            ..Default::default()
        },
        // Many small allocations of video memory in place of few big ones that stay half empty.
        memory_hints: wgpu::MemoryHints::MemoryUsage,
        ..Default::default()
    }
}

impl Renderer {
    #[must_use]
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        let layouts = Layouts::new(device);
        Self {
            device: device.clone(),
            queue: queue.clone(),
            pipelines: Pipelines::new(device, &layouts),
            shadows: None,
            around: None,
            tex_cache: None,
            pt_cache: None,
            smooth: device.create_sampler(&wgpu::SamplerDescriptor {
                address_mode_u: wgpu::AddressMode::Repeat,
                address_mode_v: wgpu::AddressMode::ClampToEdge,
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                mipmap_filter: wgpu::MipmapFilterMode::Linear,
                ..Default::default()
            }),
            tex_sampler: device.create_sampler(&wgpu::SamplerDescriptor {
                address_mode_u: wgpu::AddressMode::Repeat,
                address_mode_v: wgpu::AddressMode::Repeat,
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                mipmap_filter: wgpu::MipmapFilterMode::Linear,
                anisotropy_clamp: 8,
                ..Default::default()
            }),
            layouts,
            meshes: Meshes::default(),
            pictures: 0,
            contents: None,
            state: 0,
        }
    }

    fn texture(&self, size: [u32; 2], format: wgpu::TextureFormat, samples: u32, usage: wgpu::TextureUsages) -> wgpu::Texture {
        self.device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: samples,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | usage,
            view_formats: &[],
        })
    }

    fn group(&self, layout: &wgpu::BindGroupLayout, entries: &[(u32, wgpu::BindingResource<'_>)]) -> wgpu::BindGroup {
        let entries: Vec<_> = entries
            .iter()
            .map(|(binding, r)| wgpu::BindGroupEntry { binding: *binding, resource: r.clone() })
            .collect();
        self.device.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout, entries: &entries })
    }

    fn fit(&self, target: &mut Target, size: [u32; 2], lit: bool) {
        use wgpu::BindingResource::TextureView;
        let none = wgpu::TextureUsages::empty();
        let read = wgpu::TextureUsages::TEXTURE_BINDING;
        let view = |format, samples, usage| self.texture(size, format, samples, usage).create_view(&Default::default());
        if target.size != size || target.textures.is_none() {
            let output = self.texture(size, FORMAT, 1, read | wgpu::TextureUsages::COPY_SRC);
            let mask = view(MASK, 1, read);
            target.size = size;
            target.light = None;
            target.textures = Some(Textures {
                output_view: output.create_view(&Default::default()),
                output,
                color: view(FORMAT, SAMPLES, none),
                depth: view(DEPTH, SAMPLES, none),
                mask_group: self.group(&self.layouts.mask, &[(0, TextureView(&mask))]),
                mask,
            });
        }
        if !lit {
            (target.light, target.seen, target.spare, target.last) = (None, None, None, None);
        } else if target.light.is_none() {
            let one = view(LIGHT, 1, read);
            let sums = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("sums"),
                size: u64::from(size[0]) * u64::from(size[1]) * 16,
                usage: wgpu::BufferUsages::STORAGE,
                mapped_at_creation: false,
            });
            target.passes = 0;
            let (moved, what, depth) = (view(LIGHT, 1, read), view(WHAT, 1, read), view(DEPTH, 1, read));
            target.light = Some(LightTextures {
                adding: self.group(&self.layouts.adding, &[(0, TextureView(&one)), (1, sums.as_entire_binding())]),
                near_group: self.group(&self.layouts.near, &[(1, TextureView(&moved)), (2, TextureView(&depth))]),
                near: self
                    .texture(size.map(|x| x.div_ceil(TILE)), LIGHT, 1, read)
                    .create_view(&Default::default()),
                what_group: self.group(&self.layouts.what, &[(0, TextureView(&what)), (1, TextureView(&depth))]),
                moved,
                what,
                depth,
                sums,
                one,
            });
        }
    }

    /// Draws a frame into a target. When something moved since the last one, a rendered picture goes on from
    /// what was seen then; see also [`Self::refine`].
    pub fn render(&mut self, editor: &mut Editor, frame: &Frame, target: &mut Target) {
        let (picture, lit) = self.begin(editor, frame, target);
        // What is only drawn over the scene, such as the outline of what is selected, leaves its light alone.
        let same = target.picture.as_ref().is_some_and(|p| lit && p.shading == picture.shading && p.key == picture.key);
        if picture.shading == Shading::PathTraced {
            if !same || target.passes == 0 {
                (target.seen, target.spare, target.last, target.passes) = (None, None, None, 0);
                let init = target.at_once.clamp(1, 2);
                for _ in 0..init {
                    self.pathtrace_pass(&picture, target, target.passes);
                    target.passes += 1;
                }
            }
        } else if lit && !(same && target.seen.is_some()) {
            if target.passes > 0 && target.light.is_some() && target.seen.is_some() {
                self.settle(&picture, target);
            }
            target.passes = 0;
            let turned = target.last.as_ref().is_some_and(|l| l.contents == picture.contents);
            let most = if turned { TURNING } else { CHANGING };
            let n = if target.seen.is_none() { FIRST } else { target.at_once.clamp(1, FIRST) };
            for i in 0..n {
                let mut flow = [most, f32::from(u8::from(i == 0)), 0.0, 0.0];
                if target.seen.is_none() {
                    flow[0] = FIRST as f32;
                }
                self.light_pass(&picture, target, &Dice::of(target.made), flow);
                target.made = target.made.wrapping_add(1);
                self.follow(&picture, target);
            }
            target.last = Some(picture.last());
        }
        self.finish(&picture, target);
        target.picture = Some(picture);
    }

    /// Draws a frame as it looks when nothing moves, with so many passes at once.
    pub fn still(&mut self, editor: &mut Editor, frame: &Frame, target: &mut Target, passes: u32) {
        let (picture, lit) = self.begin(editor, frame, target);
        (target.seen, target.spare, target.last, target.passes) = (None, None, None, 0);
        target.picture = Some(picture);
        if lit {
            self.refine(target, passes);
        } else if let Some(p) = target.picture.take() {
            self.finish(&p, target);
            target.picture = Some(p);
        }
    }

    fn begin(&mut self, editor: &mut Editor, frame: &Frame, target: &mut Target) -> (Picture, bool) {
        let size = frame.size.map(|x| x.clamp(1, self.device.limits().max_texture_dimension_2d));
        let lit = matches!(frame.shading, Shading::Rendered | Shading::PathTraced);
        self.pictures += 1;
        self.fit(target, size, lit);
        (self.prepare(editor, frame, size, target.last.as_ref()), lit)
    }

    /// Makes a rendered or path-traced picture better by `n` more passes. Says whether there is more to do.
    pub fn refine(&mut self, target: &mut Target, n: u32) -> bool {
        if !target.can_refine() {
            return false;
        }
        let Some(picture) = target.picture.take() else { return false };
        let cap = if picture.shading == Shading::PathTraced { PT_PASSES } else { PASSES };
        let last = (target.passes + n).min(cap);
        if picture.shading == Shading::PathTraced {
            while target.passes < last {
                self.pathtrace_pass(&picture, target, target.passes);
                target.passes += 1;
            }
        } else {
            while target.passes < last {
                self.light_pass(&picture, target, &Dice::of(target.passes), [1.0, 0.0, 0.0, 1.0]);
                self.add(target);
                target.passes += 1;
            }
        }
        self.finish(&picture, target);
        target.picture = Some(picture);
        target.passes < cap
    }

    fn ensure_pathtrace(&mut self, p: &Picture) {
        if self.pt_cache.as_ref().is_some_and(|c| c.state == p.state) {
            return;
        }
        self.pt_cache = Some(pathtrace::build_cache(&self.device, p.state, &p.pt_sources));
    }

    fn pathtrace_pass(&mut self, p: &Picture, target: &Target, pass_idx: u32) {
        self.ensure_around(p.hdri.as_ref());
        self.ensure_pathtrace(p);
        let (Some(t), Some(around), Some(pt_cache)) = (&target.light, &self.around, &self.pt_cache) else { return };

        if pass_idx == 0 {
            let lights = light::shine(&p.lamps, &p.plan, 0);
            self.queue.write_buffer(&p.lights_buffer, 0, bytemuck::cast_slice(&lights));
        }
        let params = pathtrace::PtParams {
            size: [target.size[0], target.size[1], pass_idx, pt_cache.tri_count],
            info: [
                p.lamps.len() as u32,
                pt_cache.node_count,
                5,
                u32::from(p.globals.tone[1] > 0.5),
            ],
            sky: [p.globals.mode[2], p.globals.tone[2], 0.0, 0.0],
        };
        let params_buf = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("pt_params"),
            contents: bytemuck::bytes_of(&params),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        use wgpu::BindingResource::{Sampler, TextureView};
        let pt_group = self.group(
            &self.layouts.pathtrace,
            &[
                (0, params_buf.as_entire_binding()),
                (1, pt_cache.nodes_buf.as_entire_binding()),
                (2, pt_cache.tris_buf.as_entire_binding()),
                (3, t.sums.as_entire_binding()),
                (4, TextureView(&around.levels)),
                (5, Sampler(&self.smooth)),
            ],
        );

        let mut encoder = self.device.create_command_encoder(&Default::default());
        if pass_idx == 0 {
            // Write depth buffer once so grid, selection outlines, and gizmos occlude cleanly.
            let mut dpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("pt_depth"),
                color_attachments: &[],
                depth_stencil_attachment: Some(depth_attachment(&t.depth, Some(0.0), wgpu::StoreOp::Store)),
                ..Default::default()
            });
            dpass.set_bind_group(0, &p.group, &[]);
            dpass.set_pipeline(&self.pipelines.depth_only);
            p.items.iter().for_each(|i| triangles(&mut dpass, i, 0));
        }
        {
            let mut cpass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("pathtrace"),
                timestamp_writes: None,
            });
            cpass.set_pipeline(&self.pipelines.pathtrace);
            cpass.set_bind_group(0, &p.group, &[]);
            cpass.set_bind_group(1, &pt_group, &[]);
            cpass.dispatch_workgroups(target.size[0].div_ceil(8), target.size[1].div_ceil(8), 1);
        }
        self.queue.submit([encoder.finish()]);
    }

    fn ensure_around(&mut self, hdri: Option<&Arc<HdriData>>) {
        let same = self.around.as_ref().is_some_and(|a| match (&a.source, hdri) {
            (None, None) => true,
            (Some(x), Some(y)) => Arc::ptr_eq(x, y),
            _ => false,
        });
        if same {
            return;
        }
        let around = match hdri {
            Some(h) => Around::from_hdri(h),
            None => Around::studio(),
        };
        let map = |levels: &[around::Sphere]| {
            let [w, h] = levels[0].size;
            let bytes: Vec<u8> = levels
                .iter()
                .flat_map(|l| &l.light)
                .flat_map(|c| [c.x, c.y, c.z, 1.0].map(picture::half))
                .flat_map(u16::to_le_bytes)
                .collect();
            let desc = wgpu::TextureDescriptor {
                label: Some("around"),
                size: wgpu::Extent3d { width: w as u32, height: h as u32, depth_or_array_layers: 1 },
                mip_level_count: levels.len() as u32,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: LIGHT,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            };
            self.device
                .create_texture_with_data(&self.queue, &desc, wgpu::util::TextureDataOrder::MipMajor, &bytes)
                .create_view(&Default::default())
        };
        let (levels, even) = (map(&around.levels), map(std::slice::from_ref(&around.even)));
        self.around = Some(AroundMaps { source: hdri.cloned(), around, levels, even });
        // Rebuild shadow bind group so `around_image` & `even_image` update immediately.
        self.shadows = None;
    }

    pub(crate) fn ensure_textures(&mut self, images: &[Arc<ImageData>]) -> wgpu::TextureView {
        let same = self.tex_cache.as_ref().is_some_and(|c| {
            c.keys.len() == images.len()
                && c.keys
                    .iter()
                    .zip(images)
                    .all(|((p, w, h), img)| Arc::ptr_eq(p, &img.pixels) && *w == img.width && *h == img.height)
        });
        if same {
            return self.tex_cache.as_ref().unwrap().view.clone();
        }
        let view = if images.is_empty() {
            let desc = wgpu::TextureDescriptor {
                label: Some("textures_empty"),
                size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            };
            self.device
                .create_texture_with_data(
                    &self.queue,
                    &desc,
                    wgpu::util::TextureDataOrder::LayerMajor,
                    &[255, 255, 255, 255],
                )
                .create_view(&wgpu::TextureViewDescriptor {
                    dimension: Some(wgpu::TextureViewDimension::D2Array),
                    base_array_layer: 0,
                    array_layer_count: Some(1),
                    ..Default::default()
                })
        } else {
            let cap = if images.len() <= 8 {
                1024
            } else if images.len() <= 24 {
                512
            } else {
                256
            };
            let max_dim = images.iter().map(|i| i.width.max(i.height)).max().unwrap_or(64);
            let side = max_dim.next_power_of_two().clamp(64, cap);
            let mips = side.trailing_zeros() + 1;
            let mut all_bytes = Vec::new();
            for img in images {
                let mut cur = rooter_core::texture::resize_rgba(&img.pixels, img.width, img.height, side, side);
                all_bytes.extend_from_slice(&cur);
                let mut w = side;
                for _ in 1..mips {
                    let nw = (w / 2).max(1);
                    let mut next = vec![0u8; (nw * nw * 4) as usize];
                    for y in 0..nw {
                        for x in 0..nw {
                            let mut acc = [0u32; 4];
                            for dy in 0..2 {
                                for dx in 0..2 {
                                    let sx = (x * 2 + dx).min(w - 1);
                                    let sy = (y * 2 + dy).min(w - 1);
                                    let si = ((sy * w + sx) * 4) as usize;
                                    for c in 0..4 {
                                        acc[c] += u32::from(cur[si + c]);
                                    }
                                }
                            }
                            let di = ((y * nw + x) * 4) as usize;
                            for c in 0..4 {
                                next[di + c] = ((acc[c] + 2) / 4) as u8;
                            }
                        }
                    }
                    all_bytes.extend_from_slice(&next);
                    cur = next;
                    w = nw;
                }
            }
            let layers = images.len() as u32;
            let desc = wgpu::TextureDescriptor {
                label: Some("textures"),
                size: wgpu::Extent3d { width: side, height: side, depth_or_array_layers: layers },
                mip_level_count: mips,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            };
            self.device
                .create_texture_with_data(
                    &self.queue,
                    &desc,
                    wgpu::util::TextureDataOrder::LayerMajor,
                    &all_bytes,
                )
                .create_view(&wgpu::TextureViewDescriptor {
                    dimension: Some(wgpu::TextureViewDimension::D2Array),
                    base_array_layer: 0,
                    array_layer_count: Some(layers),
                    ..Default::default()
                })
        };
        let keys = images.iter().map(|i| (Arc::clone(&i.pixels), i.width, i.height)).collect();
        self.tex_cache = Some(TextureCache { keys, view: view.clone() });
        view
    }

    fn shadow_maps(&mut self, plan: &Plan, hdri: Option<&Arc<HdriData>>) {
        self.ensure_around(hdri);
        if self.shadows.as_ref().is_some_and(|s| s.plan == *plan) {
            return;
        }
        let Some(around) = &self.around else { return };
        let (size, layers) = (plan.size(), plan.layers);
        let all = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("shadow"),
            size: wgpu::Extent3d { width: size, height: size, depth_or_array_layers: layers },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: SHADOW,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let view = |dimension, first, count| {
            all.create_view(&wgpu::TextureViewDescriptor {
                dimension: Some(dimension),
                base_array_layer: first,
                array_layer_count: Some(count),
                ..Default::default()
            })
        };
        let whole = view(wgpu::TextureViewDimension::D2Array, 0, layers);
        let sampler = self.device.create_sampler(&wgpu::SamplerDescriptor {
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            compare: Some(wgpu::CompareFunction::LessEqual),
            ..Default::default()
        });
        use wgpu::BindingResource::{Sampler, TextureView};
        let group = self.group(
            &self.layouts.light,
            &[
                (0, TextureView(&whole)),
                (1, Sampler(&sampler)),
                (2, TextureView(&around.levels)),
                (3, TextureView(&around.even)),
                (4, Sampler(&self.smooth)),
            ],
        );
        let maps = (0..layers).map(|i| view(wgpu::TextureViewDimension::D2, i, 1)).collect();
        let nothing = picture::NO_LAYER;
        self.shadows = Some(ShadowMaps {
            plan: plan.clone(),
            maps,
            group,
            layers: vec![nothing; layers as usize],
            state: 0,
            drawn: 0,
            next: 0,
        });
    }

    /// The next look at the scene from each lamp and from the surroundings: which maps are to be drawn.
    fn look_again(&mut self, p: &Picture) -> Vec<(u32, Layer)> {
        self.shadow_maps(&p.plan, p.hdri.as_ref());
        let (Some(s), Some(around), Some(ball)) = (&mut self.shadows, &self.around, p.ball) else { return Vec::new() };
        if s.state != p.state {
            (s.state, s.drawn) = (p.state, 0);
        }
        let dice = Dice::of(s.next);
        let size = s.plan.size();
        let mut new = light::looks(&p.lamps, &s.plan, ball, s.drawn % s.plan.looks, &dice, size);
        let (mut d, light) = around.around.pick.at(dice.sky);
        // Rotate sky direction to match world.rotation!
        let rot = p.globals.tone[2] * std::f32::consts::TAU;
        if rot.abs() > 1e-6 {
            let (sr, cr) = rot.sin_cos();
            d = Vec3::new(d.x * cr - d.y * sr, d.x * sr + d.y * cr, d.z);
        }
        new.push((s.plan.sky[0] + s.drawn % s.plan.sky[1], light::sky(d, light, ball, &dice, size)));
        for (at, layer) in &new {
            s.layers[*at as usize] = *layer;
        }
        s.next = s.next.wrapping_add(1);
        s.drawn += 1;
        // Later on it matters only that there are enough, and which one is next.
        if s.drawn >= 3 * s.plan.looks * s.plan.sky[1] {
            s.drawn -= s.plan.looks * s.plan.sky[1];
        }
        new
    }

    /// One pass of a rendered picture into the textures for it. `flow` is as the shaders read it.
    fn light_pass(&mut self, p: &Picture, target: &Target, dice: &Dice, flow: [f32; 4]) {
        // While one turns the view, one new look a picture is enough.
        let settled = self.shadows.as_ref().is_some_and(|s| s.state == p.state && s.drawn >= s.plan.sky[1]);
        let new = if settled && flow[3] < 0.5 && flow[1] < 0.5 { Vec::new() } else { self.look_again(p) };
        let (Some(t), Some(shadows)) = (&target.light, &self.shadows) else { return };

        let mut g = p.globals;
        let lights = light::shine(&p.lamps, &p.plan, shadows.drawn.min(p.plan.looks));
        let begin = 3 * target.made.wrapping_add(target.passes) % p.plan.sky[1].max(1);
        g.sky = [p.plan.sky[0] as f32, shadows.drawn.min(p.plan.sky[1]) as f32, p.globals.tone[2], begin as f32];
        // Edges get smooth by looking past the pixel's middle by a little, another way each time.
        let by = (dice.pixel - 0.5) * 1.1;
        let shift = by * 2.0 / glam::Vec2::new(g.size[0], g.size[1]);
        g.matrix = glam::Mat4::from_translation(shift.extend(0.0)) * g.matrix;
        let lot = shadows.next % STANDS_FOR;
        g.chance = [by.x, -by.y, dice.chance, 1.0];
        g.scatter = light::direction(glam::Vec2::new(dice.turn, dice.soak.y)).extend(0.0).into();
        g.reach = std::array::from_fn(|i| {
            let x = (dice.soak.x + i as f32 / 4.0).fract().min(0.995);
            (-2.0 * (1.0 - x).ln()).sqrt() * 0.62
        });
        g.flow = flow;
        if flow[1] < 0.5 {
            // Nothing has moved since the pass before.
            (g.before, g.depth_before, g.eye_before) = p.now();
        }
        shadows.layers.iter().zip(&mut g.layers).for_each(|(m, at)| *at = *m);
        self.queue.write_buffer(&p.globals_buffer, 0, bytemuck::bytes_of(&g));
        self.queue.write_buffer(&p.lights_buffer, 0, bytemuck::cast_slice(&lights));
        // Few strands are all in the maps, as thick as they are; of many some stand for the others.
        let mut thick = g;
        thick.chance[3] = STANDS_FOR as f32;
        self.queue.write_buffer(&p.thick_buffer, 0, bytemuck::bytes_of(&thick));

        let mut encoder = self.device.create_command_encoder(&Default::default());
        for (k, layer) in &new {
            let map = &shadows.maps[*k as usize];
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("shadow"),
                depth_stencil_attachment: Some(depth_attachment(map, Some(1.0), wgpu::StoreOp::Store)),
                ..Default::default()
            });
            pass.set_bind_group(0, &p.group, &[]);
            let seen = || p.items.iter().filter(|i| i.bounds.is_some_and(|b| light::may_see(&layer.matrix, b)));
            pass.set_pipeline(&self.pipelines.shadow);
            seen().for_each(|i| triangles(&mut pass, i, *k));
            pass.set_pipeline(&self.pipelines.shadow_strand);
            for i in seen().filter(|i| i.strands.is_some()) {
                let many = i.strands.as_ref().is_some_and(|s| s.many);
                pass.set_bind_group(0, if many { &p.thick_group } else { &p.group }, &[]);
                strands(&mut pass, i, *k, many.then_some([lot, STANDS_FOR]));
            }
        }
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("found"),
                color_attachments: &[&t.one, &t.moved, &t.what].map(|v| Some(color_attachment(v, None))),
                depth_stencil_attachment: Some(depth_attachment(&t.depth, Some(0.0), wgpu::StoreOp::Store)),
                ..Default::default()
            });
            pass.set_bind_group(0, &p.group, &[]);
            pass.set_bind_group(2, &shadows.group, &[]);
            pass.set_pipeline(&self.pipelines.found);
            p.items.iter().for_each(|i| triangles(&mut pass, i, 0));
            for i in p.items.iter().filter(|i| i.strands.is_some()) {
                pass.set_pipeline(if i.hair { &self.pipelines.hair } else { &self.pipelines.found_strand });
                strands(&mut pass, i, 0, None);
            }
        }
        {
            let mut onto = color_attachment(&t.one, None);
            onto.ops.load = wgpu::LoadOp::Load;
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("light"),
                color_attachments: &[Some(onto)],
                ..Default::default()
            });
            pass.set_pipeline(&self.pipelines.light);
            pass.set_bind_group(0, &p.group, &[]);
            pass.set_bind_group(1, &t.what_group, &[]);
            pass.set_bind_group(2, &shadows.group, &[]);
            pass.draw(0..3, 0..1);
        }
        self.queue.submit([encoder.finish()]);
    }

    /// Adds the last pass to the sum.
    fn add(&self, target: &Target) {
        let Some(t) = &target.light else { return };
        let mut encoder = self.device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(if target.passes == 0 { &self.pipelines.begin } else { &self.pipelines.add });
            pass.set_bind_group(0, &t.adding, &[]);
            pass.dispatch_workgroups(target.size[0].div_ceil(8), target.size[1].div_ceil(8), 1);
        }
        self.queue.submit([encoder.finish()]);
    }

    fn new_seen(&self, size: [u32; 2]) -> Seen {
        let read = wgpu::TextureUsages::TEXTURE_BINDING;
        let view = |format| self.texture(size, format, 1, read).create_view(&Default::default());
        Seen { size, light: view(LIGHT), known: view(KNOWN) }
    }

    /// Draws over the whole of a picture that is seen while things move, which is then the one that is seen.
    fn onto_seen(&self, p: &Picture, target: &mut Target, way: &wgpu::RenderPipeline, group: &wgpu::BindGroup, near: bool) {
        let new = target.spare.take().filter(|s| s.size == target.size).unwrap_or_else(|| self.new_seen(target.size));
        let mut encoder = self.device.create_command_encoder(&Default::default());
        if let Some(t) = target.light.as_ref().filter(|_| near) {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("near"),
                color_attachments: &[Some(color_attachment(&t.near, None))],
                ..Default::default()
            });
            pass.set_pipeline(&self.pipelines.near);
            pass.set_bind_group(0, &p.group, &[]);
            pass.set_bind_group(1, &t.near_group, &[]);
            pass.draw(0..3, 0..1);
        }
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("follow"),
                color_attachments: &[Some(color_attachment(&new.light, None)), Some(color_attachment(&new.known, None))],
                ..Default::default()
            });
            pass.set_pipeline(way);
            pass.set_bind_group(0, &p.group, &[]);
            pass.set_bind_group(1, group, &[]);
            pass.draw(0..3, 0..1);
        }
        self.queue.submit([encoder.finish()]);
        target.spare = target.seen.replace(new);
    }

    /// Brings the last pass together with what was seen before.
    fn follow(&self, p: &Picture, target: &mut Target) {
        use wgpu::BindingResource::{Sampler, TextureView};
        let Some(t) = &target.light else { return };
        let nothing;
        let old = match &target.seen {
            Some(s) => s,
            None => {
                nothing = self.new_seen([1, 1]);
                &nothing
            }
        };
        let group = self.group(
            &self.layouts.follow,
            &[
                (0, TextureView(&t.one)),
                (1, TextureView(&t.moved)),
                (2, TextureView(&t.depth)),
                (3, TextureView(&old.light)),
                (4, TextureView(&old.known)),
                (5, Sampler(&self.smooth)),
                (6, TextureView(&t.near)),
            ],
        );
        self.onto_seen(p, target, &self.pipelines.follow, &group, true);
    }

    /// Before things move again: what the sum has come to is what the next picture goes on from.
    fn settle(&self, p: &Picture, target: &mut Target) {
        use wgpu::BindingResource::TextureView;
        let (Some(t), Some(s)) = (&target.light, &target.seen) else { return };
        if s.size != target.size {
            return;
        }
        let mut g = p.globals;
        g.high[3] = target.passes.max(1) as f32;
        g.flow = [TURNING, 0.0, target.share(), 0.0];
        self.queue.write_buffer(&p.globals_buffer, 0, bytemuck::bytes_of(&g));
        let group = self.group(
            &self.layouts.settle,
            &[(0, t.sums.as_entire_binding()), (3, TextureView(&s.light)), (4, TextureView(&s.known))],
        );
        self.onto_seen(p, target, &self.pipelines.settle, &group, false);
    }

    /// Draws the picture itself, and over it all that isn't part of the scene.
    #[allow(clippy::too_many_lines)]
    fn finish(&mut self, p: &Picture, target: &Target) {
        self.ensure_around(p.hdri.as_ref());
        let Some(tex) = &target.textures else { return };
        let Some(around) = &self.around else { return };
        let mut g = p.globals;
        g.high[3] = target.passes.max(1) as f32;
        g.flow = [1.0, 0.0, target.share(), 0.0];
        g.sky[2] = p.globals.tone[2];
        self.queue.write_buffer(&p.globals_buffer, 0, bytemuck::bytes_of(&g));
        let mut encoder = self.device.create_command_encoder(&Default::default());
        let outlined = p.items.iter().any(|i| i.selected) && p.shading != Shading::Wire;
        if outlined {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("mask"),
                color_attachments: &[Some(color_attachment(&tex.mask, None))],
                ..Default::default()
            });
            pass.set_bind_group(0, &p.group, &[]);
            let chosen = || p.items.iter().filter(|i| i.selected);
            pass.set_pipeline(&self.pipelines.mask);
            chosen().for_each(|i| triangles(&mut pass, i, 0));
            pass.set_pipeline(&self.pipelines.mask_strand);
            chosen().for_each(|i| strands(&mut pass, i, 0, None));
        }
        let shown = target
            .light
            .as_ref()
            .filter(|_| matches!(p.shading, Shading::Rendered | Shading::PathTraced))
            .map(|t| {
            use wgpu::BindingResource::{Sampler, TextureView};
            let seen = target.seen.as_ref().filter(|s| s.size == target.size).map_or(&t.one, |s| &s.light);
            let entries = [
                (0, t.sums.as_entire_binding()),
                (1, TextureView(seen)),
                (2, TextureView(&t.depth)),
                (3, TextureView(&around.levels)),
                (4, Sampler(&self.smooth)),
            ];
            self.group(&self.layouts.finish, &entries)
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("main"),
            color_attachments: &[Some(color_attachment(&tex.color, Some(&tex.output_view)))],
            depth_stencil_attachment: Some(depth_attachment(&tex.depth, Some(0.0), wgpu::StoreOp::Discard)),
            ..Default::default()
        });
        pass.set_bind_group(0, &p.group, &[]);
        if let Some(group) = &shown {
            pass.set_pipeline(&self.pipelines.finish);
            pass.set_bind_group(1, group, &[]);
            pass.draw(0..3, 0..1);
        } else {
            pass.set_pipeline(&self.pipelines.background);
            pass.draw(0..3, 0..1);
        }
        if p.shading == Shading::Solid {
            pass.set_pipeline(&self.pipelines.solid);
            p.items.iter().for_each(|i| triangles(&mut pass, i, 0));
            pass.set_pipeline(&self.pipelines.solid_strand);
            p.items.iter().for_each(|i| strands(&mut pass, i, 0, None));
        }
        if p.grid {
            pass.set_pipeline(&self.pipelines.grid);
            pass.draw(0..3, 0..1);
        }
        let instances = |pass: &mut wgpu::RenderPass<'_>, what: &Counted, object: u32| {
            if let Some((b, n)) = what {
                pass.set_bind_group(1, &p.numbers, &[object * STEP as u32]);
                pass.set_vertex_buffer(0, b.slice(..));
                pass.draw(0..4, 0..*n);
            }
        };
        pass.set_pipeline(&self.pipelines.line);
        p.items.iter().for_each(|i| instances(&mut pass, &i.edges, i.at));
        instances(&mut pass, &p.helpers, 0);
        if outlined {
            pass.set_pipeline(&self.pipelines.outline);
            pass.set_bind_group(1, &tex.mask_group, &[]);
            pass.draw(0..3, 0..1);
        }
        if let Some(c) = &p.cage {
            let ways = &self.pipelines;
            pass.set_pipeline(if c.on_top { &ways.line_on_top } else { &ways.line });
            instances(&mut pass, &c.edges, c.at);
            pass.set_pipeline(if c.on_top { &ways.dot_on_top } else { &ways.dot });
            instances(&mut pass, &c.dots, c.at);
        }
        pass.set_pipeline(&self.pipelines.line_on_top);
        instances(&mut pass, &p.extra, 0);
        drop(pass);
        self.queue.submit([encoder.finish()]);
    }

    /// The pixels of a target, RGBA, top row first.
    pub fn read(&self, target: &Target) -> Result<Vec<u8>, String> {
        let tex = target.textures.as_ref().ok_or("nothing was drawn yet")?;
        let [w, h] = target.size;
        let row = (w * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: u64::from(row) * u64::from(h),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = self.device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            tex.output.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: None },
            },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
        self.queue.submit([encoder.finish()]);
        let (send, receive) = std::sync::mpsc::channel();
        buffer.map_async(wgpu::MapMode::Read, .., move |r| drop(send.send(r)));
        self.device.poll(wgpu::PollType::wait_indefinitely()).map_err(|e| e.to_string())?;
        receive.recv().map_err(|e| e.to_string())?.map_err(|e| e.to_string())?;
        let data = buffer.get_mapped_range(..).map_err(|e| e.to_string())?;
        let mut out = Vec::with_capacity((w * h * 4) as usize);
        for r in data.chunks_exact(row as usize) {
            out.extend_from_slice(&r[..(w * 4) as usize]);
        }
        Ok(out)
    }
}

/// RGBA pixels as a PNG.
pub fn png(pixels: &[u8], size: [u32; 2]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut e = png::Encoder::new(&mut out, size[0], size[1]);
    e.set_color(png::ColorType::Rgb);
    e.set_depth(png::BitDepth::Eight);
    e.set_compression(png::Compression::Fast);
    let rgb: Vec<u8> = pixels.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).collect();
    let mut w = e.write_header().map_err(|e| e.to_string())?;
    w.write_image_data(&rgb).map_err(|e| e.to_string())?;
    w.finish().map_err(|e| e.to_string())?;
    Ok(out)
}

fn triangles(pass: &mut wgpu::RenderPass<'_>, i: &Item, map: u32) {
    if let Some(t) = &i.triangles {
        let instance = i.at | map << 24;
        pass.set_vertex_buffer(0, t.corners.slice(..));
        pass.set_vertex_buffer(1, t.before.slice(..));
        pass.set_index_buffer(t.order.slice(..), wgpu::IndexFormat::Uint32);
        let end = t.parts.last().map_or(0, |p| p.first + p.count);
        pass.draw_indexed(0..end, 0, instance..instance + 1);
    }
}

/// With `some` one of so many lots.
fn strands(pass: &mut wgpu::RenderPass<'_>, i: &Item, map: u32, some: Option<[u32; 2]>) {
    if let Some(s) = &i.strands {
        let instance = i.at | map << 24;
        let lots = s.lots.len() as u32 - 1;
        let [one, of] = some.unwrap_or([0, 1]);
        let range = s.lots[(one * lots / of) as usize]..s.lots[((one + 1) * lots / of) as usize];
        pass.set_bind_group(3, &s.group, &[]);
        pass.set_index_buffer(s.order.slice(..), wgpu::IndexFormat::Uint32);
        pass.draw_indexed(range, 0, instance..instance + 1);
    }
}

fn color_attachment<'a>(
    view: &'a wgpu::TextureView,
    resolve: Option<&'a wgpu::TextureView>,
) -> wgpu::RenderPassColorAttachment<'a> {
    wgpu::RenderPassColorAttachment {
        view,
        depth_slice: None,
        resolve_target: resolve,
        ops: wgpu::Operations {
            load: wgpu::LoadOp::Clear(wgpu::Color { r: 0.0, g: 0.0, b: 0.0, a: if resolve.is_some() { 1.0 } else { 0.0 } }),
            store: if resolve.is_some() { wgpu::StoreOp::Discard } else { wgpu::StoreOp::Store },
        },
    }
}

fn depth_attachment(
    view: &wgpu::TextureView,
    clear: Option<f32>,
    store: wgpu::StoreOp,
) -> wgpu::RenderPassDepthStencilAttachment<'_> {
    wgpu::RenderPassDepthStencilAttachment {
        view,
        depth_ops: Some(wgpu::Operations { load: clear.map_or(wgpu::LoadOp::Load, wgpu::LoadOp::Clear), store }),
        stencil_ops: None,
    }
}

/// The middle of a box.
fn middle((a, b): (Vec3, Vec3)) -> Vec3 {
    (a + b) / 2.0
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Without a graphics card there is nothing to check.
    #[test]
    fn the_shaders_are_sound() {
        if let Ok((device, queue, _)) = headless() {
            drop(Renderer::new(&device, &queue));
        }
    }
}
