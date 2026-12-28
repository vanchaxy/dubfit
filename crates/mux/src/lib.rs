//! Output: mux, track titles and naming.
//!
//! * [`builder`]: the mkvmerge command (kept chapters, font attachments
//!   only, explicit languages/titles/flags, `--sync` for container delays,
//!   `--track-order`), then `mkvpropedit --add-track-statistics-tags`.
//! * [`title`]: pages/40 track titles, auto-filled from the stream.
//! * [`name`]: pages/33 release and file names, with the common-mistake
//!   checks.
//! * [`rules`]: the release rules validator (pages/4) for one file and a
//!   season.
//! * [`mkv`]: `mkvmerge -J` facts.
//! * [`chapters`], [`image`], [`tags`]: edited chapters, covers and tags.
//! * [`mediainfo`]: MediaInfo's view of a file (summary, text, video
//!   facts for naming) and its cross-check against titles and names.

pub mod builder;
pub mod chapters;
mod error;
pub mod image;
pub mod lang;
pub mod mediainfo;
pub mod mkv;
pub mod name;
pub mod rules;
pub mod scenes;
pub mod tags;
pub mod title;

pub use builder::{AttachFile, Attachments, MuxInput, MuxRun, MuxSpec, MuxTrack, propedit_command};
pub use error::MuxError;
pub use mkv::{MkvAttachment, MkvFile, MkvTrack, TrackKind, identify, parse_identify};
pub use name::{AudioField, NameFinding, ReleaseName};
pub use rules::{Finding, Report, RulesContext, Severity, validate, validate_season};
pub use tags::GlobalIds;
pub use title::{AudioTitle, StreamFacts, SubKind, SubTitle, VoiceType};
