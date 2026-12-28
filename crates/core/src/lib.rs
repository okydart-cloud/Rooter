//! The part of Rooter that knows nothing of windows or GPUs: the scene, the commands that change
//! it, mesh editing, undo and files.
//!
//! Everything that changes a scene is a [`command::Command`] run by [`editor::Editor`]. The
//! interface and the MCP server both go through it, so an agent can do what a person can.

pub mod anim;
pub mod camera;
pub mod command;
pub mod curve;
pub mod draw;
pub mod edit;
pub mod editor;
pub mod exec;
pub mod file;
pub mod guard;
pub mod help;
pub mod io;
pub mod mesh;
pub mod modifier;
mod motion;
pub mod pick;
pub mod polyhaven;
pub mod query;
pub mod rig;
pub mod scene;
pub mod sculpt;
pub mod shapes;
pub mod shrinkwrap;
pub mod texture;
pub mod topo;
pub mod uv;

pub use bmesh::MeshData;
pub use command::Command;
pub use editor::Editor;
pub use scene::{Object, ObjectKind, Scene};
