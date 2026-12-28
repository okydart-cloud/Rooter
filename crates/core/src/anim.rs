//! Movement: the clock of a scene, and values that change along it. An animated value has keys, each
//! with a frame, and goes from one to the next by itself.

use crate::command::{Color, V3};
use crate::scene::{Object, ObjectKind, Scene};
use crate::shapes;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::sync::Arc;

/// The time in a scene.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Clock {
    /// The one that is shown.
    pub frame: f32,
    /// Playing goes from here to there and then starts over.
    pub start: f32,
    pub end: f32,
    /// Frames in a second.
    pub fps: f32,
}

impl Default for Clock {
    fn default() -> Self {
        Self { frame: 0.0, start: 0.0, end: 150.0, fps: 30.0 }
    }
}

impl Clock {
    #[must_use]
    pub fn seconds(&self, frame: f32) -> f32 {
        frame / self.fps.max(1.0)
    }
}

/// How a value goes from a key to the next one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Ease {
    /// Slow at both ends, and without stopping at keys it only passes.
    #[default]
    Smooth,
    /// At an even speed.
    Linear,
    /// Not at all until the next key, then at once.
    Hold,
}

impl Ease {
    #[allow(clippy::trivially_copy_pass_by_ref)]
    fn is_smooth(&self) -> bool {
        *self == Self::Smooth
    }
}

/// What can be animated.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum What {
    Location,
    Rotation,
    Scale,
    Visible,
    /// Of a light.
    Power,
    Color,
    Size,
    /// Of a camera.
    Fov,
    /// How much a shape of a mesh is on.
    Shape(String),
}

const PLAIN: [(&str, What); 8] = [
    ("location", What::Location),
    ("rotation", What::Rotation),
    ("scale", What::Scale),
    ("visible", What::Visible),
    ("power", What::Power),
    ("color", What::Color),
    ("size", What::Size),
    ("fov", What::Fov),
];

impl fmt::Display for What {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Shape(n) => write!(f, "shape:{n}"),
            _ => f.write_str(PLAIN.iter().find(|(_, w)| w == self).map_or("", |(n, _)| n)),
        }
    }
}

impl TryFrom<String> for What {
    type Error = String;
    fn try_from(s: String) -> Result<Self, String> {
        Self::parse(&s)
    }
}

impl From<What> for String {
    fn from(w: What) -> Self {
        w.to_string()
    }
}

impl What {
    pub fn parse(s: &str) -> Result<Self, String> {
        if let Some(n) = s.strip_prefix("shape:") {
            return Ok(Self::Shape(n.trim().to_owned()));
        }
        PLAIN.iter().find(|(n, _)| *n == s).map(|(_, w)| w.clone()).ok_or_else(|| {
            let all: Vec<&str> = PLAIN.iter().map(|(n, _)| *n).collect();
            format!("\"{s}\" can't be animated; there is {} and \"shape:Name\"", all.join(", "))
        })
    }

    /// Everything of an object that can be animated.
    #[must_use]
    pub fn all(o: &Object) -> Vec<Self> {
        let mut out: Vec<Self> = PLAIN.iter().map(|(_, w)| w.clone()).filter(|w| w.get(o).is_some()).collect();
        if let Some(m) = o.mesh() {
            out.extend(shapes::names(m).map(|n| Self::Shape(n.to_owned())));
        }
        out
    }

    /// Whether it is three numbers and not one.
    #[must_use]
    pub fn is_vector(&self) -> bool {
        matches!(self, Self::Location | Self::Rotation | Self::Scale | Self::Color)
    }

    /// The value now; a single number comes first of the three. `None` when the object has no such thing.
    #[must_use]
    pub fn get(&self, o: &Object) -> Option<V3> {
        let one = |x: f32| Some([x, 0.0, 0.0]);
        match (self, &o.kind) {
            (Self::Location, _) => Some(o.location.to_array()),
            (Self::Rotation, _) => Some(o.rotation.to_array()),
            (Self::Scale, _) => Some(o.scale.to_array()),
            (Self::Visible, _) => one(f32::from(u8::from(o.visible))),
            (Self::Power, ObjectKind::Light(l)) => one(l.power),
            (Self::Color, ObjectKind::Light(l)) => Some(l.color),
            (Self::Size, ObjectKind::Light(l)) => one(l.size),
            (Self::Fov, ObjectKind::Camera { fov }) => one(*fov),
            (Self::Shape(n), ObjectKind::Mesh(m)) if shapes::has(m, n) => one(o.shape(n)),
            _ => None,
        }
    }

