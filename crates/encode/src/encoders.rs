//! Encoder drivers.
//!
//! * [`QaacEncoder`]: Apple AAC through qaac (AAC dubs), ADTS output at the
//!   source profile, bitrate, mode and rate.
//! * [`DeewEncoder`]: Dolby through deew 5.x + DEE 6.7 with the pinned
//!   flags `-f dd|ddp -b <kbps> -dn <dialnorm> -r none -sps off -lpf off
//!   -s3a off -np -la`. deew turns `-dn N` into DEE's
//!   `--loudness-management skip:dialnorm=N` (the given dialnorm, no
//!   measurement, no gain) and compensates DEE's 256-sample delay.
//! * [`Eac3toDtsEncoder`]: DTS patches through eac3to 4.03+ (`-1509`).
//! * [`StandInEncoder`]: ffmpeg's encoders as a test double with real
//!   audio (never for releases).
//! * [`FakeEncoder`]: a test double that writes valid frames copied from a
//!   fixture (plumbing tests without DEE).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use bitstream::FrameIndex;
use serde::{Deserialize, Serialize};
use tools::{ToolCommand, ToolId, Tools};

use crate::error::{EncodeError, io_err};
use crate::params::{EncodeParams, TargetCodec};

/// What an encode run printed (logged with each patch, deew `-la`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct EncodeLog {
    pub command: String,
    pub output_tail: String,
}

pub trait Encoder: Send + Sync {
    /// Short name (`qaac`, `deew`, `eac3to`, `fake`).
    fn name(&self) -> &str;
    /// Stable identity of tool + settings, for calibration and silence
    /// cache keys.
    fn identity(&self, p: &EncodeParams) -> String;
    /// The exact command line that [`encode`](Self::encode) runs.
    fn command_line(
        &self,
        input: &Path,
        output: &Path,
        p: &EncodeParams,
    ) -> Result<String, EncodeError>;
    /// Encodes a float WAV into an elementary stream at `output`.
    fn encode(
        &self,
        input: &Path,
        output: &Path,
        p: &EncodeParams,
    ) -> Result<EncodeLog, EncodeError>;
    /// A delay known without measuring (test doubles only).
    fn known_delay(&self, _p: &EncodeParams) -> Option<i64> {
        None
    }
}

fn run(cmd: ToolCommand) -> Result<EncodeLog, EncodeError> {
    let command = cmd.display();
    let out = cmd.run_checked()?;
    let mut tail = out.stderr_tail(12);
    if tail.trim().is_empty() {
        tail = out.stdout_lossy();
    }
    Ok(EncodeLog {
        command,
        output_tail: tail,
    })
}

// ---------------------------------------------------------------- qaac

/// qaac (Apple CoreAudio AAC).
pub struct QaacEncoder {
    tools: Tools,
}

impl QaacEncoder {
    pub fn new(tools: Tools) -> Self {
        Self { tools }
    }

    /// Bitrate/mode arguments: VBR sources → constrained VBR (`--cvbr`),
    /// CBR → `--cbr`; HE-AAC → `--he`.
    pub fn mode_args(p: &EncodeParams) -> Vec<String> {
        let mut a = match p.tvbr {
            Some(q) => vec!["--tvbr".to_string(), q.to_string()],
            None => vec![
                if p.vbr { "--cvbr" } else { "--cbr" }.to_string(),
                p.bitrate_kbps.to_string(),
            ],
        };
        if p.aac_object_type == Some(5) {
            a.push("--he".into());
        }
        a
    }

