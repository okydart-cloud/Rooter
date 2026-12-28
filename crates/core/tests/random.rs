//! Thousands of random commands on random selections. Commands may refuse, but they must not break a mesh
//! or stop the program. A fault inside the kernel is counted and named, so it can be looked into.

use rooter_core::command::Command;
use rooter_core::{Editor, MeshData, Scene, mesh};
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// Always the same numbers for a seed (xorshift).
struct Dice(u64);

impl Dice {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() >> 11) as usize % n.max(1)
    }
    fn num(&mut self, lo: f64, hi: f64) -> f64 {
        lo + (self.next() >> 11) as f64 / (1u64 << 53) as f64 * (hi - lo)
    }
    fn yes(&mut self) -> bool {
        self.below(2) == 0
    }
    fn v3(&mut self, r: f64) -> [f64; 3] {
        [self.num(-r, r), self.num(-r, r), self.num(-r, r)]
    }
    fn one<'a>(&mut self, list: &[&'a str]) -> &'a str {
        list[self.below(list.len())]
    }
}

/// What must hold for every mesh.
fn sound(m: &MeshData) -> Result<(), String> {
    let (v, e, f) = (m.verts_num() as i32, m.edges.len() as i32, m.faces_num());
    if m.positions.iter().flatten().any(|x| !x.is_finite()) {
        return Err("a position isn't a number".into());
    }
    if m.edges.iter().any(|&[a, b]| a < 0 || b < 0 || a >= v || b >= v || a == b) {
        return Err("an edge leads nowhere".into());
    }
    if m.corner_verts.iter().any(|&x| x < 0 || x >= v) || m.corner_edges.iter().any(|&x| x < 0 || x >= e) {
        return Err("a corner leads nowhere".into());
    }
    for i in 0..f {
        let c: Vec<usize> = m.face(i).collect();
        if c.len() < 3 {
            return Err(format!("face {i} has {} corners", c.len()));
        }
        for (k, &c0) in c.iter().enumerate() {
            let (a, b) = (m.corner_verts[c0], m.corner_verts[c[(k + 1) % c.len()]]);
            let [p, q] = m.edges[m.corner_edges[c0] as usize];
            if !((a, b) == (p, q) || (a, b) == (q, p)) {
                return Err(format!("the edges of face {i} aren't between its corners"));
            }
        }
    }
    let s = mesh::Selection::of(m);
    if (s.verts.len(), s.edges.len(), s.faces.len()) != (v as usize, e as usize, f) {
        return Err("the selection has another size than the mesh".into());
    }
    Ok(())
}

fn selection(d: &mut Dice, m: &MeshData) -> Value {
    let mut some = |n: usize, most: usize| -> Vec<usize> {
        if n == 0 { Vec::new() } else { (0..=d.below(most)).map(|_| d.below(n)).collect() }
    };
    let (v, e, f) = (some(m.verts_num(), 5), some(m.edges.len(), 6), some(m.faces_num(), 5));
    match d.below(7) {
        0 => json!({"all": true}),
        1 => json!({"vertices": v}),
        2 => json!({"edges": e}),
        3 => json!({"edge_loop": e.first().copied().unwrap_or(0)}),
        4 => json!({"facing": d.one(&["top", "bottom", "left", "right", "front", "back"])}),
        _ => json!({"faces": f}),
    }
}

fn command(d: &mut Dice, m: &MeshData) -> Value {
    let on = selection(d, m);
    let mut c = match d.below(27) {
        0 | 1 => json!({"op": "extrude", "distance": d.num(-0.8, 1.2), "individual": d.yes()}),
        2 => json!({"op": "extrude", "offset": d.v3(1.0)}),
        3 | 4 => json!({"op": "inset", "thickness": d.num(0.0, 0.6), "depth": d.num(-0.3, 0.3), "individual": d.yes()}),
        5 | 6 => json!({"op": "bevel", "width": d.num(0.0, 0.7), "segments": 1 + d.below(5), "profile": d.num(0.0, 1.0), "vertices": d.yes()}),
        7 => json!({"op": "subdivide", "cuts": 1 + d.below(2), "smooth": d.num(0.0, 1.0)}),
        8 => json!({"op": "loop_cut", "edge": d.below(m.edges.len()), "cuts": 1 + d.below(3), "slide": d.num(-1.0, 1.0)}),
        9 => json!({"op": "delete_elements", "what": d.one(&["vertices", "edges", "faces", "only_faces"])}),
        10 => json!({"op": "dissolve"}),
        11 => json!({"op": "merge"}),
        12 => json!({"op": "merge", "distance": d.num(0.0, 0.5)}),
        13 => json!({"op": "fill"}),
        14 => json!({"op": "fill_holes", "sides": d.below(6)}),
        15 => json!({"op": "bridge", "twist": d.below(3)}),
        16 => json!({"op": "triangulate"}),
        17 => json!({"op": "tris_to_quads"}),
        18 => json!({"op": "poke", "offset": d.num(-0.2, 0.3)}),
        19 => json!({"op": "bisect", "point": d.v3(0.8), "normal": d.v3(1.0), "clear_outer": d.yes(), "fill": d.yes()}),
        20 => json!({"op": "symmetrize", "from": d.one(&["left", "right", "top", "bottom", "front", "back"])}),
        21 => json!({"op": "spin", "angle": d.num(-360.0, 360.0), "steps": 1 + d.below(8), "center": d.v3(2.0), "axis": d.one(&["x", "y", "z"]), "copies": d.yes()}),
        22 => json!({"op": "smooth_vertices", "repeat": 1 + d.below(3)}),
        23 => json!({"op": "duplicate_elements", "offset": d.v3(1.0)}),
        24 => json!({"op": "split"}),
        25 => json!({"op": "connect"}),
        _ => json!({"op": "move_elements", "translate": d.v3(0.5), "rotate": d.v3(90.0), "scale": d.v3(2.0)}),
    };
    c["on"] = on;
    c
}

