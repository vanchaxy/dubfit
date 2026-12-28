use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum SyncError {
    #[error(transparent)]
    Probe(#[from] probe::ProbeError),
    #[error(transparent)]
    Pcm(#[from] pcm::PcmError),
    #[error("stream {index} of {}: {message}", path.display())]
    Stream {
        path: PathBuf,
        index: u32,
        message: String,
    },
    #[error("analysis PCM must be mono f32 (got {channels} ch @ {rate} Hz)")]
    BadAnalysisPcm { channels: usize, rate: u32 },
    #[error("signal too short for analysis ({secs:.1} s)")]
    TooShort { secs: f64 },
    #[error("no matching content found between reference and dub")]
    NoMatch,
    #[error("MatchMap cache: {0}")]
    Cache(#[from] serde_json::Error),
}
