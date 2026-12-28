use std::path::PathBuf;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum ProjectError {
    #[error("project file {0} already exists")]
    Exists(PathBuf),
    #[error("project file {0} not found")]
    NotFound(PathBuf),
    #[error("unsupported project schema '{0}'")]
    Schema(String),
    /// An older schema, opened read only: it is migrated only when the
    /// project is opened for work.
    #[error("older project format (schema {0}): it updates when it is opened")]
    OldFormat(String),
    #[error("project file is corrupt: {0}")]
    Corrupt(String),
    #[error("no history node {0}")]
    NoNode(i64),
    #[error("{0}")]
    Op(String),
    #[error(transparent)]
    Edl(#[from] edl::EdlError),
    #[error("sqlite: {0}")]
    Sql(#[from] rusqlite::Error),
    #[error("json: {0}")]
    Json(#[from] serde_json::Error),
}