    fn command(
        &self,
        input: &Path,
        output: &Path,
        p: &EncodeParams,
    ) -> Result<ToolCommand, EncodeError> {
        if p.codec != TargetCodec::Aac {
            return Err(EncodeError::Unsupported(format!(
                "qaac cannot encode {:?}",
                p.codec
            )));
        }
        // `--silent` prints nothing until the end: scale both limits with
        // the input (a whole 110-minute track can take minutes), ~10 MB/s
        // idle and ~5 MB/s overall at worst.
        let mb = std::fs::metadata(input).map_or(0, |m| m.len()) / 1_000_000;
        Ok(self
            .tools
            .command(ToolId::Qaac)?
            .arg("--adts")
            .args(Self::mode_args(p))
            .args(["--quality", "2", "--rate", "keep", "--silent"])
            .arg("-o")
            .path_arg(output)
            .path_arg(input)
            .timeout(Duration::from_secs(600 + mb / 5))
            .idle_timeout(Duration::from_secs(120 + mb / 10)))
    }
}

impl Encoder for QaacEncoder {
    fn name(&self) -> &str {
        "qaac"
    }

    fn identity(&self, p: &EncodeParams) -> String {
        let path = self
            .tools
            .path(ToolId::Qaac)
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        format!("qaac|{path}|{}|{}", Self::mode_args(p).join(" "), p.key())
    }

    fn command_line(
        &self,
        input: &Path,
        output: &Path,
        p: &EncodeParams,
    ) -> Result<String, EncodeError> {
        Ok(self.command(input, output, p)?.display())
    }

    fn encode(
        &self,
        input: &Path,
        output: &Path,
        p: &EncodeParams,
    ) -> Result<EncodeLog, EncodeError> {
        run(self.command(input, output, p)?)
    }
}

// ---------------------------------------------------------------- deew

/// deew 5.x + DEE 6.7 (Dolby Digital / Digital Plus). DEE is
/// user-supplied. Before each run the tools crate places deew's companions
/// (`dee\`, ffmpeg, ffprobe, dee_shim) next to `deew.exe` and writes its
/// `config.toml` ([`Tools::prepare_deew`]); deew never searches PATH then.
pub struct DeewEncoder {
    tools: Tools,
    temp_dir: PathBuf,
}

/// The flags pinned for rebuilds (deew's own defaults would alter the
/// audio): DRC none, no 90° surround phase shift, no LFE low-pass, no 3 dB
/// surround attenuation, no prompt, log the DEE call.
pub const DEEW_PINNED_FLAGS: [&str; 10] = [
    "-r", "none", "-sps", "off", "-lpf", "off", "-s3a", "off", "-np", "-la",
];

/// deew's temp folder when none is given (decoded WAVs of the inputs).
pub fn default_deew_temp() -> PathBuf {
    std::env::temp_dir().join("dubfit-deew")
}

impl DeewEncoder {
    pub fn new(tools: Tools) -> Self {
        Self {
            tools,
            temp_dir: default_deew_temp(),
        }
    }

    /// deew's temp folder (`temp_path` in its config). Put it on the work
    /// disk: deew decodes inputs it cannot pipe into WAVs there.
    pub fn with_temp_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.temp_dir = dir.into();
        self
    }

    /// deew argument list (without the program).
    pub fn args(input: &Path, out_dir: &Path, p: &EncodeParams) -> Result<Vec<Arg>, EncodeError> {
        let fmt = match p.codec {
            TargetCodec::Ac3 => "dd",
            TargetCodec::Eac3 => "ddp",
            c => {
                return Err(EncodeError::Unsupported(format!(
                    "deew is used for Dolby only, not {c:?}"
                )));
            }
        };
        let dn = p.dialnorm_db.ok_or_else(|| {
            EncodeError::Unsupported("Dolby encode needs the source dialnorm".into())
        })?;
        let mut a = vec![
            Arg::S("-i".into()),
            Arg::P(input.to_owned()),
            Arg::S("-o".into()),
            Arg::P(out_dir.to_owned()),
            Arg::S("-f".into()),
            Arg::S(fmt.into()),
            Arg::S("-b".into()),
            Arg::S(p.bitrate_kbps.to_string()),
            Arg::S("-dn".into()),
            Arg::S(dn.to_string()),
        ];
        a.extend(DEEW_PINNED_FLAGS.iter().map(|s| Arg::S((*s).into())));
        Ok(a)
    }

    fn command(
        &self,
        input: &Path,
        out_dir: &Path,
        p: &EncodeParams,
    ) -> Result<ToolCommand, EncodeError> {
        let mut c = self.tools.command(ToolId::Deew)?;
        for a in Self::args(input, out_dir, p)? {
            c = match a {
                Arg::S(s) => c.arg(s),
                Arg::P(p) => c.path_arg(p),
            };
        }
        Ok(c.timeout(Duration::from_secs(1800))
            .idle_timeout(Duration::from_secs(300)))
    }
}

