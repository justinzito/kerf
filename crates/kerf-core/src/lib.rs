//! Kerf core: document model, curve math, text commands and the geometry
//! kernel wrapper. Everything above this crate talks in Kerf types; OpenCascade
//! stays inside `kernel`.

pub mod command;
pub mod curves;
pub mod expr;
pub mod doc;
pub mod geom;
pub mod kernel;
pub mod offset;
pub mod wrap;
pub mod regions;
pub mod report;
pub mod text;
pub mod b64;
pub mod xform;

pub use command::{Command, Outcome};
pub use doc::{BoolOp, Document, Layer, LayerId, Object, ObjectId, ObjectKind, SolidRecipe};
pub use geom::Curve;