fn modifier(d: &mut Dice) -> Value {
    let (kind, settings) = match d.below(13) {
        0 => ("subdivision", json!({"levels": 1 + d.below(2), "simple": d.yes()})),
        1 => ("mirror", json!({"x": d.yes(), "y": true, "bisect": d.yes()})),
        2 => ("array", json!({"count": 1 + d.below(4), "constant": d.v3(2.0), "merge": d.yes()})),
        3 => ("solidify", json!({"thickness": d.num(-0.3, 0.3), "offset": d.num(-1.0, 1.0)})),
        4 => ("bevel", json!({"width": d.num(0.0, 0.5), "segments": 1 + d.below(4), "angle": d.num(0.0, 90.0)})),
        5 => ("decimate", json!({"ratio": d.num(0.0, 1.0)})),
        6 => ("screw", json!({"angle": d.num(-720.0, 720.0), "steps": 2 + d.below(16), "rise": d.num(-1.0, 1.0)})),
        7 => ("deform", json!({"mode": d.one(&["twist", "bend", "taper", "stretch"]), "amount": d.num(-90.0, 90.0)})),
        8 => ("displace", json!({"strength": d.num(-0.5, 0.5)})),
        9 => ("wireframe", json!({"thickness": d.num(0.0, 0.2)})),
        10 => ("weld", json!({"distance": d.num(0.0, 0.5)})),
        11 => ("triangulate", json!({})),
        _ => ("boolean", json!({"object": "Tool", "operation": d.one(&["difference", "union", "intersect"])})),
    };
    json!({"op": "add_modifier", "object": "A", "type": kind, "settings": settings})
}

#[test]
fn random_commands_never_break_a_mesh() {
    let rounds: u64 = std::env::var("ROOTER_ROUNDS").ok().and_then(|s| s.parse().ok()).unwrap_or(150);
    let mut faults: BTreeMap<String, (usize, String)> = BTreeMap::new();
    let (mut done, mut refused) = (0, 0);
    // The faults are reported below; their backtraces would hide everything else.
    std::panic::set_hook(Box::new(|_| {}));
    let mut broken = None;
    'rounds: for seed in 1..=rounds {
        let mut d = Dice(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
        let mut e = Editor::new(Scene::default());
        let run = |e: &mut Editor, v: &Value| Command::from_json(v).and_then(|c| e.run(&c));
        let shape = d.one(&["cube", "cube", "plane", "grid", "circle", "ico_sphere", "cylinder", "cone", "torus"]);
        run(&mut e, &json!({"op": "add", "shape": "ico_sphere", "name": "Tool", "size": 1.7, "rings": 2, "location": d.v3(0.8)})).unwrap();
        run(&mut e, &json!({"op": "add", "shape": shape, "name": "A", "segments": 5, "rings": 3})).unwrap();
        run(&mut e, &json!({"op": "set_mode", "mode": "edit"})).unwrap();
        run(&mut e, &json!({"op": "set_select_mode", "mode": d.one(&["vertex", "edge", "face"])})).unwrap();
        let mut history = Vec::new();
        for _ in 0..12 {
            let m = e.scene().by_name("A").unwrap().mesh().unwrap().clone();
            if m.faces_num() > 20_000 || m.verts_num() == 0 {
                break;
            }
            let c = if d.below(6) == 0 { modifier(&mut d) } else { command(&mut d, &m) };
            history.push(c.to_string());
            match run(&mut e, &c) {
                Ok(_) => done += 1,
                Err(x) if x.contains("fault inside") => {
                    let n = faults.entry(format!("{}: {x}", c["op"])).or_insert((0, format!("{shape} seed {seed}: {c}")));
                    n.0 += 1;
                }
                Err(_) => refused += 1,
            }
            let id = e.scene().by_name("A").unwrap().id;
            let base = e.scene().by_id(id).unwrap().mesh().unwrap().clone();
            let shown = e.evaluated(id).unwrap();
            for (what, m) in [("mesh", &base), ("mesh after modifiers", &shown.mesh)] {
                if let Err(x) = sound(m) {
                    broken = Some(format!("seed {seed}, {shape}, {what}: {x}\n{}", history.join("\n")));
                    break 'rounds;
                }
            }
            for x in shown.errors.iter().flatten().filter(|x| x.contains("fault inside")) {
                let n = faults.entry(format!("modifier: {x}")).or_insert((0, format!("{shape} seed {seed}: {c}")));
                n.0 += 1;
            }
            // Heavy stacks would only make it slow.
            if e.scene().by_id(id).unwrap().modifiers.len() > 1 {
                let _ = run(&mut e, &json!({"op": "remove_modifier", "object": "A", "index": 0}));
            }
        }
    }
    let _ = std::panic::take_hook();
    println!("{done} commands done, {refused} refused, {} kinds of faults", faults.len());
    for (what, (n, first)) in &faults {
        println!("{n} x {what}\n    first: {first}");
    }
    assert_eq!(broken, None);
}