/// A plain or path argument.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Arg {
    S(String),
    P(PathBuf),
}

impl Encoder for DeewEncoder {
    fn name(&self) -> &str {
        "deew"
    }

    fn identity(&self, p: &EncodeParams) -> String {
        let path = self
            .tools
            .path(ToolId::Deew)
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        format!("deew|{path}|{}", p.key())
    }

    fn command_line(
        &self,
        input: &Path,
        output: &Path,
        p: &EncodeParams,
    ) -> Result<String, EncodeError> {
        let dir = output.parent().unwrap_or(Path::new("."));
        Ok(self.command(input, dir, p)?.display())
    }

    /// deew writes `<input stem>.<ac3|ec3>` into its output folder; the
    /// result is renamed to `output`.
    fn encode(
        &self,
        input: &Path,
        output: &Path,
        p: &EncodeParams,
    ) -> Result<EncodeLog, EncodeError> {
        let dir = output.parent().unwrap_or(Path::new(".")).join(format!(
            "deew-{}",
            output.file_stem().unwrap_or_default().to_string_lossy()
        ));
        std::fs::create_dir_all(&dir).map_err(io_err(&dir))?;
        self.tools.prepare_deew(&self.temp_dir)?;
        let log = run(self.command(input, &dir, p)?)?;
        let stem = input.file_stem().unwrap_or_default().to_string_lossy();
        let produced = [p.codec.extension(), "ac3", "ec3", "eac3"]
            .iter()
            .map(|e| dir.join(format!("{stem}.{e}")))
            .find(|c| c.is_file())
            .ok_or_else(|| {
                EncodeError::Output(format!("deew wrote nothing into {}", dir.display()))
            })?;
        std::fs::rename(&produced, output).map_err(io_err(output))?;
        let _ = std::fs::remove_dir_all(&dir);
        Ok(log)
    }
}

// ---------------------------------------------------------------- eac3to

/// DTS patch encoder via eac3to.
///
/// * 1509 kbps sources (2012-byte frames) use `-1509`, which only eac3to
///   **4.03+** has; other sources use `-<kbps>` (768/1536).
/// * eac3to below 4.03 has known DTS encoder bugs (and 3.61 hands DTS to
///   an external Surcode encoder that is not installed), so
///   [`check`](Self::check) refuses it with the version caveat; the
///   command is still built for the plan.
/// * eac3to writes log files into its working directory, so it runs in the
///   output's folder.
pub struct Eac3toDtsEncoder {
    tools: Tools,
}

/// Minimum eac3to version for DTS patch encoding.
pub const EAC3TO_DTS_MIN: [u32; 2] = [4, 3];

impl Eac3toDtsEncoder {
    pub fn new(tools: Tools) -> Self {
        Self { tools }
    }

    /// The eac3to bitrate switch for a DTS source of `kbps`.
    pub fn rate_switch(p: &EncodeParams) -> String {
        let rate = if p.bitrate_kbps >= 1400 { 1509 } else { 768 };
        format!("-{rate}")
    }

    /// eac3to argument list (input, output, bitrate switch).
    pub fn args(input: &Path, output: &Path, p: &EncodeParams) -> Result<Vec<Arg>, EncodeError> {
        if p.codec != TargetCodec::Dts {
            return Err(EncodeError::Unsupported(
                "eac3to encodes DTS only here".into(),
            ));
        }
        Ok(vec![
            Arg::P(input.to_owned()),
            Arg::P(output.to_owned()),
            Arg::S(Self::rate_switch(p)),
        ])
    }

