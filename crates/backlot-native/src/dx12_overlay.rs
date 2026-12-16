//! Cross-platform DX12 overlay draw-list IR, 3D world-to-screen projection, lock-free
//! [`OverlayFrameQueue`], wait-free keyboard transition ring, and dynamic Win32 DX12/DXGI
//! `IDXGISwapChain::Present` hook (zero static links to `d3d12.lib` or `dxgi.lib`).

use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::OnceLock;

use glam::{Mat4, Vec3, Vec4};

use crate::triple_buffer::{SpmcReadGuard, SpmcSnapshotRing};

/// RGBA8 color used across overlay primitives and software rasterization tests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OverlayColor {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl OverlayColor {
    pub const BLACK: Self = Self::rgba(0, 0, 0, 255);
    pub const WHITE: Self = Self::rgba(255, 255, 255, 255);
    pub const PANEL_BG: Self = Self::rgba(16, 20, 28, 224);
    pub const HEADER_BG: Self = Self::rgba(28, 38, 56, 245);
    pub const ACCENT: Self = Self::rgba(74, 163, 255, 255);
    pub const GREEN: Self = Self::rgba(80, 220, 130, 255);
    pub const AMBER: Self = Self::rgba(245, 185, 66, 255);
    pub const RED: Self = Self::rgba(240, 82, 82, 255);
    pub const CYAN: Self = Self::rgba(66, 214, 245, 255);
    pub const YELLOW: Self = Self::rgba(250, 230, 90, 255);

    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    pub const fn to_abgr_u32(self) -> u32 {
        ((self.a as u32) << 24)
            | ((self.b as u32) << 16)
            | ((self.g as u32) << 8)
            | (self.r as u32)
    }

    pub const fn to_rgba_bytes(self) -> [u8; 4] {
        [self.r, self.g, self.b, self.a]
    }
}

/// Debug inspection geometry in local space. Never submitted to the world renderer.
#[repr(C)]
#[derive(Debug, Clone, PartialEq)]
pub struct InspectVertex {
    pub pos: [f32; 3],
    pub normal: [f32; 3],
    pub uv: [f32; 2],
}

#[derive(Debug, Clone, PartialEq)]
pub struct InspectPart {
    pub vertices: Vec<InspectVertex>,
    pub indices: Vec<u32>,
    pub diffuse: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub dxgi: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct InspectMesh {
    /// Unique nonzero generation. Never reuse for changed data.
    pub id: u64,
    pub parts: Vec<InspectPart>,
}

#[cfg(target_os = "windows")]
#[repr(C)]
#[derive(Clone, Copy)]
struct PartView {
    vertices: *const InspectVertex,
    indices: *const u32,
    diffuse: *const u8,
    vertex_count: u32,
    index_count: u32,
    width: u32,
    height: u32,
    dxgi: u32,
}

#[cfg(target_os = "windows")]
#[repr(C)]
struct InspectView {
    id: u64,
    rect: [f32; 4],
    yaw: f32,
    count: u32,
    parts: [PartView; 2],
}

#[cfg(target_os = "windows")]
const _: () = {
    assert!(core::mem::size_of::<InspectVertex>() == 32);
    assert!(core::mem::size_of::<PartView>() == 48);
    assert!(core::mem::size_of::<InspectView>() == 128);
};

#[cfg(target_os = "windows")]
impl InspectMesh {
    fn view(&self, rect: [f32; 4], yaw: f32) -> Option<InspectView> {
        if self.id == 0 || !(1..=2).contains(&self.parts.len()) || !yaw.is_finite()
            || rect.iter().any(|v| !v.is_finite() || !(0.0..=16384.0).contains(v))
            || rect[2] < 1.0 || rect[3] < 1.0 { return None; }
        let view = |p: &InspectPart| {
            let block = match p.dxgi {
                71 | 72 => 8,
                74 | 75 | 77 | 78 | 98 | 99 => 16,
                _ => return None,
            };
            if !(1..=2048).contains(&p.width) || !(1..=2048).contains(&p.height)
                || !p.width.is_multiple_of(4) || !p.height.is_multiple_of(4)
                || p.diffuse.len() != ((p.width / 4) * (p.height / 4) * block) as usize
                || !(3..=1_000_000).contains(&p.vertices.len())
                || !(3..=3_000_000).contains(&p.indices.len()) || !p.indices.len().is_multiple_of(3) {
                return None;
            }
            Some(PartView { vertices: p.vertices.as_ptr(), indices: p.indices.as_ptr(),
                diffuse: p.diffuse.as_ptr(), vertex_count: p.vertices.len() as u32,
                index_count: p.indices.len() as u32, width: p.width, height: p.height, dxgi: p.dxgi })
        };
        let mut parts = [view(&self.parts[0])?; 2];
        if let Some(second) = self.parts.get(1) { parts[1] = view(second)?; }
        Some(InspectView { id: self.id, rect, yaw, count: self.parts.len() as u32, parts })
    }
}

/// Offline RGBA8 readback of the same viewport pipeline used by Present.
#[cfg(target_os = "windows")]
#[allow(unsafe_code)]
pub fn inspect_readback(mesh: &InspectMesh, yaw: f32, size: u32) -> Option<Vec<u8>> {
    extern "C" {
        fn backlot_inspect_readback(view: *const InspectView, size: u32, out: *mut u8) -> i32;
    }
    if !(4..=2048).contains(&size) { return None; }
    let view = mesh.view([0.0, 0.0, size as f32, size as f32], yaw)?;
    let mut out = vec![0; size as usize * size as usize * 4];
    // SAFETY: view borrows the immutable mesh for the synchronous call, output is size squared RGBA8.
    let ok = unsafe { backlot_inspect_readback(&view, size, out.as_mut_ptr()) };
    (ok != 0).then_some(out)
}

#[cfg(not(target_os = "windows"))]
pub fn inspect_readback(_: &InspectMesh, _: f32, _: u32) -> Option<Vec<u8>> { None }

/// Draw primitive produced on the simulation thread and consumed tear-free in `Present`.
#[derive(Debug, Clone, PartialEq)]
pub enum OverlayCommand {
    Inspect { mesh: std::sync::Arc<InspectMesh>, rect: [f32; 4], yaw: f32 },
    FilledRect {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        color: OverlayColor,
    },
    RectOutline {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        thickness: f32,
        color: OverlayColor,
    },
    Line2D {
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
        thickness: f32,
        color: OverlayColor,
    },
    Text {
        x: f32,
        y: f32,
        scale: f32,
        color: OverlayColor,
        text: String,
    },
}

/// Complete per-frame 2D draw list for the overlay renderer.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct OverlayDrawList {
    pub tick: u64,
    pub viewport_w: u32,
    pub viewport_h: u32,
    pub commands: Vec<OverlayCommand>,
}

impl OverlayDrawList {
    pub fn clear_for_tick(&mut self, tick: u64, viewport_w: u32, viewport_h: u32) {
        self.tick = tick;
        self.viewport_w = viewport_w;
        self.viewport_h = viewport_h;
        self.commands.clear();
    }

    pub fn push_filled_rect(&mut self, x: f32, y: f32, w: f32, h: f32, color: OverlayColor) {
        self.commands
            .push(OverlayCommand::FilledRect { x, y, w, h, color });
    }

    pub fn push_rect_outline(
        &mut self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        thickness: f32,
        color: OverlayColor,
    ) {
        self.commands.push(OverlayCommand::RectOutline {
            x,
            y,
            w,
            h,
            thickness,
            color,
        });
    }

    pub fn push_line_2d(
        &mut self,
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
        thickness: f32,
        color: OverlayColor,
    ) {
        self.commands.push(OverlayCommand::Line2D {
            x0,
            y0,
            x1,
            y1,
            thickness,
            color,
        });
    }

    pub fn push_text(
        &mut self,
        x: f32,
        y: f32,
        scale: f32,
        color: OverlayColor,
        text: impl Into<String>,
    ) {
        self.commands.push(OverlayCommand::Text {
            x,
            y,
            scale,
            color,
            text: text.into(),
        });
    }

    pub fn len(&self) -> usize {
        self.commands.len()
    }

    pub fn is_empty(&self) -> bool {
        self.commands.is_empty()
    }
}

/// Camera view-projection configuration used for projecting 3D gizmos into screen space.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CameraProjection {
    pub view_proj: Mat4,
    pub viewport_w: f32,
    pub viewport_h: f32,
}

impl CameraProjection {
    /// Build a perspective camera projection from RAGE Z-up world position, forward vector, and FOV.
    pub fn from_pose(
        eye: [f32; 3],
        forward: [f32; 3],
        up_hint: [f32; 3],
        fov_y_deg: f32,
        viewport_w: u32,
        viewport_h: u32,
    ) -> Self {
        let w = viewport_w.max(1) as f32;
        let h = viewport_h.max(1) as f32;
        let eye_v = Vec3::from_array(eye);
        let fwd_raw = Vec3::from_array(forward);
        let fwd_v = if fwd_raw.length_squared() > 1e-6 {
            fwd_raw.normalize()
        } else {
            Vec3::Y
        };
        let up_raw = Vec3::from_array(up_hint);
        let mut up_v = if up_raw.length_squared() > 1e-6 {
            up_raw.normalize()
        } else {
            Vec3::Z
        };
        if fwd_v.dot(up_v).abs() > 0.999 {
            up_v = Vec3::X;
        }
        let view = Mat4::look_to_rh(eye_v, fwd_v, up_v);
        let fov_rad = fov_y_deg.clamp(10.0, 150.0).to_radians();
        let proj = Mat4::perspective_rh(fov_rad, w / h, 0.05, 2000.0);
        Self {
            view_proj: proj * view,
            viewport_w: w,
            viewport_h: h,
        }
    }

    /// Build a camera projection from yaw/pitch/roll RAGE degrees (Z-up: yaw=0 -> +Y north).
    pub fn from_rage_euler_deg(
        eye: [f32; 3],
        rot_deg: [f32; 3],
        fov_y_deg: f32,
        viewport_w: u32,
        viewport_h: u32,
    ) -> Self {
        let pitch = rot_deg[0].to_radians();
        let yaw = rot_deg[2].to_radians();
        let cp = pitch.cos();
        let forward = [-yaw.sin() * cp, yaw.cos() * cp, pitch.sin()];
        Self::from_pose(eye, forward, [0.0, 0.0, 1.0], fov_y_deg, viewport_w, viewport_h)
    }

    pub fn from_view_proj(view_proj: Mat4, viewport_w: u32, viewport_h: u32) -> Self {
        Self {
            view_proj,
            viewport_w: viewport_w.max(1) as f32,
            viewport_h: viewport_h.max(1) as f32,
        }
    }
}

/// Project a 3D world point to 2D pixel coordinates `(x, y)` if in front of the camera.
pub fn project_world_to_screen(proj: &CameraProjection, world_pos: [f32; 3]) -> Option<[f32; 2]> {
    if !world_pos.iter().all(|v| v.is_finite()) {
        return None;
    }
    let clip = proj.view_proj * Vec4::new(world_pos[0], world_pos[1], world_pos[2], 1.0);
    if !clip.is_finite() || clip.w <= 1e-4 {
        return None;
    }
    let ndc = clip.truncate() / clip.w;
    if ndc.z < 0.0 || ndc.z > 1.0 {
        return None;
    }
    let sx = (ndc.x + 1.0) * 0.5 * proj.viewport_w;
    let sy = (1.0 - ndc.y) * 0.5 * proj.viewport_h;
    Some([sx, sy])
}

/// Unproject a 2D viewport pixel `(sx, sy)` onto the horizontal world plane `z = plane_z`.
///
/// Returns `None` if the projection matrix is singular, the camera ray is nearly parallel to the
/// plane, or the intersection lies behind the camera near plane.
pub fn unproject_screen_to_plane_z(
    proj: &CameraProjection,
    sx: f32,
    sy: f32,
    plane_z: f32,
) -> Option<[f32; 3]> {
    if !sx.is_finite()
        || !sy.is_finite()
        || !plane_z.is_finite()
        || proj.viewport_w <= 0.0
        || proj.viewport_h <= 0.0
    {
        return None;
    }
    let det = proj.view_proj.determinant();
    if !det.is_finite() || det.abs() <= 1e-10 {
        return None;
    }
    let inv = proj.view_proj.inverse();
    let ndc_x = (sx / proj.viewport_w) * 2.0 - 1.0;
    let ndc_y = 1.0 - (sy / proj.viewport_h) * 2.0;

    let near_h = inv * Vec4::new(ndc_x, ndc_y, 0.0, 1.0);
    let mid_h = inv * Vec4::new(ndc_x, ndc_y, 0.95, 1.0);
    if !near_h.is_finite()
        || !mid_h.is_finite()
        || near_h.w.abs() <= 1e-6
        || mid_h.w.abs() <= 1e-6
    {
        return None;
    }
    let origin = near_h.truncate() / near_h.w;
    let mid_pt = mid_h.truncate() / mid_h.w;
    let dir = mid_pt - origin;
    if !dir.is_finite() || dir.z.abs() <= 1e-4 {
        return None;
    }
    let t = (plane_z - origin.z) / dir.z;
    if !t.is_finite() || t <= 0.0 {
        return None;
    }
    let hit = origin + dir * t;
    if hit.is_finite() {
        Some([hit.x, hit.y, plane_z])
    } else {
        None
    }
}

/// Project two 3D world points and push a `Line2D` command when both endpoints project forward.
pub fn push_world_line_3d(
    draw: &mut OverlayDrawList,
    proj: &CameraProjection,
    a: [f32; 3],
    b: [f32; 3],
    thickness: f32,
    color: OverlayColor,
) -> bool {
    let Some(pa) = project_world_to_screen(proj, a) else {
        return false;
    };
    let Some(pb) = project_world_to_screen(proj, b) else {
        return false;
    };
    draw.push_line_2d(pa[0], pa[1], pb[0], pb[1], thickness, color);
    true
}

