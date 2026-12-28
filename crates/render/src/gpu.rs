//! What the graphics card gets: the data as the shaders read it, and the ways of drawing.

use bytemuck::{Pod, Zeroable};
use glam::Mat4;
use rooter_core::draw::{DrawEdge, DrawPoint, DrawVertex};

/// The picture as it is shown.
pub const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
/// Light as it is, without an upper limit, for rendered pictures; also where things were.
pub const LIGHT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
/// Of a picture that things move in: how deep, of how many passes, how much of it strands.
pub const KNOWN: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
/// The side of the squares of pixels in which the nearest thing is looked for; `TILE` in the shader.
pub const TILE: u32 = 8;
/// What was found in a pixel: normals, colour, material.
pub const WHAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba32Uint;
pub const DEPTH: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
pub const MASK: wgpu::TextureFormat = wgpu::TextureFormat::R8Unorm;
/// Of the picture that is shown. The passes of a rendered one have one each.
pub const SAMPLES: u32 = 4;
/// Of shadow maps. Finer than the scene needs, and half as large as those for pictures.
pub const SHADOW: wgpu::TextureFormat = wgpu::TextureFormat::Depth16Unorm;
/// As many as there are in the shader.
pub const MAX_LAYERS: usize = 40;
/// Dynamic uniform offsets are multiples of this everywhere.
pub const STEP: usize = 256;

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct Layer {
    pub matrix: Mat4,
    pub eye: [f32; 4],
    pub info: [f32; 4],
    pub light: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct Globals {
    pub matrix: Mat4,
    pub inverse: Mat4,
    pub before: Mat4,
    pub depth_before: [f32; 4],
    pub eye_before: [f32; 4],
    pub eye: [f32; 4],
    pub right: [f32; 4],
    pub up: [f32; 4],
    pub back: [f32; 4],
    pub size: [f32; 4],
    pub overlay: [f32; 4],
    pub mode: [f32; 4],
    pub sky: [f32; 4],
    pub scatter: [f32; 4],
    pub reach: [f32; 4],
    pub low: [f32; 4],
    pub high: [f32; 4],
    pub chance: [f32; 4],
    pub flow: [f32; 4],
    pub to_depth: [f32; 4],
    /// Exposure, show_hdri (1 or 0), hdri_rotation (turns 0..1), 0.
    pub tone: [f32; 4],
    pub layers: [Layer; MAX_LAYERS],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct GpuObject {
    pub world: Mat4,
    pub before: Mat4,
    pub normal: [[f32; 4]; 3],
    pub info: [u32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct GpuMaterial {
    pub color: [f32; 4],
    pub emission: [f32; 4],
    pub soft: [f32; 4],
    pub relief: [f32; 4],
    /// clearcoat, clearcoat_roughness, transmission, ior.
    pub coat: [f32; 4],
    /// uv_scale.x, uv_scale.y, uv_offset.x, uv_offset.y.
    pub uv_xform: [f32; 4],
    /// color_map, normal_map, roughness_map, metallic_map (-1 = none).
    pub maps0: [i32; 4],
    /// ao_map, alpha_map, emission_map, flags (-1 = none).
    pub maps1: [i32; 4],
    /// alpha, 0, 0, 0.
    pub extra: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct GpuLight {
    pub place: [f32; 4],
    pub color: [f32; 4],
    pub aim: [f32; 4],
    /// Spot light cone cosines: [cos_outer, cos_inner, 0, 0].
    pub spot: [f32; 4],
    pub shadow: [u32; 4],
}

pub struct Layouts {
    pub globals: wgpu::BindGroupLayout,
    /// The number of an object, for what is drawn in instances.
    pub number: wgpu::BindGroupLayout,
    pub mask: wgpu::BindGroupLayout,
    /// Shadow maps and what is around the scene.
    pub light: wgpu::BindGroupLayout,
    pub strands: wgpu::BindGroupLayout,
    pub finish: wgpu::BindGroupLayout,
    pub what: wgpu::BindGroupLayout,
    pub near: wgpu::BindGroupLayout,
    pub follow: wgpu::BindGroupLayout,
    pub settle: wgpu::BindGroupLayout,
    pub adding: wgpu::BindGroupLayout,
    pub pathtrace: wgpu::BindGroupLayout,
}

pub struct Pipelines {
    pub background: wgpu::RenderPipeline,
    pub finish: wgpu::RenderPipeline,
    pub near: wgpu::RenderPipeline,
    pub follow: wgpu::RenderPipeline,
    pub settle: wgpu::RenderPipeline,
    pub solid: wgpu::RenderPipeline,
    pub solid_strand: wgpu::RenderPipeline,
    pub found: wgpu::RenderPipeline,
    pub found_strand: wgpu::RenderPipeline,
    pub hair: wgpu::RenderPipeline,
    /// The light on what was found.
    pub light: wgpu::RenderPipeline,
    pub depth_only: wgpu::RenderPipeline,
    pub shadow: wgpu::RenderPipeline,
    pub shadow_strand: wgpu::RenderPipeline,
    pub mask: wgpu::RenderPipeline,
    pub mask_strand: wgpu::RenderPipeline,
    pub grid: wgpu::RenderPipeline,
    pub line: wgpu::RenderPipeline,
    pub line_on_top: wgpu::RenderPipeline,
    pub dot: wgpu::RenderPipeline,
    pub dot_on_top: wgpu::RenderPipeline,
    pub outline: wgpu::RenderPipeline,
    pub begin: wgpu::ComputePipeline,
    pub add: wgpu::ComputePipeline,
    pub pathtrace: wgpu::ComputePipeline,
}

impl Layouts {
    pub fn new(device: &wgpu::Device) -> Self {
        use wgpu::TextureViewDimension::{D2, D2Array};
        let layout = |entries: &[wgpu::BindGroupLayoutEntry]| {
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: None, entries })
        };
        let entry = |binding: u32, visibility: wgpu::ShaderStages, ty: wgpu::BindingType| {
            wgpu::BindGroupLayoutEntry { binding, visibility, ty, count: None }
        };
        let buffer = |ty: wgpu::BufferBindingType, dynamic: bool| wgpu::BindingType::Buffer {
            ty,
            has_dynamic_offset: dynamic,
            min_binding_size: None,
        };
        let texture = |sample_type, view_dimension| wgpu::BindingType::Texture {
            sample_type,
            view_dimension,
            multisampled: false,
        };
        let both = wgpu::ShaderStages::VERTEX_FRAGMENT;
        let all_stages = wgpu::ShaderStages::VERTEX_FRAGMENT | wgpu::ShaderStages::COMPUTE;
        let vertex = wgpu::ShaderStages::VERTEX;
        let fragment = wgpu::ShaderStages::FRAGMENT;
        let frag_comp = wgpu::ShaderStages::FRAGMENT | wgpu::ShaderStages::COMPUTE;
        let compute = wgpu::ShaderStages::COMPUTE;
        let read = wgpu::BufferBindingType::Storage { read_only: true };
        let rw = wgpu::BufferBindingType::Storage { read_only: false };
        let uniform = wgpu::BufferBindingType::Uniform;
        let raw = wgpu::TextureSampleType::Float { filterable: false };
        let smooth = wgpu::TextureSampleType::Float { filterable: true };
        let depth = wgpu::TextureSampleType::Depth;
        let sampler = wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering);
        Self {
            globals: layout(&[
                entry(0, all_stages, buffer(uniform, false)),
                entry(1, all_stages, buffer(read, false)),
                entry(2, all_stages, buffer(read, false)),
                entry(3, all_stages, buffer(read, false)),
                entry(4, all_stages, buffer(read, false)),
                entry(5, frag_comp, texture(smooth, D2Array)),
                entry(6, frag_comp, sampler),
            ]),
            number: layout(&[entry(0, both, buffer(uniform, true))]),
            mask: layout(&[entry(0, fragment, texture(raw, D2))]),
            light: layout(&[
                entry(0, both, texture(depth, D2Array)),
                entry(1, both, wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Comparison)),
                entry(2, both, texture(smooth, D2)),
                entry(3, both, texture(smooth, D2)),
                entry(4, both, sampler),
            ]),
            strands: layout(&[entry(0, vertex, buffer(read, false)), entry(1, vertex, buffer(read, false))]),
            finish: layout(&[
                entry(0, fragment, buffer(read, false)),
                entry(1, fragment, texture(raw, D2)),
                entry(2, fragment, texture(depth, D2)),
                entry(3, fragment, texture(smooth, D2)),
                entry(4, fragment, sampler),
            ]),
            what: layout(&[
                entry(0, fragment, texture(wgpu::TextureSampleType::Uint, D2)),
                entry(1, fragment, texture(depth, D2)),
            ]),
            near: layout(&[entry(1, fragment, texture(raw, D2)), entry(2, fragment, texture(depth, D2))]),
            follow: layout(&[
                entry(0, fragment, texture(raw, D2)),
                entry(1, fragment, texture(raw, D2)),
                entry(2, fragment, texture(depth, D2)),
                entry(3, fragment, texture(smooth, D2)),
                entry(4, fragment, texture(raw, D2)),
                entry(5, fragment, sampler),
                entry(6, fragment, texture(raw, D2)),
            ]),
            settle: layout(&[
                entry(0, fragment, buffer(read, false)),
                entry(3, fragment, texture(raw, D2)),
                entry(4, fragment, texture(raw, D2)),
            ]),
            adding: layout(&[
                entry(0, compute, texture(raw, D2)),
                entry(1, compute, buffer(rw, false)),
            ]),
            pathtrace: layout(&[
                entry(0, compute, buffer(uniform, false)),
                entry(1, compute, buffer(read, false)),
                entry(2, compute, buffer(read, false)),
                entry(3, compute, buffer(rw, false)),
                entry(4, compute, texture(smooth, D2)),
                entry(5, compute, sampler),
            ]),
        }
    }
}

/// How a render pipeline writes colour: `(format, blend_mode)` where 0 = replace, 1 = alpha blend, 2 = additive.
type Goal = (wgpu::TextureFormat, u8);

/// How one kind of thing is drawn.
struct Way<'a> {
    vs: &'a str,
    fs: Option<(&'a str, &'a [Goal])>,
    buffers: &'a [wgpu::VertexBufferLayout<'a>],
    groups: &'a [Option<&'a wgpu::BindGroupLayout>],
    depth: Option<(bool, wgpu::CompareFunction)>,
    /// `Some(true)`: strips by numbers, with an end after each.
    strip: Option<bool>,
    samples: u32,
}

