//! wgpu viewport renderer. Each pane renders offscreen (4× MSAA + depth) into
//! a texture that egui shows as an image, so 3D never fights the UI pass.
//!
//! Lines are instanced screen-space quads, so widths are real pixels on every
//! GPU (wgpu's native lines are 1px only).

use bytemuck::{Pod, Zeroable};
use eframe::egui;
use eframe::wgpu::{self, util::DeviceExt};
use glam::Mat4;

pub const SAMPLES: u32 = 4;
const COLOR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct MeshVertex {
    pub pos: [f32; 3],
    pub normal: [f32; 3],
    /// Base face color (tinted for selected/hovered solids).
    pub color: [f32; 3],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Debug)]
pub struct Segment {
    pub a: [f32; 3],
    pub width: f32,
    pub b: [f32; 3],
    /// Extra depth bias toward the camera (silhouettes sit exactly on the
    /// surface at grazing angles and would otherwise hide in it).
    pub bias: f32,
    pub color: [f32; 4],
}

impl Segment {
    pub fn new(a: [f32; 3], b: [f32; 3], color: [f32; 4], width: f32) -> Self {
        Self { a, width, b, bias: 0.0, color }
    }

    pub fn with_bias(mut self, bias: f32) -> Self {
        self.bias = bias;
        self
    }
}

pub fn polyline(out: &mut Vec<Segment>, pts: &[[f32; 3]], color: [f32; 4], width: f32) {
    for w in pts.windows(2) {
        out.push(Segment::new(w[0], w[1], color, width));
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Uniforms {
    view_proj: [[f32; 4]; 4],
    /// xyz: eye position (perspective) or view direction toward eye (ortho); w: 1 = perspective.
    eye: [f32; 4],
    face: [f32; 4],
    /// x, y: target size in physical px; z: line depth bias; w: pixels per point.
    viewport: [f32; 4],
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DisplayMode {
    Wireframe,
    Shaded,
    XRay,
}

/// Geometry shared by all panes, rebuilt when the document or selection changes.
#[derive(Default)]
pub struct SceneData {
    pub vertices: Vec<MeshVertex>,
    pub indices: Vec<u32>,
    pub lines: Vec<Segment>,
    /// Curved-surface triangles, for per-view silhouettes.
    pub silhouette: Vec<SilTri>,
}

/// A triangle of a curved surface with its smooth vertex normals. The
/// silhouette runs where the normal turns edge-on to the viewer, found by
/// interpolating inside each triangle.
#[derive(Clone, Copy, Debug)]
pub struct SilTri {
    pub p: [[f32; 3]; 3],
    pub n: [[f32; 3]; 3],
    pub color: [f32; 4],
    pub width: f32,
}

struct SceneBuffers {
    vbuf: Option<wgpu::Buffer>,
    ibuf: Option<wgpu::Buffer>,
    index_count: u32,
    lines: Option<wgpu::Buffer>,
    line_count: u32,
}

struct Target {
    size: [u32; 2],
    msaa: wgpu::TextureView,
    depth: wgpu::TextureView,
    resolve: wgpu::TextureView,
    /// The resolved image itself, kept so it can be read back (`read_pane`).
    resolve_tex: wgpu::Texture,
    texture_id: egui::TextureId,
}

struct Pane {
    uniform: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    target: Option<Target>,
    grid: GrowBuffer,
    silhouette: GrowBuffer,
    overlay: GrowBuffer,
}

/// Instance buffer that grows as needed.
struct GrowBuffer {
    buf: Option<wgpu::Buffer>,
    cap: u64,
    count: u32,
}

impl GrowBuffer {
    fn new() -> Self {
        Self { buf: None, cap: 0, count: 0 }
    }

    fn write(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, data: &[Segment]) {
        self.count = data.len() as u32;
        if data.is_empty() {
            return;
        }
        let bytes: &[u8] = bytemuck::cast_slice(data);
        if self.buf.is_none() || (bytes.len() as u64) > self.cap {
            let cap = (bytes.len() as u64).next_power_of_two().max(4096);
            self.buf = Some(device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("kerf lines"),
                size: cap,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }));
            self.cap = cap;
        }
        queue.write_buffer(self.buf.as_ref().unwrap(), 0, bytes);
    }
}

pub struct Renderer {
    mesh_opaque: wgpu::RenderPipeline,
    mesh_xray: wgpu::RenderPipeline,
    lines_depth: wgpu::RenderPipeline,
    lines_top: wgpu::RenderPipeline,
    bind_layout: wgpu::BindGroupLayout,
    scene: SceneBuffers,
    panes: Vec<Pane>,
}

pub struct PaneFrame<'a> {
    pub size_px: [u32; 2],
    pub pixels_per_point: f32,
    pub view_proj: Mat4,
    pub eye: [f32; 4],
    pub mode: DisplayMode,
    pub grid: &'a [Segment],
    /// Silhouette outlines of curved solids for this view (depth-tested like edges).
    pub silhouette: &'a [Segment],
    pub overlay: &'a [Segment],
}

