//! Actor identity, revisions, operation IDs, and checkpoints.

use std::fmt;

/// Identifies who initiated a buffer mutation or query.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Actor {
    /// Local human user driving the editor UI or CLI.
    Human,
    /// Built-in or configured AI agent instance.
    Agent(String),
    /// Sandboxed WASM extension.
    Extension(String),
    /// External client connected over MCP or ACP.
    External(String),
}

impl fmt::Display for Actor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Human => write!(f, "human"),
            Self::Agent(id) => write!(f, "agent:{id}"),
            Self::Extension(id) => write!(f, "extension:{id}"),
            Self::External(id) => write!(f, "external:{id}"),
        }
    }
}

/// Monotonic buffer revision number (starts at `0` for a newly loaded buffer).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Revision(pub u64);

impl Revision {
    /// Returns the next revision number.
    #[must_use]
    pub const fn next(self) -> Self {
        Self(self.0 + 1)
    }
}

/// Unique identifier for a single recorded operation in a buffer's op-log.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct OpId(pub u64);

/// Unique identifier for a named buffer checkpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CheckpointId(pub u64);

/// A saved revision marker enabling whole-run rollback.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checkpoint {
    /// Checkpoint identifier.
    pub id: CheckpointId,
    /// Buffer revision at the moment the checkpoint was created.
    pub revision: Revision,
    /// Human-readable label for diagnostics and UI history.
    pub label: String,
}
