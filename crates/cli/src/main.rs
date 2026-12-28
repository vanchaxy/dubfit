//! `dubfit` — headless Dub Fitter, on `core::Api` (the same surface as
//! the MCP server and the GUI).
//!
//! ```text
//! dubfit new PROJECT.dubfit [--video-tools DIR] [--tools-dir DIR] [--encoder qaac|deew|fake|fake:FILE] [--bridges on|off] [--imdb tt.. --tmdb N --tvdb N]
//! dubfit -p PROJECT settings [--encoder ..] [--bridges on|off] [--threads N] [--imdb ..] [--tmdb ..] [--tvdb ..] [--sync-tolerance-ms N]
//! dubfit -p PROJECT import --base VIDEO [--ref FILE] [--ref-stream jpn] --dub FILE [--dub-stream N]
//! dubfit -p PROJECT analyze [--ratio N/D] [--sync-tolerance-ms N] (a job; waits, prints progress)
//! dubfit -p PROJECT [-t TRACK] predict                         (the predicted final sync; a job)
//! dubfit -p PROJECT review [list | resolve ID OPTION]
//! dubfit -p PROJECT edl
//! dubfit -p PROJECT edit gain ITEM DB[,DB] [--end DB[,DB]] | xfade ITEM IN OUT | move BOUNDARY FRAMES | split SECS | slip ITEM FRAMES
//! dubfit -p PROJECT plan [--json]
//! dubfit -p PROJECT render [--yes] [--out FILE | --all] [--no-qc] [--no-sync] (gated)
//! dubfit -p PROJECT qc [--no-sync] [--json]
//! dubfit -p PROJECT history | undo | redo | revert NODE | revert --batch B | checkpoint LABEL
//! dubfit -p PROJECT retime-plan [--json]
//! dubfit -p PROJECT subs-shift IN OUT [--src-delay-ms MS] [--out-delay-ms MS]
//! dubfit -p PROJECT mux [--yes] [--out-dir DIR] [naming flags] [--keep-audio jpn,eng] [--dub-subs] [--sub FILE[:LANG[:forced]]] [--no-sync]   (gated)
//! dubfit -p PROJECT jobs [list | status ID [--wait SECS] | cancel ID | log ID [--tail N]]
//! dubfit log [--lines N] [--level L] [--area A] [--search S] | --set-level L | --folder | --report FILE [--days N] [--keep-paths]
//! dubfit -p PROJECT session-log [--session S | --sessions] [--json]
//! dubfit ads corpus [--json]
//! dubfit ads classifier [--json]   (the in-app LLM ad classifier's status; never the key)
//! dubfit -p PROJECT approvals | approve ID | deny ID
//! dubfit [-p PROJECT] name [naming flags] [--base FILE]
//! dubfit validate FILE.mkv... [--original-lang jpn] [--name TITLE] [--json]
//! dubfit [-p PROJECT] tools status [--json] | install PKG... [--yes] [--update] [--from FILE] | updates [--json] | apple-dlls [DIR] | apple-dlls --get [--yes]
//! dubfit -p PROJECT mediainfo [FILE] [--save] [--json]   (default: the muxed release file)
//! dubfit [-p PROJECT] mcp --stdio | --http [--port N]  [--allow-render]
//! dubfit -S SEASON.dubseason season create [--name N] [settings] --group base=DIR [--group ukr=DIR[:PATTERN]] [--match]
//! dubfit -S SEASON season match | status [--json] | select EP | info
//! dubfit -S SEASON season template create FROM_EP [--signatures-only] | show [--version V] | apply [EP...] [--force] [--signatures-only] [--layout-only]
//! dubfit -p PROJECT ads subtitles [--sub T] [--again] [--list] [--llm|--no-llm] [--json] | sub-decide T FINDING delete|trim|keep|suggested
//! dubfit -p PROJECT ads detect [--no-transcribe] [--no-residual] [--no-ref-vad] [--windows-only] [--model M] | list | label ID [--category C] [--action mute|keep|cut] | transcribe [--range A:B]...
//! dubfit -p PROJECT provenance [--json]
//! ```

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Result, anyhow, bail};
use clap::{Parser, Subcommand};
use dubfit_core::api::release_check_with;
use dubfit_core::api::{QcKeepReq, SubAdDecideReq, SubAdsDetectReq, SubAdsReq};
use dubfit_core::editor::EditReq;
use dubfit_core::types::*;
use dubfit_core::{Api, ApiError, Caller, DeferAll, JobRecord, JobState};
use project::Settings;
use serde_json::{Value, json};

#[derive(Parser)]
#[command(name = "dubfit", version, about = "Fit a dub track to a base video")]
struct Cli {
    /// Project file (`Name.dubfit`).
    #[arg(short, long, global = true)]
    project: Option<PathBuf>,
    /// Fitted track for analyze/review/edl/edit/plan/render/qc
    /// (`"<source>:<stream>"`, see `dubfit layout`); default: the default fit.
    #[arg(short = 't', long, global = true)]
    track: Option<String>,
    /// Season file (`Name.dubseason`) for `season` commands.
    #[arg(short = 'S', long, global = true)]
    season: Option<PathBuf>,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(clap::Args, Clone, Default)]
struct SettingsFlags {
    /// A folder with each tool in its upstream layout, for tool overrides.
    #[arg(long)]
    video_tools: Option<PathBuf>,
    #[arg(long)]
    tools_dir: Option<PathBuf>,
    /// qaac | deew | eac3to | fake | fake:FIXTURE
    #[arg(long)]
    encoder: Option<String>,
    /// Bridges at joins: on | off (default: on for AAC).
    #[arg(long)]
    bridges: Option<String>,
    #[arg(long)]
    threads: Option<usize>,
    /// IMDb id for the global tags (`tt1234567`).
    #[arg(long)]
    imdb: Option<String>,
    /// TMDB id (`N`, `movie/N`, `tv/N`).
    #[arg(long)]
    tmdb: Option<String>,
    /// TVDB id (`N`, `series/N`).
    #[arg(long)]
    tvdb: Option<String>,
    /// Original language (ISO 639-2): default fit reference, layout order.
    #[arg(long)]
    original_lang: Option<String>,
    /// Whisper model for speech timelines (default `medium`).
    #[arg(long)]
    whisper_model: Option<String>,
    /// Default release tag (optional; empty clears it).
    #[arg(long)]
    release_tag: Option<String>,
    /// The sync tolerance, ms (0–100; new projects 40): the drift plan's,
    /// the predicted sync's and QC's limit.
    #[arg(long)]
    sync_tolerance_ms: Option<f64>,
}

impl SettingsFlags {
    fn req(&self) -> Result<SettingsReq> {
        Ok(SettingsReq {
            video_tools: self.video_tools.clone(),
            tools_dir: self.tools_dir.clone(),
            bridges: match self.bridges.as_deref() {
                None => None,
                Some("on") => Some(true),
                Some("off") => Some(false),
                Some(x) => bail!("--bridges on|off, not {x}"),
            },
            threads: self.threads,
            encoder: self.encoder.clone(),
            imdb: self.imdb.clone(),
            tmdb: self.tmdb.clone(),
            tvdb: self.tvdb.clone(),
            original_lang: self.original_lang.clone(),
            whisper_model: self.whisper_model.clone(),
            base_only: None,
            release_tag: self.release_tag.clone(),
            sync_tolerance_ms: self.sync_tolerance_ms,
        })
    }
}