impl Pipelines {
    #[allow(clippy::too_many_lines)]
    pub fn new(device: &wgpu::Device, l: &Layouts) -> Self {
        use wgpu::CompareFunction::{Always, Greater, GreaterEqual, Less};
        let source = concat!(
            include_str!("wgsl/view.wgsl"),
            include_str!("wgsl/light.wgsl"),
            include_str!("wgsl/surface.wgsl"),
            include_str!("wgsl/strand.wgsl"),
            include_str!("wgsl/marks.wgsl"),
            include_str!("wgsl/screen.wgsl"),
        );
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("rooter"),
            source: wgpu::ShaderSource::Wgsl(source.into()),
        });
        let adder = device.create_shader_module(wgpu::include_wgsl!("wgsl/add.wgsl"));
        let pt_mod = device.create_shader_module(wgpu::include_wgsl!("wgsl/pathtrace.wgsl"));
        let make = |w: Way<'_>| {
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: None,
                bind_group_layouts: w.groups,
                immediate_size: 0,
            });
            let targets: Vec<_> = w
                .fs
                .iter()
                .flat_map(|(_, goals)| goals.iter())
                .map(|&(format, blend)| {
                    Some(wgpu::ColorTargetState {
                        format,
                        blend: match blend {
                            1 => Some(wgpu::BlendState {
                                color: wgpu::BlendState::ALPHA_BLENDING.color,
                                // The picture itself stays opaque.
                                alpha: wgpu::BlendComponent {
                                    src_factor: wgpu::BlendFactor::Zero,
                                    dst_factor: wgpu::BlendFactor::One,
                                    operation: wgpu::BlendOperation::Add,
                                },
                            }),
                            2 => Some(wgpu::BlendState {
                                color: wgpu::BlendComponent {
                                    src_factor: wgpu::BlendFactor::One,
                                    dst_factor: wgpu::BlendFactor::One,
                                    operation: wgpu::BlendOperation::Add,
                                },
                                alpha: wgpu::BlendComponent {
                                    src_factor: wgpu::BlendFactor::One,
                                    dst_factor: wgpu::BlendFactor::One,
                                    operation: wgpu::BlendOperation::Max,
                                },
                            }),
                            _ => None,
                        },
                        write_mask: wgpu::ColorWrites::ALL,
                    })
                })
                .collect();
            let is_shadow = w.fs.is_none();
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(w.fs.map_or(w.vs, |f| f.0)),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some(w.vs),
                    compilation_options: Default::default(),
                    buffers: &w.buffers.iter().cloned().map(Some).collect::<Vec<_>>(),
                },
                primitive: wgpu::PrimitiveState {
                    topology: if w.strip.is_some() {
                        wgpu::PrimitiveTopology::TriangleStrip
                    } else {
                        wgpu::PrimitiveTopology::TriangleList
                    },
                    strip_index_format: (w.strip == Some(true)).then_some(wgpu::IndexFormat::Uint32),
                    ..Default::default()
                },
                depth_stencil: w.depth.map(|(write, compare)| wgpu::DepthStencilState {
                    format: if is_shadow { SHADOW } else { DEPTH },
                    depth_write_enabled: Some(write),
                    depth_compare: Some(compare),
                    stencil: Default::default(),
                    bias: if is_shadow {
                        wgpu::DepthBiasState { constant: 2, slope_scale: 2.0, clamp: 0.0 }
                    } else {
                        Default::default()
                    },
                }),
                multisample: wgpu::MultisampleState { count: w.samples, ..Default::default() },
                fragment: w.fs.map(|(fs, _)| wgpu::FragmentState {
                    module: &module,
                    entry_point: Some(fs),
                    compilation_options: Default::default(),
                    targets: &targets,
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let of_vertex =
            wgpu::vertex_attr_array![0 => Float32x3, 1 => Snorm16x2, 2 => Float32x2, 3 => Uint16x2, 4 => Unorm8x4];
        // The same mesh as it was in the picture before.
        let of_before = wgpu::vertex_attr_array![5 => Float32x3];
        let of_edge = wgpu::vertex_attr_array![0 => Float32x3, 1 => Uint32, 2 => Float32x3];
        let of_point = wgpu::vertex_attr_array![0 => Float32x3, 1 => Uint32];
        let vertex = wgpu::VertexBufferLayout {
            array_stride: size_of::<DrawVertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &of_vertex,
        };
        let before = wgpu::VertexBufferLayout { attributes: &of_before, ..vertex.clone() };
        let edge = [wgpu::VertexBufferLayout {
            array_stride: size_of::<DrawEdge>() as u64,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &of_edge,
        }];
        let point = [wgpu::VertexBufferLayout {
            array_stride: size_of::<DrawPoint>() as u64,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &of_point,
        }];
        let one = [vertex.clone()];
        let two = [vertex, before];
        let globals = Some(&l.globals);
        let number = Some(&l.number);
        let light = Some(&l.light);
        let strands = Some(&l.strands);
        let alone = [globals];
        let numbered = [globals, number];
        let stranded = [globals, None, None, strands];
        let shaded_strands = [globals, None, light, strands];
        let onto_screen: &[Goal] = &[(FORMAT, 1)];
        let as_found: &[Goal] = &[(LIGHT, 0), (LIGHT, 0), (WHAT, 0)];
        let as_light: &[Goal] = &[(LIGHT, 0)];
        let as_light_add: &[Goal] = &[(LIGHT, 2)];
        let as_seen: &[Goal] = &[(LIGHT, 0), (KNOWN, 0)];
        let onto_mask: &[Goal] = &[(MASK, 0)];
        let screen = |fs, group: Option<&wgpu::BindGroupLayout>, depth| {
            make(Way {
                vs: "screen_vs",
                fs: Some((fs, onto_screen)),
                buffers: &[],
                groups: &[globals, group][..if group.is_some() { 2 } else { 1 }],
                depth: Some(depth),
                strip: None,
                samples: SAMPLES,
            })
        };
        let onto_seen = |fs, goals, group: &wgpu::BindGroupLayout| {
            make(Way {
                vs: "screen_vs",
                fs: Some((fs, goals)),
                buffers: &[],
                groups: &[globals, Some(group)],
                depth: None,
                strip: None,
                samples: 1,
            })
        };
        let surface = |fs, goals, groups, samples| {
            make(Way {
                vs: "surface_vs",
                fs: Some((fs, goals)),
                buffers: &two,
                groups,
                depth: Some((true, Greater)),
                strip: None,
                samples,
            })
        };
        let strand = |vs, fs, goals, groups, samples| {
            make(Way {
                vs,
                fs: Some((fs, goals)),
                buffers: &[],
                groups,
                depth: Some((true, Greater)),
                strip: Some(true),
                samples,
            })
        };
        let mark = |vs, fs, buffers, compare| {
            make(Way {
                vs,
                fs: Some((fs, onto_screen)),
                buffers,
                groups: &numbered,
                depth: Some((false, compare)),
                strip: Some(false),
                samples: SAMPLES,
            })
        };
        let bare = |vs, fs: Option<(&'static str, &'static [Goal])>, buffers, groups, strip| {
            make(Way { vs, fs, buffers, groups, depth: fs.is_none().then_some((true, Less)), strip, samples: 1 })
        };
        let adding = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: None,
            bind_group_layouts: &[Some(&l.adding)],
            immediate_size: 0,
        });
        let compute = |entry| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(entry),
                layout: Some(&adding),
                module: &adder,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache: None,
            })
        };
        let pt_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("pathtrace"),
            bind_group_layouts: &[globals, Some(&l.pathtrace)],
            immediate_size: 0,
        });
        let pathtrace = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("pathtrace_cs"),
            layout: Some(&pt_layout),
            module: &pt_mod,
            entry_point: Some("pathtrace_cs"),
            compilation_options: Default::default(),
            cache: None,
        });
        let depth_only_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("depth_only"),
            bind_group_layouts: &alone,
            immediate_size: 0,
        });
        let depth_only = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("depth_only"),
            layout: Some(&depth_only_layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("surface_vs"),
                compilation_options: Default::default(),
                buffers: &two.iter().cloned().map(Some).collect::<Vec<_>>(),
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH,
                depth_write_enabled: Some(true),
                depth_compare: Some(Greater),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: wgpu::MultisampleState { count: 1, ..Default::default() },
            fragment: None,
            multiview_mask: None,
            cache: None,
        });
        let solid: &[Goal] = &[(FORMAT, 0)];
        let mask = Some(("mask_fs", onto_mask));
        Self {
            background: screen("background_fs", None, (false, Always)),
            finish: screen("finish_fs", Some(&l.finish), (true, Always)),
            grid: screen("grid_fs", None, (false, Greater)),
            outline: screen("outline_fs", Some(&l.mask), (false, Always)),
            near: onto_seen("near_fs", as_light, &l.near),
            follow: onto_seen("follow_fs", as_seen, &l.follow),
            settle: onto_seen("settle_fs", as_seen, &l.settle),
            solid: surface("solid_fs", solid, &alone, SAMPLES),
            solid_strand: strand("strand_vs", "solid_strand_fs", solid, &stranded, SAMPLES),
            found: surface("found_fs", as_found, &alone, 1),
            found_strand: strand("strand_vs", "found_strand_fs", as_found, &stranded, 1),
            hair: strand("hair_vs", "hair_fs", as_found, &shaded_strands, 1),
            light: make(Way {
                vs: "screen_vs",
                fs: Some(("light_fs", as_light_add)),
                buffers: &[],
                groups: &[globals, Some(&l.what), light],
                depth: None,
                strip: None,
                samples: 1,
            }),
            depth_only,
            shadow: bare("shadow_vs", None, &one, &alone, None),
            shadow_strand: bare("strand_shadow_vs", None, &[], &stranded, Some(true)),
            mask: bare("mask_vs", mask, &one, &alone, None),
            mask_strand: bare("strand_mask_vs", mask, &[], &stranded, Some(true)),
            line: mark("line_vs", "line_fs", &edge, GreaterEqual),
            line_on_top: mark("line_vs", "line_fs", &edge, Always),
            dot: mark("dot_vs", "dot_fs", &point, GreaterEqual),
            dot_on_top: mark("dot_vs", "dot_fs", &point, Always),
            begin: compute("begin"),
            add: compute("add"),
            pathtrace,
        }
    }
}
