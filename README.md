# Rooter

A light 3D modeller written in Rust, built to compete with Blender.

One small program of about 30 MB for Windows. Nothing to install.

![Racing drone](docs/images/drone.jpg)

## Made with Rooter

| | |
|---|---|
| ![Glass of tea](docs/images/tea.jpg) | ![Coffee set](docs/images/coffee.jpg) |
| ![Car](docs/images/car.jpg) | ![Portrait](docs/images/portrait.jpg) |

These are some of the designs made and rendered in the program.

## Build

Needs Rust 1.95 or newer and a graphics card with Vulkan or DirectX 12.

```
cargo run --release
```

## License

GPL-3.0-or-later. The mesh kernel comes from [RustBlender](vendor/rustblender/VENDORED.md), a Rust port of
Blender's mesh code. Rooter is not made or endorsed by the Blender Foundation.
