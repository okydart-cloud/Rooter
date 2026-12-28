//! Runs the commands about shapes, keys, time and aims.

use crate::anim::{self, Channel, Ease, Key, What};
use crate::command::SceneOp;
use crate::exec::{find, get, names, one, targets};
use crate::scene::{Aim, Object, ObjectKind, Scene};
use crate::shapes;
use bmesh::MeshData;
use std::sync::Arc;

/// Does a command if it is one of these.
pub fn run(scene: &mut Scene, op: &SceneOp) -> Option<Result<String, String>> {
    Some(match op {
        SceneOp::Pose { objects, shapes, only } => pose(scene, objects.as_ref(), shapes, *only),
        SceneOp::SetShape { object, name, vertices, offsets, half } => set_shape(scene, object, name, vertices, offsets, half),
        SceneOp::BeginShape { object, name } => begin(scene, object.as_deref(), name),
        SceneOp::EndShape { object, keep } => end(scene, object.as_deref(), *keep),
        SceneOp::RenameShape { object, shape, name } => rename(scene, object.as_deref(), shape, name),
        SceneOp::DeleteShape { object, name } => delete(scene, object.as_deref(), name),
        SceneOp::Animate { objects, what, keys, replace } => animate(scene, objects.as_ref(), what, keys, *replace),
        SceneOp::Key { objects, what } => key(scene, objects.as_ref(), what),
        SceneOp::DeleteKeys { objects, what, from, to } => {
            let range = [from.unwrap_or(f32::MIN), to.unwrap_or(f32::MAX)];
            change_keys(scene, objects.as_ref(), what, range, "removed", |_| None)
        }
        SceneOp::MoveKeys { objects, what, from, to, by, stretch, copy } => {
            move_keys(scene, objects.as_ref(), what, [*from, *to], *by, *stretch, *copy)
        }
        SceneOp::SetTime { frame, start, end, fps } => set_time(scene, *frame, [*start, *end], *fps),
        SceneOp::AimAt { objects, target, limit } => aim_at(scene, objects.as_ref(), target.as_deref(), *limit),
        _ => return None,
    })
}

fn mesh_of(o: &mut Object) -> Result<&mut MeshData, String> {
    let name = o.name.clone();
    match &mut o.kind {
        ObjectKind::Mesh(m) => Ok(Arc::make_mut(m)),
        _ => Err(format!("\"{name}\" is not a mesh, so it has no shapes")),
    }
}

/// A name as it can be kept: something, and without what separates it from other words.
fn good_name(name: &str) -> Result<&str, String> {
    let name = name.trim();
    if name.is_empty() || name.contains(':') { Err("a shape needs a name, without \":\"".into()) } else { Ok(name) }
}

fn shapes_of(scene: &Scene, ids: &[u32]) -> String {
    let mut all: Vec<&str> = Vec::new();
    for m in ids.iter().filter_map(|&i| scene.by_id(i)?.mesh()) {
        for n in shapes::names(m).filter(|n| !all.contains(n)).collect::<Vec<_>>() {
            all.push(n);
        }
    }
    if all.is_empty() { "none".into() } else { all.join(", ") }
}

/// The objects of the same figure that have a shape.
fn with_shape(scene: &Scene, ids: &[u32], name: &str) -> Result<Vec<u32>, String> {
    let family = scene.family(ids);
    let has = |i: &u32| scene.by_id(*i).and_then(|o| o.mesh()).is_some_and(|m| shapes::has(m, name));
    let list: Vec<u32> = family.iter().copied().filter(has).collect();
    if list.is_empty() {
        return Err(format!("{} has no shape \"{name}\". There are: {}", names(scene, ids), shapes_of(scene, &family)));
    }
    Ok(list)
}