    pub fn put(&self, o: &mut Object, v: V3) {
        match (self, &mut o.kind) {
            (Self::Location, _) => o.location = v.into(),
            (Self::Rotation, _) => o.rotation = v.into(),
            (Self::Scale, _) => o.scale = v.into(),
            (Self::Visible, _) => o.visible = v[0] >= 0.5,
            (Self::Power, ObjectKind::Light(l)) => l.power = v[0].max(0.0),
            (Self::Color, ObjectKind::Light(l)) => l.color = v.map(|x| x.max(0.0)),
            (Self::Size, ObjectKind::Light(l)) => l.size = v[0].max(0.0),
            (Self::Fov, ObjectKind::Camera { fov }) => *fov = v[0].clamp(1.0, 170.0),
            (Self::Shape(n), _) => o.set_shape(n, v[0]),
            _ => {}
        }
    }
}

/// One number, three, or a colour as "#rrggbb".
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum Amount {
    One(f32),
    Three(V3),
    Hex(String),
}

/// A key as commands and files have it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct KeyAt {
    pub frame: f32,
    pub value: Amount,
    /// How it goes on from here to the next key.
    #[serde(default, skip_serializing_if = "Ease::is_smooth")]
    pub ease: Ease,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Key {
    pub frame: f32,
    pub value: V3,
    pub ease: Ease,
}

/// One animated value of an object.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "ChannelEntry", into = "ChannelEntry")]
pub struct Channel {
    pub what: What,
    /// By frame, never two at the same one, and never none.
    pub keys: Vec<Key>,
}

#[derive(Serialize, Deserialize)]
struct ChannelEntry {
    what: What,
    keys: Vec<KeyAt>,
}

impl TryFrom<ChannelEntry> for Channel {
    type Error = String;
    fn try_from(e: ChannelEntry) -> Result<Self, String> {
        let mut c = Self { what: e.what, keys: Vec::with_capacity(e.keys.len()) };
        for k in &e.keys {
            let k = read(&c.what, k)?;
            c.set(k);
        }
        Ok(c)
    }
}

impl From<Channel> for ChannelEntry {
    fn from(c: Channel) -> Self {
        let vector = c.what.is_vector();
        let value = |v: V3| if vector { Amount::Three(v) } else { Amount::One(v[0]) };
        let keys = c.keys.iter().map(|k| KeyAt { frame: k.frame, value: value(k.value), ease: k.ease }).collect();
        Self { what: c.what, keys }
    }
}

/// Checks a key that came from outside.
pub fn read(what: &What, k: &KeyAt) -> Result<Key, String> {
    let value = match (&k.value, what.is_vector()) {
        (Amount::One(x), false) => [*x, 0.0, 0.0],
        (Amount::Three(v), true) => *v,
        (Amount::Hex(s), true) if *what == What::Color => Color::Hex(s.clone()).linear()?,
        // The same along all three axes.
        (Amount::One(x), true) if *what == What::Scale => [*x; 3],
        (_, true) => return Err(format!("a key of {what} has a value of three numbers")),
        (_, false) => return Err(format!("a key of {what} has one number as its value")),
    };
    if !k.frame.is_finite() || k.frame.abs() > 1e6 || value.iter().any(|x| !x.is_finite()) {
        return Err(format!("a key of {what} has a number out of range"));
    }
    Ok(Key { frame: k.frame, value, ease: k.ease })
}

/// Frames nearer to each other than this are the same.
const SAME: f32 = 1e-3;

impl Channel {
    /// Adds a key, or changes the one at that frame.
    pub fn set(&mut self, k: Key) {
        let i = self.keys.partition_point(|x| x.frame < k.frame - SAME);
        match self.keys.get_mut(i) {
            Some(x) if (x.frame - k.frame).abs() <= SAME => *x = k,
            _ => self.keys.insert(i, k),
        }
    }

    /// The value at a frame. Before the first key and after the last it stays what it is there.
    #[must_use]
    pub fn at(&self, frame: f32) -> Option<V3> {
        let next = self.keys.partition_point(|k| k.frame <= frame);
        let Some(a) = next.checked_sub(1).map(|i| &self.keys[i]) else {
            return self.keys.first().map(|k| k.value);
        };
        let Some(b) = self.keys.get(next) else { return Some(a.value) };
        let span = b.frame - a.frame;
        let t = (frame - a.frame) / span;
        Some(match a.ease {
            Ease::Hold => a.value,
            Ease::Linear => [0, 1, 2].map(|i| a.value[i] + (b.value[i] - a.value[i]) * t),
            Ease::Smooth => {
                let (from, to) = (self.speed(next - 1), self.speed(next));
                let (t2, t3) = (t * t, t * t * t);
                [0, 1, 2].map(|i| {
                    (2.0 * t3 - 3.0 * t2 + 1.0) * a.value[i]
                        + (t3 - 2.0 * t2 + t) * span * from[i]
                        + (3.0 * t2 - 2.0 * t3) * b.value[i]
                        + (t3 - t2) * span * to[i]
                })
            }
        })
    }

