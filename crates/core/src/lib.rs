//! Statistics for answering "how identifying is this dataset?".
//!
//! This crate reads nothing from the network and writes nothing to disk. It
//! measures risk under stated assumptions; it does not certify safety.

pub mod classes;
pub mod dp;
pub mod infer;
pub mod special;
pub mod table;
pub mod detect;
pub mod lattice;
pub mod diversity;
pub mod estimate;
pub mod generalise;
pub mod remedy;
pub mod aggregate;
pub mod linkage;
pub mod io;
pub mod synth;
pub mod audit;
pub mod report;
