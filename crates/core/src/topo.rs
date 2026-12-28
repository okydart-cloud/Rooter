//! Which faces an edge has and which edges a vertex has, and the walks over them: edge loops, edge
//! rings, linked parts.

use crate::mesh::ix;
use bmesh::MeshData;
use std::collections::VecDeque;

/// Lists of numbers, one per element, in one array.
#[derive(Clone, Debug, Default)]
struct Lists {
    start: Vec<u32>,
    items: Vec<u32>,
}

impl Lists {
    fn new(n: usize, pairs: impl Iterator<Item = (usize, u32)> + Clone) -> Self {
        let mut start = vec![0u32; n + 1];
        for (k, _) in pairs.clone() {
            start[k + 1] += 1;
        }
        for i in 0..n {
            start[i + 1] += start[i];
        }
        let mut at = start.clone();
        let mut items = vec![0; start[n] as usize];
        for (k, v) in pairs {
            items[at[k] as usize] = v;
            at[k] += 1;
        }
        Self { start, items }
    }

    fn get(&self, i: usize) -> &[u32] {
        &self.items[self.start[i] as usize..self.start[i + 1] as usize]
    }
}

#[derive(Clone, Debug)]
pub struct Topo<'a> {
    m: &'a MeshData,
    edge_faces: Lists,
    vert_edges: Lists,
}

impl<'a> Topo<'a> {
    #[must_use]
    pub fn new(m: &'a MeshData) -> Self {
        let faces = (0..m.faces_num()).flat_map(|f| m.face(f).map(move |c| (c, f)));
        let edge_faces = Lists::new(m.edges.len(), faces.map(|(c, f)| (ix(m.corner_edges[c]), f as u32)));
        let ends = m.edges.iter().enumerate().flat_map(|(e, &[a, b])| [(ix(a), e as u32), (ix(b), e as u32)]);
        Self { m, edge_faces, vert_edges: Lists::new(m.verts_num(), ends) }
    }

    #[must_use]
    pub fn edge_faces(&self, e: usize) -> &[u32] {
        self.edge_faces.get(e)
    }

    #[must_use]
    pub fn vert_edges(&self, v: usize) -> &[u32] {
        self.vert_edges.get(v)
    }

    fn face_edges(&self, f: u32) -> impl Iterator<Item = u32> + '_ {
        self.m.face(f as usize).map(|c| self.m.corner_edges[c].cast_unsigned())
    }

    /// The edge that goes on from `e` over its end `v`: across a vertex of four edges, or along the
    /// border at the border of the mesh.
    fn loop_next(&self, e: u32, v: usize) -> Option<u32> {
        let around = self.vert_edges(v);
        let faces = self.edge_faces(e as usize);
        if faces.len() == 1 {
            let mut other = around.iter().copied().filter(|&o| o != e && self.edge_faces(o as usize).len() == 1);
            let next = other.next()?;
            return other.next().is_none().then_some(next);
        }
        if around.len() != 4 || faces.len() != 2 {
            return None;
        }
        around.iter().copied().find(|&o| o != e && !self.edge_faces(o as usize).iter().any(|f| faces.contains(f)))
    }

    /// The edge loop through an edge.
    #[must_use]
    pub fn edge_loop(&self, e: usize) -> Vec<u32> {
        let mut seen = vec![false; self.m.edges.len()];
        seen[e] = true;
        let mut out = vec![e as u32];
        for end in self.m.edges[e] {
            let (mut at, mut v) = (e as u32, ix(end));
            while let Some(next) = self.loop_next(at, v) {
                if std::mem::replace(&mut seen[next as usize], true) {
                    break;
                }
                out.push(next);
                let [a, b] = self.m.edges[next as usize].map(ix);
                v = if a == v { b } else { a };
                at = next;
            }
        }
        out
    }

    /// The other side of a quad from one of its edges.
    fn opposite(&self, f: u32, e: u32) -> Option<u32> {
        let edges: Vec<u32> = self.face_edges(f).collect();
        if edges.len() != 4 {
            return None;
        }
        let i = edges.iter().position(|&x| x == e)?;
        Some(edges[(i + 2) % 4])
    }

    /// The edges across from one another over quads, in order, each with its two ends given so that
    /// all first ends are on one side. The flag says whether the ring closes.
    #[must_use]
    pub fn edge_ring(&self, e: usize) -> (Vec<(u32, [usize; 2])>, bool) {
        let first = (e as u32, self.m.edges[e].map(ix));
        let mut seen = vec![false; self.m.edges.len()];
        seen[e] = true;
        let mut ring = VecDeque::from([first]);
        for (turn, &start) in self.edge_faces(e).iter().take(2).enumerate() {
            let (mut face, mut at) = (start, first);
            while let Some(next) = self.opposite(face, at.0) {
                if next == e as u32 {
                    return (ring.into(), true);
                }
                if std::mem::replace(&mut seen[next as usize], true) {
                    break;
                }
                // The end joined to our first end by a side of the quad is its first end.
                let [a, b] = self.m.edges[next as usize].map(ix);
                let joined = self.face_edges(face).any(|s| {
                    let ends = self.m.edges[s as usize].map(ix);
                    ends.contains(&at.1[0]) && ends.contains(&a)
                });
                at = (next, if joined { [a, b] } else { [b, a] });
                if turn == 0 { ring.push_back(at) } else { ring.push_front(at) }
                let faces = self.edge_faces(next as usize);
                match faces {
                    [f, g] => face = if *f == face { *g } else { *f },
                    _ => break,
                }
            }
        }
        (ring.into(), false)
    }

    /// Everything joined to the marked vertices by edges.
    pub fn grow_linked(&self, verts: &mut [bool]) {
        let mut queue: Vec<usize> = (0..verts.len()).filter(|&v| verts[v]).collect();
        while let Some(v) = queue.pop() {
            for &e in self.vert_edges(v) {
                for o in self.m.edges[e as usize].map(ix) {
                    if !std::mem::replace(&mut verts[o], true) {
                        queue.push(o);
                    }
                }
            }
        }
    }
}