/// Project the 12 wireframe edges of a 3D axis-aligned box into `draw`.
/// Returns the number of visible edges pushed (`0..=12`).
pub fn push_world_box_3d(
    draw: &mut OverlayDrawList,
    proj: &CameraProjection,
    center: [f32; 3],
    half_extents: [f32; 3],
    thickness: f32,
    color: OverlayColor,
) -> usize {
    let [cx, cy, cz] = center;
    let [hx, hy, hz] = [
        half_extents[0].abs(),
        half_extents[1].abs(),
        half_extents[2].abs(),
    ];
    let corners = [
        [cx - hx, cy - hy, cz - hz],
        [cx + hx, cy - hy, cz - hz],
        [cx + hx, cy + hy, cz - hz],
        [cx - hx, cy + hy, cz - hz],
        [cx - hx, cy - hy, cz + hz],
        [cx + hx, cy - hy, cz + hz],
        [cx + hx, cy + hy, cz + hz],
        [cx - hx, cy + hy, cz + hz],
    ];
    const EDGES: [(usize, usize); 12] = [
        (0, 1),
        (1, 2),
        (2, 3),
        (3, 0),
        (4, 5),
        (5, 6),
        (6, 7),
        (7, 4),
        (0, 4),
        (1, 5),
        (2, 6),
        (3, 7),
    ];
    let mut count = 0usize;
    for (i, j) in EDGES {
        if push_world_line_3d(draw, proj, corners[i], corners[j], thickness, color) {
            count += 1;
        }
    }
    count
}

/// Draw an RGB XYZ world-space axis gizmo at `origin`.
pub fn push_world_axes_3d(
    draw: &mut OverlayDrawList,
    proj: &CameraProjection,
    origin: [f32; 3],
    arm_len_m: f32,
    thickness: f32,
) -> usize {
    let len = arm_len_m.max(0.01);
    let mut drawn = 0;
    if push_world_line_3d(
        draw,
        proj,
        origin,
        [origin[0] + len, origin[1], origin[2]],
        thickness,
        OverlayColor::RED,
    ) {
        drawn += 1;
    }
    if push_world_line_3d(
        draw,
        proj,
        origin,
        [origin[0], origin[1] + len, origin[2]],
        thickness,
        OverlayColor::GREEN,
    ) {
        drawn += 1;
    }
    if push_world_line_3d(
        draw,
        proj,
        origin,
        [origin[0], origin[1], origin[2] + len],
        thickness,
        OverlayColor::ACCENT,
    ) {
        drawn += 1;
    }
    drawn
}

/// Virtual-key codes matching Windows `VK_GAMEPAD_*` constants for unified XInput navigation.
pub const VK_GAMEPAD_A: u32 = 0x00C3;
pub const VK_GAMEPAD_B: u32 = 0x00C4;
pub const VK_GAMEPAD_X: u32 = 0x00C5;
pub const VK_GAMEPAD_Y: u32 = 0x00C6;
pub const VK_GAMEPAD_RIGHT_SHOULDER: u32 = 0x00C7;
pub const VK_GAMEPAD_LEFT_SHOULDER: u32 = 0x00C8;
pub const VK_GAMEPAD_DPAD_UP: u32 = 0x00CB;
pub const VK_GAMEPAD_DPAD_DOWN: u32 = 0x00CC;
pub const VK_GAMEPAD_DPAD_LEFT: u32 = 0x00CD;
pub const VK_GAMEPAD_DPAD_RIGHT: u32 = 0x00CE;

/// Virtual-key transition or focus-loss signal captured by `WndProc` on the swap-chain thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OverlayKeyEvent {
    pub vk: u32,
    pub is_down: bool,
    pub was_down: bool,
    pub modifiers: u8,
    pub focus_lost: bool,
}

impl OverlayKeyEvent {
    pub const fn key(vk: u32, is_down: bool, was_down: bool) -> Self {
        Self {
            vk,
            is_down,
            was_down,
            modifiers: 0,
            focus_lost: false,
        }
    }

    pub const fn with_modifiers(vk: u32, is_down: bool, was_down: bool, modifiers: u8) -> Self {
        Self {
            vk,
            is_down,
            was_down,
            modifiers: modifiers & 0x07,
            focus_lost: false,
        }
    }

    pub const fn focus_lost() -> Self {
        Self {
            vk: 0,
            is_down: false,
            was_down: false,
            modifiers: 0,
            focus_lost: true,
        }
    }

    const fn pack(self) -> u64 {
        ((self.vk as u64) & 0xFFFF_FFFF)
            | ((self.is_down as u64) << 32)
            | ((self.was_down as u64) << 33)
            | (((self.modifiers as u64) & 0x07) << 34)
            | ((self.focus_lost as u64) << 37)
            | (1u64 << 63)
    }

    const fn unpack(raw: u64) -> Option<Self> {
        if (raw & (1u64 << 63)) == 0 {
            return None;
        }
        Some(Self {
            vk: (raw & 0xFFFF_FFFF) as u32,
            is_down: ((raw >> 32) & 1) != 0,
            was_down: ((raw >> 33) & 1) != 0,
            modifiers: ((raw >> 34) & 0x07) as u8,
            focus_lost: ((raw >> 37) & 1) != 0,
        })
    }
}

const KEY_RING_CAP: usize = 128;

/// Lock-free MPSC keyboard transition ring buffer (safe for concurrent `WndProc`, XInput, and IPC callers).
#[derive(Debug)]
pub struct OverlayKeyRing {
    head: AtomicUsize,
    tail: AtomicUsize,
    slots: [AtomicU64; KEY_RING_CAP],
}

impl Default for OverlayKeyRing {
    fn default() -> Self {
        Self::new()
    }
}

impl OverlayKeyRing {
    pub const fn new() -> Self {
        #[allow(clippy::declare_interior_mutable_const)]
        const ZERO_SLOT: AtomicU64 = AtomicU64::new(0);
        Self {
            head: AtomicUsize::new(0),
            tail: AtomicUsize::new(0),
            slots: [ZERO_SLOT; KEY_RING_CAP],
        }
    }

    pub fn push(&self, ev: OverlayKeyEvent) -> bool {
        let packed = ev.pack();
        let mut head = self.head.load(Ordering::Relaxed);
        loop {
            let tail = self.tail.load(Ordering::Acquire);
            if head.wrapping_sub(tail) >= KEY_RING_CAP {
                return false;
            }
            match self.head.compare_exchange_weak(
                head,
                head.wrapping_add(1),
                Ordering::AcqRel,
                Ordering::Relaxed,
            ) {
                Ok(_) => {
                    let idx = head % KEY_RING_CAP;
                    self.slots[idx].store(packed, Ordering::Release);
                    return true;
                }
                Err(actual) => {
                    head = actual;
                    core::hint::spin_loop();
                }
            }
        }
    }

    pub fn pop(&self) -> Option<OverlayKeyEvent> {
        let tail = self.tail.load(Ordering::Relaxed);
        let head = self.head.load(Ordering::Acquire);
        if tail == head {
            return None;
        }
        let idx = tail % KEY_RING_CAP;
        // Wait briefly if an MPSC producer just reserved `idx` via CAS and is storing `packed`.
        // If preempted, leave `tail` untouched and return `None` so no event is ever skipped.
        let mut raw = self.slots[idx].load(Ordering::Acquire);
        let mut spins = 0u32;
        while raw == 0 {
            if spins >= 64 {
                return None;
            }
            core::hint::spin_loop();
            spins += 1;
            raw = self.slots[idx].load(Ordering::Acquire);
        }
        self.slots[idx].store(0, Ordering::Relaxed);
        self.tail.store(tail.wrapping_add(1), Ordering::Release);
        OverlayKeyEvent::unpack(raw)
    }
}

/// Mouse pointer transition kind captured wait-free on `WndProc`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum OverlayPointerKind {
    Move = 1,
    LeftDown = 2,
    LeftUp = 3,
    Wheel = 4,
    RightDown = 5,
    RightUp = 6,
}

impl OverlayPointerKind {
    const fn from_u8(v: u8) -> Option<Self> {
        match v {
            1 => Some(Self::Move),
            2 => Some(Self::LeftDown),
            3 => Some(Self::LeftUp),
            4 => Some(Self::Wheel),
            5 => Some(Self::RightDown),
            6 => Some(Self::RightUp),
            _ => None,
        }
    }
}

/// Pointer motion, click, or mouse wheel event captured on the DX12 window thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OverlayPointerEvent {
    pub kind: OverlayPointerKind,
    pub x: i16,
    pub y: i16,
    pub wheel_delta: i16,
}

impl OverlayPointerEvent {
    pub const fn new(kind: OverlayPointerKind, x: i16, y: i16, wheel_delta: i16) -> Self {
        Self {
            kind,
            x,
            y,
            wheel_delta,
        }
    }

    const fn pack(self) -> u64 {
        ((self.x as u16) as u64)
            | (((self.y as u16) as u64) << 16)
            | (((self.wheel_delta as u16) as u64) << 32)
            | (((self.kind as u8) as u64) << 48)
            | (1u64 << 63)
    }

    const fn unpack(raw: u64) -> Option<Self> {
        if (raw & (1u64 << 63)) == 0 {
            return None;
        }
        let Some(kind) = OverlayPointerKind::from_u8(((raw >> 48) & 0x0F) as u8) else {
            return None;
        };
        Some(Self {
            kind,
            x: (raw & 0xFFFF) as u16 as i16,
            y: ((raw >> 16) & 0xFFFF) as u16 as i16,
            wheel_delta: ((raw >> 32) & 0xFFFF) as u16 as i16,
        })
    }
}

const POINTER_RING_CAP: usize = 128;

/// Lock-free MPSC mouse pointer & wheel ring buffer (safe to call from `WndProc` or IPC).
#[derive(Debug)]
pub struct OverlayPointerRing {
    head: AtomicUsize,
    tail: AtomicUsize,
    slots: [AtomicU64; POINTER_RING_CAP],
}

impl Default for OverlayPointerRing {
    fn default() -> Self {
        Self::new()
    }
}

impl OverlayPointerRing {
    pub const fn new() -> Self {
        #[allow(clippy::declare_interior_mutable_const)]
        const ZERO_SLOT: AtomicU64 = AtomicU64::new(0);
        Self {
            head: AtomicUsize::new(0),
            tail: AtomicUsize::new(0),
            slots: [ZERO_SLOT; POINTER_RING_CAP],
        }
    }

    pub fn push(&self, ev: OverlayPointerEvent) -> bool {
        let packed = ev.pack();
        let mut head = self.head.load(Ordering::Relaxed);
        loop {
            let tail = self.tail.load(Ordering::Acquire);
            if head.wrapping_sub(tail) >= POINTER_RING_CAP {
                return false;
            }
            match self.head.compare_exchange_weak(
                head,
                head.wrapping_add(1),
                Ordering::AcqRel,
                Ordering::Relaxed,
            ) {
                Ok(_) => {
                    let idx = head % POINTER_RING_CAP;
                    self.slots[idx].store(packed, Ordering::Release);
                    return true;
                }
                Err(actual) => {
                    head = actual;
                    core::hint::spin_loop();
                }
            }
        }
    }

    pub fn pop(&self) -> Option<OverlayPointerEvent> {
        let tail = self.tail.load(Ordering::Relaxed);
        let head = self.head.load(Ordering::Acquire);
        if tail == head {
            return None;
        }
        let idx = tail % POINTER_RING_CAP;
        let mut raw = self.slots[idx].load(Ordering::Acquire);
        let mut spins = 0u32;
        while raw == 0 {
            if spins >= 64 {
                return None;
            }
            core::hint::spin_loop();
            spins += 1;
            raw = self.slots[idx].load(Ordering::Acquire);
        }
        self.slots[idx].store(0, Ordering::Relaxed);
        self.tail.store(tail.wrapping_add(1), Ordering::Release);
        OverlayPointerEvent::unpack(raw)
    }
}

#[inline]
const fn pack_latest_move(x: i16, y: i16, seq: u32) -> u64 {
    ((x as u16) as u64) | (((y as u16) as u64) << 16) | ((seq as u64) << 32)
}

#[inline]
const fn unpack_latest_move(raw: u64) -> (i16, i16, u32) {
    let x = (raw & 0xFFFF) as u16 as i16;
    let y = ((raw >> 16) & 0xFFFF) as u16 as i16;
    let seq = (raw >> 32) as u32;
    (x, y, seq)
}

/// Scale client-area pointer coordinates `(x, y)` into swapchain viewport space `(viewport_w, viewport_h)`
/// when DPI scaling or windowed stretch causes `client != viewport`.
#[inline]
#[allow(dead_code)]
fn scale_client_to_viewport(
    x: i32,
    y: i32,
    client_w: i32,
    client_h: i32,
    viewport_w: u32,
    viewport_h: u32,
) -> (i16, i16) {
    let (sx, sy) = if client_w > 0
        && client_h > 0
        && viewport_w > 0
        && viewport_h > 0
        && (client_w as u32 != viewport_w || client_h as u32 != viewport_h)
    {
        let vx = ((x as f64) * (viewport_w as f64) / (client_w as f64)).round() as i64;
        let vy = ((y as f64) * (viewport_h as f64) / (client_h as f64)).round() as i64;
        (vx, vy)
    } else {
        (x as i64, y as i64)
    };
    (
        sx.clamp(i64::from(i16::MIN), i64::from(i16::MAX)) as i16,
        sy.clamp(i64::from(i16::MIN), i64::from(i16::MAX)) as i16,
    )
}

