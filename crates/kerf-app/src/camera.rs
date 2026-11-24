//! Viewport cameras. Ortho views look down a world axis; Perspective orbits.

use glam::{DMat4, DVec2, DVec3, DVec4, Mat4};

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ViewKind {
    Top,
    Front,
    Right,
    Perspective,
}

impl ViewKind {
    pub const ALL: [ViewKind; 4] = [ViewKind::Top, ViewKind::Front, ViewKind::Right, ViewKind::Perspective];

    pub fn label(self) -> &'static str {
        match self {
            ViewKind::Top => "Top",
            ViewKind::Front => "Front",
            ViewKind::Right => "Right",
            ViewKind::Perspective => "Perspective",
        }
    }

    /// Normal of the construction plane you draw on in this view.
    pub fn plane_normal(self) -> DVec3 {
        match self {
            ViewKind::Top | ViewKind::Perspective => DVec3::Z,
            ViewKind::Front => DVec3::NEG_Y,
            ViewKind::Right => DVec3::X,
        }
    }

    /// In-plane (right, up) axes, used for grids and plane-aligned shapes.
    pub fn plane_axes(self) -> (DVec3, DVec3) {
        match self {
            ViewKind::Top | ViewKind::Perspective => (DVec3::X, DVec3::Y),
            ViewKind::Front => (DVec3::X, DVec3::Z),
            ViewKind::Right => (DVec3::Y, DVec3::Z),
        }
    }
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Camera {
    pub kind: ViewKind,
    pub target: DVec3,
    /// Ortho: world units per logical pixel. Perspective: unused.
    pub scale: f64,
    /// Perspective orbit.
    pub distance: f64,
    pub yaw: f64,
    pub pitch: f64,
}

pub const FOV_Y: f64 = 35.0_f64.to_radians();

impl Camera {
    pub fn new(kind: ViewKind) -> Self {
        Self {
            kind,
            target: DVec3::ZERO,
            scale: 0.1,
            distance: 160.0,
            yaw: (-55.0_f64).to_radians(),
            pitch: 30.0_f64.to_radians(),
        }
    }

    /// Unit vector from target toward the eye.
    pub fn back(&self) -> DVec3 {
        match self.kind {
            ViewKind::Top => DVec3::Z,
            ViewKind::Front => DVec3::NEG_Y,
            ViewKind::Right => DVec3::X,
            ViewKind::Perspective => {
                let (sy, cy) = self.yaw.sin_cos();
                let (sp, cp) = self.pitch.sin_cos();
                DVec3::new(cp * cy, cp * sy, sp)
            }
        }
    }

    pub fn up(&self) -> DVec3 {
        match self.kind {
            ViewKind::Top => DVec3::Y,
            _ => DVec3::Z,
        }
    }

    pub fn is_ortho(&self) -> bool {
        self.kind != ViewKind::Perspective
    }

    pub fn eye(&self) -> DVec3 {
        let d = if self.is_ortho() { 1.0e4 } else { self.distance };
        self.target + self.back() * d
    }

    /// Right and up vectors in screen space.
    pub fn screen_axes(&self) -> (DVec3, DVec3) {
        let back = self.back();
        let right = self.up().cross(back).normalize();
        (right, back.cross(right))
    }

    pub fn view_proj(&self, size: DVec2) -> DMat4 {
        let aspect = (size.x / size.y.max(1.0)).max(1e-3);
        let view = look_at_rh(self.eye(), self.target, self.up());
        let proj = if self.is_ortho() {
            let hw = size.x * 0.5 * self.scale;
            let hh = size.y * 0.5 * self.scale;
            orthographic_rh(-hw, hw, -hh, hh, 1.0, 2.0e4)
        } else {
            let near = (self.distance * 0.005).max(1e-3);
            perspective_rh(FOV_Y, aspect, near, self.distance * 200.0)
        };
        proj * view
    }

