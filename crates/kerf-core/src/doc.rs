//! The document: a flat list of objects. Plain data, cheap to clone, so undo
//! is a snapshot and the file format is just this struct as JSON.

use crate::geom::Curve;
use glam::DVec3;
use serde::{Deserialize, Serialize};

pub type ObjectId = u64;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Document {
    pub version: u32,
    pub next_id: ObjectId,
    pub objects: Vec<Object>,
    /// Markup saved with the file (the app's annotations and Claude's
    /// marks). The app owns its shape; the core just carries it along, so
    /// CLI edits to the file keep it.
    #[serde(default, skip_serializing_if = "serde_json::Value::is_null")]
    pub annotations: serde_json::Value,
    /// The app's views when the file was saved (cameras, layout), restored
    /// on opening it. Carried along like `annotations`.
    #[serde(default, skip_serializing_if = "serde_json::Value::is_null")]
    pub views: serde_json::Value,
    /// Layers, in list order. Files from before layers have none: they read
    /// as one "Default" layer (see `ensure_layers`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub layers: Vec<Layer>,
    /// Where new objects go.
    #[serde(default)]
    pub current_layer: LayerId,
}

pub type LayerId = u64;

/// A named layer: its objects can be hidden or locked together, and draw
/// in its color.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Layer {
    pub id: LayerId,
    pub name: String,
    /// sRGB.
    pub color: [u8; 3],
    #[serde(default = "yes")]
    pub visible: bool,
    #[serde(default)]
    pub locked: bool,
}

fn yes() -> bool {
    true
}

/// The first layer of a new document (and of files from before layers):
/// the usual near-black lines.
pub const DEFAULT_LAYER_COLOR: [u8; 3] = [0x1E, 0x1E, 0x1E];

fn default_layer() -> Layer {
    Layer { id: 1, name: "Default".into(), color: DEFAULT_LAYER_COLOR, visible: true, locked: false }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Object {
    pub id: ObjectId,
    pub name: String,
    pub kind: ObjectKind,
    /// Its layer (0 in files from before layers: the first layer).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub layer: LayerId,
}

fn is_zero(v: &LayerId) -> bool {
    *v == 0
}

pub fn identity_rows() -> [[f64; 4]; 3] {
    [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]]
}

