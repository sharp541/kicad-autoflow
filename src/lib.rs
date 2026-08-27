//! KiCad-independent domain logic for Autoflow.
//!
//! IPC and GUI types belong in the binary adapter. Routing and ground planners should
//! only depend on the values exposed by this crate.

pub mod drc;
pub mod planner;
pub mod preflight;
pub mod router;
pub mod summary;