    pub fn view_proj_f32(&self, size: DVec2) -> Mat4 {
        self.view_proj(size).as_mat4()
    }

    /// World ray (origin, dir) through a pixel position relative to the pane's top-left.
    pub fn ray(&self, px: DVec2, size: DVec2) -> (DVec3, DVec3) {
        let ndc = DVec2::new(px.x / size.x * 2.0 - 1.0, 1.0 - px.y / size.y * 2.0);
        let inv = self.view_proj(size).inverse();
        let a = inv * DVec4::new(ndc.x, ndc.y, 0.0, 1.0);
        let b = inv * DVec4::new(ndc.x, ndc.y, 1.0, 1.0);
        let (a, b) = (a.truncate() / a.w, b.truncate() / b.w);
        (a, (b - a).normalize())
    }

    /// Project a world point to pane pixels. None if behind the camera.
    pub fn project(&self, p: DVec3, size: DVec2) -> Option<DVec2> {
        let c = self.view_proj(size) * p.extend(1.0);
        if c.w <= 1e-9 {
            return None;
        }
        let n = c.truncate() / c.w;
        Some(DVec2::new((n.x + 1.0) * 0.5 * size.x, (1.0 - n.y) * 0.5 * size.y))
    }

    /// Where a pixel hits this view's construction plane through the origin.
    pub fn plane_point(&self, px: DVec2, size: DVec2) -> Option<DVec3> {
        self.plane_point_at(px, size, DVec3::ZERO)
    }

    /// Where a pixel hits the construction plane moved to pass through `origin`.
    pub fn plane_point_at(&self, px: DVec2, size: DVec2, origin: DVec3) -> Option<DVec3> {
        let (o, d) = self.ray(px, size);
        let n = self.kind.plane_normal();
        let denom = d.dot(n);
        if denom.abs() < 1e-9 {
            return None;
        }
        let t = (origin - o).dot(n) / denom;
        (t > 0.0 || self.is_ortho()).then(|| o + d * t)
    }

    /// World units covered by one logical pixel near the target.
    pub fn units_per_pixel(&self, size: DVec2) -> f64 {
        if self.is_ortho() {
            self.scale
        } else {
            2.0 * self.distance * (FOV_Y * 0.5).tan() / size.y.max(1.0)
        }
    }

    pub fn pan_pixels(&mut self, delta: DVec2, size: DVec2) {
        let (r, u) = self.screen_axes();
        let k = self.units_per_pixel(size);
        self.target += (-r * delta.x + u * delta.y) * k;
    }

    pub fn orbit(&mut self, delta: DVec2) {
        self.yaw -= delta.x * 0.008;
        self.pitch = (self.pitch + delta.y * 0.008).clamp(-1.55, 1.55);
    }

    /// Zoom by `factor` (>1 zooms in) keeping the point under the cursor fixed.
    pub fn zoom_at(&mut self, factor: f64, px: DVec2, size: DVec2) {
        let factor = factor.clamp(0.2, 5.0);
        if self.is_ortho() {
            let before = self.ray(px, size).0;
            self.scale = (self.scale / factor).clamp(1e-5, 1e3);
            let after = self.ray(px, size).0;
            self.target += before - after;
        } else {
            // Dolly toward the point under the cursor on the ground, or the target.
            let (o, d) = self.ray(px, size);
            let hit = if d.z.abs() > 1e-6 && -o.z / d.z > 0.0 { o + d * (-o.z / d.z) } else { self.target };
            let new_distance = (self.distance / factor).clamp(1e-2, 1e6);
            let k = 1.0 - new_distance / self.distance;
            // Move the target part of the way toward the hit so zoom feels anchored.
            self.target += (hit - self.target) * k.clamp(-1.0, 1.0) * 0.6;
            self.distance = new_distance;
        }
    }