    /// How fast the value changes where it passes a key: not at all at the ends and where it turns back,
    /// so that it never goes beyond its keys (Fritsch and Butland's way).
    fn speed(&self, i: usize) -> V3 {
        let (Some(a), Some(b), Some(c)) = (i.checked_sub(1).and_then(|p| self.keys.get(p)), self.keys.get(i), self.keys.get(i + 1))
        else {
            return [0.0; 3];
        };
        if a.ease == Ease::Hold {
            return [0.0; 3];
        }
        let (h0, h1) = (b.frame - a.frame, c.frame - b.frame);
        [0, 1, 2].map(|i| {
            let (d0, d1) = ((b.value[i] - a.value[i]) / h0, (c.value[i] - b.value[i]) / h1);
            if d0 * d1 <= 0.0 { 0.0 } else { 3.0 * (h0 + h1) / ((2.0 * h1 + h0) / d0 + (h1 + 2.0 * h0) / d1) }
        })
    }
}

/// Goes to a frame and gives everything animated the value it has there.
pub fn go(scene: &mut Scene, frame: f32) {
    scene.clock.frame = frame;
    for o in &mut scene.objects {
        if o.anim.is_empty() {
            continue;
        }
        let new: Vec<(usize, V3)> = o
            .anim
            .iter()
            .enumerate()
            .filter_map(|(i, c)| {
                let v = c.at(frame)?;
                (c.what.get(o)? != v).then_some((i, v))
            })
            .collect();
        if !new.is_empty() {
            let o = Arc::make_mut(o);
            let anim = Arc::clone(&o.anim);
            new.into_iter().for_each(|(i, v)| anim[i].what.put(o, v));
        }
    }
}

/// The animated values of a scene, to find out later which of them something changed.
pub struct Before(Vec<(u32, Arc<Vec<Channel>>, Vec<Option<V3>>)>);

impl Before {
    #[must_use]
    pub fn of(scene: &Scene) -> Self {
        let animated = scene.objects.iter().filter(|o| !o.anim.is_empty());
        Self(animated.map(|o| (o.id, Arc::clone(&o.anim), o.anim.iter().map(|c| c.what.get(o)).collect())).collect())
    }

    /// Makes keys at the present frame of the values that are others now. Without them they would be lost
    /// as soon as the time goes on.
    pub fn keep_changes(self, scene: &mut Scene) {
        let frame = scene.clock.frame;
        for (id, anim, values) in self.0 {
            let Some(o) = scene.by_id(id).filter(|o| Arc::ptr_eq(&o.anim, &anim)) else { continue };
            let new: Vec<(usize, V3)> = anim
                .iter()
                .zip(values)
                .enumerate()
                .filter_map(|(i, (c, old))| {
                    let (old, now) = (old?, c.what.get(o)?);
                    let other = old.iter().zip(&now).any(|(a, b)| (a - b).abs() > 1e-4 * a.abs().max(1.0));
                    other.then_some((i, now))
                })
                .collect();
            drop(anim);
            if new.is_empty() {
                continue;
            }
            let Some(o) = scene.by_id_mut(id) else { continue };
            let anim = Arc::make_mut(&mut o.anim);
            for (i, value) in new {
                let before = anim[i].keys.partition_point(|k| k.frame <= frame + SAME);
                let ease = anim[i].keys.get(before.saturating_sub(1)).map_or(Ease::Smooth, |k| k.ease);
                anim[i].set(Key { frame, value, ease });
            }
        }
    }
}

/// The channel of an object for something, made when there is none.
pub fn channel<'o>(o: &'o mut Object, what: &What) -> &'o mut Channel {
    let list = Arc::make_mut(&mut o.anim);
    let i = list.iter().position(|c| c.what == *what).unwrap_or_else(|| {
        list.push(Channel { what: what.clone(), keys: Vec::new() });
        list.len() - 1
    });
    &mut list[i]
}

/// The frames where any of these objects has a key, in order.
#[must_use]
pub fn frames(scene: &Scene, wanted: impl Fn(&Object) -> bool) -> Vec<f32> {
    let objects = scene.objects.iter().filter(|o| wanted(o));
    let mut out: Vec<f32> = objects.flat_map(|o| o.anim.iter()).flat_map(|c| c.keys.iter().map(|k| k.frame)).collect();
    out.sort_by(f32::total_cmp);
    out.dedup_by(|a, b| (*a - *b).abs() <= SAME);
    out
}