    /// Refuses eac3to below 4.03 (DTS encoder bugs, no `-1509`).
    pub fn check(&self) -> Result<String, EncodeError> {
        let h = self.tools.tool_health(ToolId::Eac3to);
        let v = h.version.ok_or_else(|| {
            EncodeError::Unsupported(format!(
                "eac3to version unknown ({:?}); DTS patch encoding needs eac3to 4.03+",
                h.status
            ))
        })?;
        if !v.at_least(&EAC3TO_DTS_MIN) {
            return Err(EncodeError::Unsupported(format!(
                "eac3to {} cannot encode DTS patches: below 4.03 it has DTS encoder bugs and no \
                 -1509 (3.61 also delegates DTS encoding to an external Surcode encoder). \
                 Install eac3to 4.03+",
                v.text
            )));
        }
        Ok(v.text)
    }

    fn command(
        &self,
        input: &Path,
        output: &Path,
        p: &EncodeParams,
    ) -> Result<ToolCommand, EncodeError> {
        let mut c = self.tools.command(ToolId::Eac3to)?;
        for a in Self::args(input, output, p)? {
            c = match a {
                Arg::S(s) => c.arg(s),
                Arg::P(p) => c.path_arg(p),
            };
        }
        if let Some(dir) = output.parent() {
            c = c.current_dir(dir);
        }
        Ok(c.timeout(Duration::from_secs(1800)))
    }
}

impl Encoder for Eac3toDtsEncoder {
    fn name(&self) -> &str {
        "eac3to"
    }
    fn identity(&self, p: &EncodeParams) -> String {
        let path = self
            .tools
            .path(ToolId::Eac3to)
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        format!("eac3to-dts|{path}|{}|{}", Self::rate_switch(p), p.key())
    }
    fn command_line(
        &self,
        input: &Path,
        output: &Path,
        p: &EncodeParams,
    ) -> Result<String, EncodeError> {
        Ok(self.command(input, output, p)?.display())
    }
    fn encode(
        &self,
        input: &Path,
        output: &Path,
        p: &EncodeParams,
    ) -> Result<EncodeLog, EncodeError> {
        self.check()?;
        let log = run(self.command(input, output, p)?)?;
        // eac3to reports some failures with exit code 0.
        if !output.is_file() {
            return Err(EncodeError::Output(format!(
                "eac3to wrote no DTS: {}",
                log.output_tail
            )));
        }
        Ok(log)
    }
}

// ---------------------------------------------------------------- stand-in

/// **Test double with real audio**: ffmpeg's own `ac3` / `eac3` / `aac` /
/// `dca` encoders at the requested parameters. It exists so plumbing tests
/// (retime, DTS → DDP, mux, sync QC) can decode meaningful audio while DEE
/// is not installed. Never used for a release: Dolby encodes must come
/// from DEE, and the CLI labels it loudly.
pub struct StandInEncoder {
    tools: Tools,
}

impl StandInEncoder {
    pub fn new(tools: Tools) -> Self {
        Self { tools }
    }

    fn command(
        &self,
        input: &Path,
        output: &Path,
        p: &EncodeParams,
    ) -> Result<ToolCommand, EncodeError> {
        let (codec, fmt): (&[&str], &str) = match p.codec {
            TargetCodec::Ac3 => (&["-c:a", "ac3"], "ac3"),
            TargetCodec::Eac3 => (&["-c:a", "eac3"], "eac3"),
            TargetCodec::Aac => (&["-c:a", "aac"], "adts"),
            TargetCodec::Dts => (&["-strict", "-2", "-c:a", "dca"], "dts"),
        };
        let mut c = self
            .tools
            .command(ToolId::Ffmpeg)?
            .args(["-nostdin", "-hide_banner", "-v", "error", "-y", "-i"])
            .path_arg(input)
            .args(codec.iter().copied())
            .args(["-b:a", &format!("{}k", p.bitrate_kbps)]);
        if let Some(dn) = p.dialnorm_db
            && matches!(p.codec, TargetCodec::Ac3 | TargetCodec::Eac3)
        {
            c = c.args(["-dialnorm", &dn.to_string()]);
        }
        Ok(c.args(["-f", fmt])
            .path_arg(output)
            .timeout(Duration::from_secs(1800)))
    }
}