impl Renderer {
    pub fn new(device: &wgpu::Device) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("kerf shader"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let bind_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("kerf uniforms"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("kerf layout"),
            bind_group_layouts: &[Some(&bind_layout)],
            immediate_size: 0,
        });

        let blend = Some(wgpu::BlendState::ALPHA_BLENDING);
        let color_target = [Some(wgpu::ColorTargetState {
            format: COLOR_FORMAT,
            blend,
            write_mask: wgpu::ColorWrites::ALL,
        })];
        let depth = |write: bool, compare: wgpu::CompareFunction| {
            Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(write),
                depth_compare: Some(compare),
                stencil: Default::default(),
                bias: Default::default(),
            })
        };
        let msaa = wgpu::MultisampleState { count: SAMPLES, ..Default::default() };

        let mesh_layout = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<MeshVertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3, 2 => Float32x3],
        };
        let mesh_pipeline = |label: &str, frag: &str, write: bool| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_mesh"),
                    compilation_options: Default::default(),
                    buffers: &[Some(mesh_layout.clone())],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(frag),
                    compilation_options: Default::default(),
                    targets: &color_target,
                }),
                primitive: wgpu::PrimitiveState { cull_mode: None, ..Default::default() },
                // Faces are pushed back a touch, more where they're steep
                // (polygon offset), so edges drawn on them win the depth test
                // with only a tiny pull of their own. A big pull on the lines
                // instead lets hidden edges poke through near corners.
                depth_stencil: depth(write, wgpu::CompareFunction::LessEqual).map(|mut d| {
                    d.bias = wgpu::DepthBiasState { constant: 2, slope_scale: 1.5, clamp: 0.0 };
                    d
                }),
                multisample: msaa,
                multiview_mask: None,
                cache: None,
            })
        };

        let line_layout = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Segment>() as u64,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32, 2 => Float32x3, 3 => Float32, 4 => Float32x4],
        };
        let line_pipeline = |label: &str, compare: wgpu::CompareFunction| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_line"),
                    compilation_options: Default::default(),
                    buffers: &[Some(line_layout.clone())],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs_line"),
                    compilation_options: Default::default(),
                    targets: &color_target,
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: depth(false, compare),
                multisample: msaa,
                multiview_mask: None,
                cache: None,
            })
        };

        Self {
            mesh_opaque: mesh_pipeline("mesh opaque", "fs_mesh", true),
            mesh_xray: mesh_pipeline("mesh xray", "fs_mesh_xray", false),
            lines_depth: line_pipeline("lines depth", wgpu::CompareFunction::LessEqual),
            lines_top: line_pipeline("lines top", wgpu::CompareFunction::Always),
            bind_layout,
            scene: SceneBuffers { vbuf: None, ibuf: None, index_count: 0, lines: None, line_count: 0 },
            panes: Vec::new(),
        }
    }

    pub fn set_scene(&mut self, device: &wgpu::Device, data: &SceneData) {
        let make = |label, contents: &[u8], usage| {
            (!contents.is_empty()).then(|| {
                device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some(label), contents, usage })
            })
        };
        self.scene.vbuf = make("scene vertices", bytemuck::cast_slice(&data.vertices), wgpu::BufferUsages::VERTEX);
        self.scene.ibuf = make("scene indices", bytemuck::cast_slice(&data.indices), wgpu::BufferUsages::INDEX);
        self.scene.index_count = data.indices.len() as u32;
        self.scene.lines = make("scene lines", bytemuck::cast_slice(&data.lines), wgpu::BufferUsages::VERTEX);
        self.scene.line_count = data.lines.len() as u32;
    }

    /// Read back pane `index`'s last render as RGBA rows (width, height, pixels).
    /// Blocks until the GPU is done; for off-screen renders (`kerf look --fit`).
    pub fn read_pane(&self, device: &wgpu::Device, queue: &wgpu::Queue, index: usize) -> Option<(u32, u32, Vec<u8>)> {
        let t = self.panes.get(index)?.target.as_ref()?;
        let [w, h] = t.size;
        let row = (w * 4).div_ceil(256) * 256;
        let buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("pane readback"),
            size: (row * h) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo { texture: &t.resolve_tex, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
            wgpu::TexelCopyBufferInfo {
                buffer: &buf,
                layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: Some(h) },
            },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
        queue.submit([encoder.finish()]);
        let slice = buf.slice(..);
        slice.map_async(wgpu::MapMode::Read, |_| {});
        device.poll(wgpu::PollType::wait_indefinitely()).ok()?;
        let data = slice.get_mapped_range().ok()?;
        let mut out = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h as usize {
            out.extend_from_slice(&data[y * row as usize..y * row as usize + (w * 4) as usize]);
        }
        drop(data);
        buf.unmap();
        Some((w, h, out))
    }

    /// The texture from the last render of pane `index`.
    pub fn texture_for(&self, index: usize) -> Option<egui::TextureId> {
        self.panes.get(index)?.target.as_ref().map(|t| t.texture_id)
    }

    /// Render pane `index` and return the egui texture showing it.
    pub fn render_pane(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        egui_renderer: &mut egui_wgpu::Renderer,
        index: usize,
        f: &PaneFrame,
    ) -> egui::TextureId {
        while self.panes.len() <= index {
            let uniform = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("pane uniforms"),
                size: std::mem::size_of::<Uniforms>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("pane bind group"),
                layout: &self.bind_layout,
                entries: &[wgpu::BindGroupEntry { binding: 0, resource: uniform.as_entire_binding() }],
            });
            self.panes.push(Pane { uniform, bind_group, target: None, grid: GrowBuffer::new(), silhouette: GrowBuffer::new(), overlay: GrowBuffer::new() });
        }
        let size = [f.size_px[0].max(1), f.size_px[1].max(1)];
        let pane = &mut self.panes[index];

        if pane.target.as_ref().is_none_or(|t| t.size != size) {
            let tex = |label, format, samples, usage| {
                device
                    .create_texture(&wgpu::TextureDescriptor {
                        label: Some(label),
                        size: wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 },
                        mip_level_count: 1,
                        sample_count: samples,
                        dimension: wgpu::TextureDimension::D2,
                        format,
                        usage,
                        view_formats: &[],
                    })
                    .create_view(&Default::default())
            };
            let msaa = tex("pane msaa", COLOR_FORMAT, SAMPLES, wgpu::TextureUsages::RENDER_ATTACHMENT);
            let depth = tex("pane depth", DEPTH_FORMAT, SAMPLES, wgpu::TextureUsages::RENDER_ATTACHMENT);
            let resolve_tex = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("pane color"),
                size: wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: COLOR_FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            });
            let resolve = resolve_tex.create_view(&Default::default());
            let texture_id = match pane.target.take() {
                Some(old) => {
                    egui_renderer.update_egui_texture_from_wgpu_texture(
                        device,
                        &resolve,
                        wgpu::FilterMode::Nearest,
                        old.texture_id,
                    );
                    old.texture_id
                }
                None => egui_renderer.register_native_texture(device, &resolve, wgpu::FilterMode::Nearest),
            };
            pane.target = Some(Target { size, msaa, depth, resolve, resolve_tex, texture_id });
        }

        let persp = f.eye[3] > 0.5;
        let uniforms = Uniforms {
            view_proj: f.view_proj.to_cols_array_2d(),
            eye: f.eye,
            face: crate::theme::FACE,
            viewport: [size[0] as f32, size[1] as f32, if persp { 1.0e-6 } else { 5.0e-7 }, f.pixels_per_point],
        };
        queue.write_buffer(&pane.uniform, 0, bytemuck::bytes_of(&uniforms));
        pane.grid.write(device, queue, f.grid);
        pane.silhouette.write(device, queue, f.silhouette);
        pane.overlay.write(device, queue, f.overlay);

        let target = pane.target.as_ref().unwrap();
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let bg = crate::theme::VIEWPORT_BG;
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("pane"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &target.msaa,
                    depth_slice: None,
                    resolve_target: Some(&target.resolve),
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: bg.r() as f64 / 255.0,
                            g: bg.g() as f64 / 255.0,
                            b: bg.b() as f64 / 255.0,
                            a: 1.0,
                        }),
                        store: wgpu::StoreOp::Discard,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &target.depth,
                    depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(1.0), store: wgpu::StoreOp::Discard }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_bind_group(0, &pane.bind_group, &[]);

            let draw_lines = |pass: &mut wgpu::RenderPass, buf: Option<&wgpu::Buffer>, n: u32| {
                if let (Some(b), true) = (buf, n > 0) {
                    pass.set_vertex_buffer(0, b.slice(..));
                    pass.draw(0..6, 0..n);
                }
            };

            // Grid: depth-tested against nothing yet, never writes depth.
            pass.set_pipeline(&self.lines_depth);
            draw_lines(&mut pass, pane.grid.buf.as_ref(), pane.grid.count);

            let draw_mesh = |pass: &mut wgpu::RenderPass, pipeline| {
                if let (Some(v), Some(i)) = (&self.scene.vbuf, &self.scene.ibuf) {
                    pass.set_pipeline(pipeline);
                    pass.set_vertex_buffer(0, v.slice(..));
                    pass.set_index_buffer(i.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(0..self.scene.index_count, 0, 0..1);
                }
            };
            match f.mode {
                DisplayMode::Shaded => {
                    draw_mesh(&mut pass, &self.mesh_opaque);
                    pass.set_pipeline(&self.lines_depth);
                }
                DisplayMode::XRay => {
                    draw_mesh(&mut pass, &self.mesh_xray);
                    pass.set_pipeline(&self.lines_top);
                }
                DisplayMode::Wireframe => pass.set_pipeline(&self.lines_top),
            }
            draw_lines(&mut pass, self.scene.lines.as_ref(), self.scene.line_count);
            draw_lines(&mut pass, pane.silhouette.buf.as_ref(), pane.silhouette.count);

            // In-progress drawing, snaps and previews always sit on top.
            pass.set_pipeline(&self.lines_top);
            draw_lines(&mut pass, pane.overlay.buf.as_ref(), pane.overlay.count);
        }
        queue.submit([encoder.finish()]);
        target.texture_id
    }
}