pub fn is_identity_rows(r: &[[f64; 4]; 3]) -> bool {
    *r == identity_rows()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ObjectKind {
    Curve { curve: Curve },
    Solid { recipe: SolidRecipe },
}

/// How a solid was built. The kernel rebuilds B-rep from this on load, so the
/// file stays small and readable. Kerf is direct-modeling: once a solid is
/// made its inputs are gone from the document; the recipe is just storage.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum SolidRecipe {
    Extrude {
        profile: Curve,
        /// Closed curves inside the profile, cut through as holes.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        holes: Vec<Curve>,
        direction: DVec3,
    },
    Sphere {
        center: DVec3,
        radius: f64,
    },
    /// Cone or truncated cone: base circle, axis = base-to-top vector.
    /// `top_radius` 0 is a pointed cone.
    Cone {
        base: DVec3,
        axis: DVec3,
        base_radius: f64,
        top_radius: f64,
    },
    Torus {
        center: DVec3,
        normal: DVec3,
        /// Center of the tube to the torus center.
        major: f64,
        /// Tube radius.
        minor: f64,
    },
    /// A closed profile (with holes) swept around an axis in its plane.
    Revolve {
        profile: Curve,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        holes: Vec<Curve>,
        origin: DVec3,
        axis: DVec3,
        /// Radians; a full turn is 2*pi.
        angle: f64,
    },
    /// A baked union, subtraction or intersection. The input solids are
    /// gone from the document; their recipes live on here so the result
    /// can be rebuilt. Union and intersect combine target and tools alike;
    /// subtract cuts every tool out of the target.
    Boolean {
        operation: BoolOp,
        target: Box<SolidRecipe>,
        tools: Vec<SolidRecipe>,
        /// When the result falls apart into separate solids, each becomes
        /// its own object: this is the centroid of the one it keeps (the
        /// nearest solid is taken, so it survives moves and rotations).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        piece: Option<DVec3>,
    },
    /// A sphere stretched along three perpendicular semi-axes (each a
    /// direction times its radius).
    Ellipsoid {
        center: DVec3,
        axes: [DVec3; 3],
    },
    /// A round tube along a curve. Open paths can taper from `radius` at the
    /// start to `end_radius` at the end and take flat or round caps; closed
    /// paths make a ring with one radius.
    Pipe {
        path: Curve,
        radius: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        end_radius: Option<f64>,
        #[serde(default)]
        cap: PipeCap,
    },
    /// Closed sections swept along a path into a solid (see `sweep`). Each
    /// section is already placed square to the path, through its point in
    /// `at`, in order along it; between sections the shape blends. `up`
    /// fixes which way the sections face (a flat path's plane normal: they
    /// keep their angle to it, so a flat top stays flat); none uses OCC's
    /// corrected Frenet frame.
    Sweep {
        path: Curve,
        sections: Vec<Curve>,
        at: Vec<DVec3>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        up: Option<DVec3>,
        /// One surface fitted through every section (smooth, but it can
        /// bulge past them between sections); else each span between two
        /// sections is blended on its own and the spans joined, so every
        /// section is met exactly.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        smooth: bool,
    },
    /// A smooth solid skinned through closed sections, in order (see `loft`).
    Loft { sections: Vec<Curve> },
    /// Copies of a solid spun around an axis (a polar array), kept as one
    /// object made of separate pieces. Live: change `count` and it re-spaces.
    /// A full turn spaces them evenly; a smaller `angle` puts the first and
    /// last copies at its two ends.
    Array {
        base: Box<SolidRecipe>,
        center: DVec3,
        axis: DVec3,
        count: usize,
        /// Radians: the turn the copies span (2π for all the way around).
        angle: f64,
    },
    /// A flat closed drawing rolled onto a tube as a cutter (see `wrap`):
    /// `depth` deep from the outer `radius`, square to the wall.
    Wrap {
        profile: Curve,
        center: DVec3,
        axis: DVec3,
        front: DVec3,
        side: DVec3,
        radius: f64,
        depth: f64,
        /// Radians around the axis from `front` where the drawing's left
        /// edge lands (0: the front).
        #[serde(default)]
        angle: f64,
        /// A left edge shared with shapes wrapped together (across from
        /// `center`); none: the profile's own.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        left: Option<f64>,
    },
    /// A flat closed drawing wrapped onto the tube a closed outline (lines
    /// and arcs) stands for: the outline run along `axis`. Across the
    /// drawing is distance along the outline from 0 (where a line from its
    /// middle toward `front` last crosses it) plus `shift` of the way
    /// around, going counter-clockwise about `front × across`; `depth` in
    /// from the wall, square to it.
    WrapOutline {
        profile: Curve,
        outline: Curve,
        axis: DVec3,
        front: DVec3,
        across: DVec3,
        depth: f64,
        /// Fraction of the way around past 0 where the drawing's left edge lands.
        shift: f64,
        /// A left edge shared with shapes wrapped together (across from the
        /// outline's middle); none: the profile's own.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        left: Option<f64>,
    },
    /// Solids joined into one object (Join), each still its own piece.
    /// Explode splits it again.
    Group { parts: Vec<SolidRecipe> },
    /// Round edges of a solid (baked, like booleans: the base stays inside).
    /// Edges are points on them; the rebuilt base's nearest edges are used,
    /// so they follow moves, rotations and mirrors.
    Fillet {
        base: Box<SolidRecipe>,
        edges: Vec<DVec3>,
        radius: f64,
    },
    /// A solid brought in from a STEP file (see `import`): its exact B-rep
    /// as it came in (OCC binary, base64) and the moves, rotations, mirrors
    /// and scales applied since, as rows of [m | t]. Direct modeling only:
    /// there's no history to edit, but booleans, fillets and the rest work.
    Imported {
        brep: String,
        #[serde(default = "identity_rows", skip_serializing_if = "is_identity_rows")]
        xform: [[f64; 4]; 3],
    },
    /// Cut edges of a solid back, the same distance on both faces.
    Chamfer {
        base: Box<SolidRecipe>,
        edges: Vec<DVec3>,
        /// Along each edge's first face: the flat one if only one is flat,
        /// else the larger.
        distance: f64,
        /// Along the other face, for an uneven chamfer (a ramp); else the same.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        distance2: Option<f64>,
    },
}

/// How an open pipe's ends are closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PipeCap {
    #[default]
    Flat,
    Round,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BoolOp {
    Union,
    Subtract,
    Intersect,
}

impl BoolOp {
    pub const ALL: [BoolOp; 3] = [BoolOp::Union, BoolOp::Subtract, BoolOp::Intersect];