fn pose(
    scene: &mut Scene,
    objects: Option<&Vec<String>>,
    values: &std::collections::BTreeMap<String, f32>,
    only: bool,
) -> Result<String, String> {
    let ids = targets(scene, objects)?;
    if values.values().any(|v| !v.is_finite() || v.abs() > 10.0) {
        return Err("a shape is on by 0 to 1".into());
    }
    let before = anim::Before::of(scene);
    if only {
        for id in scene.family(&ids) {
            if scene.by_id(id).is_some_and(|o| !o.shapes.is_empty()) {
                get(scene, id)?.shapes.clear();
            }
        }
    }
    let mut said = Vec::new();
    for (name, v) in values {
        for id in with_shape(scene, &ids, name)? {
            get(scene, id)?.set_shape(name, *v);
        }
        said.push(format!("{name} {v}"));
    }
    before.keep_changes(scene);
    Ok(format!("{}: {}", names(scene, &ids), if said.is_empty() { "all shapes off".into() } else { said.join(", ") }))
}

fn set_shape(
    scene: &mut Scene,
    object: &str,
    name: &str,
    vertices: &[u32],
    offsets: &[[f32; 3]],
    half: &[[f32; 3]],
) -> Result<String, String> {
    let name = good_name(name)?;
    let id = find(scene, object)?;
    let m = mesh_of(get(scene, id)?)?;
    let n = m.verts_num();
    let all = |offsets: &[[f32; 3]]| {
        if offsets.iter().flatten().any(|x| !x.is_finite()) {
            return Err("an offset is not a finite number".into());
        }
        if vertices.is_empty() {
            if offsets.len() != n {
                return Err(format!("\"{object}\" has {n} vertices, but there are {} offsets", offsets.len()));
            }
            return Ok(offsets.to_vec());
        }
        if offsets.len() != vertices.len() {
            return Err(format!("{} vertices but {} offsets", vertices.len(), offsets.len()));
        }
        let mut all = vec![[0.0; 3]; n];
        for (&v, d) in vertices.iter().zip(offsets) {
            *all.get_mut(v as usize).ok_or_else(|| format!("there is no vertex {v}: the mesh has {n}"))? = *d;
        }
        Ok(all)
    };
    let full = all(offsets)?;
    let middle = if half.is_empty() { None } else { Some(all(half).map_err(|e| format!("half: {e}"))?) };
    let moved = full.iter().filter(|d| **d != [0.0; 3]).count();
    let verb = if shapes::has(m, name) { "changed" } else { "added" };
    shapes::set(m, name, full);
    if let Some(h) = middle {
        shapes::set_half(m, name, h);
    }
    Ok(format!("{verb} shape \"{name}\" of \"{object}\", which moves {moved} of {n} vertices; turn it on with pose"))
}

fn begin(scene: &mut Scene, object: Option<&str>, name: &str) -> Result<String, String> {
    let name = good_name(name)?;
    let id = one(scene, object)?;
    let o = get(scene, id)?;
    let m = mesh_of(o)?;
    if let Some(n) = shapes::making(m) {
        return Err(format!("the shape \"{n}\" is still being made: end it first with end_shape"));
    }
    let new = !shapes::has(m, name);
    shapes::begin(m, name);
    if new {
        let n = m.verts_num();
        shapes::set(m, name, vec![[0.0; 3]; n]);
    }
    Ok(format!("change the mesh now; end_shape makes what you changed the shape \"{name}\""))
}

fn end(scene: &mut Scene, object: Option<&str>, keep: bool) -> Result<String, String> {
    let id = one(scene, object)?;
    let o = get(scene, id)?;
    let before = o.mesh().is_some_and(|m| shapes::making(m).is_some());
    if !before {
        return Err("no shape is being made here; begin_shape begins one".into());
    }
    let name = shapes::end(mesh_of(o)?, keep).ok_or("the shape is damaged")?;
    if keep {
        // So that one sees what one has made.
        o.set_shape(&name, 1.0);
        return Ok(format!("made the shape \"{name}\"; it is on now"));
    }
    let empty = o.mesh().and_then(|m| shapes::offsets(m, &name).map(|d| d.iter().all(|x| *x == [0.0; 3])));
    if empty == Some(true) {
        shapes::remove(mesh_of(o)?, &name);
        o.set_shape(&name, 0.0);
    }
    Ok(format!("left the shape \"{name}\" as it was"))
}

