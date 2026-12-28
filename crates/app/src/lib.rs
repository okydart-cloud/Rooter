//! The window, and the MCP server through which agents work in it.

pub mod actions;
pub mod app;
pub mod bridge;
pub mod drag;
pub mod forms;
pub mod gizmo;
pub mod host;
pub mod icons;
pub mod mcp;
pub mod numpad;
pub mod panels;
pub mod show;
pub mod theme;
pub mod timeline;
pub mod viewport;

use std::path::PathBuf;

/// How the window gets its graphics card: Vulkan, or else DirectX 12.
#[must_use]
pub fn gpu_setup() -> egui_wgpu::WgpuSetup {
    let mut setup = egui_wgpu::WgpuSetupCreateNew::without_display_handle();
    setup.instance_descriptor.backends = wgpu::Backends::from_env().unwrap_or(wgpu::Backends::PRIMARY);
    setup.device_descriptor = std::sync::Arc::new(rooter_render::device_descriptor);
    egui_wgpu::WgpuSetup::CreateNew(setup)
}

/// Where Rooter keeps its own small files: the running session, settings, the automatic backup.
#[must_use]
pub fn home() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA").map_or_else(std::env::temp_dir, PathBuf::from);
    base.join("Rooter")
}
