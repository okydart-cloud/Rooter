# Vendored: the mesh kernel of RustBlender

Source: https://github.com/bearcraft-studios/rustblender
Commit: 86f796ebf0c303e115ec1d98a2e8d25d1f7a63e5 (2026-12-23), copied 2026-12-27.
Licence: GPL-3.0-or-later as a whole; ported files keep Blender's GPL-2.0-or-later notices.

A Rust port of Blender 5.3.1's mesh code. Only the crates the mesh kernel needs are here; the
interface, drawing, Python and RNA crates are left out.

Changes from upstream:
- `Cargo.toml`: members and dependencies cut down to the crates kept.
- `crates/blenkernel/Cargo.toml`: dev-dependency `makesrna` removed (93k lines, only for its tests),
  so `blenkernel`'s own tests do not build here. The `bmesh` and `modifiers` tests do.

Do not edit the crates by hand unless fixing a bug; list every such change here.
