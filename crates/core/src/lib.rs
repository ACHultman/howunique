//! Statistics for answering "how identifying is this dataset?".
//!
//! This crate reads nothing from the network and writes nothing to disk. It
//! measures risk under stated assumptions; it does not certify safety.

pub mod aggregate;
pub mod audit;
pub mod classes;
pub mod detect;
pub mod diversity;
pub mod dp;
pub mod estimate;
pub mod generalise;
pub mod infer;
pub mod io;
pub mod lattice;
pub mod linkage;
pub mod remedy;
pub mod report;
pub mod special;
pub mod synth;
pub mod table;