#[derive(Subcommand)]
enum Cmd {
    /// Create a project file.
    New {
        path: PathBuf,
        #[command(flatten)]
        settings: SettingsFlags,
    },
    /// Change project settings (unset flags keep their value).
    Settings {
        #[command(flatten)]
        settings: SettingsFlags,
    },
    /// Set the base video, reference audio and dub.
    Import {
        #[arg(long)]
        base: PathBuf,
        /// Reference file (default: the base video).
        #[arg(long = "ref")]
        reference: Option<PathBuf>,
        /// Reference stream: language (`jpn`) or index; default first audio.
        #[arg(long, default_value = "")]
        ref_stream: String,
        #[arg(long)]
        dub: PathBuf,
        #[arg(long, default_value = "")]
        dub_stream: String,
    },
    /// Sync analysis → EDL + review items (a job; one history node).
    Analyze {
        /// Confirm/override the retime ratio (`25025/24000`).
        #[arg(long)]
        ratio: Option<String>,
        /// Every fitted track of the layout, as parallel jobs.
        #[arg(long)]
        all: bool,
        /// Variable-speed dubs: auto | whole | patches.
        #[arg(long)]
        speed_strategy: Option<String>,
        /// A small constant drift (≤ 100 ppm): auto | frame-copy | retime.
        #[arg(long)]
        drift_plan: Option<String>,
        /// The project's sync tolerance, ms (0–100): the drift plan's, the
        /// predicted sync's and QC's limit; recorded with the analysis.
        #[arg(long, alias = "sync-limit-ms")]
        sync_tolerance_ms: Option<f64>,
        /// Skip the ad detection that runs after each match.
        #[arg(long)]
        no_ads: bool,
        /// Ad detection with keywords only (no LLM).
        #[arg(long)]
        no_llm: bool,
        /// Match against another base audio track (`<source>:<stream>`); the
        /// reference changes with the analysis.
        #[arg(long)]
        reference: Option<String>,
        /// The wider search for a dub that couldn't be matched (coarse
        /// threshold 13 bits, anchor radius 6 s).
        #[arg(long)]
        wide: bool,
    },
    /// The predicted final sync of a fit's edit list (a job):
    /// "within N ms" or each stretch over the sync tolerance in words.
    Predict,
    /// Sync by hand: sections, offsets, boundaries, sync points, find
    /// again, reset. Each change is one history node.
    Sync {
        #[command(subcommand)]
        op: SyncCmd,
    },
    /// Per-segment speed of a variable-speed analysis: ranges, exact
    /// ratio, pitch class, confidence.
    Speed {
        #[arg(long)]
        json: bool,
    },
    /// The track pool: every source and stream.
    Pool,
    /// Add / remove sources, set the base.
    Source {
        #[command(subcommand)]
        action: SourceCmd,
    },
    /// The output layout (mkvmerge-style track list).
    Layout {
        #[command(subcommand)]
        action: Option<LayoutCmd>,
    },
    /// Fitted tracks: reference, analysis, review, render.
    Fits,
    /// How closely each fit matches each base audio track (a job; changes
    /// nothing).
    RefCheck {
        /// Fitted tracks (default: every fit not checked yet).
        tracks: Vec<String>,
    },
    /// Subtitle sync.
    Subsync {
        #[command(subcommand)]
        action: SubsyncCmd,
    },
    /// Whisper speech timeline of an audio track (timings only, cached).
    Speech {
        track: String,
    },
    /// Print the retime plan (fps conversion).
    RetimePlan {
        /// (accepted for compatibility; the plan uses the default output)
        #[arg(long)]
        out: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Shift a subtitle file (SRT/ASS/PGS) from the dub's source along the
    /// EDL's time map (overwriting a file is gated).
    SubsShift {
        input: PathBuf,
        output: PathBuf,
        #[arg(long, allow_hyphen_values = true)]
        src_delay_ms: Option<f64>,
        #[arg(long, allow_hyphen_values = true)]
        out_delay_ms: Option<f64>,
        #[arg(long)]
        yes: bool,
    },
    /// Mux the release MKV (gated: --yes or a prompt), validate it and
    /// re-check sync from the muxed file.
    Mux {
        #[arg(long)]
        yes: bool,
        #[arg(long)]
        out_dir: Option<PathBuf>,
        #[command(flatten)]
        naming: NamingFlags,
        #[arg(long, value_delimiter = ',')]
        keep_audio: Option<Vec<String>>,
        #[arg(long)]
        keep_base_ukr: bool,
        #[arg(long)]
        no_base_subs: bool,
        /// Take the dub file's subtitles, shifted along the EDL.
        #[arg(long)]
        dub_subs: bool,
        /// An already-shifted subtitle file: `FILE[:LANG[:forced]]`.
        #[arg(long = "sub")]
        subs: Vec<String>,
        #[arg(long)]
        no_sync: bool,
        /// Use the legacy single-dub builder instead of the output layout.
        #[arg(long)]
        legacy: bool,
        /// Mux although a QC check failed, with this reason (recorded).
        #[arg(long)]
        qc_override: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// The Mux step's cover, chapters, tags, attachments, fonts and the
    /// junk preview.
    Extras {
        #[arg(long)]
        json: bool,
    },
    /// Set or remove a cover: SLOT is portrait (cover.jpg) or landscape
    /// (cover_land.jpg).
    Cover {
        slot: String,
        #[arg(long, conflicts_with_all = ["base", "frame", "remove"])]
        file: Option<PathBuf>,
        /// A base attachment id (`dubfit extras` lists the images).
        #[arg(long, conflicts_with_all = ["frame", "remove"])]
        base: Option<u32>,
        /// A frame of the base video at SECS.
        #[arg(long, conflicts_with_all = ["remove", "default"])]
        frame: Option<f64>,
        #[arg(long, conflicts_with = "default")]
        remove: bool,
        /// Back to the base's own cover (kept by default when it has one).
        #[arg(long, conflicts_with_all = ["file", "base"])]
        default: bool,
    },
    /// Edit the output chapters in place.
    Chapters {
        #[command(subcommand)]
        action: ChaptersCmd,
    },
    /// Keep, strip, edit or add tags; strip junk.
    Tags {
        #[command(subcommand)]
        action: TagsCmd,
    },
    /// Attach or drop a font file for the subtitles.
    Fonts {
        #[command(subcommand)]
        action: FontsCmd,
    },
    /// MediaInfo of the muxed release file (or FILE): the text, the
    /// cross-check against titles and the name; --save writes the text
    /// next to the muxed file.
    Mediainfo {
        file: Option<PathBuf>,
        #[arg(long)]
        save: bool,
        #[arg(long)]
        json: bool,
    },
    /// Release name, file name, MKV Title (pages/33) and track titles.
    Name {
        #[command(flatten)]
        naming: NamingFlags,
        #[arg(long)]
        base: Option<PathBuf>,
    },
    /// The release rules validator on MKV files (one file or a season).
    Validate {
        files: Vec<PathBuf>,
        #[arg(long)]
        original_lang: Option<String>,
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        video_tools: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// List or resolve review items.
    Review {
        #[command(subcommand)]
        action: Option<ReviewCmd>,
    },
    /// Print the EDL.
    Edl,
    /// Edit the EDL (each edit is a history node).
    Edit {
        #[command(subcommand)]
        op: EditCmd,
    },
    /// Print the render plan: units, encode budget, commands.
    Plan {
        #[arg(long)]
        json: bool,
    },
    /// Render (gated: --yes or a prompt), then QC.
    Render {
        #[arg(long)]
        yes: bool,
        #[arg(long)]
        out: Option<PathBuf>,
        #[arg(long)]
        no_qc: bool,
        #[arg(long)]
        no_sync: bool,
        /// Accept the track's unconfirmed suggestions first (one undoable
        /// history change); without it such a render is refused.
        #[arg(long)]
        accept_suggestions: bool,
        /// Every fitted track of the output under one approval.
        #[arg(long, conflicts_with = "out")]
        all: bool,
    },
    /// QC the last rendered output.
    Qc {
        #[arg(long)]
        no_sync: bool,
        #[arg(long)]
        json: bool,
    },
    /// Keep a fill's or mute's bed level on purpose: START END in
    /// output seconds as the QC row gives them.
    QcKeep {
        start: f64,
        end: f64,
        /// Why it is kept (required unless --remove).
        #[arg(long)]
        reason: Option<String>,
        /// Take the stored keep back.
        #[arg(long)]
        remove: bool,
    },
    /// List history nodes.
    History,
    Undo,
    Redo,
    /// Set HEAD to any history node, or revert a whole batch.
    Revert {
        node: Option<i64>,
        #[arg(long)]
        batch: Option<String>,
    },
    /// Label HEAD (and snapshot it).
    Checkpoint {
        label: String,
    },
    /// Jobs of this project.
    Jobs {
        #[command(subcommand)]
        action: Option<JobsCmd>,
    },
    /// Gated requests (e.g. a render Claude asked for).
    Approvals,
    /// Approve a pending gated request and run it.
    Approve {
        id: u64,
    },
    /// Deny a pending gated request.
    Deny {
        id: u64,
    },
    /// Season mode: episode matching, templates, batch apply, status.
    Season {
        #[command(subcommand)]
        action: SeasonCmd,
    },
    /// Ad / promo detection.
    Ads {
        #[command(subcommand)]
        action: AdsCmd,
    },
    /// The provenance log of the last render (processing chain + the
    /// suggested Ukrainian description line).
    Provenance {
        #[arg(long)]
        json: bool,
    },
    /// The app log (GUI, CLI and MCP server): print, set the level,
    /// write a debug report.
    Log {
        /// How many lines (newest).
        #[arg(long, default_value_t = 100)]
        lines: usize,
        /// error | warn | info | debug | trace: that level and above.
        #[arg(long)]
        level: Option<String>,
        /// tools | tasks | mcp | playback | project | interface
        #[arg(long)]
        area: Option<String>,
        #[arg(long)]
        search: Option<String>,
        /// Save the log level (applies to new processes; the GUI's in
        /// Settings → About at once).
        #[arg(long)]
        set_level: Option<String>,
        /// Print the log folder.
        #[arg(long)]
        folder: bool,
        /// Write the debug report (zip) to FILE.
        #[arg(long)]
        report: Option<PathBuf>,
        #[arg(long, default_value_t = 2)]
        days: u32,
        /// Keep folder paths in the report.
        #[arg(long)]
        keep_paths: bool,
    },
    /// The project's recorded MCP calls.
    SessionLog {
        #[arg(long)]
        session: Option<String>,
        /// List the sessions.
        #[arg(long)]
        sessions: bool,
        #[arg(long)]
        json: bool,
    },
    /// External tools: status, one-click install (asks first), update
    /// check, qaac's Apple DLLs.
    Tools {
        #[command(subcommand)]
        action: ToolsCmd,
    },
    /// Run the MCP server.
    Mcp {
        /// One session on stdin/stdout (for `claude mcp add`).
        #[arg(long)]
        stdio: bool,
        /// Streamable HTTP on 127.0.0.1 (token in the user config).
        #[arg(long)]
        http: bool,
        #[arg(long)]
        port: Option<u16>,
        /// Let the MCP client approve gated operations (headless).
        #[arg(long)]
        allow_render: bool,
    },
}

#[derive(Subcommand)]
enum ChaptersCmd {
    /// The chapters as they will be muxed.
    List,
    /// Add a chapter at SECS (snapped to the first frame of a scene within
    /// 2 s, else an I-frame within 5 s, by default).
    Add {
        at: f64,
        name: Option<String>,
        /// The Ukrainian name (yours).
        #[arg(long)]
        uk: Option<String>,
        /// auto | scene | keyframe | none
        #[arg(long)]
        snap: Option<String>,
    },
    /// Change chapter N's name, Ukrainian name or time.
    Set {
        n: usize,
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        uk: Option<String>,
        #[arg(long)]
        at: Option<f64>,
        #[arg(long)]
        snap: Option<String>,
    },
    /// Remove chapter N.
    Remove { n: usize },
    /// Replace the list with an OGM or Matroska XML file.
    Import { file: PathBuf },
    /// Write the list as OGM or XML (by --format or the extension).
    Export {
        file: PathBuf,
        #[arg(long)]
        format: Option<String>,
        #[arg(long)]
        overwrite: bool,
    },
    /// Back to the source's chapters.
    Reset,
    /// Move every chapter that is not on the first frame of a scene to its
    /// nearest scene start within 2 s.
    SnapAll,
    /// The scene threshold (0.05–0.95, default 0.30; lower for fades).
    Threshold { value: f64 },
}

#[derive(Subcommand)]
enum TagsCmd {
    /// Keep a base tag (undo a strip or an edit).
    Keep {
        name: String,
        /// global (default) or an output track id.
        #[arg(long)]
        target: Option<String>,
    },
    /// Strip a base tag.
    Strip {
        name: String,
        #[arg(long)]
        target: Option<String>,
    },
    /// Give a tag a new value.
    Edit {
        name: String,
        value: String,
        #[arg(long)]
        target: Option<String>,
    },
    /// Add a tag of ours (NAME in capitals, e.g. ENCODER_SETTINGS).
    Add {
        name: String,
        value: String,
        #[arg(long)]
        target: Option<String>,
    },
    /// Remove a tag of ours.
    Remove {
        name: String,
        #[arg(long)]
        target: Option<String>,
    },
    /// List the junk tags and attachments; --yes strips them.
    StripJunk {
        #[arg(long)]
        yes: bool,
    },
    /// Keep or leave out a base attachment (id from `dubfit extras`).
    Attachment {
        id: u32,
        #[arg(long)]
        keep: bool,
    },
}

#[derive(Subcommand)]
enum FontsCmd {
    /// Attach a TTF, OTF or TTC file.
    Add { file: PathBuf },
    /// Drop a font file added before.
    Remove { file: PathBuf },
}

#[derive(Subcommand)]
enum ToolsCmd {
    /// Each tool's status and each package's source and verification.
    Status {
        #[arg(long)]
        json: bool,
    },
    /// Download, verify and install packages (asks y/N on a terminal;
    /// elsewhere needs --yes).
    Install {
        packages: Vec<String>,
        #[arg(long)]
        yes: bool,
        /// The version found by `dubfit tools updates` (checked again now).
        #[arg(long)]
        update: bool,
        /// Install this archive or executable you downloaded (one package).
        #[arg(long)]
        from: Option<PathBuf>,
    },
    /// Read each GitHub package's latest release (network).
    Updates {
        #[arg(long)]
        json: bool,
    },
    /// Copy Apple's CoreAudio DLLs for qaac from DIR (default: Apple
    /// Application Support), or with --get download Apple's iTunes
    /// installer (about 200 MB) and take them out of it.
    AppleDlls {
        dir: Option<PathBuf>,
        /// Download Apple's installer and take the DLLs out of it.
        #[arg(long, conflicts_with = "dir")]
        get: bool,
        /// Don't ask before downloading (--get).
        #[arg(long, requires = "get")]
        yes: bool,
    },
}

#[derive(Subcommand)]
#[allow(clippy::large_enum_variant, reason = "parsed once per run")]
enum SeasonCmd {
    /// Create the season file (`-S`), with source groups.
    Create {
        #[arg(long)]
        name: Option<String>,
        #[command(flatten)]
        settings: SettingsFlags,
        /// `NAME=DIR[:PATTERN]`; the group named `base` holds the videos.
        #[arg(long = "group")]
        groups: Vec<String>,
        /// Match episodes right away.
        #[arg(long = "match")]
        match_now: bool,
    },
    /// Groups, episodes, templates.
    Info,
    /// Add or replace a group: `NAME=DIR[:PATTERN]` (`base=…` for videos).
    Group { spec: String },
    /// Match the groups' files to episodes.
    Match,
    /// The dashboard.
    Status {
        #[arg(long)]
        json: bool,
    },
    /// Open (create) an episode's project; prints its path.
    Select { ep: String },
    /// Season templates.
    Template {
        #[command(subcommand)]
        action: TemplateCmd,
    },
}

#[derive(Subcommand)]
enum TemplateCmd {
    /// A new template version from a finished episode.
    Create {
        from_ep: String,
        /// Skip the full per-episode ad detection when applying (template
        /// signatures only).
        #[arg(long)]
        signatures_only: bool,
        #[arg(long)]
        anime_mal: bool,
    },
    Show {
        #[arg(long)]
        version: Option<u32>,
    },
    /// Apply to episodes (default: all but the template's own), one job
    /// each; waits for them and prints the dashboard.
    Apply {
        eps: Vec<String>,
        #[arg(long)]
        version: Option<u32>,
        #[arg(long)]
        force: bool,
        /// Template signatures only (no whisper / residual detection).
        #[arg(long)]
        signatures_only: bool,
        #[arg(long)]
        layout_only: bool,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand)]
enum AdsCmd {
    /// The fit's recognised speech (from the last detection) with output
    /// times and ad marks.
    Text {
        #[arg(long)]
        json: bool,
    },
    /// Mark a recognised-speech line (dub seconds, `ads text`) as
    /// recognition noise by hand (`--not` takes it back); an ad there is
    /// cleared. One history node.
    Noise {
        dub_start: f64,
        dub_end: f64,
        #[arg(long = "not")]
        not: bool,
    },
    /// Mark an output range (seconds) as an ad by hand: a manual candidate,
    /// muted by default (one history node).
    Mark {
        start: f64,
        end: f64,
        #[arg(long)]
        category: String,
        /// mute or keep (default from the policy).
        #[arg(long)]
        action: Option<String>,
    },
    /// The ad-text corpus: entries per studio.
    Corpus {
        #[arg(long)]
        json: bool,
    },
    /// The in-app LLM ad classifier's status (set it in the app; the key
    /// is never shown).
    Classifier {
        #[arg(long)]
        json: bool,
    },
    /// Run the detectors (a job; one history node).
    Detect {
        #[arg(long)]
        no_transcribe: bool,
        #[arg(long)]
        no_residual: bool,
        #[arg(long)]
        no_ref_vad: bool,
        /// Kept for scripts: the whole track is the default now.
        #[arg(long)]
        whole: bool,
        /// Transcribe only the start/end windows and the candidate spans.
        #[arg(long)]
        windows_only: bool,
        #[arg(long)]
        model: Option<String>,
        #[arg(long)]
        design_flags: bool,
        #[arg(long)]
        anime_mal: bool,
        /// Use the in-app LLM ad classifier (the default when it is set up
        /// in the app).
        #[arg(long, conflicts_with = "no_llm")]
        llm: bool,
        /// Keywords only for this run.
        #[arg(long)]
        no_llm: bool,
        #[arg(long)]
        json: bool,
    },
    /// The candidates.
    List {
        #[arg(long)]
        json: bool,
    },
    /// Relabel a candidate and apply its action.
    Label {
        id: u32,
        #[arg(long)]
        category: Option<String>,
        /// mute | keep | cut (default: the utp §3.3 policy)
        #[arg(long)]
        action: Option<String>,
        #[arg(long)]
        reason: Option<String>,
    },
    /// Scan the release's subtitle tracks for ads (promo text, links,
    /// payment details, QR codes drawn with ASS drawings) and list the
    /// findings.
    Subtitles {
        /// One subtitle track (default: every subtitle track of the release).
        #[arg(long)]
        sub: Option<String>,
        /// Scan again even when the file was already scanned.
        #[arg(long)]
        again: bool,
        /// List the findings without scanning.
        #[arg(long)]
        list: bool,
        #[arg(long, conflicts_with = "no_llm")]
        llm: bool,
        #[arg(long)]
        no_llm: bool,
        #[arg(long)]
        json: bool,
    },
    /// Decide a subtitle ad finding: delete | trim | keep (an ad kept on
    /// purpose) | not-an-ad | suggested.
    SubDecide {
        /// The subtitle track.
        sub: String,
        /// The finding's key or id.
        finding: String,
        action: String,
    },
    /// Whisper transcript of dub ranges (classification only).
    Transcribe {
        /// `START:END` seconds of the dub (repeatable); default the first
        /// 90 s and the last 150 s.
        #[arg(long = "range")]
        ranges: Vec<String>,
        #[arg(long)]
        model: Option<String>,
    },
}

fn group_req(spec: &str) -> Result<GroupReq> {
    let (name, rest) = spec
        .split_once('=')
        .ok_or_else(|| anyhow!("group '{spec}': use NAME=DIR[:PATTERN]"))?;
    // A Windows drive letter (`D:\…`) is not a pattern separator.
    let (dir, pattern) = match rest.rfind(':') {
        Some(i) if i > 1 => (&rest[..i], Some(rest[i + 1..].to_string())),
        _ => (rest, None),
    };
    Ok(GroupReq {
        name: name.to_string(),
        role: Some(if name == "base" { "base" } else { "extra" }.into()),
        dir: Some(PathBuf::from(dir)),
        files: vec![],
        pattern,
    })
}

fn print_status(v: &Value) {
    println!(
        "season {} — template v{}",
        s(v, "season"),
        v["template"].as_u64().map_or("-".into(), |t| t.to_string())
    );
    println!(
        "  {:<8} {:<9} {:>4} {:>6} {:>10} {:>8} {:>6} {:>9}",
        "ep", "status", "tmpl", "except", "re-enc s", "budget%", "QC", "sync ms"
    );
    for r in v["episodes"].as_array().into_iter().flatten() {
        let f = |k: &str, p: usize| {
            r[k].as_f64()
                .map_or("-".to_string(), |x| format!("{x:.p$}"))
        };
        println!(
            "  {:<8} {:<9} {:>4} {:>6} {:>10} {:>8} {:>6} {:>9}",
            s(r, "id"),
            s(r, "status"),
            r["template_version"]
                .as_u64()
                .map_or("-".into(), |t| format!("v{t}")),
            r["exceptions"],
            f("reencoded_secs", 3),
            f("budget_pct", 3),
            r["qc"].as_str().unwrap_or("-"),
            f("final_sync_ms", 3),
        );
        for x in r["exception_list"].as_array().into_iter().flatten() {
            println!("      ! [{}] {}", s(x, "kind"), s(x, "message"));
        }
        for a in r["ambiguities"].as_array().into_iter().flatten() {
            println!("      ? {}", a.as_str().unwrap_or(""));
        }
    }
    let t = &v["totals"];
    println!(
        "  {} episode(s), {} exception(s), {} ready, {} rendered",
        t["episodes"], t["exceptions"], t["ready"], t["rendered"]
    );
}

fn run_season(api: &Api, user: &Caller, season: &Path, action: SeasonCmd) -> Result<()> {
    if let SeasonCmd::Create {
        name,
        settings,
        groups,
        match_now,
    } = &action
    {
        let v = api.season_create(&SeasonCreateReq {
            path: season.to_owned(),
            name: name.clone(),
            settings: settings.req()?,
            groups: groups.iter().map(|g| group_req(g)).collect::<Result<_>>()?,
            match_now: *match_now,
        })?;
        println!("{}", pretty(&v)?);
        return Ok(());
    }
    api.season_open(&SeasonOpenReq {
        path: season.to_owned(),
    })?;
    match action {
        SeasonCmd::Create { .. } => unreachable!(),
        SeasonCmd::Info => println!("{}", pretty(&api.season_info()?)?),
        SeasonCmd::Group { spec } => {
            println!("{}", pretty(&api.season_add_group(&group_req(&spec)?)?)?)
        }
        SeasonCmd::Match => {
            let v = api.episode_match(&EpisodeMatchReq::default())?;
            println!("{}", pretty(&v["report"])?);
            for e in v["season"]["episodes"].as_array().into_iter().flatten() {
                println!("{} {}", s(e, "id"), e["files"]);
            }
        }
        SeasonCmd::Status { json } => {
            let v = api.season_status()?;
            if json {
                println!("{}", pretty(&v)?);
            } else {
                print_status(&v);
            }
        }
        SeasonCmd::Select { ep } => {
            let i = api.episode_select(user, &EpisodeSelectReq { ep })?;
            println!("{}", i.path.display());
        }
        SeasonCmd::Template { action } => match action {
            TemplateCmd::Create {
                from_ep,
                signatures_only,
                anime_mal,
            } => {
                let v = api.template_create(&TemplateCreateReq {
                    from_ep,
                    detect_ads: signatures_only.then_some(false),
                    anime_mal: anime_mal.then_some(true),
                })?;
                println!("{}", pretty(&v)?);
            }
            TemplateCmd::Show { version } => {
                println!(
                    "{}",
                    pretty(&api.template_get(&TemplateGetReq { version })?)?
                )
            }
            TemplateCmd::Apply {
                eps,
                version,
                force,
                signatures_only,
                layout_only,
                json,
            } => {
                let jobs = api.template_apply(
                    user,
                    &TemplateApplyReq {
                        eps,
                        version,
                        force,
                        detect_ads: signatures_only.then_some(false),
                        layout_only,
                    },
                )?;
                let mut failed = 0;
                for j in &jobs {
                    let id = j["job_id"].as_i64().unwrap_or(0);
                    match wait_job(api, id) {
                        Ok(r) => {
                            let res = r.result.unwrap_or_default();
                            eprintln!(
                                "{}: {} exception(s), {} auto-resolved",
                                s(j, "episode"),
                                res["exceptions"].as_array().map_or(0, |a| a.len()),
                                res["auto_resolved"].as_array().map_or(0, |a| a.len())
                            );
                        }
                        Err(e) => {
                            failed += 1;
                            eprintln!("{}: {e:#}", s(j, "episode"));
                        }
                    }
                }
                let v = api.season_status()?;
                if json {
                    println!("{}", pretty(&v)?);
                } else {
                    print_status(&v);
                }
                if failed > 0 {
                    bail!("{failed} episode(s) failed");
                }
            }
        },
    }
    Ok(())
}

#[derive(Subcommand)]
enum SourceCmd {
    /// Add a file (mkv, raw audio or subtitles) to the pool.
    Add {
        path: PathBuf,
        /// Do not tick its default tracks.
        #[arg(long)]
        no_include: bool,
    },
    Remove {
        id: u32,
    },
    Base {
        id: u32,
    },
}

#[derive(Subcommand)]
enum LayoutCmd {
    Show {
        #[arg(long)]
        json: bool,
    },
    /// Tick a pool track.
    Include {
        track: String,
        /// pass_through | fit | sub_sync
        #[arg(long)]
        treatment: Option<String>,
        #[arg(long)]
        at: Option<usize>,
        /// Reference of a fitted track.
        #[arg(long = "ref")]
        reference: Option<String>,
    },
    /// Strip a track.
    Exclude {
        track: String,
    },
    Move {
        track: String,
        to: usize,
    },
    /// Reorder: every layout track, comma-separated.
    Order {
        tracks: String,
    },
    /// Output properties (empty string clears a text field).
    Props {
        track: String,
        #[arg(long)]
        lang: Option<String>,
        #[arg(long)]
        title: Option<String>,
        #[arg(long)]
        default: Option<bool>,
        #[arg(long)]
        forced: Option<bool>,
        #[arg(long)]
        commentary: Option<bool>,
        #[arg(long)]
        voice: Option<String>,
        #[arg(long)]
        source: Option<String>,
        #[arg(long)]
        studio: Option<String>,
        /// Full | Forced | SDH
        #[arg(long)]
        kind: Option<String>,
        #[arg(long)]
        translator: Option<String>,
    },
    Treatment {
        track: String,
        /// pass_through | fit | sub_sync | derived
        treatment: String,
        #[arg(long)]
        from: Option<String>,
        #[arg(long)]
        codec: Option<String>,
    },
    Reference {
        track: String,
        reference: String,
    },
    /// base | none | SOURCE_ID
    Chapters {
        from: String,
    },
    /// Auto-arrange per the utp rules.
    Auto,
}

#[derive(Clone, clap::Args)]
struct SubsyncFlags {
    track: String,
    /// auto | pass_through | follow | base_subs | speech | manual
    #[arg(long)]
    method: Option<String>,
    #[arg(long = "ref")]
    reference: Option<String>,
    #[arg(long)]
    offset_ms: Option<f64>,
    #[arg(long)]
    ratio: Option<String>,
}

impl SubsyncFlags {
    fn req(&self) -> SubSyncReq {
        SubSyncReq {
            track: self.track.clone(),
            method: self.method.clone(),
            reference: self.reference.clone(),
            offset_ms: self.offset_ms,
            ratio: self.ratio.clone(),
        }
    }
}

#[derive(Subcommand)]
enum SubsyncCmd {
    Show {
        track: String,
    },
    /// Choose the method (no run).
    Set(SubsyncFlags),
    /// Run (a job) and accept the result.
    Run(SubsyncFlags),
    /// Compute without recording.
    Preview(SubsyncFlags),
    /// Every cue: number, timeline times, text and checks.
    Cues {
        track: String,
        #[arg(long)]
        json: bool,
    },
    /// Link the subtitles to a fitted audio track (any file): they follow
    /// every edit of it. `--speech` aligns them to its speech first.
    Link {
        track: String,
        audio: String,
        #[arg(long)]
        speech: bool,
    },
    /// Hand edit (one history node): shift, section, move-cue, drop-cue,
    /// two-point, clear; text (`--cue N --text "…"`, tags kept) and
    /// original (`--cue N`); delete and restore (`--cue N` or `--cues
    /// 3,4,9`: kept by cue, survives a re-sync). Times in timeline seconds.
    Edit {
        track: String,
        /// shift | section | move_cue | drop_cue | two_point | clear | text | original | delete | restore
        action: String,
        #[arg(long, allow_hyphen_values = true)]
        delta: Option<f64>,
        #[arg(long)]
        from: Option<f64>,
        #[arg(long)]
        to: Option<f64>,
        #[arg(long)]
        cue: Option<usize>,
        /// delete / restore: several cues, comma-separated.
        #[arg(long, value_delimiter = ',')]
        cues: Option<Vec<usize>>,
        /// two_point: CUE=SECS for the first point.
        #[arg(long)]
        a: Option<String>,
        /// two_point: CUE=SECS for the second point.
        #[arg(long)]
        b: Option<String>,
        /// text: what the cue should read; `\n` (backslash n) or a real
        /// line break starts a new line.
        #[arg(long)]
        text: Option<String>,
        /// Only say what it would do.
        #[arg(long)]
        preview: bool,
    },
    /// Checks: cut, dropped, overlapping, out-of-order cues; sections and
    /// their confidence; fonts.
    Checks {
        track: String,
        #[arg(long)]
        json: bool,
    },
}

/// A cue text typed on the command line: `\n` (backslash n) is a line
/// break, like a real one.
pub fn cue_text_arg(s: &str) -> String {
    s.replace("\\n", "\n")
}

/// `CUE=SECS` of a two-point pick.
fn cue_at(s: Option<&str>) -> anyhow::Result<(Option<usize>, Option<f64>)> {
    let Some(s) = s else { return Ok((None, None)) };
    let (c, t) = s
        .split_once('=')
        .ok_or_else(|| anyhow::anyhow!("expected CUE=SECS, got '{s}'"))?;
    Ok((Some(c.trim().parse()?), Some(t.trim().parse()?)))
}

#[derive(Subcommand)]
enum JobsCmd {
    List,
    Status {
        id: i64,
        /// Wait up to SECS for it to finish.
        #[arg(long)]
        wait: Option<f64>,
    },
    Cancel {
        id: i64,
    },
    /// A job's stages and tool log.
    Log {
        id: i64,
        /// The last N lines of each tool run.
        #[arg(long)]
        tail: Option<usize>,
        #[arg(long)]
        json: bool,
    },
}

/// Naming and title flags (pages/33 fields; unset ones are suggested
/// from the base; an empty value clears a suggestion).
#[derive(clap::Args, Clone, Default)]
struct NamingFlags {
    #[arg(long)]
    title: Option<String>,
    #[arg(long)]
    aka: Option<String>,
    /// Country of first certification (`US`), only to tell releases apart.
    #[arg(long)]
    locale: Option<String>,
    #[arg(long)]
    year: Option<u32>,
    #[arg(long)]
    season: Option<u32>,
    #[arg(long)]
    episode: Option<u32>,
    /// episode | season | daily | special | extras | ova | film
    #[arg(long)]
    episode_form: Option<String>,
    /// Daily shows: YYYY-MM-DD or YYYY-MM.
    #[arg(long)]
    daily: Option<String>,
    /// After the season label: a special's name, Extras or OVA.
    #[arg(long)]
    special: Option<String>,
    /// BDRemux | BDRip | WEB-DL | WEBRip | HDDVDRemux | HDDVDRip | "Disc image" | HDTV
    #[arg(long = "type")]
    kind: Option<String>,
    #[arg(long = "res")]
    resolution: Option<String>,
    #[arg(long)]
    source: Option<String>,
    #[arg(long)]
    hdr: Option<String>,
    #[arg(long)]
    vcodec: Option<String>,
    #[arg(long)]
    cut: Option<String>,
    /// IMAX | "Open Matte" | MAR
    #[arg(long)]
    ratio: Option<String>,
    #[arg(long)]
    hybrid: Option<bool>,
    /// REPACK | REPACK2 | PROPER | PROPER2 | RERip | RERip2
    #[arg(long)]
    repack: Option<String>,
    #[arg(long)]
    edition: Option<String>,
    #[arg(long)]
    region: Option<String>,
    #[arg(long = "3d")]
    three_d: Option<bool>,
    /// The audio field's codec (empty: none).
    #[arg(long)]
    acodec: Option<String>,
    #[arg(long)]
    channels: Option<String>,
    /// Atmos | Auro3D
    #[arg(long)]
    object: Option<String>,
    #[arg(long)]
    tag: Option<String>,
    /// DUB | MVO | DVO | SVO
    #[arg(long)]
    voice: Option<String>,
    #[arg(long)]
    dub_source: Option<String>,
    #[arg(long)]
    studio: Option<String>,
    #[arg(long)]
    original_lang: Option<String>,
    #[arg(long)]
    episode_name: Option<String>,
}

impl NamingFlags {
    fn req(&self) -> NamingReq {
        NamingReq {
            title: self.title.clone(),
            aka: self.aka.clone(),
            locale: self.locale.clone(),
            year: self.year,
            season: self.season,
            episode: self.episode,
            episode_form: self.episode_form.clone(),
            daily: self.daily.clone(),
            special: self.special.clone(),
            kind: self.kind.clone(),
            resolution: self.resolution.clone(),
            source: self.source.clone(),
            hdr: self.hdr.clone(),
            vcodec: self.vcodec.clone(),
            cut: self.cut.clone(),
            ratio: self.ratio.clone(),
            hybrid: self.hybrid,
            repack: self.repack.clone(),
            edition: self.edition.clone(),
            region: self.region.clone(),
            three_d: self.three_d,
            acodec: self.acodec.clone(),
            channels: self.channels.clone(),
            object: self.object.clone(),
            tag: self.tag.clone(),
            voice: self.voice.clone(),
            dub_source: self.dub_source.clone(),
            studio: self.studio.clone(),
            original_lang: self.original_lang.clone(),
            episode_name: self.episode_name.clone(),
        }
    }
}

#[derive(Subcommand)]
enum ReviewCmd {
    List,
    Resolve { id: u32, option: String },
}

#[derive(Subcommand)]
enum SyncCmd {
    /// The fit's sections, sync points and hand sync changes.
    List,
    /// Set the offset of the section at AT ("late 3.43", "early 0.2", or a
    /// signed number of seconds), whole audio frames.
    Offset {
        at: String,
        #[arg(allow_hyphen_values = true, num_args = 1..)]
        offset: Vec<String>,
        /// Only say what would change.
        #[arg(long)]
        preview: bool,
    },
    /// Move the boundary near AT to TO.
    Boundary { at: String, to: String },
    /// Split the piece at AT (so a part can get its own offset).
    Split { at: String },
    /// Sync points: base time BASE plays the dub at file time FILE.
    Point {
        #[command(subcommand)]
        op: PointCmd,
    },
    /// Derive the edit list again without the hand changes (shows what
    /// starts over; `--yes` applies).
    Reset {
        #[arg(long)]
        yes: bool,
    },
    /// Find again: run the match on START..END only.
    Again { start: String, end: String },
}

#[derive(Subcommand)]
enum PointCmd {
    Add { base: String, file: String },
    Remove { id: u32 },
}

#[derive(Subcommand)]
enum EditCmd {
    /// Fill gain in dB, one value or one per channel (`-6,-6.5`).
    Gain {
        item: usize,
        #[arg(allow_hyphen_values = true)]
        db: String,
        #[arg(long, allow_hyphen_values = true)]
        end: Option<String>,
    },
    /// Fill crossfades in ms (5–80).
    Xfade {
        item: usize,
        in_ms: f32,
        out_ms: f32,
    },
    /// Split the item at a time (seconds, snapped to the frame grid).
    Split { secs: f64 },
    /// Slip a dub item's source by whole frames.
    Slip {
        item: usize,
        #[arg(allow_hyphen_values = true)]
        frames: i64,
    },
    /// Move boundary (start of item BOUNDARY) by whole frames.
    Move {
        boundary: usize,
        #[arg(allow_hyphen_values = true)]
        frames: i64,
    },
    /// An edit by time (output seconds), one undo step: delete, silence,
    /// fill, mute, restore (as delivered: the dub's own audio again),
    /// speed, split, uncut (removes the cut at START), cut_length (that
    /// cut skips `--length` seconds). `--tracks` makes it in several dubs
    /// at once.
    Range {
        action: String,
        start: f64,
        end: Option<f64>,
        /// Fitted tracks (`2:1,3:1`); default: `-t` or the default fit.
        #[arg(long, value_delimiter = ',')]
        tracks: Vec<String>,
        /// Speed ratio (output / dub duration) for `speed`.
        #[arg(long)]
        ratio: Option<f64>,
        /// The cut's new length in seconds for `cut_length` (0 removes it).
        #[arg(long)]
        length: Option<f64>,
        /// Edit edges off the audio frame grid (re-encodes a frame each).
        #[arg(long)]
        no_snap: bool,
    },
    /// The pitch of a selection (output seconds) for a speed change:
    /// speed (the pitch moved with it), tempo (already corrected) or
    /// uncertain. Records nothing.
    Pitch {
        start: f64,
        end: f64,
        /// Speed ratio (dub / output duration).
        #[arg(long)]
        ratio: Option<f64>,
        #[arg(long)]
        from_fps: Option<f64>,
        #[arg(long)]
        to_fps: Option<f64>,
        #[arg(long)]
        json: bool,
    },
}

fn dbs(s: &str, ch: usize) -> Result<Vec<f32>> {
    let v: Vec<f32> = s
        .split(',')
        .map(|x| x.trim().parse::<f32>())
        .collect::<Result<_, _>>()?;
    Ok(if v.len() == 1 { vec![v[0]; ch] } else { v })
}

#[allow(clippy::too_many_arguments, reason = "the flags of one command")]
fn run_log(
    api: &Api,
    lines: usize,
    level: Option<&str>,
    area: Option<&str>,
    search: Option<&str>,
    set_level: Option<&str>,
    folder: bool,
    report: Option<&Path>,
    days: u32,
    keep_paths: bool,
) -> Result<()> {
    let dir = applog::log_dir().ok_or_else(|| anyhow!("no app data folder (APPDATA / HOME)"))?;
    if folder {
        println!("{}", dir.display());
        return Ok(());
    }
    if let Some(l) = set_level {
        let lv = applog::Level::parse(l)
            .ok_or_else(|| anyhow!("--set-level error|warn|info|debug|trace"))?;
        let mut st = applog::AppSettings::load();
        st.log_level = lv.name().into();
        st.save()?;
        println!("log level: {}", lv.name());
        return Ok(());
    }
    if let Some(out) = report {
        let tools = api
            .tools_status()
            .ok()
            .and_then(|t| serde_json::to_value(t).ok());
        let r = applog::report::write(
            out,
            Some(&dir),
            &applog::report::ReportOptions {
                days,
                hide_paths: !keep_paths,
            },
            json!({
                "version": env!("CARGO_PKG_VERSION"),
                "os": std::env::consts::OS,
                "arch": std::env::consts::ARCH,
                "tools": tools,
            }),
        )?;
        println!("{} ({} files, {} bytes)", r.path, r.files.len(), r.bytes);
        return Ok(());
    }
    let f = LogRecentReq {
        lines: Some(lines),
        level: level.map(str::to_string),
        area: area.map(str::to_string),
        search: search.map(str::to_string),
        job: None,
        after: None,
    }
    .filter()?;
    let mut f = f;
    f.limit = lines.max(1);
    for l in applog::read_files(&dir, &f) {
        println!("{}", l.to_file_line());
    }
    Ok(())
}

/// The Mux extras in text.
fn print_extras(v: &Value) {
    for c in v["cover"].as_array().into_iter().flatten() {
        println!(
            "cover {}: {} from {}{} ({}×{}, {} bytes)",
            s(c, "slot"),
            s(c, "name"),
            s(c, "from_words"),
            if c["auto"] == true {
                ", kept by default"
            } else {
                ""
            },
            c["width"],
            c["height"],
            c["bytes"]
        );
    }
    println!("chapters {}:", s(v, "chapters_from_words"));
    for c in v["chapter_list"].as_array().into_iter().flatten() {
        let uk = c["name_uk"]
            .as_str()
            .map(|u| format!(" / {u}"))
            .unwrap_or_default();
        let note = c["note"]
            .as_str()
            .map(|u| format!("  ({u})"))
            .unwrap_or_default();
        let scene = c["scene"]["words"]
            .as_str()
            .map(|w| format!("  [{w}]"))
            .unwrap_or_default();
        println!(
            "  {:>2} {} {}{uk}{note}{scene}",
            c["n"],
            s(c, "time"),
            s(c, "name")
        );
    }
    for t in v["tags"].as_array().into_iter().flatten() {
        println!(
            "tag {} {} = {} [{}]",
            s(t, "target_words"),
            s(t, "name"),
            s(t, "value"),
            s(t, "state")
        );
    }
    for a in v["attachments_list"].as_array().into_iter().flatten() {
        println!(
            "attachment {} ({}, {}) from {}{}",
            s(a, "name"),
            s(a, "mime"),
            s(a, "kind"),
            s(a, "from"),
            if a["kept"] == true {
                ""
            } else {
                " — left out"
            }
        );
    }
    for f in v["fonts_report"].as_array().into_iter().flatten() {
        let uses: Vec<String> = f["uses"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|u| format!("{} cues of {}", u["cues"], s(u, "track")))
            .collect();
        println!(
            "font {}: {}{}{}",
            s(f, "name"),
            s(f, "status"),
            f["from"]
                .as_str()
                .map(|x| format!(" ({x})"))
                .unwrap_or_default(),
            if uses.is_empty() {
                String::new()
            } else {
                format!("; used by {}", uses.join(", "))
            }
        );
    }
    print_junk(v);
    if let Some(p) = v["partial"].as_str() {
        println!("note: {p}");
    }
}

fn print_junk(v: &Value) {
    for j in v["junk"].as_array().into_iter().flatten() {
        println!(
            "junk {} {} {} = {} ({}){}",
            s(j, "kind"),
            s(j, "target_words"),
            s(j, "name"),
            s(j, "value"),
            s(j, "reason"),
            if j["already"] == true {
                " — already left out"
            } else {
                ""
            }
        );
    }
}

fn pretty(v: &impl serde::Serialize) -> Result<String> {
    Ok(serde_json::to_string_pretty(v)?)
}

fn s(v: &Value, k: &str) -> String {
    match v.get(k) {
        Some(Value::String(x)) => x.clone(),
        Some(Value::Null) | None => String::new(),
        Some(x) => x.to_string(),
    }
}

/// `dubfit tools …`. Installs run as the user, after a y/N on a
/// terminal or `--yes`.
fn run_tools(api: &Api, action: &ToolsCmd) -> Result<()> {
    match action {
        ToolsCmd::Status { json } => {
            let st = api.tools_status()?;
            if *json {
                println!("{}", pretty(&json!(st))?);
                return Ok(());
            }
            println!("tools folder: {}", st.tools_dir.display());
            for t in &st.tools {
                println!(
                    "{:<12} {:<9} {:<10} {}",
                    t.tool,
                    t.status,
                    t.version.as_deref().unwrap_or("?"),
                    t.path
                        .as_ref()
                        .map(|p| p.display().to_string())
                        .unwrap_or_default()
                );
            }
            println!();
            for p in &st.packages {
                let how = match (&p.verification, &p.not_installable) {
                    (Some(v), None) => format!("one click ({v})"),
                    (_, Some(w)) => w.clone(),
                    _ => String::new(),
                };
                println!("{:<11} {:<9} {how}", p.name, p.version);
                if let Some(l) = &p.last {
                    println!("            last: {} — {}", l.state, l.message);
                }
            }
            if !st.blocking.is_empty() {
                println!("\nmissing required tools: {}", st.blocking.join(", "));
            }
            Ok(())
        }
        ToolsCmd::Updates { json } => {
            let u = api.tools_check_updates()?;
            if *json {
                println!("{}", pretty(&json!(u))?);
            } else {
                let st = api.tools_status()?;
                for p in st.packages.iter().filter(|p| p.update.is_some()) {
                    let x = p.update.as_ref().expect("filtered");
                    let line = match (&x.latest, x.newer, &x.error) {
                        (Some(l), true, None) => format!(
                            "{} → {l} (install: dubfit tools install {} --update)",
                            x.current, p.name
                        ),
                        (Some(l), true, Some(e)) => format!("{} → {l} ({e})", x.current),
                        (_, _, None) => format!("{} is the latest", x.current),
                        (_, _, Some(e)) => e.clone(),
                    };
                    println!("{:<11} {line}", p.name);
                }
            }
            Ok(())
        }
        ToolsCmd::AppleDlls {
            dir, get: false, ..
        } => {
            let r = api.tools_apple_dlls(&Caller::user(), dir.as_deref())?;
            println!("{}", pretty(&r)?);
            Ok(())
        }
        ToolsCmd::AppleDlls { yes, .. } => {
            let st = api.tools_status()?;
            let a = st
                .packages
                .iter()
                .find(|p| p.name == "qaac")
                .and_then(|p| p.apple_dlls.as_ref())
                .ok_or_else(|| anyhow!("the download table names no Apple installer"))?;
            eprintln!(
                "About to download Apple's current iTunes for Windows installer (about 200 MB) from {}\n  (Apple's link names no version, so no checksum is pinned: the length, the installer's structure and each DLL's size are checked)\nand take qaac's CoreAudio DLLs out of it. Nothing is installed or run; the installer is deleted afterwards.",
                a.url
            );
            if !*yes {
                confirm("Download?")?;
            }
            let j = api.tools_install_start(
                &Caller::user(),
                &ToolInstallReq {
                    package: "qaac".into(),
                    apple_dlls: true,
                    ..Default::default()
                },
            )?;
            let r = wait_job(api, j.job_id)?;
            println!("{}", pretty(&r.result.unwrap_or_default())?);
            Ok(())
        }
        ToolsCmd::Install {
            packages,
            yes,
            update,
            from,
        } => {
            if packages.is_empty() {
                bail!("name the packages to install (see `dubfit tools status`)");
            }
            if *update {
                api.tools_check_updates()?;
            }
            let st = api.tools_status()?;
            eprintln!("About to install:");
            for n in packages {
                let p = st
                    .packages
                    .iter()
                    .find(|p| &p.name == n)
                    .ok_or_else(|| anyhow!("no package '{n}' (see `dubfit tools status`)"))?;
                match (from, *update, &p.update) {
                    (Some(f), _, _) => eprintln!("  {n} from your file {}", f.display()),
                    (None, true, Some(u)) => eprintln!(
                        "  {n} {} from {} ({} bytes, SHA-256 {})",
                        u.latest.as_deref().unwrap_or("?"),
                        u.url.as_deref().unwrap_or("?"),
                        u.size.unwrap_or(0),
                        u.sha256.as_deref().unwrap_or("none")
                    ),
                    _ => eprintln!(
                        "  {n} {} from {} ({}, licence {}, verified by {})",
                        p.version,
                        p.url,
                        p.size
                            .map_or_else(|| "size not known".into(), |b| format!("{b} bytes")),
                        p.license,
                        p.verification
                            .as_deref()
                            .unwrap_or("nothing: not installable")
                    ),
                }
            }
            if !*yes {
                confirm("Download and install?")?;
            }
            let j = api.tools_install_start(
                &Caller::user(),
                &ToolInstallReq {
                    packages: packages.clone(),
                    update: *update,
                    from_file: from.clone(),
                    ..Default::default()
                },
            )?;
            let r = wait_job(api, j.job_id)?;
            println!("{}", pretty(&r.result.unwrap_or_default())?);
            Ok(())
        }
    }
}

/// A y/N question on the terminal; refuses without one (`--yes`).
fn confirm(question: &str) -> Result<()> {
    use std::io::{BufRead, IsTerminal, Write};
    if !std::io::stdin().is_terminal() {
        bail!("not on a terminal: pass --yes to download and install");
    }
    eprint!("{question} [y/N] ");
    let _ = std::io::stderr().flush();
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line)?;
    if !matches!(line.trim(), "y" | "Y" | "yes") {
        bail!("not installed");
    }
    Ok(())
}

/// Waits for a job, printing its progress on stderr.
fn wait_job(api: &Api, id: i64) -> Result<JobRecord> {
    eprintln!("job {id} started");
    let mut last = String::new();
    loop {
        let r = api.job_status(&JobReq {
            id,
            wait_secs: Some(0.5),
        })?;
        let line = format!("[{:>3.0}%] {}", r.progress * 100.0, r.message);
        if line != last && !r.state.is_finished() {
            eprintln!("  job {id} {line}");
            last = line;
        }
        if r.state.is_finished() {
            return match r.state {
                JobState::Succeeded => Ok(r),
                _ => bail!(
                    "job {id} ({}) {:?}: {}",
                    r.kind,
                    r.state,
                    r.error.clone().unwrap_or_default()
                ),
            };
        }
    }
}

/// The result of a gated call: waits for a started job, or explains how to
/// approve.
fn gate_result(api: &Api, out: GateOutcome, what: &str) -> Result<Value> {
    match out {
        GateOutcome::Started { job_id, .. } => {
            Ok(wait_job(api, job_id)?.result.unwrap_or_default())
        }
        GateOutcome::Done { result } => Ok(result),
        GateOutcome::Denied { reason } => bail!("{what} denied: {reason}"),
        GateOutcome::PendingApproval {
            approval_id,
            summary,
            ..
        } => {
            if summary.ends_with('\n') {
                print!("{summary}");
            } else {
                println!("{summary}");
            }
            bail!(
                "{what} needs approval (request #{approval_id}): review the plan above and re-run with --yes, or `dubfit -p {} approve {approval_id}`",
                api.project_path().unwrap_or_default().display()
            )
        }
    }
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    applog::init("cli");
    tracing::info!(
        target: "app",
        "dubfit {} started ({} {}): {}",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH,
        std::env::args().skip(1).collect::<Vec<_>>().join(" ")
    );
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    let yes = matches!(
        cli.cmd,
        Cmd::Render { yes: true, .. }
            | Cmd::Mux { yes: true, .. }
            | Cmd::SubsShift { yes: true, .. }
    );
    let approver: Arc<dyn dubfit_core::Approver> = match &cli.cmd {
        Cmd::Mcp { allow_render, .. } => Arc::new(DeferAll {
            allow_mcp: *allow_render,
        }),
        _ => cli::approver::for_cli(yes),
    };
    let api = Api::new(rt.handle(), jobs::default_workers(), approver);
    let user = Caller::user();

    match &cli.cmd {
        Cmd::New { path, settings } => {
            let info = api.project_create(
                &user,
                &ProjectCreateReq {
                    path: path.clone(),
                    settings: settings.req()?,
                },
            )?;
            println!(
                "created {} (cache {})",
                path.display(),
                info.cache_dir.display()
            );
            return Ok(());
        }
        Cmd::Validate {
            files,
            original_lang,
            name,
            video_tools,
            json,
        } => {
            let tools = match (&cli.project, video_tools) {
                (Some(p), None) => dubfit_core::pipeline::Session::open(p)?.tools,
                // Without a project: `--video-tools`, else the bundled
                // `tools\` (or `$DUBFIT_TOOLS_DIR`).
                (_, v) => dubfit_core::pipeline::tools_for(&Settings {
                    video_tools: v.clone(),
                    ..Default::default()
                }),
            };
            let r = release_check_with(
                &tools,
                &ReleaseCheckReq {
                    files: files.clone(),
                    original_lang: original_lang.clone(),
                    name: name.clone(),
                    mediainfo: false,
                },
            )?;
            if *json {
                println!("{}", pretty(&r)?);
            } else {
                print!("{}", r.describe());
            }
            if !r.passes {
                bail!("validation failed");
            }
            return Ok(());
        }
        Cmd::Tools { action } => return run_tools(&api, action),
        Cmd::Log {
            lines,
            level,
            area,
            search,
            set_level,
            folder,
            report,
            days,
            keep_paths,
        } => {
            return run_log(
                &api,
                *lines,
                level.as_deref(),
                area.as_deref(),
                search.as_deref(),
                set_level.as_deref(),
                *folder,
                report.as_deref(),
                *days,
                *keep_paths,
            );
        }
        Cmd::Ads {
            action: AdsCmd::Classifier { json },
        } => {
            let v = api.ad_classifier_status()?;
            if *json {
                println!("{}", pretty(&v)?);
            } else if v["enabled"] != true {
                println!(
                    "ad classifier off (keywords only); set it up in the app: Settings → Defaults → Ad classifier"
                );
            } else {
                println!(
                    "ad classifier {} · {} · key {} · prompt version {}",
                    s(&v, "by"),
                    s(&v, "base_url"),
                    if v["key_set"] == true {
                        format!("set ({})", s(&v, "key_store"))
                    } else {
                        "not set".into()
                    },
                    v["prompt_version"]
                );
                if v["sends_text_off_this_computer"] == true {
                    println!(
                        "note: the transcript text of ad candidates is sent to {}",
                        s(&v, "provider_label")
                    );
                }
                if let Some(p) = v["problem"].as_str() {
                    println!("problem: {p}");
                }
            }
            return Ok(());
        }
        Cmd::Ads {
            action: AdsCmd::Corpus { json },
        } => {
            let v = api.ads_corpus_stats()?;
            if *json {
                println!("{}", pretty(&v)?);
            } else {
                println!(
                    "ad corpus {} · {} entries ({} not an ad) · {}",
                    if v["enabled"] == true { "on" } else { "off" },
                    v["entries"],
                    v["not_an_ad"],
                    v["folder"].as_str().unwrap_or("no data folder")
                );
                for st in v["studios"].as_array().into_iter().flatten() {
                    println!(
                        "  {:<24} {:>5} entries  {:>4} not an ad",
                        s(st, "studio"),
                        st["entries"],
                        st["not_an_ad"]
                    );
                }
            }
            return Ok(());
        }
        Cmd::Name { naming, base } if cli.project.is_none() => {
            let base = base
                .clone()
                .ok_or_else(|| anyhow!("name needs --base FILE (or a project)"))?;
            // No project: the bundled `tools\` (or `$DUBFIT_TOOLS_DIR`).
            let tools = dubfit_core::pipeline::tools_for(&Settings::default());
            let n = dubfit_core::api::naming_from_base(
                &tools,
                &cli::release::NamingArgs::default().or(&naming_args(&naming.req())),
                &base,
            )?;
            print_naming(&n);
            return Ok(());
        }
        Cmd::Season { .. } => {
            let season = cli
                .season
                .clone()
                .ok_or_else(|| anyhow!("season commands need -S SEASON.dubseason"))?;
            let Cmd::Season { action } = cli.cmd else {
                unreachable!()
            };
            return run_season(&api, &user, &season, action);
        }
        Cmd::Mcp {
            stdio,
            http,
            port,
            allow_render: _,
        } => {
            if let Some(sp) = &cli.season {
                api.season_open(&SeasonOpenReq { path: sp.clone() })?;
            }
            if let Some(p) = &cli.project {
                api.project_open(&ProjectOpenReq { path: p.clone() })?;
            }
            let a2 = api.clone();
            std::thread::spawn(move || a2.log_startup("dubfit mcp"));
            return rt.block_on(run_mcp(api.clone(), *stdio, *http, *port));
        }
        _ => {}
    }
    let Some(path) = cli.project.clone() else {
        bail!("--project is required");
    };
    if let Some(sp) = &cli.season {
        api.season_open(&SeasonOpenReq { path: sp.clone() })?;
    }
    api.project_open(&ProjectOpenReq { path })?;
    let track = cli.track.clone();
    let ep = EpReq {
        ep: None,
        track: track.clone(),
    };
    let gated_hint = |e: ApiError, what: &str| -> anyhow::Error {
        if yes {
            anyhow!("{e}")
        } else {
            anyhow!("{e}\n({what} needs approval: review `dubfit plan` and re-run with --yes)")
        }
    };

    match cli.cmd {
        Cmd::New { .. }
        | Cmd::Validate { .. }
        | Cmd::Mcp { .. }
        | Cmd::Season { .. }
        | Cmd::Tools { .. }
        | Cmd::Log { .. } => {
            unreachable!()
        }
        Cmd::Ads { action } => run_ads(&api, &user, &ep, &track, action)?,
        Cmd::Provenance { json } => {
            let v = api.provenance_get(&ep)?;
            if json {
                println!("{}", pretty(&v)?);
            } else {
                println!("{}", s(&v, "line_uk"));
                for st in v["chain"].as_array().into_iter().flatten() {
                    println!("  - {}: {}", s(st, "kind"), s(st, "detail"));
                }
                if let Some(d) = v.get("dialnorm").filter(|d| !d.is_null()) {
                    println!(
                        "  dialnorm: source {} measured {} used {} ({})",
                        d["source"],
                        d["measured"],
                        d["used"],
                        s(d, "note")
                    );
                }
                for n in v["notes"].as_array().into_iter().flatten() {
                    println!("  note: {}", n.as_str().unwrap_or(""));
                }
            }
        }
        Cmd::Settings { settings } => {
            let i = api.project_settings_set(&user, &settings.req()?)?;
            println!("{}", pretty(&i.settings)?);
        }
        Cmd::Import {
            base,
            reference,
            ref_stream,
            dub,
            dub_stream,
        } => {
            let r = api.sources_import(
                &user,
                &ImportReq {
                    ep: None,
                    base,
                    reference,
                    ref_stream,
                    dub,
                    dub_stream,
                    subs: vec![],
                },
            )?;
            println!("{}", r.lines.join("\n"));
        }
        Cmd::Analyze {
            ratio,
            all,
            speed_strategy,
            drift_plan,
            sync_tolerance_ms,
            no_ads,
            no_llm,
            reference,
            wide,
        } => {
            let req = |t: Option<String>| AnalyzeReq {
                ep: None,
                track: t,
                ratio: ratio.clone(),
                speed_strategy: speed_strategy.clone(),
                drift_plan: drift_plan.clone(),
                sync_tolerance_ms,
                sync_limit_ms: None,
                ads: Some(!no_ads),
                llm: no_llm.then_some(false),
                reference: reference.clone(),
                search: wide.then(|| "wide".to_string()),
            };
            if all && (reference.is_some() || wide) {
                bail!("--reference and --wide work on one fitted track (-t), not --all");
            }
            let jobs = if all && !no_ads && !no_llm {
                api.analyze_all(&user, &ep)?
            } else if all {
                let fits = api.fits_list()?;
                let mut v = Vec::new();
                for f in fits["fits"].as_array().into_iter().flatten() {
                    if f["in_layout"] == json!(true) {
                        v.push(
                            api.analyze_sync(&user, &req(f["track"].as_str().map(String::from)))?,
                        );
                    }
                }
                v
            } else {
                vec![api.analyze_sync(&user, &req(track.clone()))?]
            };
            for j in jobs {
                let r = wait_job(&api, j.job_id)?.result.unwrap_or_default();
                println!("== {}\n{}", s(&r, "track"), s(&r, "summary"));
            }
        }
        Cmd::Predict => {
            let j = api.sync_predict(
                &user,
                &EpReq {
                    ep: None,
                    track: track.clone(),
                },
            )?;
            let r = wait_job(&api, j.job_id)?.result.unwrap_or_default();
            let p = &r["predicted"];
            println!(
                "{}: predicted sync {} (sync tolerance {} ms)",
                s(&r, "track"),
                s(&r, "words"),
                p["tolerance_ms"]
            );
            let tol = p["tolerance_ms"].as_f64().unwrap_or(40.0);
            let frame = p["frame_ms"].as_f64().unwrap_or(1024.0 / 48.0);
            for x in p["stretches"].as_array().into_iter().flatten() {
                let Ok(st) = serde_json::from_value::<edl::Stretch>(x.clone()) else {
                    continue;
                };
                println!(
                    "  {} {}: {} (total {:.1} ms)",
                    if st.total_ms > tol { "over " } else { "     " },
                    st.kind.as_str(),
                    dubfit_core::predict::stretch_words(&st, frame, "audio"),
                    st.total_ms
                );
            }
            if r["review_items"].as_u64().unwrap_or(0) > 0 {
                println!("  {} sync step(s) to review in Check", r["review_items"]);
            }
        }
        Cmd::Sync { op } => run_sync(&api, &user, &ep, &track, op)?,
        Cmd::Pool => {
            let v = api.pool_list()?;
            for src in v["sources"].as_array().into_iter().flatten() {
                println!(
                    "source #{}{} {}",
                    s(src, "id"),
                    if src["base"] == json!(true) {
                        " (base)"
                    } else {
                        ""
                    },
                    s(src, "path")
                );
                for t in src["streams"].as_array().into_iter().flatten() {
                    println!(
                        "  [{}] {:<5} {:<10} {:<9} {:<4} {}{}",
                        if t["included"] == json!(true) {
                            "x"
                        } else {
                            " "
                        },
                        s(t, "track"),
                        s(t, "kind"),
                        s(t, "codec"),
                        s(t, "lang"),
                        t["title"].as_str().unwrap_or(""),
                        t["treatment"]
                            .as_str()
                            .map(|x| format!("  → {x} #{}", s(t, "position")))
                            .unwrap_or_default()
                    );
                }
            }
        }
        Cmd::Source { action } => {
            let v = match action {
                SourceCmd::Add { path, no_include } => api.source_add(
                    &user,
                    &SourceAddReq {
                        path,
                        auto_include: !no_include,
                    },
                )?["layout"]
                    .clone(),
                SourceCmd::Remove { id } => api.source_remove(&user, &SourceIdReq { id })?,
                SourceCmd::Base { id } => api.base_set(&user, &SourceIdReq { id })?,
            };
            print_layout(&v);
        }
        Cmd::Layout { action } => run_layout(&api, &user, action)?,
        Cmd::Fits => println!("{}", pretty(&api.fits_list()?)?),
        Cmd::RefCheck { tracks } => {
            let j = api.reference_check(
                &user,
                &ReferenceCheckReq {
                    ep: None,
                    tracks: (!tracks.is_empty()).then_some(tracks),
                },
            )?;
            let r = wait_job(&api, j.job_id)?.result.unwrap_or_default();
            let fits = r["fits"].as_array().cloned().unwrap_or_default();
            if fits.is_empty() {
                println!("nothing to check: every fit was checked");
            }
            for f in fits {
                println!("{}: {}", s(&f, "track"), s(&f, "words"));
            }
        }
        Cmd::Speed { json } => {
            let v = api.speed_segments(&ep)?;
            if json {
                println!("{}", pretty(&v)?);
            } else {
                println!(
                    "variable speed: {}; EDL {}; {} speed item(s)",
                    v["variable"],
                    s(&v, "edl_mode"),
                    v["speed_items"]
                );
                println!(
                    "  #  dub range (s)          ref range (s)          speed      ratio              pitch class      pitch st (resample)  conf"
                );
                for g in v["segments"].as_array().into_iter().flatten() {
                    let f = |k: &str| g[k].as_f64().unwrap_or(f64::NAN);
                    println!(
                        "  {:<2} {:>9.3}–{:<10.3} {:>9.3}–{:<10.3} {:<10.6} {:<18} {:<16} {:>+6.2} ({:>+6.2})       {:.2}/{:.2}",
                        g["index"],
                        f("dub_start"),
                        f("dub_end"),
                        f("ref_start"),
                        f("ref_end"),
                        f("speed"),
                        g["ratio"].as_str().unwrap_or("-"),
                        g["pitch_class"].as_str().unwrap_or("-"),
                        f("pitch_measured_st"),
                        f("pitch_if_resampled_st"),
                        f("confidence"),
                        f("speed_confidence"),
                    );
                }
                for n in v["notes"].as_array().into_iter().flatten() {
                    if let Some(n) = n.as_str() {
                        println!("note: {n}");
                    }
                }
            }
        }
        Cmd::Subsync { action } => run_subsync(&api, &user, action)?,
        Cmd::Speech { track } => {
            let j = api.speech_timeline(&user, &TrackReq { track })?;
            let r = wait_job(&api, j.job_id)?.result.unwrap_or_default();
            println!("{}", pretty(&r)?);
        }
        Cmd::RetimePlan { out: _, json } => {
            let p = api.fps_plan(&FpsPlanReq {
                track: track.clone(),
                ..Default::default()
            })?;
            if json {
                println!("{}", pretty(&p["plan"])?);
            } else {
                println!("{}", p["describe"].as_str().unwrap_or(&s(&p, "message")));
                print_blocked(&api, &ep);
            }
        }
        Cmd::SubsShift {
            input,
            output,
            src_delay_ms,
            out_delay_ms,
            yes: _,
        } => {
            let out = api.subs_shift(
                &user,
                &SubsShiftReq {
                    ep: None,
                    track: track.clone(),
                    input,
                    output: output.clone(),
                    src_delay_ms,
                    out_delay_ms,
                },
            )?;
            let r = gate_result(&api, out, "overwriting the subtitle file")?;
            println!("{}", s(&r, "report"));
            println!("wrote {}", output.display());
            if let Some(c) = r["constant_shift_ms"].as_f64() {
                println!(
                    "constant shift {c:+.3} ms: mkvmerge --sync TID:{c:.0} on the original track is the lossless alternative"
                );
            }
        }
        Cmd::Mux {
            yes: _,
            out_dir,
            naming,
            keep_audio,
            keep_base_ukr,
            no_base_subs,
            dub_subs,
            subs,
            no_sync,
            legacy,
            qc_override,
            json,
        } => {
            let extra_subs = subs
                .iter()
                .map(|x| parse_sub(x))
                .collect::<Result<Vec<_>>>()?;
            let req = MuxReq {
                ep: None,
                out_dir,
                naming: naming.req(),
                keep_audio,
                keep_base_ukr,
                no_base_subs,
                dub_subs,
                extra_subs,
                no_sync,
                legacy,
                qc_override: qc_override.clone(),
                reason_at_approval: false,
            };
            let out = api.mux(&user, &req).map_err(|e| gated_hint(e, "mux"))?;
            if let GateOutcome::Started { .. } = &out {
                // The plan was approved: show it like before.
                if let Some(a) = api.approvals_list()?.last() {
                    print!("{}", a.summary);
                }
            }
            let r = gate_result(&api, out, "mux")?;
            println!("wrote {}", s(&r, "output"));
            for w in r["mkvmerge_warnings"].as_array().into_iter().flatten() {
                println!("mkvmerge: {}", w.as_str().unwrap_or(""));
            }
            print!("{}", s(&r, "validation"));
            if r["sync"].is_string() {
                println!("post-mux sync: {}", s(&r, "sync"));
            }
            for t in r["tracks"].as_array().into_iter().flatten() {
                println!("post-mux: {}", t.as_str().unwrap_or(""));
            }
            if json {
                println!("{}", pretty(&r)?);
            }
            if r["passes"] == json!(false) {
                bail!("the muxed file fails the rules validator");
            }
            if r["sync_pass"] == json!(false) {
                bail!("the post-mux sync check failed");
            }
        }
        Cmd::Extras { json } => {
            let v = api.mux_extras(&ep)?;
            if json {
                println!("{}", pretty(&v)?);
            } else {
                print_extras(&v);
            }
        }
        Cmd::Cover {
            slot,
            file,
            base,
            frame,
            remove,
            default,
        } => {
            let from = if file.is_some() {
                "file"
            } else if base.is_some() {
                "base"
            } else if frame.is_some() {
                "frame"
            } else if remove {
                "none"
            } else if default {
                "default"
            } else {
                bail!("give --file, --base, --frame, --remove or --default");
            };
            let v = api.mux_cover_set(
                &user,
                &MuxCoverReq {
                    slot,
                    from: from.into(),
                    path: file,
                    attachment: base,
                    at: frame,
                },
            )?;
            println!("{}", s(&v, "done"));
            print_extras(&v);
        }
        Cmd::Chapters { action } => run_chapters(&api, &user, &ep, action)?,
        Cmd::Tags { action } => run_tags(&api, &user, action)?,
        Cmd::Fonts { action } => {
            let r = match action {
                FontsCmd::Add { file } => MuxFontsReq {
                    op: "add".into(),
                    path: file,
                },
                FontsCmd::Remove { file } => MuxFontsReq {
                    op: "remove".into(),
                    path: file,
                },
            };
            let v = api.mux_fonts(&user, &r)?;
            println!("{}", s(&v, "done"));
            print_extras(&v);
        }
        Cmd::Mediainfo { file, save, json } => {
            let v = api.mediainfo(&MediaInfoReq {
                ep: ep.ep.clone(),
                path: file,
                save,
            })?;
            if json {
                println!("{}", pretty(&v)?);
            } else {
                print!("{}", s(&v, "text"));
                for c in v["checks"].as_array().into_iter().flatten() {
                    println!("{}: {}", s(c, "severity"), s(c, "text"));
                }
                if v["saved"].is_string() {
                    println!("saved {}", s(&v, "saved"));
                }
            }
        }
        Cmd::Name { naming, base } => {
            let n = api.naming_preview(&NamingPreviewReq {
                ep: None,
                naming: naming.req(),
                base,
            })?;
            print_naming(&n);
        }
        Cmd::Review { action } => match action {
            None | Some(ReviewCmd::List) => {
                let v = api.review_list(&ep)?;
                let items = v["items"].as_array().cloned().unwrap_or_default();
                if items.is_empty() {
                    println!("no review items");
                }
                for r in items {
                    println!(
                        "#{} [{}] {} — out {:.3}–{:.3} s — {}",
                        s(&r, "id"),
                        s(&r, "kind"),
                        s(&r, "message"),
                        r["start_secs"].as_f64().unwrap_or(0.0),
                        r["end_secs"].as_f64().unwrap_or(0.0),
                        match r["resolved"].as_str() {
                            Some(o) => format!("RESOLVED: {o}"),
                            None => format!("open (default {})", s(&r, "default_option")),
                        }
                    );
                    for o in r["options"].as_array().into_iter().flatten() {
                        println!("    {:<8} {}", s(o, "name"), s(o, "description"));
                    }
                }
            }
            Some(ReviewCmd::Resolve { id, option }) => {
                let v = api.review_accept(
                    &user,
                    &ReviewItemReq {
                        ep: None,
                        track: track.clone(),
                        item: id,
                        option: Some(option),
                        more: None,
                        reason: None,
                    },
                )?;
                println!("{}", s(&v, "edl"));
            }
        },
        Cmd::Edl => {
            match api.edl_get(&ep) {
                Ok(v) => print!("{}", s(&v, "describe")),
                Err(_) => println!("no EDL yet"),
            }
            if let Ok(a) = api.analysis_get(&AnalysisGetReq {
                track: track.clone(),
                ..Default::default()
            }) {
                println!("{}", s(&a, "summary"));
                for n in a["notes"].as_array().into_iter().flatten() {
                    println!("note: {}", n.as_str().unwrap_or(""));
                }
            }
        }
        Cmd::Edit {
            op:
                EditCmd::Range {
                    action,
                    start,
                    end,
                    tracks,
                    ratio,
                    length,
                    no_snap,
                },
        } => {
            let r = api.edit_range(
                &user,
                &EditReq {
                    track: if tracks.is_empty() {
                        track.clone()
                    } else {
                        None
                    },
                    tracks: (!tracks.is_empty()).then_some(tracks),
                    action,
                    start,
                    end,
                    ratio,
                    length,
                    snap: Some(!no_snap),
                    ..Default::default()
                },
            )?;
            println!("{}", s(&r, "label"));
            for k in r["skipped"].as_array().into_iter().flatten() {
                println!("not in {}: {}", s(k, "name"), s(k, "reason"));
            }
        }
        Cmd::Edit {
            op:
                EditCmd::Pitch {
                    start,
                    end,
                    ratio,
                    from_fps,
                    to_fps,
                    json,
                },
        } => {
            let v = api.speed_pitch(&dubfit_core::types::SpeedPitchReq {
                ep: None,
                track: track.clone(),
                start,
                end: Some(end),
                ratio,
                from_fps,
                to_fps,
                picture: None,
            })?;
            if json {
                println!("{}", pretty(&v)?);
            } else {
                println!("{}: {}", s(&v, "suggest"), s(&v, "words"));
                if v["spectral_words"].is_string() {
                    println!("spectrum: {}", s(&v, "spectral_words"));
                }
            }
        }
        Cmd::Edit { op } => {
            let v = api.edl_get(&ep)?;
            let ch = v["edl"]["channels"].as_u64().unwrap_or(2) as usize;
            let n = v["edl"]["frame_samples"].as_i64().unwrap_or(1).max(1);
            let rate = v["edl"]["rate"].as_f64().unwrap_or(48_000.0);
            let op = match op {
                EditCmd::Gain { item, db, end } => json!({"op": "set_gain",
                    "item": item, "start_db": dbs(&db, ch)?,
                    "end_db": end.map(|e| dbs(&e, ch)).transpose()?}),
                EditCmd::Xfade {
                    item,
                    in_ms,
                    out_ms,
                } => json!({"op": "set_crossfade", "item": item, "in_ms": in_ms, "out_ms": out_ms}),
                EditCmd::Split { secs } => {
                    json!({"op": "split", "at": ((secs * rate / n as f64).round() as i64) * n})
                }
                EditCmd::Slip { item, frames } => {
                    json!({"op": "slip", "item": item, "delta": frames * n})
                }
                EditCmd::Move { boundary, frames } => {
                    json!({"op": "move_boundary", "boundary": boundary, "delta": frames * n})
                }
                EditCmd::Range { .. } | EditCmd::Pitch { .. } => unreachable!("handled above"),
            };
            let r = api.edl_apply(
                &user,
                &EdlApplyReq {
                    ep: None,
                    track: track.clone(),
                    ops: vec![op],
                },
            )?;
            print!("{}", s(&r, "describe"));
        }
        Cmd::Plan { json } => {
            let p = api.render_plan(&ep)?;
            if json {
                println!("{}", pretty(&p.plan)?);
            } else {
                print!("{}", p.describe);
                for b in &p.blocked {
                    println!("render blocked: {b}");
                }
            }
        }
        Cmd::Render {
            all: true,
            no_qc,
            no_sync,
            accept_suggestions,
            ..
        } => {
            let out = api
                .render_all(
                    &user,
                    &RenderAllReq {
                        ep: None,
                        tracks: track.clone().map(|t| vec![t]),
                        no_qc,
                        no_sync,
                        accept_suggestions,
                    },
                )
                .map_err(|e| gated_hint(e, "render"))?;
            let r = gate_result(&api, out, "render")?;
            for j in r["jobs"].as_array().into_iter().flatten() {
                let id = j["job_id"].as_i64().unwrap_or_default();
                let res = wait_job(&api, id)?.result.unwrap_or_default();
                println!(
                    "{}: wrote {}{}",
                    s(j, "track"),
                    s(&res, "output"),
                    res["qc_overall"]
                        .as_str()
                        .map(|q| format!(" · QC {q}"))
                        .unwrap_or_default()
                );
            }
        }
        Cmd::Render {
            yes: _,
            out,
            no_qc,
            no_sync,
            accept_suggestions,
            ..
        } => {
            let out = api
                .render(
                    &user,
                    &RenderReq {
                        ep: None,
                        track: track.clone(),
                        out,
                        no_qc,
                        no_sync,
                        accept_suggestions,
                    },
                )
                .map_err(|e| gated_hint(e, "render"))?;
            let r = gate_result(&api, out, "render")?;
            println!("wrote {}", s(&r, "output"));
            for n in r["encoder_notes"].as_array().into_iter().flatten() {
                println!("note: {}", n.as_str().unwrap_or(""));
            }
            if r["kind"] == "retime" {
                println!("{}", s(&r, "plan"));
                if let Some(t) = r["timings"].as_array() {
                    let parts: Vec<String> = t
                        .iter()
                        .filter_map(|x| Some(format!("{} {:.1} s", x[0].as_str()?, x[1].as_f64()?)))
                        .collect();
                    println!("timings: {}", parts.join(" | "));
                }
                if let Some(p) = r["pitch"].get("message") {
                    println!("{}", p.as_str().unwrap_or(""));
                }
            } else {
                println!(
                    "encoder {}, {} patch(es); budget {}",
                    s(&r, "encoder"),
                    s(&r, "patches"),
                    r["budget"]
                );
                for x in r["rounds"].as_array().into_iter().flatten() {
                    println!("{}", x.as_str().unwrap_or(""));
                }
            }
            println!(
                "mux note: the output is in reference stream-frame time; mux it with the reference's container delay ({:+.3} ms)",
                r["ref_container_delay_ms"].as_f64().unwrap_or(0.0)
            );
            if r["qc"].is_string() {
                print!("QC:\n{}", s(&r, "qc"));
            }
        }
        Cmd::Qc { no_sync, json } => {
            let j = api.qc_run(
                &user,
                &QcRunReq {
                    ep: None,
                    track: track.clone(),
                    checks: if no_sync {
                        vec!["basic".into()]
                    } else {
                        vec![]
                    },
                },
            )?;
            let r = wait_job(&api, j.job_id)?.result.unwrap_or_default();
            if json {
                println!("{}", pretty(&r["report"])?);
            } else {
                print!("{}", s(&r, "describe"));
            }
        }
        Cmd::QcKeep {
            start,
            end,
            reason,
            remove,
        } => {
            let v = api.qc_keep(
                &user,
                &QcKeepReq {
                    ep: None,
                    track: track.clone(),
                    check: None,
                    start,
                    end,
                    reason,
                    remove,
                },
            )?;
            println!("{}", s(&v, "label"));
        }
        Cmd::History => {
            for n in api.history_list()? {
                println!(
                    "{} {:>4} ← {:<4} {:<5} {}{}{}{}",
                    if n.is_head {
                        "*"
                    } else if n.on_head_path {
                        "|"
                    } else {
                        " "
                    },
                    n.id,
                    n.parent.map(|p| p.to_string()).unwrap_or_default(),
                    n.actor.as_str(),
                    n.summary,
                    n.label.map(|l| format!(" [{l}]")).unwrap_or_default(),
                    n.batch.map(|b| format!(" {{{b}}}")).unwrap_or_default(),
                    if n.has_snapshot { " (snapshot)" } else { "" }
                );
            }
        }
        Cmd::Undo => println!("{}", api.undo()?.message),
        Cmd::Redo => println!("{}", api.redo()?.message),
        Cmd::Revert { node, batch } => {
            println!("{}", api.revert(&RevertReq { node, batch })?.message)
        }
        Cmd::Checkpoint { label } => println!("{}", api.checkpoint(&LabelReq { label })?.message),
        Cmd::SessionLog {
            session,
            sessions,
            json,
        } => {
            let v = api.session_log(
                &SessionLogReq {
                    session,
                    sessions: Some(sessions),
                    limit: None,
                },
                None,
            )?;
            if json {
                println!("{}", pretty(&v)?);
            } else if sessions {
                for x in v["sessions"].as_array().into_iter().flatten() {
                    println!(
                        "{} · {} calls, {} errors · {}",
                        s(x, "session"),
                        x["calls"],
                        x["errors"],
                        applog::format_utc(x["last_ms"].as_i64().unwrap_or(0))
                    );
                }
            } else {
                for x in v["calls"].as_array().into_iter().flatten() {
                    println!(
                        "{} {} {:<22} {:<8} {:>6} ms  {}",
                        applog::format_utc(x["ts_ms"].as_i64().unwrap_or(0)),
                        s(x, "session"),
                        s(x, "tool"),
                        if x["ok"] == true {
                            "ok".to_string()
                        } else {
                            s(x, "error_kind")
                        },
                        x["ms"],
                        s(x, "summary")
                    );
                }
            }
        }
        Cmd::Jobs { action } => match action {
            None | Some(JobsCmd::List) => {
                let all = api.jobs_list()?;
                if all.is_empty() {
                    println!("no jobs");
                }
                for j in all {
                    println!(
                        "{:>4} {:<8} {:<11} {:>3.0}% {} — {}{}",
                        j.id,
                        j.kind,
                        format!("{:?}", j.state).to_lowercase(),
                        j.progress * 100.0,
                        j.label,
                        j.message,
                        j.error.map(|e| format!(" ({e})")).unwrap_or_default()
                    );
                }
            }
            Some(JobsCmd::Status { id, wait }) => {
                let r = api.job_status(&JobReq {
                    id,
                    wait_secs: wait,
                })?;
                println!("{}", pretty(&r)?);
            }
            Some(JobsCmd::Log { id, tail, json }) => {
                let v = api.job_log(&JobLogReq { id, tail })?;
                if json {
                    println!("{}", pretty(&v)?);
                } else {
                    println!("job {id} · {} · {}", s(&v, "label"), s(&v, "state"));
                    for st in v["stages"].as_array().into_iter().flatten() {
                        let secs = match (st["started_ms"].as_i64(), st["ended_ms"].as_i64()) {
                            (Some(a), Some(b)) => format!(" {:.1} s", (b - a) as f64 / 1000.0),
                            _ => String::new(),
                        };
                        println!("  [{}] {}{secs}", s(st, "state"), s(st, "name"));
                    }
                    if let Some(e) = v["error"].as_str() {
                        println!("error: {e}");
                    }
                    print!("{}", v["text"].as_str().unwrap_or(""));
                }
            }
            Some(JobsCmd::Cancel { id }) => match api.job_cancel(&JobReq {
                id,
                wait_secs: None,
            }) {
                Ok(r) => println!("job {id}: {:?}", r.state),
                Err(e) => bail!(
                    "{e} (a job can only be cancelled by the process running it: the MCP server or GUI)"
                ),
            },
        },
        Cmd::Approvals => {
            for a in api.approvals_list()? {
                println!(
                    "#{} {} {:?} by {} — {:?}{}",
                    a.id,
                    a.op,
                    a.kinds,
                    a.actor,
                    a.state,
                    a.job_id.map(|j| format!(" (job {j})")).unwrap_or_default()
                );
            }
        }
        Cmd::Approve { id } => {
            let out = api.approve(&user, &IdReq { id })?;
            let r = gate_result(&api, out, "approval")?;
            println!("{}", pretty(&r)?);
        }
        Cmd::Deny { id } => {
            let a = api.deny(&IdReq { id })?;
            println!("#{} {:?}", a.id, a.state);
        }
    }
    Ok(())
}

/// `dubfit ads …` (project commands).
fn run_ads(
    api: &Api,
    user: &Caller,
    ep: &EpReq,
    track: &Option<String>,
    action: AdsCmd,
) -> Result<()> {
    match action {
        AdsCmd::Corpus { .. } | AdsCmd::Classifier { .. } => unreachable!(),
        AdsCmd::Detect {
            no_transcribe,
            no_residual,
            no_ref_vad,
            whole,
            windows_only,
            model,
            design_flags,
            anime_mal,
            llm,
            no_llm,
            json,
        } => {
            let j = api.ads_detect(
                user,
                &AdsDetectReq {
                    ep: None,
                    track: track.clone(),
                    transcribe: Some(!no_transcribe),
                    residual: Some(!no_residual),
                    reference_vad: Some(!no_ref_vad),
                    whole_track: Some(whole || !windows_only),
                    model,
                    design_flags,
                    anime_mal,
                    signatures: None,
                    llm: if no_llm {
                        Some(false)
                    } else if llm {
                        Some(true)
                    } else {
                        None
                    },
                },
            )?;
            let r = wait_job(api, j.job_id)?.result.unwrap_or_default();
            if json {
                println!("{}", pretty(&r)?);
            } else {
                println!("{}", s(&r, "summary"));
                for n in r["notes"].as_array().into_iter().flatten() {
                    println!("note: {}", n.as_str().unwrap_or(""));
                }
                print_ads(&r["candidates"]);
            }
        }
        AdsCmd::List { json } => {
            let v = api.ads_candidates(ep)?;
            if json {
                println!("{}", pretty(&v)?);
            } else {
                println!("{}", s(&v["ads"], "summary"));
                print_ads(&v["ads"]["candidates"]);
            }
        }
        AdsCmd::Text { json } => {
            let v = api.speech_text(&EpReq {
                ep: None,
                track: track.clone(),
            })?;
            if json {
                println!("{}", pretty(&v)?);
            } else {
                if let Some(m) = v["missing"].as_str() {
                    println!("{m}");
                }
                for l in v["lines"].as_array().into_iter().flatten() {
                    let t = |k: &str| {
                        l[k].as_f64()
                            .map(|x| format!("{x:9.3}"))
                            .unwrap_or_else(|| "      cut".into())
                    };
                    let res = if l["residual"] == json!(true) {
                        " (residual)"
                    } else {
                        ""
                    };
                    let ad = if l["ad"].is_object() {
                        format!(
                            "  [ad {} {}]",
                            s(&l["ad"], "category"),
                            s(&l["ad"], "action")
                        )
                    } else {
                        String::new()
                    };
                    println!(
                        "#{:<4} {} {}  {}{res}{ad}",
                        s(l, "n"),
                        t("start"),
                        t("end"),
                        s(l, "text")
                    );
                }
            }
        }
        AdsCmd::Noise {
            dub_start,
            dub_end,
            not,
        } => {
            let v = api.ads_noise(
                user,
                &AdsNoiseReq {
                    ep: None,
                    track: track.clone(),
                    dub_start,
                    dub_end,
                    noise: !not,
                },
            )?;
            println!("{}", s(&v, "label"));
        }
        AdsCmd::Mark {
            start,
            end,
            category,
            action,
        } => {
            let v = api.ads_mark(
                user,
                &AdsMarkReq {
                    ep: None,
                    track: track.clone(),
                    start,
                    end,
                    category,
                    action,
                },
            )?;
            println!("{}", pretty(&v)?);
        }
        AdsCmd::Label {
            id,
            category,
            action,
            reason,
        } => {
            let v = api.ads_label(
                user,
                &AdsLabelReq {
                    ep: None,
                    track: track.clone(),
                    item: id,
                    category,
                    action,
                    reason,
                },
            )?;
            println!("{}", pretty(&v)?);
        }
        AdsCmd::Subtitles {
            sub,
            again,
            list,
            llm,
            no_llm,
            json,
        } => {
            if !list {
                let j = api.subtitle_ads_detect(
                    user,
                    &SubAdsDetectReq {
                        ep: None,
                        track: sub.clone(),
                        llm: if no_llm {
                            Some(false)
                        } else if llm {
                            Some(true)
                        } else {
                            None
                        },
                        again,
                    },
                )?;
                wait_job(api, j.job_id)?;
            }
            let v = api.subtitle_ads(&SubAdsReq {
                ep: None,
                track: sub,
            })?;
            if json {
                println!("{}", pretty(&v)?);
            } else {
                for t in v["tracks"].as_array().into_iter().flatten() {
                    println!("== {} ({})", s(t, "track_name"), s(t, "track"));
                    if let Some(n) = t["note"].as_str() {
                        println!("  {n}");
                    }
                    for f in t["findings"].as_array().into_iter().flatten() {
                        println!(
                            "  {:<16} {:>8.2}  {:<12} {:<10} → {:<6} {}",
                            s(f, "key"),
                            f["start_secs"].as_f64().unwrap_or(0.0),
                            s(f, "kind"),
                            s(f, "state"),
                            s(f, "action"),
                            if f["decided_by"] == "auto" {
                                // A QR code removed by the scan.
                                format!("{} (auto)", s(f, "reason"))
                            } else {
                                s(f, "text").lines().next().unwrap_or("").to_string()
                            }
                        );
                    }
                }
            }
        }
        AdsCmd::SubDecide {
            sub,
            finding,
            action,
        } => {
            let v = api.subtitle_ad_decide(
                user,
                &SubAdDecideReq {
                    ep: None,
                    track: sub,
                    finding,
                    // `not-an-ad`: kept, and the corpus says so.
                    not_ad: matches!(action.as_str(), "not-an-ad" | "not_an_ad").then_some(true),
                    action: match action.as_str() {
                        "suggested" => None,
                        "not-an-ad" | "not_an_ad" => Some("keep".into()),
                        _ => Some(action),
                    },
                },
            )?;
            println!("{}", s(&v, "label"));
        }
        AdsCmd::Transcribe { ranges, model } => {
            let ranges = ranges
                .iter()
                .map(|r| -> Result<(f64, f64)> {
                    let (a, b) = r
                        .split_once(':')
                        .ok_or_else(|| anyhow!("--range {r}: use START:END"))?;
                    Ok((a.parse()?, b.parse()?))
                })
                .collect::<Result<Vec<_>>>()?;
            let j = api.ads_transcribe(
                user,
                &AdsTranscribeReq {
                    ep: None,
                    track: track.clone(),
                    ranges,
                    model,
                },
            )?;
            let r = wait_job(api, j.job_id)?.result.unwrap_or_default();
            for p in r["pieces"].as_array().into_iter().flatten() {
                println!("== {} {}", s(p, "tag"), p["span"]);
                for g in p["segments"].as_array().into_iter().flatten() {
                    println!(
                        "  {:>8.2}–{:<8.2} [{}] {}",
                        g["start"].as_f64().unwrap_or(0.0),
                        g["end"].as_f64().unwrap_or(0.0),
                        s(g, "category"),
                        s(g, "text")
                    );
                }
            }
        }
    }
    Ok(())
}

/// `dubfit sync …`.
fn run_sync(
    api: &Api,
    user: &Caller,
    ep: &EpReq,
    track: &Option<String>,
    op: SyncCmd,
) -> Result<()> {
    use cli::timearg::{parse_offset, parse_time};
    let t = |x: &str| parse_time(x).map_err(|e| anyhow!(e));
    let print_sections = |v: &Value| {
        for x in v["sections"].as_array().into_iter().flatten() {
            println!(
                "  section {}: base {}–{}  file {}–{}  {}",
                s(x, "number"),
                dubfit_core::editor::tc(x["base_start"].as_f64().unwrap_or(0.0)),
                dubfit_core::editor::tc(x["base_end"].as_f64().unwrap_or(0.0)),
                dubfit_core::editor::tc(x["file_start"].as_f64().unwrap_or(0.0)),
                dubfit_core::editor::tc(x["file_end"].as_f64().unwrap_or(0.0)),
                s(x, "words")
            );
        }
    };
    let edit = |req: SyncEditReq| -> Result<Value> {
        api.sync_edit(
            user,
            &SyncEditReq {
                track: track.clone(),
                ..req
            },
        )
        .map_err(Into::into)
    };
    match op {
        SyncCmd::List => {
            let v = api.sync_edits(ep)?;
            print_sections(&v);
            for p in v["points"].as_array().into_iter().flatten() {
                println!("  point #{}: {}", s(p, "id"), s(p, "words"));
            }
            for e in v["edits"].as_array().into_iter().flatten() {
                println!("  change #{}: {}", s(e, "id"), s(e, "words"));
            }
        }
        SyncCmd::Offset {
            at,
            offset,
            preview,
        } => {
            let o = parse_offset(&offset.join(" ")).map_err(|e| anyhow!(e))?;
            let v = edit(SyncEditReq {
                op: "offset".into(),
                section_at: Some(t(&at)?),
                offset: Some(o),
                preview,
                ..Default::default()
            })?;
            println!("{}", s(&v, "words"));
            print_sections(&v);
        }
        SyncCmd::Boundary { at, to } => {
            let v = edit(SyncEditReq {
                op: "boundary".into(),
                at: Some(t(&at)?),
                to: Some(t(&to)?),
                ..Default::default()
            })?;
            println!("{}", s(&v, "words"));
        }
        SyncCmd::Split { at } => {
            let v = edit(SyncEditReq {
                op: "split".into(),
                at: Some(t(&at)?),
                ..Default::default()
            })?;
            println!("{}", s(&v, "words"));
        }
        SyncCmd::Point {
            op: PointCmd::Add { base, file },
        } => {
            let v = edit(SyncEditReq {
                op: "point_add".into(),
                base_t: Some(t(&base)?),
                file_t: Some(t(&file)?),
                ..Default::default()
            })?;
            println!("point #{}: {}", s(&v, "point"), s(&v, "words"));
        }
        SyncCmd::Point {
            op: PointCmd::Remove { id },
        } => {
            let v = edit(SyncEditReq {
                op: "point_remove".into(),
                id: Some(id),
                ..Default::default()
            })?;
            println!("{}", s(&v, "words"));
        }
        SyncCmd::Reset { yes } => {
            let v = edit(SyncEditReq {
                op: "reset".into(),
                preview: true,
                ..Default::default()
            })?;
            println!("{}", s(&v["starts_over"], "words"));
            if !yes {
                println!("nothing changed: add --yes to reset the sync");
            } else {
                let v = edit(SyncEditReq {
                    op: "reset".into(),
                    ..Default::default()
                })?;
                let j = v["job_id"].as_i64().unwrap_or_default();
                wait_job(api, j)?;
                println!("the sync is automatic again");
            }
        }
        SyncCmd::Again { start, end } => {
            let j = api.sync_rematch(
                user,
                &SyncRematchReq {
                    ep: None,
                    track: track.clone(),
                    start: t(&start)?,
                    end: t(&end)?,
                },
            )?;
            let r = wait_job(api, j.job_id)?.result.unwrap_or_default();
            println!("{}", s(&r, "words"));
        }
    }
    Ok(())
}

/// `dubfit layout …`.
fn run_layout(api: &Api, user: &Caller, action: Option<LayoutCmd>) -> Result<()> {
    let v = match action {
        None => api.layout_get()?,
        Some(LayoutCmd::Show { json }) => {
            let v = api.layout_get()?;
            if json {
                println!("{}", pretty(&v)?);
                return Ok(());
            }
            v
        }
        Some(LayoutCmd::Include {
            track,
            treatment,
            at,
            reference,
        }) => api.layout_include(
            user,
            &LayoutIncludeReq {
                track,
                treatment,
                at,
                reference,
                props: TrackPropsReq::default(),
            },
        )?,
        Some(LayoutCmd::Exclude { track }) => api.layout_exclude(user, &TrackReq { track })?,
        Some(LayoutCmd::Move { track, to }) => {
            api.layout_move(user, &LayoutMoveReq { track, to })?
        }
        Some(LayoutCmd::Order { tracks }) => api.layout_order(
            user,
            &LayoutOrderReq {
                tracks: tracks.split(',').map(|x| x.trim().to_string()).collect(),
            },
        )?,
        Some(LayoutCmd::Props {
            track,
            lang,
            title,
            default,
            forced,
            commentary,
            voice,
            source,
            studio,
            kind,
            translator,
        }) => api.layout_props(
            user,
            &LayoutPropsReq {
                track,
                props: TrackPropsReq {
                    lang,
                    title,
                    default,
                    forced,
                    commentary,
                    vo_type: voice,
                    source_label: source,
                    studio,
                    sub_kind: kind,
                    translator,
                },
            },
        )?,
        Some(LayoutCmd::Treatment {
            track,
            treatment,
            from,
            codec,
        }) => api.layout_treatment(
            user,
            &LayoutTreatmentReq {
                track,
                treatment,
                from,
                codec,
            },
        )?,
        Some(LayoutCmd::Reference { track, reference }) => {
            api.layout_reference(user, &LayoutReferenceReq { track, reference })?
        }
        Some(LayoutCmd::Chapters { from }) => {
            api.layout_chapters(user, &LayoutChaptersReq { from })?
        }
        Some(LayoutCmd::Auto) => api.layout_auto_arrange(user)?,
    };
    print_layout(&v);
    Ok(())
}

/// `dubfit subsync …`.
fn run_subsync(api: &Api, user: &Caller, action: SubsyncCmd) -> Result<()> {
    match action {
        SubsyncCmd::Cues { track, json } => {
            let v = api.subtitle_cues(&TrackReq { track })?;
            if json {
                println!("{}", pretty(&v)?);
            } else {
                for r in v["rows"].as_array().into_iter().flatten() {
                    let gone = if r["deleted"] == true {
                        "deleted"
                    } else {
                        "dropped"
                    };
                    let t = |k: &str| {
                        r[k].as_f64()
                            .map_or(gone.to_string(), |x| format!("{x:.3}"))
                    };
                    let flags: Vec<&str> = r["flags"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|f| f["message"].as_str())
                        .collect();
                    println!(
                        "#{:<5} {:>10} {:>10}  {}{}",
                        r["n"],
                        t("start"),
                        t("end"),
                        r["text"].as_str().unwrap_or("").replace('\n', " / "),
                        if flags.is_empty() {
                            String::new()
                        } else {
                            format!("  ! {}", flags.join("; "))
                        }
                    );
                }
            }
        }
        SubsyncCmd::Link {
            track,
            audio,
            speech,
        } => print_layout(&api.subsync_set(
            user,
            &SubSyncReq {
                track,
                method: Some(if speech { "follow_speech" } else { "follow" }.into()),
                reference: Some(audio),
                offset_ms: None,
                ratio: None,
            },
        )?),
        SubsyncCmd::Edit {
            track,
            action,
            delta,
            from,
            to,
            cue,
            cues,
            a,
            b,
            text,
            preview,
        } => {
            let (a_cue, a_at) = cue_at(a.as_deref())?;
            let (b_cue, b_at) = cue_at(b.as_deref())?;
            let action = action.replace('-', "_");
            let text_edit = action == "text" || action == "original";
            let delete = action == "delete" || action == "restore";
            let v = api.subtitle_edit(
                user,
                &SubEditReq {
                    track,
                    action,
                    text: text.map(|t| cue_text_arg(&t)),
                    delta,
                    from,
                    to,
                    cue,
                    cues,
                    a_cue,
                    a_at,
                    b_cue,
                    b_at,
                    preview,
                },
            )?;
            if text_edit {
                println!(
                    "{}{}{}",
                    if preview { "preview — " } else { "" },
                    v["label"].as_str().unwrap_or("cue text"),
                    if v["unchanged"] == true {
                        " (nothing changes)"
                    } else {
                        ""
                    }
                );
                println!(
                    "  now reads: {}",
                    v["text"].as_str().unwrap_or("").replace('\n', " / ")
                );
                if v["tags_kept"].as_u64().unwrap_or(0) > 0 {
                    println!("  written as: {}", v["raw"].as_str().unwrap_or(""));
                }
                return Ok(());
            }
            if delete {
                println!(
                    "{}{}",
                    if preview { "preview — " } else { "" },
                    v["label"].as_str().unwrap_or("cues")
                );
                for c in v["cues"].as_array().into_iter().flatten() {
                    println!(
                        "  #{} {}",
                        c["cue"],
                        c["text"].as_str().unwrap_or("").replace('\n', " / ")
                    );
                }
                return Ok(());
            }
            println!(
                "{}{}: {} cue(s) move; flags after: {}",
                if preview { "preview — " } else { "" },
                v["label"].as_str().unwrap_or("hand edits"),
                v["moved"].as_u64().unwrap_or(0),
                v["flags"]
            );
        }
        SubsyncCmd::Checks { track, json } => {
            let v = api.subtitle_checks(&TrackReq { track })?;
            if json {
                println!("{}", pretty(&v)?);
            } else {
                println!(
                    "{} cues · method {} · follows {} · cut {} · dropped {} · overlap {} · out of order {} · hand edits {}",
                    v["cues"],
                    s(&v, "method"),
                    v["follows"].as_str().unwrap_or("—"),
                    v["cut"],
                    v["dropped"],
                    v["overlap"],
                    v["order"],
                    v["edits"].as_array().map_or(0, |x| x.len())
                );
                println!(
                    "sections against {}:",
                    v["reference"]
                        .as_str()
                        .unwrap_or("nothing (no base subtitles, no cached speech)")
                );
                for x in v["sections"].as_array().into_iter().flatten() {
                    println!(
                        "  {:>9.3}–{:<9.3} {:>4} cues  offset {:+.0} ms  {}",
                        x["start"].as_f64().unwrap_or(0.0),
                        x["end"].as_f64().unwrap_or(0.0),
                        x["cues"],
                        x["offset_ms"].as_f64().unwrap_or(0.0),
                        s(x, "level")
                    );
                }
                for f in v["fonts"].as_array().into_iter().flatten() {
                    println!(
                        "  font {} — {} ({} cues)",
                        s(f, "name"),
                        s(f, "status"),
                        f["cues"]
                    );
                }
            }
        }
        SubsyncCmd::Show { track } => {
            println!("{}", pretty(&api.subsync_get(&TrackReq { track })?)?)
        }
        SubsyncCmd::Set(f) => print_layout(&api.subsync_set(user, &f.req())?),
        SubsyncCmd::Preview(f) => {
            let v = api.subsync_preview(&f.req())?;
            println!("{}", s(&v, "describe"));
            for n in v["result"]["notes"].as_array().into_iter().flatten() {
                println!("note: {}", n.as_str().unwrap_or(""));
            }
        }
        SubsyncCmd::Run(f) => {
            let j = api.subsync_run(user, &f.req())?;
            let r = wait_job(api, j.job_id)?.result.unwrap_or_default();
            println!("{}", s(&r, "describe"));
            for n in r["result"]["notes"].as_array().into_iter().flatten() {
                println!("note: {}", n.as_str().unwrap_or(""));
            }
            println!(
                "confidence {} → {} ({:.1} s{})",
                r["result"]["confidence_before"],
                r["result"]["confidence_after"],
                r["secs"].as_f64().unwrap_or(0.0),
                r["whisper_secs"]
                    .as_f64()
                    .map(|w| format!(", whisper {w:.1} s"))
                    .unwrap_or_default()
            );
        }
    }
    Ok(())
}

/// `dubfit chapters …`.
fn run_chapters(api: &Api, user: &Caller, ep: &EpReq, action: ChaptersCmd) -> Result<()> {
    let r = match action {
        ChaptersCmd::List => {
            print_extras(&api.mux_extras(ep)?);
            return Ok(());
        }
        ChaptersCmd::Add { at, name, uk, snap } => MuxChaptersReq {
            op: "add".into(),
            at: Some(at),
            name,
            name_uk: uk,
            snap,
            ..Default::default()
        },
        ChaptersCmd::Set {
            n,
            name,
            uk,
            at,
            snap,
        } => MuxChaptersReq {
            op: "set".into(),
            n: Some(n),
            name,
            name_uk: uk,
            at,
            snap,
            ..Default::default()
        },
        ChaptersCmd::Remove { n } => MuxChaptersReq {
            op: "remove".into(),
            n: Some(n),
            ..Default::default()
        },
        ChaptersCmd::Import { file } => MuxChaptersReq {
            op: "import".into(),
            path: Some(file),
            ..Default::default()
        },
        ChaptersCmd::Export {
            file,
            format,
            overwrite,
        } => MuxChaptersReq {
            op: "export".into(),
            path: Some(file),
            format,
            overwrite,
            ..Default::default()
        },
        ChaptersCmd::Reset => MuxChaptersReq {
            op: "reset".into(),
            ..Default::default()
        },
        ChaptersCmd::SnapAll => MuxChaptersReq {
            op: "snap_all".into(),
            ..Default::default()
        },
        ChaptersCmd::Threshold { value } => MuxChaptersReq {
            op: "threshold".into(),
            threshold: Some(value),
            ..Default::default()
        },
    };
    let v = api.mux_chapters_edit(user, &r)?;
    if v["exported"].is_string() {
        println!(
            "exported {} chapters to {}",
            v["chapters"],
            s(&v, "exported")
        );
    } else {
        println!("{}", s(&v, "done"));
        print_extras(&v);
    }
    Ok(())
}

/// `dubfit tags …`.
fn run_tags(api: &Api, user: &Caller, action: TagsCmd) -> Result<()> {
    let t = |op: &str, name: String, value: Option<String>, target: Option<String>| MuxTagsReq {
        op: op.into(),
        name: Some(name),
        value,
        target,
        ..Default::default()
    };
    let r = match action {
        TagsCmd::Keep { name, target } => t("keep", name, None, target),
        TagsCmd::Strip { name, target } => t("strip", name, None, target),
        TagsCmd::Edit {
            name,
            value,
            target,
        } => t("edit", name, Some(value), target),
        TagsCmd::Add {
            name,
            value,
            target,
        } => t("add", name, Some(value), target),
        TagsCmd::Remove { name, target } => t("remove", name, None, target),
        TagsCmd::StripJunk { yes } => MuxTagsReq {
            op: "strip_junk".into(),
            preview: !yes,
            ..Default::default()
        },
        TagsCmd::Attachment { id, keep } => MuxTagsReq {
            op: if keep {
                "keep_attachment"
            } else {
                "strip_attachment"
            }
            .into(),
            id: Some(id),
            ..Default::default()
        },
    };
    let v = api.mux_tags_edit(user, &r)?;
    if v["preview"] == true {
        print_junk(&v);
        println!("(nothing changed: --yes strips them)");
    } else {
        println!("{}", s(&v, "done"));
        print_extras(&v);
    }
    Ok(())
}

fn naming_args(n: &NamingReq) -> cli::release::NamingArgs {
    n.clone()
}

fn print_layout(v: &Value) {
    for t in v["tracks"].as_array().into_iter().flatten() {
        let mut extra = String::new();
        if let Some(f) = t.get("fit") {
            extra.push_str(&format!(
                " ref {} {}{}",
                s(f, "reference"),
                if f["analysed"] == json!(true) {
                    format!("analysed ({} review open)", s(f, "review_open"))
                } else {
                    "not analysed".into()
                },
                if f["rendered"].is_string() {
                    ", rendered"
                } else {
                    ""
                }
            ));
        }
        if let Some(x) = t.get("sub_sync") {
            extra.push_str(&format!(
                " sync {}",
                x["method"]["method"].as_str().unwrap_or("?")
            ));
            if let Some(r) = x["result"].as_object() {
                extra.push_str(&format!(
                    " → {} conf {}",
                    r.get("method").and_then(Value::as_str).unwrap_or(""),
                    r.get("confidence_after").cloned().unwrap_or(json!(null))
                ));
            }
        }
        println!(
            "#{} {:<6} {:<10} {:<12} {:<4}{}{} {}{}",
            s(t, "position"),
            s(t, "track"),
            s(t, "kind"),
            t["treatment"]["kind"].as_str().unwrap_or(""),
            if t["lang_suggested"] == json!(true) {
                format!("{}?", s(t, "lang"))
            } else {
                s(t, "lang")
            },
            if t["default"] == json!(true) {
                " [D]"
            } else {
                ""
            },
            if t["forced"] == json!(true) {
                " [F]"
            } else {
                ""
            },
            t["title"].as_str().unwrap_or("(auto title)"),
            extra
        );
    }
    if let Some(c) = v.get("chapters") {
        println!("chapters: {c}");
    }
    for w in v["warnings"].as_array().into_iter().flatten() {
        println!("warning: {}", s(w, "message"));
    }
}

fn print_naming(n: &NamingResp) {
    println!("release:   {}", n.release);
    println!("file name: {}", n.file_name);
    println!("MKV Title: '{}'", n.mkv_title);
    for t in &n.track_titles {
        println!("  {t}");
    }
    for e in &n.name_errors {
        println!("NAME ERROR: {e}");
    }
}

fn print_blocked(api: &Api, ep: &EpReq) {
    if let Ok(p) = api.render_plan(ep) {
        for b in p.blocked {
            println!("render blocked: {b}");
        }
    }
}

/// `FILE[:LANG[:forced]]` (a Windows drive letter is not a separator).
fn parse_sub(x: &str) -> Result<dubfit_core::release::SubFile> {
    let mut parts: Vec<&str> = x.rsplitn(3, ':').collect();
    parts.reverse();
    let looks_lang = |s: &str| s.len() == 3 && s.chars().all(|c| c.is_ascii_lowercase());
    let (path, lang, forced) = match parts.as_slice() {
        [p, l, f] if looks_lang(l) && *f == "forced" => (p.to_string(), Some(l.to_string()), true),
        [p, l] if looks_lang(l) => (p.to_string(), Some(l.to_string()), false),
        [p, l, f] if !looks_lang(l) && looks_lang(f) => {
            (format!("{p}:{l}"), Some(f.to_string()), false)
        }
        _ => (x.to_string(), None, false),
    };
    if !Path::new(&path).exists() {
        bail!("--sub {path}: no such file");
    }
    Ok(dubfit_core::release::SubFile {
        path: PathBuf::from(path),
        lang,
        title: None,
        forced,
    })
}

fn print_ads(c: &Value) {
    for x in c.as_array().into_iter().flatten() {
        println!(
            "  #{:<3} {:<9} {:<13} out {:>8.2}–{:<8.2} dub {:>8.2}–{:<8.2} {:<18} {:<6} → {:<4}{} {}",
            x["id"],
            s(x, "detector"),
            s(x, "placement"),
            x["out_start"].as_f64().unwrap_or(0.0),
            x["out_end"].as_f64().unwrap_or(0.0),
            x["dub_start"].as_f64().unwrap_or(0.0),
            x["dub_end"].as_f64().unwrap_or(0.0),
            s(x, "category"),
            s(x, "confidence"),
            s(x, "action"),
            if x["review"].as_bool() == Some(true) {
                " (review)"
            } else {
                ""
            },
            s(x, "text")
        );
    }
}

async fn run_mcp(api: Api, stdio: bool, http: bool, port: Option<u16>) -> Result<()> {
    match (stdio, http) {
        (true, false) => mcp::serve_stdio(api).await.map_err(|e| anyhow!(e)),
        (false, true) => {
            let cfg_path = mcp::config::config_path()?;
            let cfg = mcp::config::UserConfig::mcp_settings(&cfg_path, port)?;
            // An explicit --port is used or refused; the saved one falls back
            // to the default and a few others when it can't be bound.
            let srv = if port.is_some() {
                mcp::http::HttpServer::start(api, cfg.port, cfg.token.clone())
                    .await
                    .map_err(|e| {
                        anyhow!(mcp::config::bind_error_words(
                            cfg.port,
                            &e,
                            mcp::config::port_answers(cfg.port)
                        ))
                    })?
            } else {
                let (srv, failed) =
                    mcp::http::HttpServer::start_with_fallback(api, cfg.port, cfg.token.clone())
                        .await
                        .map_err(|e| anyhow!(e))?;
                for f in failed {
                    eprintln!("{f}");
                }
                srv
            };
            eprintln!(
                "dubfit MCP (Streamable HTTP) on {}\nbearer token: in {} ([mcp] token)\nCtrl-C to stop",
                srv.url,
                cfg_path.display()
            );
            tokio::signal::ctrl_c().await?;
            srv.shutdown().await;
            Ok(())
        }
        _ => bail!("give one of --stdio or --http"),
    }
}