fn rename(scene: &mut Scene, object: Option<&str>, old: &str, new: &str) -> Result<String, String> {
    let new = good_name(new)?;
    let id = one(scene, object)?;
    if old == new {
        return Ok("the name is the same".into());
    }
    // Lashes and lids have shapes of the same name, and it stays the same.
    let list = with_shape(scene, &[id], old)?;
    let taken = |i: &u32| scene.by_id(*i).and_then(|o| o.mesh()).is_some_and(|m| shapes::has(m, new));
    if list.iter().any(taken) {
        return Err(format!("there is a shape \"{new}\" already"));
    }
    for id in list {
        let o = get(scene, id)?;
        let m = mesh_of(o)?;
        if shapes::making(m).is_some() {
            return Err("a shape is still being made: end it first with end_shape".into());
        }
        shapes::rename(m, old, new);
        if let Some(v) = o.shapes.remove(old) {
            o.shapes.insert(new.to_owned(), v);
        }
        let what = What::Shape(old.to_owned());
        if o.anim.iter().any(|c| c.what == what) {
            anim::channel(o, &what).what = What::Shape(new.to_owned());
        }
    }
    Ok(format!("shape \"{old}\" is now \"{new}\""))
}

fn delete(scene: &mut Scene, object: Option<&str>, name: &str) -> Result<String, String> {
    let id = one(scene, object)?;
    let o = get(scene, id)?;
    if !o.mesh().is_some_and(|m| shapes::has(m, name)) {
        return Err(format!("{} has no shape \"{name}\". There are: {}", names(scene, &[id]), shapes_of(scene, &[id])));
    }
    let m = mesh_of(o)?;
    if shapes::making(m) == Some(name) {
        shapes::end(m, false);
    }
    shapes::remove(m, name);
    o.set_shape(name, 0.0);
    let what = What::Shape(name.to_owned());
    if o.anim.iter().any(|c| c.what == what) {
        Arc::make_mut(&mut o.anim).retain(|c| c.what != what);
    }
    Ok(format!("deleted shape \"{name}\" of {}", names(scene, &[id])))
}

/// The objects that something is animated on: for a shape all of the figure that have it.
fn owners(scene: &Scene, ids: &[u32], what: &What) -> Result<Vec<u32>, String> {
    if let What::Shape(n) = what {
        return with_shape(scene, ids, n);
    }
    if let Some(o) = ids.iter().filter_map(|&i| scene.by_id(i)).find(|o| what.get(o).is_none()) {
        return Err(format!("\"{}\" is a {} and has no {what}", o.name, o.kind_name()));
    }
    Ok(ids.to_vec())
}

fn animate(scene: &mut Scene, objects: Option<&Vec<String>>, what: &str, keys: &[anim::KeyAt], replace: bool) -> Result<String, String> {
    let ids = targets(scene, objects)?;
    let what = What::parse(what)?;
    if keys.is_empty() {
        return Err("\"keys\" is empty; delete_keys removes keys".into());
    }
    let keys: Vec<Key> = keys.iter().map(|k| anim::read(&what, k)).collect::<Result<_, _>>()?;
    for id in owners(scene, &ids, &what)? {
        let c = anim::channel(get(scene, id)?, &what);
        if replace {
            c.keys.clear();
        }
        keys.iter().for_each(|k| c.set(*k));
    }
    let frame = scene.clock.frame;
    anim::go(scene, frame);
    let (a, b) = keys.iter().fold((f32::MAX, f32::MIN), |(a, b), k| (a.min(k.frame), b.max(k.frame)));
    let past = if b > scene.clock.end {
        format!(". Playing ends at frame {} already; set_time changes that", scene.clock.end)
    } else {
        String::new()
    };
    Ok(format!("{} keys for {what} of {}, from frame {a} to {b}{past}", keys.len(), names(scene, &ids)))
}