impl Encoder for StandInEncoder {
    fn name(&self) -> &str {
        "standin"
    }
    fn identity(&self, p: &EncodeParams) -> String {
        format!("standin-ffmpeg|{}", p.key())
    }
    fn command_line(
        &self,
        input: &Path,
        output: &Path,
        p: &EncodeParams,
    ) -> Result<String, EncodeError> {
        Ok(format!(
            "{}  # TEST DOUBLE (ffmpeg stand-in for DEE/qaac/eac3to)",
            self.command(input, output, p)?.display()
        ))
    }
    fn encode(
        &self,
        input: &Path,
        output: &Path,
        p: &EncodeParams,
    ) -> Result<EncodeLog, EncodeError> {
        run(self.command(input, output, p)?)
    }
}

// ---------------------------------------------------------------- fake

/// Test double: writes `ceil((frames + delay) / N)` valid units copied
/// (cyclically) from a fixture stream of the target codec. The audio is
/// meaningless; the plumbing (framing, alignment, splicing, budget) is
/// what gets tested.
pub struct FakeEncoder {
    data: Arc<Vec<u8>>,
    index: Arc<FrameIndex>,
    delay: i64,
}

impl FakeEncoder {
    pub fn new(fixture: Vec<u8>, delay: i64) -> Result<Self, EncodeError> {
        let index = bitstream::scan(&fixture)?;
        if index.units.is_empty() {
            return Err(EncodeError::Output("fixture has no units".into()));
        }
        Ok(Self {
            data: Arc::new(fixture),
            index: Arc::new(index),
            delay,
        })
    }

    pub fn from_file(path: &Path, delay: i64) -> Result<Self, EncodeError> {
        Self::new(std::fs::read(path).map_err(io_err(path))?, delay)
    }
}

impl Encoder for FakeEncoder {
    fn name(&self) -> &str {
        "fake"
    }
    fn identity(&self, p: &EncodeParams) -> String {
        format!("fake|{}|{}|{}", self.data.len(), self.delay, p.key())
    }
    fn command_line(
        &self,
        input: &Path,
        output: &Path,
        _p: &EncodeParams,
    ) -> Result<String, EncodeError> {
        Ok(format!(
            "fake-encoder {} -o {}",
            input.display(),
            output.display()
        ))
    }
    fn encode(
        &self,
        input: &Path,
        output: &Path,
        p: &EncodeParams,
    ) -> Result<EncodeLog, EncodeError> {
        if self.index.codec != p.codec.bitstream() {
            return Err(EncodeError::Unsupported(format!(
                "fake fixture is {:?}, asked for {:?}",
                self.index.codec, p.codec
            )));
        }
        let frames = pcm::PcmFile::open(input)?.frames() as i64;
        let n = p.frame_samples as i64;
        let units = (frames + self.delay + n - 1).div_euclid(n).max(1) as usize;
        let mut out = Vec::new();
        for i in 0..units {
            out.extend_from_slice(
                self.index
                    .unit_bytes(&self.data, i % self.index.units.len()),
            );
        }
        std::fs::write(output, &out).map_err(io_err(output))?;
        Ok(EncodeLog {
            command: self.command_line(input, output, p)?,
            output_tail: format!("{units} units"),
        })
    }
    fn known_delay(&self, _p: &EncodeParams) -> Option<i64> {
        Some(self.delay)
    }
}
