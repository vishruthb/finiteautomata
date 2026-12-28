//! Draws and runs finite automata.

pub mod animate;
pub mod diagram;
pub mod geom;
pub mod gif;
pub mod machine;
pub mod matcher;
pub mod mp4;
pub mod notation;
mod place;
pub mod player;
#[cfg(feature = "python")]
mod python;
pub mod raster;
mod route;
pub mod stage;
pub mod style;
pub mod svg;
pub mod text;
mod threads;
pub mod timeline;
pub mod trace;