/// Wait-free SEH-safe SPMC render-to-sim / sim-to-render overlay mailbox + live telemetry counters.
#[derive(Debug)]
pub struct OverlayFrameQueue {
    draw_lists: SpmcSnapshotRing<OverlayDrawList, 4>,
    keys: OverlayKeyRing,
    pointers: OverlayPointerRing,
    latest_pointer_move: AtomicU64,
    last_drained_move_seq: AtomicU32,
    present_count: AtomicU64,
    resize_count: AtomicU64,
    last_consumed_tick: AtomicU64,
    last_command_count: AtomicU64,
    viewport_w: AtomicU32,
    viewport_h: AtomicU32,
    gpu_draws_completed: AtomicU64,
    last_vertex_count: AtomicU32,
    last_index_count: AtomicU32,
    hook_installed: AtomicBool,
    modal_input_swallow: AtomicBool,
}

impl Default for OverlayFrameQueue {
    fn default() -> Self {
        Self::new()
    }
}

impl OverlayFrameQueue {
    pub fn new() -> Self {
        Self {
            draw_lists: SpmcSnapshotRing::default(),
            keys: OverlayKeyRing::new(),
            pointers: OverlayPointerRing::new(),
            latest_pointer_move: AtomicU64::new(0),
            last_drained_move_seq: AtomicU32::new(0),
            present_count: AtomicU64::new(0),
            resize_count: AtomicU64::new(0),
            last_consumed_tick: AtomicU64::new(0),
            last_command_count: AtomicU64::new(0),
            viewport_w: AtomicU32::new(1920),
            viewport_h: AtomicU32::new(1080),
            gpu_draws_completed: AtomicU64::new(0),
            last_vertex_count: AtomicU32::new(0),
            last_index_count: AtomicU32::new(0),
            hook_installed: AtomicBool::new(false),
            modal_input_swallow: AtomicBool::new(false),
        }
    }

    pub fn set_viewport_size(&self, width: u32, height: u32) {
        self.viewport_w.store(width.max(1), Ordering::Release);
        self.viewport_h.store(height.max(1), Ordering::Release);
    }

    pub fn viewport_size(&self) -> (u32, u32) {
        (
            self.viewport_w.load(Ordering::Acquire).max(1),
            self.viewport_h.load(Ordering::Acquire).max(1),
        )
    }

    pub fn record_gpu_draw(&self, vertex_count: u32, index_count: u32) {
        self.gpu_draws_completed.fetch_add(1, Ordering::Relaxed);
        self.last_vertex_count.store(vertex_count, Ordering::Release);
        self.last_index_count.store(index_count, Ordering::Release);
    }

    pub fn gpu_draws_completed(&self) -> u64 {
        self.gpu_draws_completed.load(Ordering::Acquire)
    }

    pub fn last_gpu_geometry(&self) -> (u32, u32) {
        (
            self.last_vertex_count.load(Ordering::Acquire),
            self.last_index_count.load(Ordering::Acquire),
        )
    }

    /// Copy `src` into a free SPMC ring slot without allocating when capacity suffices.
    pub fn publish_draw_list(&self, src: &OverlayDrawList) -> bool {
        self.draw_lists.publish_with(|dst| {
            dst.clear_for_tick(src.tick, src.viewport_w, src.viewport_h);
            dst.commands.extend_from_slice(&src.commands);
        })
    }

    /// Acquire a wait-free SPMC draw-list guard **strictly outside** any `seh::try_seh` block so
    /// an SEH fault in DX12 rendering can never skip `Drop` or wedge the overlay queue.
    #[inline]
    pub fn acquire_draw_list(&self) -> SpmcReadGuard<'_, OverlayDrawList, 4> {
        self.draw_lists.acquire_slot()
    }

    /// Active reader count across all SPMC draw-list slots (diagnostic/test helper).
    #[inline]
    pub fn active_readers_total(&self) -> u32 {
        self.draw_lists.active_readers_total()
    }

    /// Record telemetry for a `Present` frame consuming `dl`.
    pub fn record_present_consumed(&self, dl: &OverlayDrawList) {
        self.present_count.fetch_add(1, Ordering::Relaxed);
        self.last_consumed_tick.store(dl.tick, Ordering::Release);
        self.last_command_count
            .store(dl.commands.len() as u64, Ordering::Release);
    }

    /// Consume the latest published `OverlayDrawList` on the DX12 render thread without blocking.
    pub fn consume_draw_list<R>(&self, f: impl FnOnce(&OverlayDrawList, bool) -> R) -> Option<R> {
        self.draw_lists.consume_latest(|dl, fresh| {
            self.record_present_consumed(dl);
            f(dl, fresh)
        })
    }

    pub fn record_resize(&self) {
        self.resize_count.fetch_add(1, Ordering::Relaxed);
    }

    pub fn push_key(&self, ev: OverlayKeyEvent) -> bool {
        self.keys.push(ev)
    }

    pub fn drain_keys(&self, max: usize, out: &mut Vec<OverlayKeyEvent>) {
        out.clear();
        for _ in 0..max {
            let Some(ev) = self.keys.pop() else {
                break;
            };
            out.push(ev);
        }
    }

    pub fn push_pointer(&self, ev: OverlayPointerEvent) -> bool {
        if ev.kind == OverlayPointerKind::Move {
            let mut cur = self.latest_pointer_move.load(Ordering::Relaxed);
            loop {
                let (_, _, seq) = unpack_latest_move(cur);
                let next = pack_latest_move(ev.x, ev.y, seq.wrapping_add(1));
                match self.latest_pointer_move.compare_exchange_weak(
                    cur,
                    next,
                    Ordering::AcqRel,
                    Ordering::Relaxed,
                ) {
                    Ok(_) => return true,
                    Err(actual) => {
                        cur = actual;
                        core::hint::spin_loop();
                    }
                }
            }
        }
        self.pointers.push(ev)
    }

    pub fn drain_pointers(&self, max: usize, out: &mut Vec<OverlayPointerEvent>) {
        out.clear();
        if max == 0 {
            return;
        }
        let latest_seq = unpack_latest_move(self.latest_pointer_move.load(Ordering::Acquire)).2;
        let last_seq = self.last_drained_move_seq.load(Ordering::Relaxed);
        let ring_budget = if latest_seq != last_seq { max - 1 } else { max };
        for _ in 0..ring_budget {
            let Some(ev) = self.pointers.pop() else {
                break;
            };
            out.push(ev);
        }
        if out.len() < max {
            let (mx, my, mseq) =
                unpack_latest_move(self.latest_pointer_move.load(Ordering::Acquire));
            if mseq != self.last_drained_move_seq.load(Ordering::Relaxed) {
                self.last_drained_move_seq.store(mseq, Ordering::Release);
                out.push(OverlayPointerEvent::new(OverlayPointerKind::Move, mx, my, 0));
            }
        }
    }

    pub fn present_count(&self) -> u64 {
        self.present_count.load(Ordering::Relaxed)
    }

    pub fn resize_count(&self) -> u64 {
        self.resize_count.load(Ordering::Relaxed)
    }

    pub fn last_consumed_tick(&self) -> u64 {
        self.last_consumed_tick.load(Ordering::Acquire)
    }

    pub fn last_command_count(&self) -> u64 {
        self.last_command_count.load(Ordering::Acquire)
    }

    pub fn is_hook_installed(&self) -> bool {
        self.hook_installed.load(Ordering::Acquire)
    }

    pub fn set_hook_installed(&self, installed: bool) {
        self.hook_installed.store(installed, Ordering::Release);
    }

    pub fn is_modal_input_swallow(&self) -> bool {
        self.modal_input_swallow.load(Ordering::Acquire)
    }

    pub fn set_modal_input_swallow(&self, swallow: bool) {
        self.modal_input_swallow.store(swallow, Ordering::Release);
    }
}

static GLOBAL_OVERLAY_QUEUE: OnceLock<OverlayFrameQueue> = OnceLock::new();

/// Process-wide wait-free DX12 overlay mailbox shared between `RuntimeHost` and DX12 `Present`.
pub fn global_overlay_queue() -> &'static OverlayFrameQueue {
    GLOBAL_OVERLAY_QUEUE.get_or_init(OverlayFrameQueue::new)
}

/// Deterministic software RGBA rasterizer for testing `OverlayDrawList` geometry offscreen.
pub fn rasterize_draw_list_rgba(draw: &OverlayDrawList, width: u32, height: u32) -> Vec<u8> {
    let w = width.max(1) as usize;
    let h = height.max(1) as usize;
    let mut fb = vec![0u8; w * h * 4];

    for cmd in &draw.commands {
        match cmd {
            OverlayCommand::Inspect { .. } => {}
            OverlayCommand::FilledRect {
                x,
                y,
                w: rw,
                h: rh,
                color,
            } => {
                fill_rect_rgba(&mut fb, w, h, *x, *y, *rw, *rh, *color);
            }
            OverlayCommand::RectOutline {
                x,
                y,
                w: rw,
                h: rh,
                thickness,
                color,
            } => {
                let t = thickness.max(1.0);
                fill_rect_rgba(&mut fb, w, h, *x, *y, *rw, t, *color);
                fill_rect_rgba(&mut fb, w, h, *x, *y + *rh - t, *rw, t, *color);
                fill_rect_rgba(&mut fb, w, h, *x, *y, t, *rh, *color);
                fill_rect_rgba(&mut fb, w, h, *x + *rw - t, *y, t, *rh, *color);
            }
            OverlayCommand::Line2D {
                x0,
                y0,
                x1,
                y1,
                thickness,
                color,
            } => {
                draw_line_rgba(&mut fb, w, h, *x0, *y0, *x1, *y1, *thickness, *color);
            }
            OverlayCommand::Text {
                x,
                y,
                scale,
                color,
                text,
            } => {
                draw_bitmap_text_rgba(&mut fb, w, h, *x, *y, *scale, *color, text);
            }
        }
    }
    fb
}

#[allow(clippy::too_many_arguments)]
fn blend_pixel(fb: &mut [u8], w: usize, h: usize, px: i32, py: i32, c: OverlayColor) {
    if px < 0 || py < 0 {
        return;
    }
    let ux = px as usize;
    let uy = py as usize;
    if ux >= w || uy >= h || c.a == 0 {
        return;
    }
    let off = (uy * w + ux) * 4;
    if c.a == 255 {
        fb[off] = c.r;
        fb[off + 1] = c.g;
        fb[off + 2] = c.b;
        fb[off + 3] = 255;
        return;
    }
    let a = c.a as u32;
    let inv = 255 - a;
    fb[off] = ((c.r as u32 * a + fb[off] as u32 * inv) / 255) as u8;
    fb[off + 1] = ((c.g as u32 * a + fb[off + 1] as u32 * inv) / 255) as u8;
    fb[off + 2] = ((c.b as u32 * a + fb[off + 2] as u32 * inv) / 255) as u8;
    fb[off + 3] = fb[off + 3].saturating_add(c.a);
}

