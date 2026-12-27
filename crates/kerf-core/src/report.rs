//! JSON summaries of objects, shared by `kerf list` and the app's live state.

use crate::doc::{Object, ObjectKind};
use serde_json::{Value, json};

/// One object as JSON. `bbox` comes from a tessellation when the caller has one.
pub fn object_json(obj: &Object, bbox: Option<([f32; 3], [f32; 3])>) -> Value {
    let mut v = object_json_kind(obj, bbox);
    v["layer"] = json!(obj.layer);
    v
}

fn object_json_kind(obj: &Object, bbox: Option<([f32; 3], [f32; 3])>) -> Value {
    match &obj.kind {
        ObjectKind::Curve { curve } => json!({
            "id": obj.id, "name": obj.name, "kind": "curve",
            "closed": curve.is_closed(), "curve": curve,
            "grips": crate::curves::grips(curve)
                .iter()
                .enumerate()
                .map(|(i, g)| json!({ "index": i, "pos": g.pos, "handle": g.anchor.is_some() }))
                .collect::<Vec<_>>(),
        }),
        ObjectKind::Solid { recipe } => json!({
            "id": obj.id, "name": obj.name, "kind": "solid",
            "bbox": bbox.map(|(min, max)| json!({ "min": min, "max": max })),
            "recipe": recipe,
        }),
    }
}
