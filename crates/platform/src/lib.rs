//! Platform abstraction (PLAN §3). P0 holds the shared types and the Windows
//! desktop-embedding spike; the full `DesktopHost` arrives in P5.

#[cfg(windows)]
pub mod win;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct MonitorId(pub String);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RectI {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl RectI {
    pub fn width(&self) -> i32 {
        self.right - self.left
    }
    pub fn height(&self) -> i32 {
        self.bottom - self.top
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct MonitorInfo {
    pub id: MonitorId,
    /// Virtual-desktop pixel coordinates. The origin can be negative.
    pub rect_px: RectI,
    pub scale: f32,
    pub physical_mm: Option<(f32, f32)>,
    pub refresh_hz: f32,
    pub is_primary: bool,
}
