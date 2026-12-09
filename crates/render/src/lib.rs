//! wgpu renderer. P0: GPU setup, shader loading with hot reload, and the
//! virtual-monitor test pattern. The real scene passes (PLAN §4) come later.

pub mod gpu;
pub mod monitors;
pub mod offscreen;
pub mod shaders;
pub mod sky;

pub use gpu::{desktop_instance, Gpu};
pub use monitors::MonitorsPass;
pub use shaders::ShaderFile;
pub use sky::SkyPass;