    pub fn fit(&mut self, min: DVec3, max: DVec3, size: DVec2) {
        let center = (min + max) * 0.5;
        let radius = ((max - min).length() * 0.5).max(1.0);
        self.target = center;
        if self.is_ortho() {
            let (r, u) = self.screen_axes();
            let corners = (0..8).map(|i| {
                DVec3::new(
                    if i & 1 == 0 { min.x } else { max.x },
                    if i & 2 == 0 { min.y } else { max.y },
                    if i & 4 == 0 { min.z } else { max.z },
                ) - center
            });
            let (mut w, mut h) = (1e-3_f64, 1e-3_f64);
            for c in corners {
                w = w.max(c.dot(r).abs());
                h = h.max(c.dot(u).abs());
            }
            self.scale = (w * 2.0 / size.x).max(h * 2.0 / size.y) * 1.25;
        } else {
            let aspect = size.x / size.y.max(1.0);
            let half = (FOV_Y * 0.5).tan().min((FOV_Y * 0.5).tan() * aspect);
            self.distance = radius / half * 1.15;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn top_view_center_hits_origin() {
        let c = Camera::new(ViewKind::Top);
        let size = DVec2::new(800.0, 600.0);
        let p = c.plane_point(size * 0.5, size).unwrap();
        assert!(p.length() < 1e-6);
        let s = c.project(DVec3::new(10.0, 0.0, 0.0), size).unwrap();
        assert!((s.x - (400.0 + 10.0 / c.scale)).abs() < 1e-6);
    }

    #[test]
    fn front_view_up_is_z() {
        let c = Camera::new(ViewKind::Front);
        let size = DVec2::new(800.0, 600.0);
        let s = c.project(DVec3::new(0.0, 0.0, 10.0), size).unwrap();
        assert!(s.y < 300.0);
        let s = c.project(DVec3::new(10.0, 0.0, 0.0), size).unwrap();
        assert!(s.x > 400.0);
    }

    #[test]
    fn right_view_x_points_at_viewer() {
        let c = Camera::new(ViewKind::Right);
        let size = DVec2::new(800.0, 600.0);
        let s = c.project(DVec3::new(0.0, 10.0, 0.0), size).unwrap();
        assert!(s.x > 400.0, "+Y should be screen-right in Right view");
    }
}

// Right-handed, depth 0..1 (wgpu) matrices.

fn look_at_rh(eye: DVec3, center: DVec3, up: DVec3) -> DMat4 {
    let f = (center - eye).normalize();
    let s = f.cross(up).normalize();
    let u = s.cross(f);
    DMat4::from_cols(
        DVec4::new(s.x, u.x, -f.x, 0.0),
        DVec4::new(s.y, u.y, -f.y, 0.0),
        DVec4::new(s.z, u.z, -f.z, 0.0),
        DVec4::new(-s.dot(eye), -u.dot(eye), f.dot(eye), 1.0),
    )
}

fn perspective_rh(fov_y: f64, aspect: f64, near: f64, far: f64) -> DMat4 {
    let h = 1.0 / (fov_y * 0.5).tan();
    let w = h / aspect;
    let r = far / (near - far);
    DMat4::from_cols(
        DVec4::new(w, 0.0, 0.0, 0.0),
        DVec4::new(0.0, h, 0.0, 0.0),
        DVec4::new(0.0, 0.0, r, -1.0),
        DVec4::new(0.0, 0.0, r * near, 0.0),
    )
}

fn orthographic_rh(l: f64, r: f64, b: f64, t: f64, near: f64, far: f64) -> DMat4 {
    let (rw, rh, rd) = (1.0 / (r - l), 1.0 / (t - b), 1.0 / (near - far));
    DMat4::from_cols(
        DVec4::new(2.0 * rw, 0.0, 0.0, 0.0),
        DVec4::new(0.0, 2.0 * rh, 0.0, 0.0),
        DVec4::new(0.0, 0.0, rd, 0.0),
        DVec4::new(-(l + r) * rw, -(t + b) * rh, rd * near, 1.0),
    )
}