const SHADER: &str = r#"
struct U {
    view_proj: mat4x4<f32>,
    eye: vec4<f32>,
    face: vec4<f32>,
    viewport: vec4<f32>,
};
@group(0) @binding(0) var<uniform> u: U;

struct MeshOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) color: vec3<f32>,
};

@vertex
fn vs_mesh(@location(0) pos: vec3<f32>, @location(1) normal: vec3<f32>, @location(2) color: vec3<f32>) -> MeshOut {
    var o: MeshOut;
    o.clip = u.view_proj * vec4<f32>(pos, 1.0);
    o.world = pos;
    o.normal = normal;
    o.color = color;
    return o;
}

fn shade(world: vec3<f32>, normal: vec3<f32>, base: vec3<f32>) -> vec3<f32> {
    var to_eye = u.eye.xyz;
    if (u.eye.w > 0.5) { to_eye = u.eye.xyz - world; }
    let v = normalize(to_eye);
    // Two-sided: light whichever side of the face we're looking at, so a
    // flipped normal never shows as a dark face.
    var n = normalize(normal);
    if (dot(n, v) < 0.0) { n = -n; }
    // Headlight plus a soft key from above-left so faces read distinctly.
    let head = abs(dot(n, v));
    let key = max(dot(n, normalize(vec3<f32>(-0.35, -0.5, 0.8))), 0.0);
    let k = 0.62 + 0.26 * head + 0.14 * key;
    return base * k;
}