#[allow(clippy::too_many_arguments)]
fn fill_rect_rgba(
    fb: &mut [u8],
    w: usize,
    h: usize,
    x: f32,
    y: f32,
    rw: f32,
    rh: f32,
    c: OverlayColor,
) {
    let x0 = x.floor().max(0.0) as i32;
    let y0 = y.floor().max(0.0) as i32;
    let x1 = (x + rw).ceil().min(w as f32) as i32;
    let y1 = (y + rh).ceil().min(h as f32) as i32;
    for py in y0..y1 {
        for px in x0..x1 {
            blend_pixel(fb, w, h, px, py, c);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_bitmap_text_rgba(
    fb: &mut [u8],
    w: usize,
    h: usize,
    x: f32,
    y: f32,
    scale: f32,
    c: OverlayColor,
    text: &str,
) {
    let s = scale.clamp(0.5, 8.0);
    let adv_x = 8.0 * s * 0.85;
    let line_h = 8.0 * s * 1.25;
    let mut cur_x = x;
    let mut cur_y = y;

    for ch in text.chars() {
        if ch == '\n' {
            cur_x = x;
            cur_y += line_h;
            continue;
        }
        if ch == '\r' {
            continue;
        }
        if ch == ' ' {
            cur_x += adv_x;
            continue;
        }
        let rows = crate::overlay_tessellator::glyph_bitmap_8x8(ch);
        for (ry, &bits) in rows.iter().enumerate() {
            for rx in 0..8usize {
                if ((bits >> rx) & 1) != 0 {
                    fill_rect_rgba(
                        fb,
                        w,
                        h,
                        cur_x + (rx as f32) * s,
                        cur_y + (ry as f32) * s,
                        s.max(1.0),
                        s.max(1.0),
                        c,
                    );
                }
            }
        }
        cur_x += adv_x;
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_line_rgba(
    fb: &mut [u8],
    w: usize,
    h: usize,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    thickness: f32,
    c: OverlayColor,
) {
    let dx = x1 - x0;
    let dy = y1 - y0;
    let steps = dx.abs().max(dy.abs()).ceil().max(1.0) as i32;
    let r = (thickness.max(1.0) * 0.5).floor() as i32;
    for i in 0..=steps {
        let t = (i as f32) / (steps as f32);
        let cx = (x0 + dx * t).round() as i32;
        let cy = (y0 + dy * t).round() as i32;
        for oy in -r..=r {
            for ox in -r..=r {
                blend_pixel(fb, w, h, cx + ox, cy + oy, c);
            }
        }
    }
}

#[cfg(target_os = "windows")]
pub mod win32_dx12 {
    //! Dynamic zero-static-link Win32 DX12/DXGI `Present` + `WndProc` hook implementation.

    #![allow(unsafe_code)]

    use core::ffi::c_void;
    use core::sync::atomic::{AtomicBool, AtomicIsize, AtomicU16, AtomicUsize, Ordering};
    use std::sync::OnceLock;

    use crate::detour::{self, DetourPatch};
    use crate::seh::try_seh;

    use super::{
        global_overlay_queue, OverlayKeyEvent, OverlayPointerEvent, OverlayPointerKind,
        VK_GAMEPAD_A, VK_GAMEPAD_B, VK_GAMEPAD_DPAD_DOWN, VK_GAMEPAD_DPAD_LEFT,
        VK_GAMEPAD_DPAD_RIGHT, VK_GAMEPAD_DPAD_UP, VK_GAMEPAD_LEFT_SHOULDER,
        VK_GAMEPAD_RIGHT_SHOULDER, VK_GAMEPAD_X, VK_GAMEPAD_Y,
    };

    #[link(name = "kernel32")]
    extern "system" {
        fn GetModuleHandleA(lp_module_name: *const u8) -> *mut c_void;
        fn LoadLibraryA(lp_lib_file_name: *const u8) -> *mut c_void;
        fn GetProcAddress(h_module: *mut c_void, lp_proc_name: *const u8) -> *mut c_void;
    }

    #[link(name = "user32")]
    extern "system" {
        fn RegisterClassExA(lpwcx: *const WndClassExA) -> u16;
        fn UnregisterClassA(lp_class_name: *const u8, h_instance: *mut c_void) -> i32;
        fn CreateWindowExA(
            dw_ex_style: u32,
            lp_class_name: *const u8,
            lp_window_name: *const u8,
            dw_style: u32,
            x: i32,
            y: i32,
            n_width: i32,
            n_height: i32,
            h_wnd_parent: *mut c_void,
            h_menu: *mut c_void,
            h_instance: *mut c_void,
            lp_param: *mut c_void,
        ) -> *mut c_void;
        fn DestroyWindow(h_wnd: *mut c_void) -> i32;
        fn DefWindowProcA(h_wnd: *mut c_void, msg: u32, w_param: usize, l_param: isize) -> isize;
        fn DefWindowProcW(h_wnd: *mut c_void, msg: u32, w_param: usize, l_param: isize) -> isize;
        fn GetWindowLongPtrW(h_wnd: *mut c_void, n_index: i32) -> isize;
        fn SetWindowLongPtrW(h_wnd: *mut c_void, n_index: i32, dw_new_long: isize) -> isize;
        fn CallWindowProcW(
            lp_prev_wnd_func: isize,
            h_wnd: *mut c_void,
            msg: u32,
            w_param: usize,
            l_param: isize,
        ) -> isize;
        fn GetKeyState(n_virt_key: i32) -> i16;
        fn GetClientRect(h_wnd: *mut c_void, lp_rect: *mut WinRect) -> i32;
        fn ScreenToClient(h_wnd: *mut c_void, lp_point: *mut WinPoint) -> i32;
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct WinRect {
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct WinPoint {
        x: i32,
        y: i32,
    }

    unsafe fn pointer_viewport_coords(
        hwnd: *mut c_void,
        lparam: isize,
        is_screen_coords: bool,
    ) -> (i16, i16) {
        let mut pt = WinPoint {
            x: ((lparam as usize) & 0xFFFF) as u16 as i16 as i32,
            y: (((lparam as usize) >> 16) & 0xFFFF) as u16 as i16 as i32,
        };
        if is_screen_coords && !hwnd.is_null() {
            let _ = ScreenToClient(hwnd, &mut pt);
        }
        let (vw, vh) = global_overlay_queue().viewport_size();
        let mut rect = WinRect::default();
        if !hwnd.is_null() && GetClientRect(hwnd, &mut rect) != 0 {
            let client_w = rect.right.saturating_sub(rect.left);
            let client_h = rect.bottom.saturating_sub(rect.top);
            super::scale_client_to_viewport(pt.x, pt.y, client_w, client_h, vw, vh)
        } else {
            (
                pt.x.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16,
                pt.y.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16,
            )
        }
    }

    const GWLP_WNDPROC: i32 = -4;
    const WM_KILLFOCUS: u32 = 0x0008;
    const WM_KEYDOWN: u32 = 0x0100;
    const WM_KEYUP: u32 = 0x0101;
    const WM_CHAR: u32 = 0x0102;
    const WM_SYSKEYDOWN: u32 = 0x0104;
    const WM_SYSKEYUP: u32 = 0x0105;
    const WM_MOUSEMOVE: u32 = 0x0200;
    const WM_LBUTTONDOWN: u32 = 0x0201;
    const WM_LBUTTONUP: u32 = 0x0202;
    const WM_RBUTTONDOWN: u32 = 0x0204;
    const WM_RBUTTONUP: u32 = 0x0205;
    const WM_MOUSEWHEEL: u32 = 0x020A;

    unsafe fn current_modifier_bits() -> u8 {
        let mut bits = 0u8;
        if (unsafe { GetKeyState(0x10) } as u16 & 0x8000) != 0 {
            bits |= 1 << 0;
        }
        if (unsafe { GetKeyState(0x11) } as u16 & 0x8000) != 0 {
            bits |= 1 << 1;
        }
        if (unsafe { GetKeyState(0x12) } as u16 & 0x8000) != 0 {
            bits |= 1 << 2;
        }
        bits
    }

    const D3D_FEATURE_LEVEL_11_0: u32 = 0xB000;
    const DXGI_FORMAT_R8G8B8A8_UNORM: u32 = 28;
    const DXGI_USAGE_RENDER_TARGET_OUTPUT: u32 = 0x0000_0020;
    const DXGI_SWAP_EFFECT_FLIP_DISCARD: u32 = 4;

    #[repr(C)]
    #[allow(dead_code)]
    #[derive(Clone, Copy)]
    struct Guid {
        data1: u32,
        data2: u16,
        data3: u16,
        data4: [u8; 8],
    }

    const IID_ID3D12_DEVICE: Guid = Guid {
        data1: 0x1898_19f1,
        data2: 0x1db6,
        data3: 0x4b57,
        data4: [0xbe, 0x54, 0x18, 0x21, 0x33, 0x9b, 0x85, 0xf7],
    };
    const IID_ID3D12_COMMAND_QUEUE: Guid = Guid {
        data1: 0x0ec8_70a6,
        data2: 0x5d7e,
        data3: 0x4c22,
        data4: [0x8c, 0xfc, 0x5b, 0xaa, 0xe0, 0x76, 0x16, 0xed],
    };
    const IID_IDXGIFACTORY1: Guid = Guid {
        data1: 0x770a_ae78,
        data2: 0xf26f,
        data3: 0x4dba,
        data4: [0xa8, 0x29, 0x25, 0x3c, 0x83, 0xd1, 0xb3, 0x87],
    };

    #[repr(C)]
    #[allow(dead_code)]
    struct WndClassExA {
        cb_size: u32,
        style: u32,
        lpfn_wnd_proc: unsafe extern "system" fn(*mut c_void, u32, usize, isize) -> isize,
        cb_cls_extra: i32,
        cb_wnd_extra: i32,
        h_instance: *mut c_void,
        h_icon: *mut c_void,
        h_cursor: *mut c_void,
        hbr_background: *mut c_void,
        lpsz_menu_name: *const u8,
        lpsz_class_name: *const u8,
        h_icon_sm: *mut c_void,
    }

    #[repr(C)]
    #[allow(dead_code)]
    struct D3d12CommandQueueDesc {
        ty: i32,
        priority: i32,
        flags: u32,
        node_mask: u32,
    }

    #[repr(C)]
    #[allow(dead_code)]
    struct DxgiRational {
        numerator: u32,
        denominator: u32,
    }

    #[repr(C)]
    #[allow(dead_code)]
    struct DxgiModeDesc {
        width: u32,
        height: u32,
        refresh_rate: DxgiRational,
        format: u32,
        scanline_ordering: u32,
        scaling: u32,
    }

    #[repr(C)]
    #[allow(dead_code)]
    struct DxgiSampleDesc {
        count: u32,
        quality: u32,
    }

    #[repr(C)]
    #[allow(dead_code)]
    struct DxgiSwapChainDesc {
        buffer_desc: DxgiModeDesc,
        sample_desc: DxgiSampleDesc,
        buffer_usage: u32,
        buffer_count: u32,
        output_window: *mut c_void,
        windowed: i32,
        swap_effect: u32,
        flags: u32,
    }

    type FnD3d12CreateDevice =
        unsafe extern "system" fn(*mut c_void, u32, *const Guid, *mut *mut c_void) -> i32;
    type FnCreateDxgiFactory1 = unsafe extern "system" fn(*const Guid, *mut *mut c_void) -> i32;
    type FnComRelease = unsafe extern "system" fn(*mut c_void) -> u32;
    type FnCreateCommandQueue = unsafe extern "system" fn(
        *mut c_void,
        *const D3d12CommandQueueDesc,
        *const Guid,
        *mut *mut c_void,
    ) -> i32;
    type FnCreateSwapChain = unsafe extern "system" fn(
        *mut c_void,
        *mut c_void,
        *const DxgiSwapChainDesc,
        *mut *mut c_void,
    ) -> i32;
    type FnSwapChainPresent = unsafe extern "system" fn(*mut c_void, u32, u32) -> i32;
    type FnSwapChainGetDesc =
        unsafe extern "system" fn(*mut c_void, *mut DxgiSwapChainDesc) -> i32;
    type FnSwapChainResizeBuffers =
        unsafe extern "system" fn(*mut c_void, u32, u32, u32, u32, u32) -> i32;

    static ORIG_PRESENT_ADDR: AtomicUsize = AtomicUsize::new(0);
    static ORIG_RESIZE_ADDR: AtomicUsize = AtomicUsize::new(0);
    static ORIG_EXECUTE_LISTS_ADDR: AtomicUsize = AtomicUsize::new(0);
    /// Calls currently inside `hooked_present` / `hooked_resize_buffers` /
    /// `hooked_execute_command_lists`. Uninstall waits on it before releasing overlay resources.
    static IN_FLIGHT_HOOK_CALLS: detour::InFlightCalls = detour::InFlightCalls::new();
    static CAPTURED_DIRECT_QUEUE: AtomicUsize = AtomicUsize::new(0);
    static DIRECT_QUEUE_RING: [AtomicUsize; 8] = [
        AtomicUsize::new(0),
        AtomicUsize::new(0),
        AtomicUsize::new(0),
        AtomicUsize::new(0),
        AtomicUsize::new(0),
        AtomicUsize::new(0),
        AtomicUsize::new(0),
        AtomicUsize::new(0),
    ];
    static DIRECT_QUEUE_CURSOR: AtomicUsize = AtomicUsize::new(0);
    static SUBCLASSED_HWND: AtomicUsize = AtomicUsize::new(0);
    static ORIG_WNDPROC: AtomicIsize = AtomicIsize::new(0);
    static HOOK_ACTIVE: AtomicBool = AtomicBool::new(false);
    static COMPUTE_PSO_UNAVAILABLE: AtomicBool = AtomicBool::new(false);
    static INSTALLED_PATCHES: OnceLock<std::sync::Mutex<Vec<DetourPatch>>> = OnceLock::new();
    static FONT_ATLAS_CACHE: OnceLock<(u32, u32, Vec<u8>)> = OnceLock::new();
    static CUSTOM_MESH_SCRATCH: OnceLock<std::sync::Mutex<CustomMeshScratch>> = OnceLock::new();

    #[derive(Default)]
    struct CustomMeshScratch {
        filtered_actors: Vec<crate::tier2_deform::CustomMeshActorDraw>,
        packed_fields: Vec<crate::tier2_deform::NativeDeformFieldPod>,
        actor_prim_ranges: Vec<u32>,
        cpu_deformed_verts: Vec<crate::tier2_deform::NativeDeformVertexPod>,
    }

    type FnExecuteCommandLists =
        unsafe extern "system" fn(*mut c_void, u32, *const *mut c_void);

    /// How long uninstall waits for calls already inside a hook entry.
    const UNINSTALL_DRAIN_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(250);

    extern "C" {
        fn backlot_dx12_is_direct_queue(command_queue: *mut c_void) -> i32;
        fn backlot_dx12_queue_matches_swapchain(
            swap_chain: *mut c_void,
            command_queue: *mut c_void,
        ) -> i32;
        fn backlot_dx12_on_resize_buffers();
        fn backlot_dx12_shutdown();
        fn backlot_dx12_render_custom_meshes(
            swap_chain: *mut c_void,
            command_queue: *mut c_void,
            orig_exec_fn: *mut c_void,
            view_proj_16: *const f32,
            cam_pos_3: *const f32,
            vertices: *const c_void,
            vertex_count: u32,
            indices: *const u32,
            index_count: u32,
            actors: *const crate::tier2_deform::CustomMeshActorDraw,
            actor_count: u32,
            deform_fields: *const c_void,
            deform_field_count: u32,
            actor_prim_ranges: *const u32,
            tier2_dxil_bytes: *const u8,
            tier2_dxil_len: u32,
            viewport_w: u32,
            viewport_h: u32,
            out_gpu_compute_active: *mut u32,
        ) -> i32;
        fn backlot_dx12_selftest_pipelines(
            tier2_dxil_bytes: *const u8,
            tier2_dxil_len: u32,
            out_compute_ok: *mut u32,
            out_graphics_ok: *mut u32,
        ) -> i32;
        fn backlot_dx12_render_overlay(
            swap_chain: *mut c_void,
            command_queue: *mut c_void,
            orig_exec_fn: *mut c_void,
            vertices: *const c_void,
            vertex_count: u32,
            indices: *const u32,
            index_count: u32,
            font_atlas_rgba: *const u8,
            atlas_w: u32,
            atlas_h: u32,
            viewport_w: u32,
            viewport_h: u32,
            inspect: *const super::InspectView,
        ) -> i32;
    }

    /// Verify dynamically on a real D3D12 device that both the Tier 2 compute PSO
    /// (`TIER2_DEFORM_DXIL_BYTES`) and 3D custom-body lit graphics PSO (`D32_FLOAT`) compile and create cleanly.
    pub fn selftest_dx12_custom_mesh_pipelines() -> Option<(bool, bool)> {
        let mut compute_ok = 0u32;
        let mut graphics_ok = 0u32;
        let dxil = crate::tier2_deform::TIER2_DEFORM_DXIL_BYTES;
        let ok = unsafe {
            backlot_dx12_selftest_pipelines(
                dxil.as_ptr(),
                dxil.len() as u32,
                &mut compute_ok,
                &mut graphics_ok,
            )
        };
        if ok != 0 {
            Some((compute_ok != 0, graphics_ok != 0))
        } else {
            None
        }
    }

    fn cached_font_atlas() -> &'static (u32, u32, Vec<u8>) {
        FONT_ATLAS_CACHE.get_or_init(crate::overlay_tessellator::build_hd_font_atlas_rgba8)
    }

    /// Probe status returned by dynamic `d3d12.dll` / `dxgi.dll` discovery.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct Dx12DllAvailability {
        pub d3d12_loaded_or_found: bool,
        pub dxgi_loaded_or_found: bool,
        pub has_d3d12_create_device: bool,
        pub has_create_dxgi_factory1: bool,
    }

    /// Status of installing the live DX12 `Present` hook.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Dx12HookStatus {
        Installed {
            present_addr: usize,
            resize_addr: usize,
        },
        AlreadyInstalled,
        Dx12Unavailable,
        DeviceOrSwapChainFailed,
        PrologueUnsupported,
    }

    /// Check dynamically whether `d3d12.dll` and `dxgi.dll` expose their factory entry points.
    pub fn probe_dll_availability() -> Dx12DllAvailability {
        unsafe {
            let mut d3d12 = GetModuleHandleA(c"d3d12.dll".as_ptr().cast::<u8>());
            if d3d12.is_null() {
                d3d12 = LoadLibraryA(c"d3d12.dll".as_ptr().cast::<u8>());
            }
            let mut dxgi = GetModuleHandleA(c"dxgi.dll".as_ptr().cast::<u8>());
            if dxgi.is_null() {
                dxgi = LoadLibraryA(c"dxgi.dll".as_ptr().cast::<u8>());
            }
            let has_dev = !d3d12.is_null()
                && !GetProcAddress(d3d12, c"D3D12CreateDevice".as_ptr().cast::<u8>()).is_null();
            let has_fac = !dxgi.is_null()
                && !GetProcAddress(dxgi, c"CreateDXGIFactory1".as_ptr().cast::<u8>()).is_null();
            Dx12DllAvailability {
                d3d12_loaded_or_found: !d3d12.is_null(),
                dxgi_loaded_or_found: !dxgi.is_null(),
                has_d3d12_create_device: has_dev,
                has_create_dxgi_factory1: has_fac,
            }
        }
    }

    unsafe fn vtable_slot<T: Copy>(obj: *mut c_void, slot: usize) -> T {
        let vtbl = *(obj as *const *const usize);
        let addr = *vtbl.add(slot);
        core::mem::transmute_copy::<usize, T>(&addr)
    }

    unsafe fn com_release(obj: *mut c_void) {
        if !obj.is_null() {
            let release: FnComRelease = vtable_slot(obj, 2);
            let _ = release(obj);
        }
    }

    unsafe extern "system" fn dummy_wnd_proc(
        hwnd: *mut c_void,
        msg: u32,
        wparam: usize,
        lparam: isize,
    ) -> isize {
        DefWindowProcA(hwnd, msg, wparam, lparam)
    }

    /// Records one window message into the overlay input queue. Returns `true` when the
    /// message must be swallowed because a Backlot modal owns input.
    unsafe fn capture_wnd_message(hwnd: *mut c_void, msg: u32, wparam: usize, lparam: isize) -> bool {
        let q = global_overlay_queue();
        match msg {
            WM_KILLFOCUS => {
                q.push_key(OverlayKeyEvent::focus_lost());
            }
            WM_KEYDOWN | WM_SYSKEYDOWN => {
                let was_down = ((lparam >> 30) & 1) != 0;
                let modifiers = unsafe { current_modifier_bits() };
                q.push_key(OverlayKeyEvent::with_modifiers(
                    wparam as u32,
                    true,
                    was_down,
                    modifiers,
                ));
                if q.is_modal_input_swallow() {
                    return true;
                }
            }
            WM_KEYUP | WM_SYSKEYUP => {
                let modifiers = unsafe { current_modifier_bits() };
                q.push_key(OverlayKeyEvent::with_modifiers(
                    wparam as u32,
                    false,
                    true,
                    modifiers,
                ));
                if q.is_modal_input_swallow() {
                    return true;
                }
            }
            WM_CHAR if q.is_modal_input_swallow() => {
                return true;
            }
            WM_MOUSEMOVE => {
                let (x, y) = pointer_viewport_coords(hwnd, lparam, false);
                q.push_pointer(OverlayPointerEvent::new(OverlayPointerKind::Move, x, y, 0));
            }
            WM_LBUTTONDOWN => {
                let (x, y) = pointer_viewport_coords(hwnd, lparam, false);
                q.push_pointer(OverlayPointerEvent::new(
                    OverlayPointerKind::LeftDown,
                    x,
                    y,
                    0,
                ));
                if q.is_modal_input_swallow() {
                    return true;
                }
            }
            WM_LBUTTONUP => {
                let (x, y) = pointer_viewport_coords(hwnd, lparam, false);
                q.push_pointer(OverlayPointerEvent::new(OverlayPointerKind::LeftUp, x, y, 0));
                if q.is_modal_input_swallow() {
                    return true;
                }
            }
            WM_RBUTTONDOWN => {
                let (x, y) = pointer_viewport_coords(hwnd, lparam, false);
                q.push_pointer(OverlayPointerEvent::new(
                    OverlayPointerKind::RightDown,
                    x,
                    y,
                    0,
                ));
                if q.is_modal_input_swallow() {
                    return true;
                }
            }
            WM_RBUTTONUP => {
                let (x, y) = pointer_viewport_coords(hwnd, lparam, false);
                q.push_pointer(OverlayPointerEvent::new(
                    OverlayPointerKind::RightUp,
                    x,
                    y,
                    0,
                ));
                if q.is_modal_input_swallow() {
                    return true;
                }
            }
            WM_MOUSEWHEEL => {
                let (x, y) = pointer_viewport_coords(hwnd, lparam, true);
                let delta = ((wparam >> 16) & 0xFFFF) as u16 as i16;
                q.push_pointer(OverlayPointerEvent::new(
                    OverlayPointerKind::Wheel,
                    x,
                    y,
                    delta,
                ));
                if q.is_modal_input_swallow() {
                    return true;
                }
            }
            _ => {}
        }
        false
    }

    unsafe extern "system" fn hooked_wnd_proc(
        hwnd: *mut c_void,
        msg: u32,
        wparam: usize,
        lparam: isize,
    ) -> isize {
        // Gate check + panic guard: unless single-player is proved, input is neither recorded
        // nor swallowed and the message goes straight to the game.
        let swallow = crate::safety_gate::hook_entry_guard(|| unsafe {
            capture_wnd_message(hwnd, msg, wparam, lparam)
        })
        .unwrap_or(false);
        if swallow {
            return 0;
        }
        let orig = ORIG_WNDPROC.load(Ordering::Acquire);
        if orig != 0 {
            CallWindowProcW(orig, hwnd, msg, wparam, lparam)
        } else {
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
    }

    unsafe fn maybe_subclass_swapchain_window(swap_chain: *mut c_void) {
        if SUBCLASSED_HWND.load(Ordering::Acquire) != 0 || swap_chain.is_null() {
            return;
        }
        let get_desc: FnSwapChainGetDesc = vtable_slot(swap_chain, 12);
        let mut desc: DxgiSwapChainDesc = core::mem::zeroed();
        if get_desc(swap_chain, &mut desc) >= 0 && !desc.output_window.is_null() {
            let hwnd_val = desc.output_window as usize;
            if SUBCLASSED_HWND
                .compare_exchange(0, hwnd_val, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
            {
                // Same rule as the detour trampolines: publish the game's window procedure
                // BEFORE ours goes live, so a message dispatched in between is still forwarded
                // to the game instead of falling through to `DefWindowProcW`.
                let hooked = hooked_wnd_proc as *const () as usize as isize;
                if let Some(res) = crate::shim_host::shim_attach_wndproc_into(
                    hwnd_val,
                    hooked as usize as u64,
                    &ORIG_WNDPROC,
                ) {
                    if res.is_err() {
                        SUBCLASSED_HWND.store(0, Ordering::Release);
                    }
                    return;
                }
                let current = GetWindowLongPtrW(desc.output_window, GWLP_WNDPROC);
                if current != 0 && current != hooked {
                    ORIG_WNDPROC.store(current, Ordering::Release);
                }
                let prev = SetWindowLongPtrW(desc.output_window, GWLP_WNDPROC, hooked);
                if prev != 0 && prev != hooked {
                    ORIG_WNDPROC.store(prev, Ordering::Release);
                }
            }
        }
    }

    unsafe extern "system" fn hooked_execute_command_lists(
        command_queue: *mut c_void,
        num_command_lists: u32,
        command_lists: *const *mut c_void,
    ) {
        let _in_flight = IN_FLIGHT_HOOK_CALLS.enter();
        let _ = crate::safety_gate::hook_entry_guard(|| {
            if !command_queue.is_null()
                && unsafe { backlot_dx12_is_direct_queue(command_queue) } != 0
            {
                let q_addr = command_queue as usize;
                let mut already = false;
                for slot in &DIRECT_QUEUE_RING {
                    if slot.load(Ordering::Acquire) == q_addr {
                        already = true;
                        break;
                    }
                }
                if !already {
                    let idx = DIRECT_QUEUE_CURSOR.fetch_add(1, Ordering::Relaxed)
                        % DIRECT_QUEUE_RING.len();
                    DIRECT_QUEUE_RING[idx].store(q_addr, Ordering::Release);
                }
                let _ = CAPTURED_DIRECT_QUEUE.compare_exchange(
                    0,
                    q_addr,
                    Ordering::AcqRel,
                    Ordering::Acquire,
                );
            }
        });
        // Never zero here: the slot is published before the jump is written and is not cleared
        // on uninstall (`detour::publish_trampoline`).
        let tramp = ORIG_EXECUTE_LISTS_ADDR.load(Ordering::Acquire);
        if tramp != 0 {
            let orig = core::mem::transmute::<*const c_void, FnExecuteCommandLists>(
                tramp as *const c_void,
            );
            orig(command_queue, num_command_lists, command_lists);
        }
    }

    unsafe fn select_swapchain_affine_queue(swap_chain: *mut c_void) -> *mut c_void {
        if swap_chain.is_null() {
            return core::ptr::null_mut();
        }
        let cached = CAPTURED_DIRECT_QUEUE.load(Ordering::Acquire) as *mut c_void;
        if !cached.is_null() && unsafe { backlot_dx12_queue_matches_swapchain(swap_chain, cached) } != 0
        {
            return cached;
        }
        for slot in &DIRECT_QUEUE_RING {
            let candidate = slot.load(Ordering::Acquire) as *mut c_void;
            if !candidate.is_null()
                && unsafe { backlot_dx12_queue_matches_swapchain(swap_chain, candidate) } != 0
            {
                CAPTURED_DIRECT_QUEUE.store(candidate as usize, Ordering::Release);
                return candidate;
            }
        }
        core::ptr::null_mut()
    }

    unsafe fn refresh_swapchain_viewport(swap_chain: *mut c_void) {
        if swap_chain.is_null() {
            return;
        }
        let get_desc: FnSwapChainGetDesc = vtable_slot(swap_chain, 12);
        let mut desc: DxgiSwapChainDesc = core::mem::zeroed();
        if get_desc(swap_chain, &mut desc) >= 0
            && desc.buffer_desc.width > 0
            && desc.buffer_desc.height > 0
        {
            global_overlay_queue().set_viewport_size(desc.buffer_desc.width, desc.buffer_desc.height);
        }
    }

    unsafe fn render_custom_meshes_from_packet(
        swap_chain: *mut c_void,
        queue: *mut c_void,
        orig_exec: *mut c_void,
        custom_q: &crate::tier2_deform::CustomMeshQueue,
        packet: &crate::tier2_deform::CustomMeshFramePacket,
        viewport_w: u32,
        viewport_h: u32,
    ) {
        let scratch_lock =
            CUSTOM_MESH_SCRATCH.get_or_init(|| std::sync::Mutex::new(CustomMeshScratch::default()));
        let mut scratch = match scratch_lock.lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        };
        scratch.filtered_actors.clear();
        scratch.packed_fields.clear();
        scratch.actor_prim_ranges.clear();

        // VS2: demote post-Present 3D meshes strictly to debug cutaway inspection unless an
        // explicit ForceAllCustomBodies developer policy override was armed.
        let policy = custom_q.post_present_mesh_policy();
        for actor in &packet.actors {
            if !crate::tier2_deform::should_draw_post_present_actor(policy, actor.flags) {
                continue;
            }
            scratch.filtered_actors.push(*actor);
            let off = scratch.packed_fields.len() as u32;
            let mut cnt = 0u32;
            for f in &packet.deform_fields {
                if f.actor_slot == actor.actor_slot {
                    scratch.packed_fields.push(*f);
                    cnt += 1;
                    if cnt >= crate::tier2_deform::MAX_TIER2_PRIMITIVES_PER_ACTOR as u32 {
                        break;
                    }
                }
            }
            scratch.actor_prim_ranges.push(off);
            scratch.actor_prim_ranges.push(cnt);
        }
        if scratch.filtered_actors.is_empty() {
            return;
        }

        let use_cpu_fallback =
            COMPUTE_PSO_UNAVAILABLE.load(Ordering::Acquire) && !scratch.packed_fields.is_empty();
        let (v_ptr, fields_ptr, field_count) = if use_cpu_fallback {
            let scratch_ref = &mut *scratch;
            scratch_ref.cpu_deformed_verts.clear();
            scratch_ref.cpu_deformed_verts.extend_from_slice(&packet.vertices);
            for actor in &scratch_ref.filtered_actors {
                crate::tier2_deform::apply_tier2_deform_cpu_fallback(
                    &mut scratch_ref.cpu_deformed_verts,
                    &scratch_ref.packed_fields,
                    actor,
                );
            }
            (
                scratch_ref.cpu_deformed_verts.as_ptr().cast::<c_void>(),
                core::ptr::null(),
                0u32,
            )
        } else {
            let f_ptr = if scratch.packed_fields.is_empty() {
                core::ptr::null()
            } else {
                scratch.packed_fields.as_ptr().cast::<c_void>()
            };
            (
                packet.vertices.as_ptr().cast::<c_void>(),
                f_ptr,
                scratch.packed_fields.len() as u32,
            )
        };

        let ranges_ptr = if scratch.actor_prim_ranges.is_empty() {
            core::ptr::null()
        } else {
            scratch.actor_prim_ranges.as_ptr()
        };
        let dxil = crate::tier2_deform::TIER2_DEFORM_DXIL_BYTES;
        let v_count = packet.vertices.len() as u32;
        let i_ptr = packet.indices.as_ptr();
        let i_count = packet.indices.len() as u32;
        let a_ptr = scratch.filtered_actors.as_ptr();
        let a_count = scratch.filtered_actors.len() as u32;
        let vp_ptr = packet.view_proj.as_ptr();
        let cam_ptr = packet.cam_pos.as_ptr();
        let dxil_ptr = dxil.as_ptr();
        let dxil_len = dxil.len() as u32;
        let mut gpu_compute_active = 0u32;

        // `scratch` MutexGuard and caller's `SpmcReadGuard` stay strictly outside `try_seh`.
        let render_res = try_seh(|| unsafe {
            backlot_dx12_render_custom_meshes(
                swap_chain,
                queue,
                orig_exec,
                vp_ptr,
                cam_ptr,
                v_ptr,
                v_count,
                i_ptr,
                i_count,
                a_ptr,
                a_count,
                fields_ptr,
                field_count,
                ranges_ptr,
                dxil_ptr,
                dxil_len,
                viewport_w,
                viewport_h,
                &mut gpu_compute_active,
            )
        });
        drop(scratch);

        if let Ok(ok) = render_res {
            if ok != 0 {
                let compute_on = gpu_compute_active != 0;
                if !compute_on && !packet.deform_fields.is_empty() {
                    COMPUTE_PSO_UNAVAILABLE.store(true, Ordering::Release);
                }
                custom_q.record_gpu_draw(packet.tick, a_count, v_count, i_count, compute_on);
            }
        }
    }

    unsafe extern "system" fn hooked_present(
        swap_chain: *mut c_void,
        sync_interval: u32,
        flags: u32,
    ) -> i32 {
        let _in_flight = IN_FLIGHT_HOOK_CALLS.enter();
        // Gate check + panic guard around everything Backlot draws. Unless single-player is
        // proved this is a plain pass-through to the game's own Present.
        let _ = crate::safety_gate::hook_entry_guard(|| {
            crate::graphics_hook::set_active_render_backend(
                crate::graphics_hook::ActiveRenderBackend::Dx12,
            );
            let _ = try_seh(|| unsafe {
                maybe_subclass_swapchain_window(swap_chain);
                refresh_swapchain_viewport(swap_chain);
            });

            let q = global_overlay_queue();
            let queue = select_swapchain_affine_queue(swap_chain);
            let orig_exec = ORIG_EXECUTE_LISTS_ADDR.load(Ordering::Acquire) as *mut c_void;

            // 1. Render 3D custom bodies + Tier 2 GPU compute deform BEFORE 2D HUD and BEFORE capture readback.
            let custom_q = crate::tier2_deform::global_custom_mesh_queue();
            if custom_q.has_published()
                && !swap_chain.is_null()
                && !queue.is_null()
                && !orig_exec.is_null()
            {
                let custom_guard = custom_q.acquire_packet();
                if !custom_guard.actors.is_empty()
                    && !custom_guard.vertices.is_empty()
                    && !custom_guard.indices.is_empty()
                {
                    let (vp_w, vp_h) = q.viewport_size();
                    render_custom_meshes_from_packet(
                        swap_chain,
                        queue,
                        orig_exec,
                        custom_q,
                        &custom_guard,
                        vp_w,
                        vp_h,
                    );
                }
                drop(custom_guard);
            }

            // 2. Acquire SPMC draw-list snapshot and tessellate STRICTLY OUTSIDE `try_seh` so an SEH
            // fault inside DX12 / driver code NEVER skips Rust `Drop` on the reader guard or `Vec`s!
            let guard = q.acquire_draw_list();
            q.record_present_consumed(&guard);

            if !swap_chain.is_null()
                && !queue.is_null()
                && !orig_exec.is_null()
                && !guard.commands.is_empty()
            {
                let tess = crate::overlay_tessellator::tessellate_draw_list(&guard);
                if !tess.vertices.is_empty() && !tess.indices.is_empty() {
                    let (atlas_w, atlas_h, atlas_rgba) = cached_font_atlas();
                    let v_ptr = tess.vertices.as_ptr().cast::<c_void>();
                    let v_len = tess.vertices.len() as u32;
                    let i_ptr = tess.indices.as_ptr();
                    let i_len = tess.indices.len() as u32;
                    let a_ptr = atlas_rgba.as_ptr();
                    let a_w = *atlas_w;
                    let a_h = *atlas_h;
                    let vp_w = tess.viewport_w;
                    let vp_h = tess.viewport_h;

                    let inspection = guard.commands.iter().find_map(|cmd| match cmd {
                        super::OverlayCommand::Inspect { mesh, rect, yaw } => mesh.view(*rect, *yaw),
                        _ => None,
                    });
                    let render_res = try_seh(|| unsafe {
                        backlot_dx12_render_overlay(
                            swap_chain,
                            queue,
                            orig_exec,
                            v_ptr,
                            v_len,
                            i_ptr,
                            i_len,
                            a_ptr,
                            a_w,
                            a_h,
                            vp_w,
                            vp_h,
                            inspection.as_ref().map_or(core::ptr::null(), core::ptr::from_ref),
                        )
                    });
                    if let Ok(ok) = render_res {
                        if ok != 0 {
                            q.record_gpu_draw(v_len, i_len);
                        }
                    }
                }
            }
            drop(guard);

            if crate::frame_capture::is_frame_capture_active() {
                crate::frame_capture::on_dx12_present(
                    swap_chain,
                    queue,
                    orig_exec,
                    SUBCLASSED_HWND.load(Ordering::Acquire),
                );
            }
        });

        // Never zero here: see `detour::publish_trampoline`.
        let tramp = ORIG_PRESENT_ADDR.load(Ordering::Acquire);
        if tramp != 0 {
            let orig = core::mem::transmute::<*const c_void, FnSwapChainPresent>(
                tramp as *const c_void,
            );
            orig(swap_chain, sync_interval, flags)
        } else {
            0
        }
    }

    unsafe extern "system" fn hooked_resize_buffers(
        swap_chain: *mut c_void,
        buffer_count: u32,
        width: u32,
        height: u32,
        new_format: u32,
        flags: u32,
    ) -> i32 {
        let _in_flight = IN_FLIGHT_HOOK_CALLS.enter();
        // No gate check here on purpose: releasing Backlot's own back-buffer references must
        // happen even when the gate is closed, or the game's resize would fail. Panics are
        // still contained.
        let _ = std::panic::catch_unwind(|| unsafe {
            global_overlay_queue().record_resize();
            backlot_dx12_on_resize_buffers();
            if width > 0 && height > 0 {
                global_overlay_queue().set_viewport_size(width, height);
            }
        });
        // Never zero here: see `detour::publish_trampoline`.
        let tramp = ORIG_RESIZE_ADDR.load(Ordering::Acquire);
        if tramp != 0 {
            let orig = core::mem::transmute::<*const c_void, FnSwapChainResizeBuffers>(
                tramp as *const c_void,
            );
            orig(swap_chain, buffer_count, width, height, new_format, flags)
        } else {
            0
        }
    }

    unsafe fn install_vtable_detour(
        target_addr: usize,
        hook_addr: usize,
        trampoline_slot: &AtomicUsize,
    ) -> Option<DetourPatch> {
        let code_slice = try_seh(|| unsafe {
            let mut buf = [0u8; 64];
            core::ptr::copy_nonoverlapping(target_addr as *const u8, buf.as_mut_ptr(), 64);
            buf
        })
        .ok()?;
        let tramp_ptr = detour::win32::alloc_trampoline_near(target_addr as u64, 128);
        if tramp_ptr.is_null() {
            return None;
        }
        // Present and friends live in system DLLs that other overlays hook too, so chain onto
        // an earlier hook instead of writing over it (`detour::build_chainable_detour`).
        let patch = detour::build_chainable_detour(
            target_addr as u64,
            hook_addr as u64,
            &code_slice,
            tramp_ptr as u64,
        )
        .ok()?;
        if patch.trampoline_bytes.len() > 128 {
            return None;
        }
        core::ptr::copy_nonoverlapping(
            patch.trampoline_bytes.as_ptr(),
            tramp_ptr,
            patch.trampoline_bytes.len(),
        );
        if !detour::win32::finalize_trampoline_rx(tramp_ptr, patch.trampoline_bytes.len()) {
            return None;
        }
        // Publish the trampoline BEFORE the jump goes live: the entry is only reachable through
        // the jump, so it can never observe an empty slot.
        let previous = detour::publish_trampoline(trampoline_slot, patch.trampoline_addr as usize);
        if !detour::win32::write_code_patch(patch.target_addr, &patch.patch_bytes) {
            // The jump was never written, so the entry did not become reachable through this
            // install. Put back what was there (zero, or an older still-valid trampoline).
            detour::unpublish_trampoline(trampoline_slot, previous);
            return None;
        }
        Some(patch)
    }

    /// Resolve `IDXGISwapChain::{Present, ResizeBuffers}` dynamically from a temporary DX12 swap
    /// chain and install SEH-guarded detours. Safe to call repeatedly; fails cleanly without panics.
    pub fn try_install_dx12_present_hook() -> Dx12HookStatus {
        if HOOK_ACTIVE
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return Dx12HookStatus::AlreadyInstalled;
        }

        let avail = probe_dll_availability();
        if !avail.has_d3d12_create_device || !avail.has_create_dxgi_factory1 {
            HOOK_ACTIVE.store(false, Ordering::Release);
            return Dx12HookStatus::Dx12Unavailable;
        }

        unsafe {
            let d3d12 = GetModuleHandleA(c"d3d12.dll".as_ptr().cast::<u8>());
            let dxgi = GetModuleHandleA(c"dxgi.dll".as_ptr().cast::<u8>());
            let create_dev_raw = GetProcAddress(d3d12, c"D3D12CreateDevice".as_ptr().cast::<u8>());
            let create_fac_raw =
                GetProcAddress(dxgi, c"CreateDXGIFactory1".as_ptr().cast::<u8>());
            if create_dev_raw.is_null() || create_fac_raw.is_null() {
                HOOK_ACTIVE.store(false, Ordering::Release);
                return Dx12HookStatus::Dx12Unavailable;
            }
            let d3d12_create_device =
                core::mem::transmute::<*mut c_void, FnD3d12CreateDevice>(create_dev_raw);
            let create_dxgi_factory1 =
                core::mem::transmute::<*mut c_void, FnCreateDxgiFactory1>(create_fac_raw);

            let class_name = c"BacklotDx12ProbeWnd".as_ptr().cast::<u8>();
            let wc = WndClassExA {
                cb_size: core::mem::size_of::<WndClassExA>() as u32,
                style: 0,
                lpfn_wnd_proc: dummy_wnd_proc,
                cb_cls_extra: 0,
                cb_wnd_extra: 0,
                h_instance: GetModuleHandleA(core::ptr::null()),
                h_icon: core::ptr::null_mut(),
                h_cursor: core::ptr::null_mut(),
                hbr_background: core::ptr::null_mut(),
                lpsz_menu_name: core::ptr::null(),
                lpsz_class_name: class_name,
                h_icon_sm: core::ptr::null_mut(),
            };
            let _ = RegisterClassExA(&wc);
            let hwnd = CreateWindowExA(
                0,
                class_name,
                c"BacklotProbe".as_ptr().cast::<u8>(),
                0,
                0,
                0,
                64,
                64,
                core::ptr::null_mut(),
                core::ptr::null_mut(),
                wc.h_instance,
                core::ptr::null_mut(),
            );
            if hwnd.is_null() {
                let _ = UnregisterClassA(class_name, wc.h_instance);
                HOOK_ACTIVE.store(false, Ordering::Release);
                return Dx12HookStatus::DeviceOrSwapChainFailed;
            }

            let mut device: *mut c_void = core::ptr::null_mut();
            let mut queue: *mut c_void = core::ptr::null_mut();
            let mut factory: *mut c_void = core::ptr::null_mut();
            let mut swap_chain: *mut c_void = core::ptr::null_mut();

            let dev_hr = d3d12_create_device(
                core::ptr::null_mut(),
                D3D_FEATURE_LEVEL_11_0,
                &IID_ID3D12_DEVICE,
                &mut device,
            );
            let fac_hr = create_dxgi_factory1(&IID_IDXGIFACTORY1, &mut factory);

            let mut present_addr = 0usize;
            let mut resize_addr = 0usize;
            let mut exec_lists_addr = 0usize;

            if dev_hr >= 0 && fac_hr >= 0 && !device.is_null() && !factory.is_null() {
                let qdesc = D3d12CommandQueueDesc {
                    ty: 0,
                    priority: 0,
                    flags: 0,
                    node_mask: 0,
                };
                let create_queue: FnCreateCommandQueue = vtable_slot(device, 8);
                let q_hr = create_queue(device, &qdesc, &IID_ID3D12_COMMAND_QUEUE, &mut queue);
                if q_hr >= 0 && !queue.is_null() {
                    let q_vtbl = *(queue as *const *const usize);
                    exec_lists_addr = *q_vtbl.add(10);
                    let sc_desc = DxgiSwapChainDesc {
                        buffer_desc: DxgiModeDesc {
                            width: 64,
                            height: 64,
                            refresh_rate: DxgiRational {
                                numerator: 60,
                                denominator: 1,
                            },
                            format: DXGI_FORMAT_R8G8B8A8_UNORM,
                            scanline_ordering: 0,
                            scaling: 0,
                        },
                        sample_desc: DxgiSampleDesc {
                            count: 1,
                            quality: 0,
                        },
                        buffer_usage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                        buffer_count: 2,
                        output_window: hwnd,
                        windowed: 1,
                        swap_effect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                        flags: 0,
                    };
                    let create_sc: FnCreateSwapChain = vtable_slot(factory, 10);
                    let sc_hr = create_sc(factory, queue, &sc_desc, &mut swap_chain);
                    if sc_hr >= 0 && !swap_chain.is_null() {
                        let vtbl = *(swap_chain as *const *const usize);
                        present_addr = *vtbl.add(8);
                        resize_addr = *vtbl.add(13);
                    }
                }
            }

            com_release(swap_chain);
            com_release(queue);
            com_release(factory);
            com_release(device);
            let _ = DestroyWindow(hwnd);
            let _ = UnregisterClassA(class_name, wc.h_instance);

            if present_addr == 0 || resize_addr == 0 {
                HOOK_ACTIVE.store(false, Ordering::Release);
                return Dx12HookStatus::DeviceOrSwapChainFailed;
            }

            if crate::shim_host::is_shim_hosted() {
                let Some(Ok(_)) = crate::shim_host::shim_attach_detour_into_usize(
                    backlot_bridge::DetourSlotId::Dx12Present,
                    present_addr as u64,
                    hooked_present as *const () as usize as u64,
                    &ORIG_PRESENT_ADDR,
                ) else {
                    HOOK_ACTIVE.store(false, Ordering::Release);
                    return Dx12HookStatus::PrologueUnsupported;
                };
                let _ = crate::shim_host::shim_attach_detour_into_usize(
                    backlot_bridge::DetourSlotId::Dx12ResizeBuffers,
                    resize_addr as u64,
                    hooked_resize_buffers as *const () as usize as u64,
                    &ORIG_RESIZE_ADDR,
                );
                if exec_lists_addr != 0 {
                    let _ = crate::shim_host::shim_attach_detour_into_usize(
                        backlot_bridge::DetourSlotId::Dx12ExecuteCommandLists,
                        exec_lists_addr as u64,
                        hooked_execute_command_lists as *const () as usize as u64,
                        &ORIG_EXECUTE_LISTS_ADDR,
                    );
                }
                global_overlay_queue().set_hook_installed(true);
                return Dx12HookStatus::Installed {
                    present_addr,
                    resize_addr,
                };
            }

            let Some(present_patch) = install_vtable_detour(
                present_addr,
                hooked_present as *const () as usize,
                &ORIG_PRESENT_ADDR,
            ) else {
                HOOK_ACTIVE.store(false, Ordering::Release);
                return Dx12HookStatus::PrologueUnsupported;
            };

            let mut patches = vec![present_patch];
            if let Some(resize_patch) = install_vtable_detour(
                resize_addr,
                hooked_resize_buffers as *const () as usize,
                &ORIG_RESIZE_ADDR,
            ) {
                patches.push(resize_patch);
            }
            if exec_lists_addr != 0 {
                if let Some(exec_patch) = install_vtable_detour(
                    exec_lists_addr,
                    hooked_execute_command_lists as *const () as usize,
                    &ORIG_EXECUTE_LISTS_ADDR,
                ) {
                    patches.push(exec_patch);
                }
            }

            let lock = INSTALLED_PATCHES.get_or_init(|| std::sync::Mutex::new(Vec::new()));
            if let Ok(mut guard) = lock.lock() {
                guard.extend(patches);
            }
            global_overlay_queue().set_hook_installed(true);
            Dx12HookStatus::Installed {
                present_addr,
                resize_addr,
            }
        }
    }

    /// Restore original `WndProc` and unpatch DX12 detours cleanly before DLL unload.
    pub fn uninstall_dx12_present_hook() {
        unsafe {
            let hwnd = SUBCLASSED_HWND.swap(0, Ordering::AcqRel);
            let mut restore_pending = false;
            if crate::shim_host::is_shim_hosted() {
                crate::shim_host::shim_detach_detour(backlot_bridge::DetourSlotId::Dx12WndProc);
                crate::shim_host::shim_detach_detour(backlot_bridge::DetourSlotId::Dx12Present);
                crate::shim_host::shim_detach_detour(backlot_bridge::DetourSlotId::Dx12ResizeBuffers);
                crate::shim_host::shim_detach_detour(
                    backlot_bridge::DetourSlotId::Dx12ExecuteCommandLists,
                );
            } else {
                // `ORIG_WNDPROC` is read, not cleared: a message already inside `hooked_wnd_proc`
                // must still be forwarded to the game's own window procedure.
                let orig_proc = ORIG_WNDPROC.load(Ordering::Acquire);
                if hwnd != 0 && orig_proc != 0 {
                    let _ = SetWindowLongPtrW(hwnd as *mut c_void, GWLP_WNDPROC, orig_proc);
                }

                // 1. Restore the original bytes first, so no new call can enter a hook entry. A
                //    patch whose restore was refused stays recorded (and the hook stays marked
                //    active) so a later uninstall can retry and a later install cannot stack a
                //    second detour on top of it.
                if let Some(lock) = INSTALLED_PATCHES.get() {
                    if let Ok(mut patches) = lock.lock() {
                        patches.retain(|patch| {
                            !detour::win32::write_code_patch(patch.target_addr, &patch.original_bytes)
                        });
                        restore_pending = !patches.is_empty();
                    }
                }
            }

            // 2. Let calls that are already inside an entry finish before releasing the
            //    overlay resources they draw with. Bounded: a Present blocked in the driver
            //    must not hang shutdown.
            let _ = IN_FLIGHT_HOOK_CALLS.wait_until_drained(UNINSTALL_DRAIN_TIMEOUT);

            let _ = crate::frame_capture::stop_frame_capture();
            backlot_dx12_shutdown();
            COMPUTE_PSO_UNAVAILABLE.store(false, Ordering::Release);
            CAPTURED_DIRECT_QUEUE.store(0, Ordering::Release);
            // 3. The `ORIG_*_ADDR` trampoline slots are deliberately NOT cleared and the
            //    trampolines are not freed: a thread that took a detour jump just before the
            //    restore, but has not been counted yet, still needs them to reach the game's
            //    function (`detour::publish_trampoline`, rule 2).
            if !restore_pending {
                HOOK_ACTIVE.store(false, Ordering::Release);
            }
            global_overlay_queue().set_hook_installed(false);
        }
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct XInputGamepad {
        buttons: u16,
        left_trigger: u8,
        right_trigger: u8,
        thumb_lx: i16,
        thumb_ly: i16,
        thumb_rx: i16,
        thumb_ry: i16,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct XInputState {
        packet_number: u32,
        gamepad: XInputGamepad,
    }

    type FnXInputGetState = unsafe extern "system" fn(u32, *mut XInputState) -> u32;
    static XINPUT_GET_STATE: OnceLock<Option<FnXInputGetState>> = OnceLock::new();
    static PREV_GAMEPAD_BUTTONS: AtomicU16 = AtomicU16::new(0);

    fn resolve_xinput_get_state() -> Option<FnXInputGetState> {
        *XINPUT_GET_STATE.get_or_init(|| unsafe {
            for dll in [
                c"xinput1_4.dll".as_ptr().cast::<u8>(),
                c"xinput9_1_0.dll".as_ptr().cast::<u8>(),
            ] {
                let mut h = GetModuleHandleA(dll);
                if h.is_null() {
                    h = LoadLibraryA(dll);
                }
                if !h.is_null() {
                    let proc = GetProcAddress(h, c"XInputGetState".as_ptr().cast::<u8>());
                    if !proc.is_null() {
                        let addr = proc as usize;
                        return Some(core::mem::transmute_copy::<usize, FnXInputGetState>(&addr));
                    }
                }
            }
            None
        })
    }

    /// Poll XInput controller 0 button edges into `global_overlay_queue()`.
    pub fn poll_xinput_gamepad_to_queue() {
        let Some(xinput_get_state) = resolve_xinput_get_state() else {
            return;
        };
        let mut st = XInputState::default();
        if unsafe { xinput_get_state(0, &mut st) } != 0 {
            return;
        }
        let buttons = st.gamepad.buttons;
        let prev = PREV_GAMEPAD_BUTTONS.swap(buttons, Ordering::AcqRel);
        let changed = buttons ^ prev;
        if changed == 0 {
            return;
        }
        const MAP: [(u16, u32); 10] = [
            (0x0001, VK_GAMEPAD_DPAD_UP),
            (0x0002, VK_GAMEPAD_DPAD_DOWN),
            (0x0004, VK_GAMEPAD_DPAD_LEFT),
            (0x0008, VK_GAMEPAD_DPAD_RIGHT),
            (0x0100, VK_GAMEPAD_LEFT_SHOULDER),
            (0x0200, VK_GAMEPAD_RIGHT_SHOULDER),
            (0x1000, VK_GAMEPAD_A),
            (0x2000, VK_GAMEPAD_B),
            (0x4000, VK_GAMEPAD_X),
            (0x8000, VK_GAMEPAD_Y),
        ];
        let q = global_overlay_queue();
        for (mask, vk) in MAP {
            if (changed & mask) != 0 {
                let is_down = (buttons & mask) != 0;
                let was_down = (prev & mask) != 0;
                let _ = q.push_key(OverlayKeyEvent::key(vk, is_down, was_down));
            }
        }
    }
}

/// Poll XInput controller 0 button transitions into `global_overlay_queue()` on Windows (no-op elsewhere).
pub fn poll_xinput_gamepad_to_queue() {
    #[cfg(target_os = "windows")]
    win32_dx12::poll_xinput_gamepad_to_queue();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn world_projection_maps_forward_point_to_center_and_rejects_behind() {
        let proj = CameraProjection::from_pose(
            [0.0, 0.0, 2.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
            60.0,
            1920,
            1080,
        );
        let center = project_world_to_screen(&proj, [0.0, 10.0, 2.0]).expect("in front");
        assert!((center[0] - 960.0).abs() < 1.0, "center x={}", center[0]);
        assert!((center[1] - 540.0).abs() < 1.0, "center y={}", center[1]);

        let right = project_world_to_screen(&proj, [2.0, 10.0, 2.0]).expect("right point");
        assert!(right[0] > center[0]);

        let above = project_world_to_screen(&proj, [0.0, 10.0, 4.0]).expect("above point");
        assert!(above[1] < center[1]);

        assert!(project_world_to_screen(&proj, [0.0, -5.0, 2.0]).is_none());
    }

    #[test]
    fn unproject_screen_to_plane_z_roundtrips_and_rejects_sky_rays() {
        let proj = CameraProjection::from_pose(
            [0.0, -4.0, 1.8],
            [0.0, 1.0, -0.2],
            [0.0, 0.0, 1.0],
            60.0,
            1920,
            1080,
        );
        for target in [[0.0, 3.0, 0.0], [2.2, 5.5, 0.0], [-1.7, 2.4, 0.5]] {
            let screen = project_world_to_screen(&proj, target).expect("target in front");
            let hit = unproject_screen_to_plane_z(&proj, screen[0], screen[1], target[2])
                .expect("ray intersects ground plane");
            assert!(
                (hit[0] - target[0]).abs() < 1e-3 && (hit[1] - target[1]).abs() < 1e-3,
                "expected {target:?}, got {hit:?}"
            );
            assert!((hit[2] - target[2]).abs() < 1e-6);
        }

        // Ray pointing up into the sky (top of viewport) must not intersect z = 0 ahead.
        assert!(unproject_screen_to_plane_z(&proj, 960.0, 20.0, 0.0).is_none());
    }

    #[test]
    fn overlay_frame_queue_publishes_consumes_and_rasterizes_box_gizmo() {
        let queue = OverlayFrameQueue::new();
        let proj = CameraProjection::from_pose(
            [0.0, -6.0, 2.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
            60.0,
            320,
            240,
        );
        let mut draw = OverlayDrawList::default();
        draw.clear_for_tick(7, 320, 240);
        draw.push_filled_rect(8.0, 8.0, 100.0, 32.0, OverlayColor::PANEL_BG);
        draw.push_text(14.0, 14.0, 1.0, OverlayColor::WHITE, "BACKLOT");
        let edges = push_world_box_3d(&mut draw, &proj, [0.0, 2.0, 1.0], [0.5, 0.5, 1.0], 1.5, OverlayColor::CYAN);
        assert_eq!(edges, 12);

        assert!(queue.publish_draw_list(&draw));
        let consumed = queue
            .consume_draw_list(|dl, fresh| {
                assert!(fresh);
                assert_eq!(dl.tick, 7);
                rasterize_draw_list_rgba(dl, 320, 240)
            })
            .expect("consume succeeds");
        assert_eq!(queue.present_count(), 1);
        assert_eq!(queue.last_consumed_tick(), 7);
        assert!(consumed.as_chunks::<4>().0.iter().any(|px| px[3] > 0));
    }

    #[test]
    fn key_ring_roundtrips_transitions_wait_free() {
        let queue = OverlayFrameQueue::new();
        assert!(queue.push_key(OverlayKeyEvent::with_modifiers(0x73, true, false, 0x03)));
        assert!(queue.push_key(OverlayKeyEvent::focus_lost()));
        let mut out = Vec::new();
        queue.drain_keys(16, &mut out);
        assert_eq!(
            out,
            vec![
                OverlayKeyEvent::with_modifiers(0x73, true, false, 0x03),
                OverlayKeyEvent::focus_lost(),
            ]
        );
        queue.drain_keys(16, &mut out);
        assert!(out.is_empty());
    }

    #[test]
    fn overlay_queue_tracks_viewport_and_gpu_draw_counters() {
        let queue = OverlayFrameQueue::new();
        assert_eq!(queue.viewport_size(), (1920, 1080));
        queue.set_viewport_size(2560, 1440);
        assert_eq!(queue.viewport_size(), (2560, 1440));
        queue.set_viewport_size(0, 0);
        assert_eq!(queue.viewport_size(), (1, 1));

        queue.record_gpu_draw(64, 96);
        assert_eq!(queue.gpu_draws_completed(), 1);
        assert_eq!(queue.last_gpu_geometry(), (64, 96));
    }

    #[test]
    fn pointer_ring_roundtrips_events_and_wheel_deltas() {
        // Direct OverlayPointerRing preserves raw FIFO order for all pointer kinds.
        let ring = OverlayPointerRing::new();
        assert!(ring.push(OverlayPointerEvent::new(
            OverlayPointerKind::Move,
            120,
            240,
            0
        )));
        assert!(ring.push(OverlayPointerEvent::new(
            OverlayPointerKind::LeftDown,
            -12,
            88,
            0
        )));
        assert!(ring.push(OverlayPointerEvent::new(
            OverlayPointerKind::Wheel,
            120,
            240,
            -120
        )));
        assert!(ring.push(OverlayPointerEvent::new(
            OverlayPointerKind::RightDown,
            400,
            300,
            0
        )));
        assert!(ring.push(OverlayPointerEvent::new(
            OverlayPointerKind::RightUp,
            402,
            301,
            0
        )));
        assert_eq!(
            ring.pop(),
            Some(OverlayPointerEvent::new(OverlayPointerKind::Move, 120, 240, 0))
        );
        assert_eq!(
            ring.pop(),
            Some(OverlayPointerEvent::new(OverlayPointerKind::LeftDown, -12, 88, 0))
        );
        assert_eq!(
            ring.pop(),
            Some(OverlayPointerEvent::new(OverlayPointerKind::Wheel, 120, 240, -120))
        );
        assert_eq!(
            ring.pop(),
            Some(OverlayPointerEvent::new(OverlayPointerKind::RightDown, 400, 300, 0))
        );
        assert_eq!(
            ring.pop(),
            Some(OverlayPointerEvent::new(OverlayPointerKind::RightUp, 402, 301, 0))
        );
        assert_eq!(ring.pop(), None);

        // OverlayFrameQueue drains discrete ring events FIFO and appends the latest coalesced Move.
        let queue = OverlayFrameQueue::new();
        assert!(queue.push_pointer(OverlayPointerEvent::new(
            OverlayPointerKind::Move,
            120,
            240,
            0
        )));
        assert!(queue.push_pointer(OverlayPointerEvent::new(
            OverlayPointerKind::LeftDown,
            -12,
            88,
            0
        )));
        assert!(queue.push_pointer(OverlayPointerEvent::new(
            OverlayPointerKind::Wheel,
            120,
            240,
            -120
        )));
        let mut out = Vec::new();
        queue.drain_pointers(16, &mut out);
        assert_eq!(
            out,
            vec![
                OverlayPointerEvent::new(OverlayPointerKind::LeftDown, -12, 88, 0),
                OverlayPointerEvent::new(OverlayPointerKind::Wheel, 120, 240, -120),
                OverlayPointerEvent::new(OverlayPointerKind::Move, 120, 240, 0),
            ]
        );
        queue.drain_pointers(16, &mut out);
        assert!(out.is_empty());
    }

    #[test]
    fn pointer_move_coalescing_handles_500_moves_without_dropping_clicks_or_backlog() {
        let queue = OverlayFrameQueue::new();

        // Simulate 500 high-polling-rate WM_MOUSEMOVE events interspersed with clicks and wheel.
        for i in 0..500i16 {
            assert!(queue.push_pointer(OverlayPointerEvent::new(
                OverlayPointerKind::Move,
                100 + i,
                200 + (i % 50),
                0
            )));
            if i == 100 {
                assert!(queue.push_pointer(OverlayPointerEvent::new(
                    OverlayPointerKind::LeftDown,
                    200,
                    200,
                    0
                )));
            } else if i == 250 {
                assert!(queue.push_pointer(OverlayPointerEvent::new(
                    OverlayPointerKind::LeftUp,
                    350,
                    200,
                    0
                )));
            } else if i == 400 {
                assert!(queue.push_pointer(OverlayPointerEvent::new(
                    OverlayPointerKind::Wheel,
                    500,
                    200,
                    120
                )));
            }
        }

        let mut out = Vec::new();
        queue.drain_pointers(128, &mut out);
        assert_eq!(
            out,
            vec![
                OverlayPointerEvent::new(OverlayPointerKind::LeftDown, 200, 200, 0),
                OverlayPointerEvent::new(OverlayPointerKind::LeftUp, 350, 200, 0),
                OverlayPointerEvent::new(OverlayPointerKind::Wheel, 500, 200, 120),
                OverlayPointerEvent::new(OverlayPointerKind::Move, 599, 249, 0),
            ],
            "all discrete clicks/wheel must stay FIFO and 500 moves must coalesce into the single latest Move"
        );

        // Zero backlog on the next drain!
        queue.drain_pointers(128, &mut out);
        assert!(out.is_empty(), "coalesced moves must leave zero backlog");

        // Tight max budget reserves 1 slot for pending move without dropping discrete events.
        assert!(queue.push_pointer(OverlayPointerEvent::new(
            OverlayPointerKind::LeftDown,
            10,
            20,
            0
        )));
        assert!(queue.push_pointer(OverlayPointerEvent::new(
            OverlayPointerKind::LeftUp,
            10,
            20,
            0
        )));
        assert!(queue.push_pointer(OverlayPointerEvent::new(
            OverlayPointerKind::Move,
            -40,
            999,
            0
        )));
        queue.drain_pointers(2, &mut out);
        assert_eq!(
            out,
            vec![
                OverlayPointerEvent::new(OverlayPointerKind::LeftDown, 10, 20, 0),
                OverlayPointerEvent::new(OverlayPointerKind::Move, -40, 999, 0),
            ]
        );
        queue.drain_pointers(2, &mut out);
        assert_eq!(
            out,
            vec![OverlayPointerEvent::new(OverlayPointerKind::LeftUp, 10, 20, 0)]
        );
        queue.drain_pointers(2, &mut out);
        assert!(out.is_empty());

        // Client-to-viewport scaling handles DPI/stretch mismatches, identical sizes, and 0x0 minimized windows.
        assert_eq!(scale_client_to_viewport(960, 540, 1920, 1080, 1920, 1080), (960, 540));
        assert_eq!(scale_client_to_viewport(960, 540, 1920, 1080, 2560, 1440), (1280, 720));
        assert_eq!(scale_client_to_viewport(1280, 720, 2560, 1440, 1920, 1080), (960, 540));
        assert_eq!(scale_client_to_viewport(-12, 88, 0, 0, 2560, 1440), (-12, 88));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn win32_dx12_dlls_are_resolvable_dynamically() {
        let avail = win32_dx12::probe_dll_availability();
        assert!(avail.d3d12_loaded_or_found);
        assert!(avail.dxgi_loaded_or_found);
        assert!(avail.has_d3d12_create_device);
        assert!(avail.has_create_dxgi_factory1);
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn win32_dx12_custom_mesh_and_compute_pipelines_compile_and_create() {
        if let Some((compute_ok, graphics_ok)) = win32_dx12::selftest_dx12_custom_mesh_pipelines() {
            assert!(
                compute_ok,
                "CreateComputePipelineState must accept TIER2_DEFORM_DXIL_BYTES with matching Compute Root Signature"
            );
            assert!(
                graphics_ok,
                "CreateGraphicsPipelineState must accept 3D custom mesh HLSL + D32_FLOAT depth format"
            );
        }
    }

    #[test]
    fn key_ring_mpsc_4_producers_1_consumer_zero_lost_or_corrupted_events() {
        use std::sync::Arc;

        let ring = Arc::new(OverlayKeyRing::new());
        let producers_done = Arc::new(AtomicU32::new(0));
        const NUM_PRODUCERS: u32 = 4;
        const EVENTS_PER_PRODUCER: u32 = 2_000;

        let mut threads = Vec::new();
        for tid in 0..NUM_PRODUCERS {
            let r = Arc::clone(&ring);
            let done = Arc::clone(&producers_done);
            threads.push(std::thread::spawn(move || {
                for seq in 0..EVENTS_PER_PRODUCER {
                    // Encode (tid, seq) uniquely into vk + modifiers so any corruption is detected.
                    let vk = (tid << 16) | seq;
                    let ev = OverlayKeyEvent::with_modifiers(
                        vk,
                        (seq & 1) == 0,
                        (seq & 2) != 0,
                        (tid as u8) & 0x07,
                    );
                    while !r.push(ev) {
                        std::thread::yield_now();
                    }
                }
                done.fetch_add(1, Ordering::Release);
            }));
        }

        let mut seen = vec![vec![false; EVENTS_PER_PRODUCER as usize]; NUM_PRODUCERS as usize];
        let mut received = 0usize;
        let expected_total = (NUM_PRODUCERS * EVENTS_PER_PRODUCER) as usize;

        while received < expected_total {
            if let Some(ev) = ring.pop() {
                assert!(!ev.focus_lost);
                let tid = (ev.vk >> 16) as usize;
                let seq = (ev.vk & 0xFFFF) as usize;
                assert!(tid < NUM_PRODUCERS as usize, "corrupted tid {tid}");
                assert!(seq < EVENTS_PER_PRODUCER as usize, "corrupted seq {seq}");
                assert_eq!(ev.is_down, (seq & 1) == 0);
                assert_eq!(ev.was_down, (seq & 2) != 0);
                assert_eq!(ev.modifiers, (tid as u8) & 0x07);
                assert!(
                    !seen[tid][seq],
                    "duplicate event delivered for tid={tid} seq={seq}"
                );
                seen[tid][seq] = true;
                received += 1;
            } else if producers_done.load(Ordering::Acquire) == NUM_PRODUCERS {
                // One final drain attempt after all producers finished.
                if ring.pop().is_none() {
                    break;
                }
            } else {
                std::thread::yield_now();
            }
        }

        for h in threads {
            h.join().expect("producer thread completes");
        }
        assert_eq!(received, expected_total, "zero key events may be lost");
        assert!(ring.pop().is_none());
    }

    #[test]
    fn overlay_frame_queue_spmc_survives_seh_fault_without_lockout() {
        let queue = OverlayFrameQueue::new();
        let mut draw = OverlayDrawList::default();
        draw.clear_for_tick(11, 640, 360);
        draw.push_filled_rect(0.0, 0.0, 20.0, 20.0, OverlayColor::ACCENT);
        assert!(queue.publish_draw_list(&draw));

        let guard = queue.acquire_draw_list();
        queue.record_present_consumed(&guard);
        assert_eq!(queue.active_readers_total(), 1);
        let cmd_count = guard.commands.len();

        #[allow(unsafe_code)]
        let seh_res = crate::seh::try_seh(|| {
            #[cfg(target_os = "windows")]
            {
                let bad = 0x10usize as *const u64;
                let _ = unsafe { core::ptr::read_volatile(bad) };
            }
            cmd_count
        });
        drop(guard);

        #[cfg(target_os = "windows")]
        assert!(seh_res.is_err());
        #[cfg(not(target_os = "windows"))]
        assert_eq!(seh_res, Ok(1));

        // Reader count returns to 0 and subsequent publishes & consumes continue without lockout!
        assert_eq!(queue.active_readers_total(), 0);
        draw.clear_for_tick(12, 640, 360);
        draw.push_filled_rect(10.0, 10.0, 40.0, 40.0, OverlayColor::GREEN);
        assert!(queue.publish_draw_list(&draw));
        let tick = queue.consume_draw_list(|dl, fresh| {
            assert!(fresh);
            dl.tick
        });
        assert_eq!(tick, Some(12));
        assert_eq!(queue.active_readers_total(), 0);
    }
}

#[cfg(all(test, target_os = "windows"))]
#[test]
fn inspect_gpu_readback_samples_bc1_and_keeps_nearest_part() {
    let triangle = |depth: f32, color: u16| {
        let [lo, hi] = color.to_le_bytes();
        InspectPart {
            vertices: [[-0.8, depth, -0.8], [0.8, depth, -0.8], [0.0, depth, 0.8]]
                .map(|pos| InspectVertex { pos, normal: [0.0, -1.0, 0.0], uv: [0.5; 2] })
                .to_vec(),
            indices: vec![0, 1, 2],
            diffuse: vec![lo, hi, 0, 0, 0, 0, 0, 0],
            width: 4,
            height: 4,
            dxgi: 71,
        }
    };
    let mesh = InspectMesh { id: 1, parts: vec![triangle(-0.2, 0xf800), triangle(0.2, 0x07e0)] };
    let pixels = inspect_readback(&mesh, 0.0, 65).expect("DX12 inspection readback");
    let mid = (32 * 65 + 32) * 4;
    assert!(pixels[mid] > 120 && pixels[mid + 1] == 0 && pixels[mid + 3] == 255);
    assert_eq!(&pixels[..4], &[0; 4]);
    let back = inspect_readback(&mesh, std::f32::consts::PI, 65).unwrap();
    assert!(back[mid + 1] > 80 && back[mid] == 0);
}