    pub fn name(self) -> &'static str {
        match self {
            BoolOp::Union => "Union",
            BoolOp::Subtract => "Subtract",
            BoolOp::Intersect => "Intersect",
        }
    }
}

impl ObjectKind {
    pub fn translated(&self, d: DVec3) -> ObjectKind {
        match self {
            ObjectKind::Curve { curve } => ObjectKind::Curve { curve: curve.translated(d) },
            ObjectKind::Solid { recipe } => ObjectKind::Solid { recipe: recipe.translated(d) },
        }
    }
}

impl SolidRecipe {
    /// A polar array's copies, in order (the first is the base itself).
    /// Anything else is just itself.
    pub fn array_copies(&self) -> Vec<SolidRecipe> {
        match self {
            SolidRecipe::Array { base, center, axis, count, angle } => {
                let n = (*count).max(1);
                let full = (angle.abs() - std::f64::consts::TAU).abs() < 1e-9;
                let step = if full { angle / n as f64 } else if n > 1 { angle / (n - 1) as f64 } else { 0.0 };
                (0..n).map(|k| base.transformed(&crate::xform::Xform::rotation(*center, *axis, step * k as f64))).collect()
            }
            // A group's parts (arrays inside it count as all their copies).
            SolidRecipe::Group { parts } => parts.iter().flat_map(|p| p.array_copies()).collect(),
            other => vec![other.clone()],
        }
    }

    pub fn translated(&self, d: DVec3) -> SolidRecipe {
        match self {
            SolidRecipe::Extrude { profile, holes, direction } => SolidRecipe::Extrude {
                profile: profile.translated(d),
                holes: holes.iter().map(|h| h.translated(d)).collect(),
                direction: *direction,
            },
            SolidRecipe::Sphere { center, radius } => SolidRecipe::Sphere { center: *center + d, radius: *radius },
            SolidRecipe::Cone { base, axis, base_radius, top_radius } => {
                SolidRecipe::Cone { base: *base + d, axis: *axis, base_radius: *base_radius, top_radius: *top_radius }
            }
            SolidRecipe::Torus { center, normal, major, minor } => {
                SolidRecipe::Torus { center: *center + d, normal: *normal, major: *major, minor: *minor }
            }
            SolidRecipe::Revolve { profile, holes, origin, axis, angle } => SolidRecipe::Revolve {
                profile: profile.translated(d),
                holes: holes.iter().map(|h| h.translated(d)).collect(),
                origin: *origin + d,
                axis: *axis,
                angle: *angle,
            },
            SolidRecipe::Boolean { operation, target, tools, piece } => SolidRecipe::Boolean {
                operation: *operation,
                target: Box::new(target.translated(d)),
                tools: tools.iter().map(|t| t.translated(d)).collect(),
                piece: piece.map(|p| p + d),
            },
            SolidRecipe::Ellipsoid { center, axes } => SolidRecipe::Ellipsoid { center: *center + d, axes: *axes },
            SolidRecipe::Fillet { base, edges, radius } => SolidRecipe::Fillet {
                base: Box::new(base.translated(d)),
                edges: edges.iter().map(|p| *p + d).collect(),
                radius: *radius,
            },
            SolidRecipe::Pipe { path, radius, end_radius, cap } => {
                SolidRecipe::Pipe { path: path.translated(d), radius: *radius, end_radius: *end_radius, cap: *cap }
            }
            SolidRecipe::Sweep { path, sections, at, up, smooth } => SolidRecipe::Sweep {
                path: path.translated(d),
                sections: sections.iter().map(|c| c.translated(d)).collect(),
                at: at.iter().map(|p| *p + d).collect(),
                up: *up,
                smooth: *smooth,
            },
            SolidRecipe::Loft { sections } => SolidRecipe::Loft { sections: sections.iter().map(|c| c.translated(d)).collect() },
            SolidRecipe::Group { parts } => SolidRecipe::Group { parts: parts.iter().map(|p| p.translated(d)).collect() },
            SolidRecipe::Wrap { profile, center, axis, front, side, radius, depth, angle, left } => SolidRecipe::Wrap {
                angle: *angle,
                left: *left,
                profile: profile.translated(d),
                center: *center + d,
                axis: *axis,
                front: *front,
                side: *side,
                radius: *radius,
                depth: *depth,
            },
            SolidRecipe::WrapOutline { profile, outline, axis, front, across, depth, shift, left } => SolidRecipe::WrapOutline {
                left: *left,
                profile: profile.translated(d),
                outline: outline.translated(d),
                axis: *axis,
                front: *front,
                across: *across,
                depth: *depth,
                shift: *shift,
            },
            SolidRecipe::Array { base, center, axis, count, angle } => {
                SolidRecipe::Array { base: Box::new(base.translated(d)), center: *center + d, axis: *axis, count: *count, angle: *angle }
            }
            SolidRecipe::Imported { brep, xform } => {
                let mut x = *xform;
                for (r, v) in [d.x, d.y, d.z].into_iter().enumerate() {
                    x[r][3] += v;
                }
                SolidRecipe::Imported { brep: brep.clone(), xform: x }
            }
            SolidRecipe::Chamfer { base, edges, distance, distance2 } => SolidRecipe::Chamfer {
                base: Box::new(base.translated(d)),
                edges: edges.iter().map(|p| *p + d).collect(),
                distance: *distance,
                distance2: *distance2,
            },
        }
    }
}