@fragment
fn fs_mesh(i: MeshOut) -> @location(0) vec4<f32> {
    return vec4<f32>(shade(i.world, i.normal, i.color), 1.0);
}

@fragment
fn fs_mesh_xray(i: MeshOut) -> @location(0) vec4<f32> {
    return vec4<f32>(shade(i.world, i.normal, i.color), 0.28);
}

struct LineOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) color: vec4<f32>,
};

// Clip a segment end against the near plane (w > eps) so perspective grids
// crossing behind the camera don't explode.
fn clip_near(p: vec4<f32>, q: vec4<f32>) -> vec4<f32> {
    let eps = 1e-5;
    if (p.w >= eps) { return p; }
    let t = (eps - p.w) / (q.w - p.w);
    return mix(p, q, t);
}

@vertex
fn vs_line(
    @builtin(vertex_index) vi: u32,
    @location(0) a: vec3<f32>,
    @location(1) width: f32,
    @location(2) b: vec3<f32>,
    @location(3) bias: f32,
    @location(4) color: vec4<f32>,
) -> LineOut {
    var ends = array<f32, 6>(0.0, 0.0, 1.0, 0.0, 1.0, 1.0);
    var sides = array<f32, 6>(-1.0, 1.0, 1.0, -1.0, 1.0, -1.0);
    let end = ends[vi];
    let side = sides[vi];

    let ca0 = u.view_proj * vec4<f32>(a, 1.0);
    let cb0 = u.view_proj * vec4<f32>(b, 1.0);
    var o: LineOut;
    o.color = color;
    if (ca0.w < 1e-5 && cb0.w < 1e-5) {
        o.clip = vec4<f32>(2.0, 2.0, 2.0, 1.0);
        return o;
    }
    let ca = clip_near(ca0, cb0);
    let cb = clip_near(cb0, ca0);

    let res = u.viewport.xy;
    let sa = ca.xy / ca.w * res;
    let sb = cb.xy / cb.w * res;
    var dir = sb - sa;
    if (dot(dir, dir) < 1e-8) { dir = vec2<f32>(1.0, 0.0); }
    dir = normalize(dir);
    let nrm = vec2<f32>(-dir.y, dir.x);
    // Width in logical px -> physical px; +0.5 px of feather for MSAA coverage.
    let w = width * u.viewport.w * 0.5 + 0.25;
    let along = select(-1.0, 1.0, end > 0.5);
    let offset_px = nrm * side * w + dir * along * w * 0.5;

    var p = select(ca, cb, end > 0.5);
    p = vec4<f32>(p.xy + offset_px / res * 2.0 * p.w, p.z - (u.viewport.z + bias) * p.w, p.w);
    o.clip = p;
    return o;
}

@fragment
fn fs_line(i: LineOut) -> @location(0) vec4<f32> {
    return i.color;
}
"#;