fn key(scene: &mut Scene, objects: Option<&Vec<String>>, what: &[String]) -> Result<String, String> {
    let ids = targets(scene, objects)?;
    let frame = scene.clock.frame;
    let mut list: Vec<(u32, What)> = Vec::new();
    for w in what {
        let w = What::parse(w)?;
        list.extend(owners(scene, &ids, &w)?.into_iter().map(|i| (i, w.clone())));
    }
    if what.is_empty() {
        for id in scene.family(&ids) {
            let Some(o) = scene.by_id(id) else { continue };
            let mine = ids.contains(&id);
            let wanted = |w: &What| matches!(w, What::Shape(_)) || mine && *w != What::Visible;
            list.extend(What::all(o).into_iter().filter(wanted).map(|w| (id, w)));
        }
    }
    let count = list.len();
    for (id, w) in list {
        let o = get(scene, id)?;
        let Some(value) = w.get(o) else { continue };
        let c = anim::channel(o, &w);
        // It goes on from here the way it did before.
        let ease = c.keys.iter().rfind(|k| k.frame <= frame).map_or(Ease::Smooth, |k| k.ease);
        c.set(Key { frame, value, ease });
    }
    Ok(format!("{count} keys at frame {frame} for {}", names(scene, &ids)))
}

/// Which channels are meant: of the shapes also those of the rest of the figure.
fn chosen(scene: &Scene, ids: &[u32], what: &[String]) -> Result<Vec<(u32, Option<What>)>, String> {
    let mut out = Vec::new();
    if what.is_empty() {
        for id in scene.family(ids) {
            out.push((id, None));
        }
    }
    for w in what {
        let w = What::parse(w)?;
        let list = if matches!(w, What::Shape(_)) { scene.family(ids) } else { ids.to_vec() };
        out.extend(list.into_iter().map(|i| (i, Some(w.clone()))));
    }
    Ok(out)
}

/// Gives the keys between two frames to `change`, which says what becomes of each.
fn change_keys(
    scene: &mut Scene,
    objects: Option<&Vec<String>>,
    what: &[String],
    range: [f32; 2],
    verb: &str,
    change: impl Fn(Key) -> Option<Key>,
) -> Result<String, String> {
    let ids = targets(scene, objects)?;
    let mut count = 0;
    for (id, w) in chosen(scene, &ids, what)? {
        let mine = ids.contains(&id);
        // Of the rest of the figure only the shapes.
        let meant = |c: &Channel| w.as_ref().map_or(mine || matches!(c.what, What::Shape(_)), |w| *w == c.what);
        let inside = |k: &Key| (range[0]..=range[1]).contains(&k.frame);
        let o = scene.by_id(id).ok_or("gone")?;
        if !o.anim.iter().any(|c| meant(c) && c.keys.iter().any(inside)) {
            continue;
        }
        let list = Arc::make_mut(&mut get(scene, id)?.anim);
        for c in list.iter_mut().filter(|c| meant(c)) {
            let (old, rest): (Vec<Key>, Vec<Key>) = c.keys.iter().partition(|k| inside(k));
            count += old.len();
            c.keys = rest;
            old.into_iter().filter_map(&change).for_each(|k| c.set(k));
        }
        list.retain(|c| !c.keys.is_empty());
    }
    if count == 0 {
        return Err(format!("{} has no such keys", names(scene, &ids)));
    }
    let frame = scene.clock.frame;
    anim::go(scene, frame);
    Ok(format!("{verb} {count} keys of {}", names(scene, &ids)))
}

