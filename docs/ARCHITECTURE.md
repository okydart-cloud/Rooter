# Architecture

## The idea in three lines

1. Every change to a scene is a **`Command`**: a small JSON object such as `{"op": "extrude", "distance": 1}`.
2. The window and the AI agents both only make commands. So what a person can do, an agent can do.
3. The picture an agent gets comes from the same renderer as the window.

```
 mouse, keys, menus ──► Command ──┐
                                  ├──► Editor (scene + undo) ──► mesh kernel
 agent ─ MCP ─ tools ─► Command ──┘            │
                                               ▼
              window  ◄──── same Renderer ────► picture for the agent
```

## Crates

| Crate | What it holds | Knows nothing of |
|---|---|---|
| `crates/core` | scene, commands, mesh editing, modifiers, selection, picking, undo, files | windows, GPUs |
| `crates/render` | wgpu renderer: solid, rendered, wireframe; off-screen pictures | windows, egui |
| `crates/app` | `rooter.exe`: the window (egui) and `rooter mcp` (the MCP server) | |
| `vendor/rustblender` | copied: a Rust port of Blender 5.3.1's mesh kernel, see `VENDORED.md` there | |

### core

- `command.rs`: all commands as two enums, `SceneOp` and `MeshOp`. **Their doc comments are the help
  that agents read** (`help.rs` makes it with schemars), so write them for that reader.
- `exec.rs` runs scene commands, `edit.rs` runs mesh commands through the kernel's BMesh operators.
- `editor.rs`: undo by snapshots. A `Scene` is cheap to clone because objects and meshes are `Arc`s.
  `run` makes a step, `run_all` makes one step of many commands or changes nothing, `preview` shows a
  drag without a step, `adjust_last` changes the settings of the last step in place.
- `modifier.rs`: our small, readable settings, translated to the kernel's port of Blender's modifiers.
- `query.rs`: choosing elements by what they are (`{"facing": "top"}`), because numbers change with
  every edit.
- `file.rs`: `.rooter` files: the magic `ROOTER01`, then zstd of a JSON header and the mesh arrays.
- `io.rs`: imports OBJ, STL, GLB/glTF and .blend; exports GLB, OBJ, STL.

Conventions: Z is up, the front of a model faces -Y. Rotation is in degrees, X then Y then Z. Objects
are referred to by unique names. Colours are linear inside; `"#rrggbb"` is accepted anywhere.
Selection lives in the mesh attributes `.select_vert`, `.select_edge`, `.select_poly`, as in Blender.

### render

One forward pass with reversed depth and 4x antialiasing, outlines from an id texture, one shadow
caster (the strongest light). Meshes are uploaded when their `Arc` changes. `Frame` says all there is
about a picture; when neither it nor `Editor::version` changed, nothing is drawn. That is what keeps
an idle window at zero.

### app

- `app.rs`: state, menus, keys, files, dialogs. `viewport.rs`: looking around, selecting, dragging,
  what is drawn over the scene. `panels.rs`: everything around it.
- `actions.rs`: one table of actions. Menus, keys, the search and the F1 sheet all read it.
- `drag.rs`: what a mouse movement means as a command: plain arithmetic, tested without a window.
- `forms.rs`: fields made from the help's parameter list, so a new command or modifier needs no window
  code to be adjustable.
- `host.rs`: the agent's tools (`inspect`, `run`, `look`, `help`, `history`, `file`).
- `bridge.rs`: the window listens on 127.0.0.1 on a random port and asks for a token, both written to
  `%LOCALAPPDATA%\Rooter\session.json`. `mcp.rs` is the MCP server on stdin and stdout; it passes the
  tools on to the window, and opens one if there is none. `--headless` does without a window.

## How to add things

- **A command**: a variant in `command.rs` with a doc comment, an arm in `exec.rs` or `edit.rs`, a test
  in `crates/core/tests/commands.rs`. Agents have it at once. For people add a line to `actions.rs`.
- **A modifier**: a variant of `ModifierKind`, its translation in `modifier.rs`, a test. The panel and
  the help follow by themselves.
- **A key**: `actions.rs`; a test there fails when two actions share one.

## Why it is built this way

- *A new program on a borrowed kernel*, and not a fork: RustBlender is 430,000 lines whose window is only a
  viewer, but its mesh kernel is a faithful port that is tested against output recorded from Blender.
  Writing those operators again would take years and be worse. Its app would break rule number one.
- *egui*: one small library in Rust with no installation. It draws only when asked to.
- *Few tools with rich arguments* for agents instead of a hundred small ones: each tool's description
  costs the agent room in every conversation. The idea is Sculta's.
- *One process owns the scene.* The MCP server is a thin pipe, so the person and the agent can't drift
  apart.
