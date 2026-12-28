//! Project state, history and the SQLite project file.
//!
//! * [`ProjectState`]: immutable state on `im` persistent structures; each
//!   [`Op`] yields a new state sharing structure with the old one.
//! * [`Project`]: the `Name.dubfit` file. Every op is a history node in a
//!   tree (undo, redo, branch, revert to any node), with snapshots.

mod error;
pub mod layout;
mod state;
mod store;

pub use error::ProjectError;
pub use layout::*;
pub use state::{
    ActBreakPause, Actor, Analysis, DECISION_STATES, Marker, Op, ProjectState, Settings, Sources,
    StreamRef,
};
pub use store::{Artifact, NodeId, NodeInfo, Project, SNAPSHOT_EVERY};