fn move_keys(
    scene: &mut Scene,
    objects: Option<&Vec<String>>,
    what: &[String],
    [from, to]: [Option<f32>; 2],
    by: f32,
    stretch: f32,
    copy: bool,
) -> Result<String, String> {
    if !by.is_finite() || !(0.001..=1000.0).contains(&stretch) {
        return Err("\"by\" is a number of frames and \"stretch\" a factor above 0".into());
    }
    let range = [from.unwrap_or(f32::MIN), to.unwrap_or(f32::MAX)];
    let ids = targets(scene, objects)?;
    let family = scene.family(&ids);
    let first = anim::frames(scene, |o| family.contains(&o.id)).into_iter().find(|f| *f >= range[0]).unwrap_or(0.0);
    let kept = if copy { Some(scene.clone()) } else { None };
    let said = change_keys(scene, objects, what, range, if copy { "copied" } else { "moved" }, |k| {
        Some(Key { frame: first + (k.frame - first) * stretch + by, ..k })
    })?;
    if let Some(old) = kept {
        for o in old.objects.iter().filter(|o| !o.anim.is_empty()) {
            if scene.by_id(o.id).is_some_and(|n| Arc::ptr_eq(&n.anim, &o.anim)) {
                continue;
            }
            let new = get(scene, o.id)?;
            for c in o.anim.iter() {
                let there = anim::channel(new, &c.what);
                for k in &c.keys {
                    // A copy that landed on an old key has its place.
                    if there.keys.iter().all(|x| (x.frame - k.frame).abs() > 1e-3) {
                        there.set(*k);
                    }
                }
            }
        }
        let frame = scene.clock.frame;
        anim::go(scene, frame);
    }
    Ok(said)
}

fn set_time(scene: &mut Scene, frame: Option<f32>, [start, end]: [Option<f32>; 2], fps: Option<f32>) -> Result<String, String> {
    let mut c = scene.clock;
    if [frame, start, end, fps].into_iter().flatten().any(|x| !x.is_finite() || x.abs() > 1e6) {
        return Err("a frame is out of range".into());
    }
    if let Some(f) = fps {
        if !(1.0..=240.0).contains(&f) {
            return Err("\"fps\" is between 1 and 240".into());
        }
        c.fps = f;
    }
    c.start = start.unwrap_or(c.start);
    c.end = end.unwrap_or(c.end);
    if c.end < c.start + 1.0 {
        return Err(format!("the end (frame {}) has to come after the start (frame {})", c.end, c.start));
    }
    scene.clock = c;
    let frame = frame.unwrap_or(c.frame);
    anim::go(scene, frame);
    Ok(format!("at frame {frame}; playing goes from {} to {} at {} frames a second", c.start, c.end, c.fps))
}

fn aim_at(scene: &mut Scene, objects: Option<&Vec<String>>, target: Option<&str>, limit: f32) -> Result<String, String> {
    let mut ids = targets(scene, objects)?;
    let Some(name) = target else {
        for &id in &ids {
            get(scene, id)?.aim = None;
        }
        return Ok(format!("{} aims at nothing", names(scene, &ids)));
    };
    let t = find(scene, name)?;
    ids.retain(|&i| i != t);
    if ids.is_empty() {
        return Err("an object can't aim at itself".into());
    }
    if !(0.0..=180.0).contains(&limit) {
        return Err("\"limit\" is between 0 and 180 degrees".into());
    }
    for &id in &ids {
        if depends(scene, t, id, 0) {
            return Err(format!("\"{name}\" moves with {}, which so can't aim at it", names(scene, &[id])));
        }
        get(scene, id)?.aim = Some(Aim { at: name.to_owned(), limit });
    }
    Ok(format!("{} aims at \"{name}\"", names(scene, &ids)))
}

/// Whether an object turns towards another one or something that moves with that.
pub fn aims_at(scene: &Scene, id: u32, at: u32) -> bool {
    let aim = scene.by_id(id).and_then(|o| o.aim.as_ref()).and_then(|a| scene.by_name(&a.at));
    aim.is_some_and(|t| t.id == at || depends(scene, t.id, at, 0))
}

/// Whether where an object is depends on another one, through its parents and what those aim at.
fn depends(scene: &Scene, id: u32, on: u32, depth: u32) -> bool {
    if depth > 16 {
        return true;
    }
    let mut at = scene.by_id(id).and_then(|o| o.parent.clone());
    while let Some(p) = at.and_then(|n| scene.by_name(&n)) {
        if p.id == on {
            return true;
        }
        let aim = p.aim.as_ref().and_then(|a| scene.by_name(&a.at));
        if aim.is_some_and(|t| t.id == on || depends(scene, t.id, on, depth + 1)) {
            return true;
        }
        at = p.parent.clone();
    }
    false
}