pub const FILE_VERSION: u32 = 1;

impl Document {
    pub fn new() -> Self {
        Self {
            version: FILE_VERSION,
            next_id: 1,
            objects: Vec::new(),
            annotations: serde_json::Value::Null,
            views: serde_json::Value::Null,
            layers: vec![default_layer()],
            current_layer: 1,
        }
    }

    /// Give a document from before layers (or a hand-made one) its Default
    /// layer, and point stray layer ids (0, or a deleted layer) at the first.
    pub fn ensure_layers(&mut self) {
        if self.layers.is_empty() {
            self.layers.push(default_layer());
        }
        let first = self.layers[0].id;
        let known = |id: LayerId, layers: &[Layer]| layers.iter().any(|l| l.id == id);
        if !known(self.current_layer, &self.layers) {
            self.current_layer = first;
        }
        let layers = self.layers.clone();
        for o in &mut self.objects {
            if !known(o.layer, &layers) {
                o.layer = first;
            }
        }
    }

    pub fn add(&mut self, prefix: &str, kind: ObjectKind) -> ObjectId {
        let id = self.next_id.max(1);
        self.next_id = id + 1;
        let layer = if self.layer(self.current_layer).is_some() { self.current_layer } else { self.layers.first().map_or(0, |l| l.id) };
        self.objects.push(Object { id, name: format!("{prefix} {id}"), kind, layer });
        id
    }

    pub fn layer(&self, id: LayerId) -> Option<&Layer> {
        self.layers.iter().find(|l| l.id == id)
    }

    pub fn layer_mut(&mut self, id: LayerId) -> Option<&mut Layer> {
        self.layers.iter_mut().find(|l| l.id == id)
    }

    /// The layer an object draws and behaves by (its own, else the first).
    pub fn layer_of(&self, obj: &Object) -> Option<&Layer> {
        self.layer(obj.layer).or(self.layers.first())
    }

    /// Drawn (its layer is shown).
    pub fn is_visible(&self, obj: &Object) -> bool {
        self.layer_of(obj).is_none_or(|l| l.visible)
    }

    /// Can be clicked, box-selected or edited by hand: shown and not locked.
    /// Locked layers still draw and still snap.
    pub fn is_pickable(&self, obj: &Object) -> bool {
        self.layer_of(obj).is_none_or(|l| l.visible && !l.locked)
    }

    pub fn get(&self, id: ObjectId) -> Option<&Object> {
        self.objects.iter().find(|o| o.id == id)
    }

    pub fn get_mut(&mut self, id: ObjectId) -> Option<&mut Object> {
        self.objects.iter_mut().find(|o| o.id == id)
    }

    pub fn remove(&mut self, id: ObjectId) -> Option<Object> {
        let i = self.objects.iter().position(|o| o.id == id)?;
        Some(self.objects.remove(i))
    }

    pub fn last_id(&self) -> Option<ObjectId> {
        self.objects.last().map(|o| o.id)
    }

    pub fn load(path: &std::path::Path) -> anyhow::Result<Self> {
        let text = std::fs::read_to_string(path)?;
        let mut doc: Document = serde_json::from_str(&text)?;
        anyhow::ensure!(doc.version <= FILE_VERSION, "file version {} is newer than this kerf", doc.version);
        doc.ensure_layers();
        Ok(doc)
    }

    pub fn save(&self, path: &std::path::Path) -> anyhow::Result<()> {
        let tmp = path.with_extension("kerf.tmp");
        std::fs::write(&tmp, serde_json::to_string_pretty(self)?)?;
        std::fs::rename(tmp, path)?;
        Ok(())
    }
}
