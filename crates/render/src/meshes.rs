//! Meshes on the graphics card, made again only when they change.

use crate::gpu::Layouts;
use bytemuck::Pod;
use glam::{Mat4, Vec3};
use rooter_core::draw::{self, LOTS, Part, Surface};
use rooter_core::{MeshData, mesh};
use std::collections::HashMap;
use std::sync::Arc;
use wgpu::util::DeviceExt;

/// A buffer and how many things are in it. `None` when there are none.
pub type Counted = Option<(wgpu::Buffer, u32)>;

/// With fewer strands than this, all of them are in every shadow map.
const MANY: usize = 2000;

#[derive(Clone)]
pub struct Triangles {
    pub corners: wgpu::Buffer,
    /// As they were in the picture before.
    pub before: wgpu::Buffer,
    pub order: wgpu::Buffer,
    pub parts: Arc<[Part]>,
}

#[derive(Clone)]
pub struct Strands {
    /// The points, as they are and as they were in the picture before.
    pub group: wgpu::BindGroup,
    pub order: wgpu::Buffer,
    pub lots: [u32; LOTS + 1],
    /// Whether some of them can stand for all in a pass.
    pub many: bool,
}

pub struct GpuMesh {
    source: Arc<MeshData>,
    with_selection: bool,
    /// Kept to go along with movements.
    surface: Surface,
    pub triangles: Option<Triangles>,
    points: Option<wgpu::Buffer>,
    pub strands: Option<Strands>,
    pub edges: Option<Counted>,
    pub dots: Option<Counted>,
    /// In its own space.
    pub bounds: Option<(Vec3, Vec3)>,
    /// The picture it changed in.
    changed: u64,
}

/// By object, and whether it is the mesh as edited or else after modifiers.
#[derive(Default)]
pub struct Meshes(HashMap<(u32, bool), GpuMesh>);

pub fn upload<T: Pod>(device: &wgpu::Device, data: &[T], usage: wgpu::BufferUsages) -> Counted {
    (!data.is_empty()).then(|| {
        let contents = bytemuck::cast_slice(data);
        let desc = wgpu::util::BufferInitDescriptor { label: None, contents, usage };
        (device.create_buffer_init(&desc), data.len() as u32)
    })
}

fn strand_group(device: &wgpu::Device, l: &Layouts, now: &wgpu::Buffer, before: &wgpu::Buffer) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("strands"),
        layout: &l.strands,
        entries: &[
            wgpu::BindGroupEntry { binding: 0, resource: now.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 1, resource: before.as_entire_binding() },
        ],
    })
}

impl GpuMesh {
    fn new(device: &wgpu::Device, l: &Layouts, m: &Arc<MeshData>, select: bool, picture: u64) -> Self {
        let mut surface = draw::surface(m, select);
        let vertex = wgpu::BufferUsages::VERTEX;
        let triangles = upload(device, &surface.corners, vertex).zip(upload(
            device,
            &surface.triangles,
            wgpu::BufferUsages::INDEX,
        ));
        let triangles = triangles.map(|((corners, _), (order, _))| Triangles {
            before: corners.clone(),
            corners,
            order,
            parts: surface.parts.clone().into(),
        });
        // These don't change while the vertices move.
        surface.triangles = Vec::new();
        let s = draw::strands(m);
        let points = upload(device, &s.points, wgpu::BufferUsages::STORAGE).map(|p| p.0);
        let strands = points.as_ref().zip(upload(device, &s.order, wgpu::BufferUsages::INDEX)).map(|(p, order)| Strands {
            group: strand_group(device, l, p, p),
            order: order.0,
            lots: s.lots,
            many: s.count >= MANY,
        });
        Self {
            source: Arc::clone(m),
            with_selection: select,
            surface,
            triangles,
            points,
            strands,
            edges: None,
            dots: None,
            bounds: mesh::bounds(m, Mat4::IDENTITY),
            changed: picture,
        }
    }

    /// The mesh changed. What was there stays for this picture, to see where everything came from.
    fn change(&mut self, device: &wgpu::Device, l: &Layouts, m: &Arc<MeshData>, select: bool, picture: u64) {
        let same = self.with_selection == select;
        if same && self.strands.is_none() && self.surface.follow(&self.source, m) {
            if let (Some(t), Some((new, _))) =
                (&mut self.triangles, upload(device, &self.surface.corners, wgpu::BufferUsages::VERTEX))
            {
                t.before = std::mem::replace(&mut t.corners, new);
            }
            self.source = Arc::clone(m);
            (self.edges, self.dots) = (None, None);
            self.bounds = mesh::bounds(m, Mat4::IDENTITY);
            self.changed = picture;
            return;
        }
        let mut new = Self::new(device, l, m, select, picture);
        if let (Some(a), Some(b)) = (&self.triangles, &mut new.triangles)
            && a.corners.size() == b.corners.size()
        {
            b.before = a.corners.clone();
        }
        if let (Some(a), Some(b), Some(s)) = (&self.points, &new.points, &mut new.strands)
            && a.size() == b.size()
        {
            s.group = strand_group(device, l, b, a);
        }
        *self = new;
    }

    /// One picture after a change nothing has moved any more.
    fn rest(&mut self, device: &wgpu::Device, l: &Layouts) {
        if let Some(t) = &mut self.triangles {
            t.before = t.corners.clone();
        }
        if let (Some(p), Some(s)) = (&self.points, &mut self.strands) {
            s.group = strand_group(device, l, p, p);
        }
        self.changed = 0;
    }
}

/// What of a mesh is wanted.
#[derive(Clone, Copy, Default)]
pub struct Wanted {
    pub selection: bool,
    pub edges: bool,
    pub dots: bool,
}

impl Meshes {
    /// Forgets the meshes of objects that are gone.
    pub fn keep(&mut self, is_there: impl Fn(u32) -> bool) {
        self.0.retain(|k, _| is_there(k.0));
    }

    /// Makes sure a mesh is on the card, with the parts asked for. `picture` counts the pictures.
    pub fn get(
        &mut self,
        device: &wgpu::Device,
        l: &Layouts,
        key: (u32, bool),
        m: &Arc<MeshData>,
        want: Wanted,
        picture: u64,
    ) -> &GpuMesh {
        let g = self.0.entry(key).or_insert_with(|| GpuMesh::new(device, l, m, want.selection, 0));
        if !Arc::ptr_eq(&g.source, m) || g.with_selection != want.selection {
            g.change(device, l, m, want.selection, picture);
        } else if g.changed != 0 && g.changed != picture {
            g.rest(device, l);
        }
        let vertex = wgpu::BufferUsages::VERTEX;
        if want.edges && g.edges.is_none() {
            g.edges = Some(upload(device, &draw::edges(m, want.selection), vertex));
        }
        if want.dots && g.dots.is_none() {
            g.dots = Some(upload(device, &draw::points(m), vertex));
        }
        g
    }
}
