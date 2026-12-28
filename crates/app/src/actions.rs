//! Everything the window can do, in one table: menus, keys, the search and the list of keys all read
//! it. Those that are plain commands are written as an agent would write them.

use crate::drag::Op;
use egui::{Key, Modifiers};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Do {
    /// A command as JSON.
    Run(&'static str),
    New,
    Open,
    Save,
    SaveAs,
    Import,
    Export,
    ExportSelected,
    Undo,
    Redo,
    /// Starts a change that follows the mouse.
    Start(Op),
    LoopCut,
    ToggleEdit,
    ToggleSculpt,
    /// Opens a menu at the mouse.
    Menu(Menu),
    Rename,
    Parent,
    Linked,
    LinkedAtMouse,
    /// A named view: front, right, ...
    View(&'static str),
    ToggleOrtho,
    Camera,
    CameraHere,
    FrameSelected,
    FrameAll,
    NextShading,
    ToggleWires,
    ToggleGrid,
    ToggleHelpers,
    ToggleSide,
    ToggleTools,
    ToggleTime,
    /// Plays the animation, or stops it.
    Play,
    ToStart,
    KeyBefore,
    KeyAfter,
    /// By this many frames.
    Step(i32),
    InsertKey,
    DeleteKey,
    Keys,
    Search,
    /// How agents connect.
    Agents,
    /// The active object with the other selected ones as tools: difference, union, intersect.
    Boolean(&'static str),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Menu {
    Add,
    Delete,
    Merge,
    Context,
}

/// Where an action makes sense.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum On {
    Any,
    Object,
    Edit,
}

pub struct Action {
    pub what: Do,
    pub label: &'static str,
    pub keys: Option<(Modifiers, Key)>,
    pub on: On,
    pub hint: &'static str,
}

const NONE: Modifiers = Modifiers::NONE;
const CTRL: Modifiers = Modifiers::COMMAND;
const SHIFT: Modifiers = Modifiers::SHIFT;
const ALT: Modifiers = Modifiers::ALT;
const CTRL_SHIFT: Modifiers = Modifiers { shift: true, ..Modifiers::COMMAND };

const fn a(what: Do, label: &'static str, keys: Option<(Modifiers, Key)>, on: On, hint: &'static str) -> Action {
    Action { what, label, keys, on, hint }
}

pub const ACTIONS: &[Action] = &[
    // Files
    a(Do::New, "New", Some((CTRL, Key::N)), On::Any, "Starts a new scene"),
    a(Do::Open, "Open...", Some((CTRL, Key::O)), On::Any, "Opens a .rooter file"),
    a(Do::Save, "Save", Some((CTRL, Key::S)), On::Any, "Saves the scene"),
    a(Do::SaveAs, "Save as...", Some((CTRL_SHIFT, Key::S)), On::Any, "Saves under another name"),
    a(Do::Import, "Import...", None, On::Any, "Adds OBJ, STL, GLB or Blender files to the scene"),
    a(Do::Export, "Export...", None, On::Any, "Writes everything as GLB, OBJ or STL"),
    a(Do::ExportSelected, "Export selection...", None, On::Any, "Writes the selected objects as GLB, OBJ or STL"),
    a(Do::Undo, "Undo", Some((CTRL, Key::Z)), On::Any, "Takes the last step back"),
    a(Do::Redo, "Redo", Some((CTRL_SHIFT, Key::Z)), On::Any, "Does an undone step again"),
    a(Do::Search, "Search commands...", Some((NONE, Key::F3)), On::Any, "Finds any command by its name"),
    a(Do::Keys, "Keys and mouse", Some((NONE, Key::F1)), On::Any, "Shows all keys"),
    a(Do::Agents, "Connect an AI agent", None, On::Any, "How Claude Code or Antigravity can work in this window"),
    // Both modes
    a(Do::ToggleEdit, "Edit mode", Some((NONE, Key::Tab)), On::Any, "Changes between whole objects and the vertices, edges and faces of one"),
    a(Do::ToggleSculpt, "Sculpt mode", Some((CTRL, Key::Tab)), On::Any, "Sculpt the active mesh directly with 3D brushes"),
    a(Do::Start(Op::Move), "Move", Some((NONE, Key::G)), On::Any, "Moves the selection. Then X, Y or Z for one axis, or type a number"),
    a(Do::Start(Op::Rotate), "Rotate", Some((NONE, Key::R)), On::Any, "Turns the selection. Then X, Y or Z for an axis, or type degrees"),
    a(Do::Start(Op::Scale), "Scale", Some((NONE, Key::S)), On::Any, "Makes the selection larger or smaller"),
    a(Do::Start(Op::Duplicate), "Duplicate", Some((SHIFT, Key::D)), On::Any, "Copies the selection and moves the copy"),
    // Objects
    a(Do::Menu(Menu::Add), "Add", Some((SHIFT, Key::A)), On::Object, "Adds a shape, a light or a camera"),
    a(Do::Run(r#"{"op":"select"}"#), "Select all", Some((NONE, Key::A)), On::Object, "Selects every object"),
    a(Do::Run(r#"{"op":"select_none"}"#), "Select none", Some((ALT, Key::A)), On::Object, "Deselects everything"),
    a(Do::Run(r#"{"op":"select","action":"toggle"}"#), "Invert selection", Some((CTRL, Key::I)), On::Object, "Selects what isn't selected"),
    a(Do::Run(r#"{"op":"delete"}"#), "Delete", Some((NONE, Key::X)), On::Object, "Deletes the selected objects"),
    a(Do::Rename, "Rename", Some((NONE, Key::F2)), On::Object, "Gives the active object another name"),
    a(Do::Run(r#"{"op":"join"}"#), "Join", Some((CTRL, Key::J)), On::Object, "Makes the selected meshes one object"),
    a(Do::Boolean("difference"), "Cut out", None, On::Object, "Cuts the other selected objects out of the active one"),
    a(Do::Boolean("union"), "Unite", None, On::Object, "Melts the selected objects into one closed body"),
    a(Do::Boolean("intersect"), "Intersect", None, On::Object, "Keeps only what the selected objects share"),
    a(Do::Parent, "Parent to active", Some((CTRL, Key::P)), On::Object, "The selected objects follow the active one"),
    a(Do::Run(r#"{"op":"set_parent"}"#), "Clear parent", Some((ALT, Key::P)), On::Object, "The selected objects follow no other"),
    a(Do::Run(r#"{"op":"apply_transform","location":false}"#), "Apply rotation and scale", Some((CTRL, Key::A)), On::Object, "Bakes rotation and scale into the mesh"),
    a(Do::Run(r#"{"op":"set_origin","to":"center"}"#), "Origin to center", None, On::Object, "The object turns and scales around its middle"),
    a(Do::Run(r#"{"op":"set_origin","to":"bottom"}"#), "Origin to bottom", None, On::Object, "The object turns and scales around the middle of its bottom"),
    a(Do::Run(r#"{"op":"drop_to"}"#), "Drop to floor", None, On::Object, "Puts the selected objects down on the ground"),
    a(Do::Run(r#"{"op":"shade","smooth":true}"#), "Shade smooth", None, On::Object, "Rounds the shading; sharp edges stay sharp"),
    a(Do::Run(r#"{"op":"shade","smooth":false}"#), "Shade flat", None, On::Object, "Shows every face flat"),
    a(Do::Run(r#"{"op":"set_visible","visible":false}"#), "Hide", Some((NONE, Key::H)), On::Object, "Hides the selected objects"),
    // Mesh
    a(Do::Run(r#"{"op":"select_elements","on":{"all":true}}"#), "Select all", Some((NONE, Key::A)), On::Edit, "Selects the whole mesh"),
    a(Do::Run(r#"{"op":"deselect_elements"}"#), "Select none", Some((ALT, Key::A)), On::Edit, "Deselects everything"),
    a(Do::Run(r#"{"op":"invert_elements"}"#), "Invert selection", Some((CTRL, Key::I)), On::Edit, "Selects what isn't selected"),
    a(Do::Run(r#"{"op":"grow_elements"}"#), "Select more", Some((CTRL, Key::Plus)), On::Edit, "Grows the selection by a step"),
    a(Do::Run(r#"{"op":"grow_elements","shrink":true}"#), "Select less", Some((CTRL, Key::Minus)), On::Edit, "Shrinks the selection by a step"),
    a(Do::Linked, "Select linked", Some((CTRL, Key::L)), On::Edit, "Selects all that is connected to the selection"),
    a(Do::LinkedAtMouse, "Select linked under mouse", Some((NONE, Key::L)), On::Edit, "Selects the connected piece under the mouse"),
    a(Do::Run(r#"{"op":"select_elements","on":{"boundary":true}}"#), "Select open borders", None, On::Edit, "Selects the edges of holes"),
    a(Do::Run(r#"{"op":"select_elements","on":{"sharper_than":30}}"#), "Select sharp edges", None, On::Edit, "Selects edges sharper than 30 degrees"),
    a(Do::Start(Op::Extrude), "Extrude", Some((NONE, Key::E)), On::Edit, "Pulls the selected faces out of the mesh"),
    a(Do::Run(r#"{"op":"extrude","distance":0.2,"individual":true}"#), "Extrude each face", Some((ALT, Key::E)), On::Edit, "Pulls out every selected face on its own"),
    a(Do::Start(Op::Inset), "Inset", Some((NONE, Key::I)), On::Edit, "New faces inside the selected ones"),
    a(Do::Start(Op::Bevel), "Bevel", Some((CTRL, Key::B)), On::Edit, "Rounds the selected edges. The wheel sets how round"),
    a(Do::LoopCut, "Loop cut", Some((CTRL, Key::R)), On::Edit, "Cuts new edges around the mesh. The wheel sets how many"),
    a(Do::Run(r#"{"op":"fill"}"#), "Fill", Some((NONE, Key::F)), On::Edit, "Makes a face or an edge from the selection"),
    a(Do::Run(r#"{"op":"grid_fill"}"#), "Grid fill", None, On::Edit, "Fills a closed border with squares"),
    a(Do::Run(r#"{"op":"fill_holes"}"#), "Fill all holes", None, On::Edit, "Closes every hole of the mesh"),
    a(Do::Run(r#"{"op":"bridge"}"#), "Bridge", None, On::Edit, "Joins two edge loops or face regions with a tube"),
    a(Do::Menu(Menu::Merge), "Merge", Some((NONE, Key::M)), On::Edit, "Makes one vertex of several"),
    a(Do::Menu(Menu::Delete), "Delete", Some((NONE, Key::X)), On::Edit, "Deletes the selected elements"),
    a(Do::Run(r#"{"op":"dissolve"}"#), "Dissolve", Some((CTRL_SHIFT, Key::X)), On::Edit, "Removes the selected elements but leaves no hole"),
    a(Do::Run(r#"{"op":"subdivide"}"#), "Subdivide", None, On::Edit, "Cuts the selection into smaller faces"),
    a(Do::Run(r#"{"op":"connect"}"#), "Connect vertices", Some((NONE, Key::J)), On::Edit, "Cuts faces between the selected vertices"),
    a(Do::Run(r#"{"op":"separate"}"#), "Separate", Some((NONE, Key::P)), On::Edit, "Makes the selected faces an object of their own"),
    a(Do::Run(r#"{"op":"split"}"#), "Split", Some((NONE, Key::Y)), On::Edit, "Cuts the selected faces loose"),
    a(Do::Run(r#"{"op":"poke"}"#), "Poke faces", None, On::Edit, "A vertex in the middle of each selected face"),
    a(Do::Run(r#"{"op":"triangulate"}"#), "Triangulate", Some((CTRL, Key::T)), On::Edit, "Cuts the selected faces into triangles"),
    a(Do::Run(r#"{"op":"tris_to_quads"}"#), "Triangles to quads", Some((ALT, Key::J)), On::Edit, "Joins pairs of triangles"),
    a(Do::Run(r#"{"op":"inflate","distance":0.1}"#), "Inflate", Some((ALT, Key::S)), On::Edit, "Moves the selection along its normals"),
    a(Do::Run(r#"{"op":"smooth_vertices"}"#), "Smooth vertices", None, On::Edit, "Relaxes the selected vertices"),
    a(Do::Run(r#"{"op":"to_sphere"}"#), "To sphere", None, On::Edit, "Pushes the selected vertices onto a sphere"),
    a(Do::Run(r#"{"op":"spin","angle":90}"#), "Spin", None, On::Edit, "Turns the selection around an axis and leaves a trail of faces"),
    a(Do::Run(r#"{"op":"symmetrize","from":"right"}"#), "Symmetrize", None, On::Edit, "Copies one half of the mesh over the other"),
    a(Do::Run(r#"{"op":"recalc_normals"}"#), "Normals outwards", Some((SHIFT, Key::N)), On::Edit, "Makes the selected faces face outwards"),
    a(Do::Run(r#"{"op":"flip_normals"}"#), "Flip normals", None, On::Edit, "Turns the selected faces around"),
    a(Do::Run(r#"{"op":"shade_elements","smooth":true}"#), "Shade faces smooth", None, On::Edit, "Rounds the shading of the selected faces"),
    a(Do::Run(r#"{"op":"shade_elements","smooth":false}"#), "Shade faces flat", None, On::Edit, "Shows the selected faces flat"),
    // Animation
    a(Do::Play, "Play", Some((NONE, Key::Space)), On::Any, "Plays the animation, or stops it"),
    a(Do::InsertKey, "Insert key", Some((NONE, Key::K)), On::Object, "Keeps the selected objects as they are now at this frame"),
    a(Do::DeleteKey, "Delete key", Some((ALT, Key::K)), On::Object, "Removes the keys of the selected objects at this frame"),
    a(Do::ToStart, "To the start", Some((SHIFT, Key::ArrowLeft)), On::Any, "Goes to the first frame"),
    a(Do::Step(1), "Next frame", Some((NONE, Key::ArrowRight)), On::Any, "Goes one frame on"),
    a(Do::Step(-1), "Frame before", Some((NONE, Key::ArrowLeft)), On::Any, "Goes one frame back"),
    a(Do::KeyAfter, "Next key", Some((NONE, Key::ArrowUp)), On::Any, "Goes to the next key of what is selected"),
    a(Do::KeyBefore, "Key before", Some((NONE, Key::ArrowDown)), On::Any, "Goes to the key before of what is selected"),
    // View
    a(Do::View("front"), "Front", Some((NONE, Key::Num1)), On::Any, "Looks from the front"),
    a(Do::View("back"), "Back", Some((CTRL, Key::Num1)), On::Any, "Looks from behind"),
    a(Do::View("right"), "Right", Some((NONE, Key::Num3)), On::Any, "Looks from the right"),
    a(Do::View("left"), "Left", Some((CTRL, Key::Num3)), On::Any, "Looks from the left"),
    a(Do::View("top"), "Top", Some((NONE, Key::Num7)), On::Any, "Looks from above"),
    a(Do::View("bottom"), "Bottom", Some((CTRL, Key::Num7)), On::Any, "Looks from below"),
    a(Do::ToggleOrtho, "Perspective on or off", Some((NONE, Key::Num5)), On::Any, "Without perspective, far things are as large as near ones"),
    a(Do::Camera, "Through the camera", Some((NONE, Key::Num0)), On::Any, "Shows what the camera sees"),
    a(Do::CameraHere, "Camera to this view", None, On::Any, "Puts the camera where you look from now"),
    a(Do::FrameSelected, "Frame selection", Some((NONE, Key::Period)), On::Any, "Brings the selection into view"),
    a(Do::FrameAll, "Frame everything", Some((NONE, Key::Home)), On::Any, "Brings the whole scene into view"),
    a(Do::NextShading, "Next shading", Some((NONE, Key::Z)), On::Any, "Solid, rendered, path-traced, wireframe"),
    a(Do::ToggleWires, "Edges over surfaces", Some((SHIFT, Key::Z)), On::Any, "Shows the edges of all meshes"),
    a(Do::ToggleGrid, "Grid", None, On::Any, "Shows or hides the ground grid"),
    a(Do::ToggleHelpers, "Lights and cameras", None, On::Any, "Shows or hides the signs of lights, cameras and empty points"),
    a(Do::ToggleTime, "Timeline", None, On::Any, "Shows or hides the strip with the time under the view"),
    a(Do::ToggleSide, "Side panel", Some((NONE, Key::N)), On::Any, "Shows or hides the panel on the right"),
    a(Do::ToggleTools, "Toolbar", Some((NONE, Key::T)), On::Any, "Shows or hides the tools on the left"),
];

/// The table's entry of an action.
#[must_use]
pub fn entry(what: Do, edit: bool) -> Option<&'static Action> {
    ACTIONS.iter().find(|a| a.what == what && fits(a, edit)).or_else(|| ACTIONS.iter().find(|a| a.what == what))
}

#[must_use]
pub fn fits(a: &Action, edit: bool) -> bool {
    match a.on {
        On::Any => true,
        On::Object => !edit,
        On::Edit => edit,
    }
}

/// "Ctrl+Shift+S".
#[must_use]
pub fn key_text(keys: Option<(Modifiers, Key)>) -> String {
    let Some((m, k)) = keys else { return String::new() };
    let mut s = String::new();
    for (on, name) in [(m.ctrl || m.command, "Ctrl+"), (m.alt, "Alt+"), (m.shift, "Shift+")] {
        if on {
            s.push_str(name);
        }
    }
    s.push_str(match k {
        Key::Delete => "Del",
        Key::Period => ".",
        Key::Plus => "+",
        Key::Minus => "-",
        // The font has no signs for these.
        Key::ArrowLeft | Key::ArrowRight | Key::ArrowUp | Key::ArrowDown => k.name(),
        k => k.symbol_or_name(),
    });
    s
}

/// The action of a key, given the mode. Plus and equals are one key on most keyboards.
#[must_use]
pub fn by_key(m: Modifiers, k: Key, edit: bool) -> Option<Do> {
    let k = match k {
        Key::Equals => Key::Plus,
        Key::Delete => Key::X,
        k => k,
    };
    if (k, m.command, m.shift, m.alt) == (Key::Y, true, false, false) {
        return Some(Do::Redo);
    }
    ACTIONS
        .iter()
        .filter(|a| fits(a, edit))
        .find(|a| {
            // Shift is needed to type a plus on many keyboards.
            let same = |(n, key): (Modifiers, Key)| {
                key == k && n.command == m.command && n.alt == m.alt && (n.shift == m.shift || k == Key::Plus)
            };
            a.keys.is_some_and(same)
        })
        .map(|a| a.what)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_in_the_table_are_commands() {
        for a in ACTIONS {
            if let Do::Run(json) = a.what {
                let v = serde_json::from_str(json).unwrap();
                rooter_core::Command::from_json(&v).unwrap_or_else(|e| panic!("{}: {e}", a.label));
            }
        }
    }

    #[test]
    fn no_key_means_two_things() {
        for edit in [false, true] {
            let mut seen: Vec<(Modifiers, Key)> = Vec::new();
            for a in ACTIONS.iter().filter(|a| fits(a, edit)) {
                let Some(k) = a.keys else { continue };
                assert!(!seen.contains(&k), "{} has the key of another", a.label);
                seen.push(k);
                assert_eq!(by_key(k.0, k.1, edit), Some(a.what), "{}", a.label);
            }
        }
    }
}
