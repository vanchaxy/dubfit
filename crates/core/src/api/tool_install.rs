//! Settings → Tools on the [`Api`]: the structured status with each
//! package's source, verification, receipt and last outcome; installs as a
//! job only the user starts; the update check; qaac's Apple DLLs.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, RwLock};

use jobs::{JobOutput, JobSpec, JobState};
use project::Actor;
use serde::Serialize;
use serde_json::{Value, json};
use tools::download::{self, HttpFetcher, InstallStage, Source};
use tools::updates::{self, UpdateInfo};
use tools::{ArchiveKind, LockEntry, LockFile};

use super::{Api, ApiError, ApiResult, Caller, lock};
use crate::types::{
    JobStarted, ToolAppleInstaller, ToolAppleReceipt, ToolInstallReq, ToolOutcome, ToolPackage,
    ToolReceipt, ToolRow, ToolUpdate, ToolsStatus,
};

/// The job kind of an install.
pub const INSTALL_KIND: &str = "tools_install";

/// Install state kept for the app session.
#[derive(Default)]
pub(crate) struct ToolsState {
    /// Another download table (dev and tests).
    lock: RwLock<Option<LockFile>>,
    /// Another tools folder (dev and tests).
    dir: RwLock<Option<PathBuf>>,
    /// Another update-check server (tests).
    api_base: RwLock<Option<String>>,
    last: Mutex<BTreeMap<String, ToolOutcome>>,
    updates: Mutex<Option<Vec<UpdateInfo>>>,
}

fn now() -> i64 {
    jobs::now()
}

fn receipt(r: download::Receipt) -> ToolReceipt {
    ToolReceipt {
        version: r.version,
        source: r.source,
        verified: r.verified,
        size: r.size,
        sha256: r.sha256,
        installed_at: r.installed_at,
    }
}

fn update_of(u: &UpdateInfo) -> ToolUpdate {
    ToolUpdate {
        current: u.current.clone(),
        latest: u.latest.clone(),
        newer: u.newer,
        published: u.published.clone(),
        notes: u.notes.clone(),
        url: u.url.clone(),
        size: u.size,
        sha256: u.sha256.clone(),
        installable: u.installable,
        error: u.error.clone(),
    }
}

impl Api {
    /// Dev and tests: another download table, tools folder and
    /// update-check server (`None` keeps the built-in one).
    pub fn tools_use(
        &self,
        lock: Option<LockFile>,
        dir: Option<PathBuf>,
        api_base: Option<String>,
    ) {
        let t = &self.inner.tools;
        *t.lock.write().unwrap_or_else(|e| e.into_inner()) = lock;
        *t.dir.write().unwrap_or_else(|e| e.into_inner()) = dir;
        *t.api_base.write().unwrap_or_else(|e| e.into_inner()) = api_base;
    }

    /// The resolver with the current settings and the session's table.
    pub(crate) fn install_tools(&self) -> tools::Tools {
        let mut settings = self.current_settings();
        let t = &self.inner.tools;
        if let Some(d) = t.dir.read().unwrap_or_else(|e| e.into_inner()).clone() {
            settings.tools_dir = Some(d);
        }
        let tools = crate::pipeline::tools_for(&settings);
        match t.lock.read().unwrap_or_else(|e| e.into_inner()).clone() {
            Some(l) => tools.with_lock(l),
            None => tools,
        }
    }

    /// The bundled tools folder, or a package's folder in it when the
    /// package is in the table and installed.
    pub fn tools_folder(&self, package: Option<&str>) -> PathBuf {
        let tools = self.install_tools();
        let dir = tools.tools_dir().to_path_buf();
        match package {
            Some(p) if tools.lock().get(p).is_some() && dir.join(p).is_dir() => dir.join(p),
            _ => dir,
        }
    }

    /// Structured tool health for Settings → Tools: per tool its resolved
    /// path, origin, version, status and caveats; per package its source,
    /// verification, receipt, last outcome and update. Works without a
    /// project (default settings).
    pub fn tools_status(&self) -> ApiResult<ToolsStatus> {
        let settings = self.current_settings();
        let tools = self.install_tools();
        let h = tools.health();
        fn name_of(v: &impl Serialize) -> String {
            serde_json::to_value(v)
                .map(|x| x.to_string().trim_matches('"').to_string())
                .unwrap_or_default()
        }
        let rows = h
            .tools
            .iter()
            .map(|t| ToolRow {
                tool: t.tool.name().into(),
                package: t.tool.package().into(),
                requirement: name_of(&t.requirement),
                status: name_of(&t.status),
                origin: t.origin.as_ref().map(name_of),
                path: t.path.clone(),
                version: t.version.as_ref().map(|v| v.text.clone()),
                banner: t.banner.clone(),
                pinned_version: t.pinned_version.clone(),
                caveats: t
                    .caveats
                    .iter()
                    .map(|c| (name_of(&c.level), c.text.clone()))
                    .collect(),
                override_path: settings.tool_overrides.get(t.tool.name()).cloned(),
            })
            .collect();
        let last = lock(&self.inner.tools.last).clone();
        let ups = lock(&self.inner.tools.updates).clone().unwrap_or_default();
        let packages = tools
            .lock()
            .tools
            .iter()
            .map(|e| {
                let why = if e.archive == ArchiveKind::UserSupplied {
                    Some(
                        "user-supplied (licence): get it yourself, then choose its folder"
                            .to_string(),
                    )
                } else if e.url.is_empty() {
                    Some(
                        "no download link the app can use: download it, then Install from a file"
                            .to_string(),
                    )
                } else if e.verification().is_none() {
                    Some("no checksum or size in the download table".to_string())
                } else {
                    None
                };
                ToolPackage {
                    name: e.name.clone(),
                    version: e.version.clone(),
                    url: e.url.clone(),
                    homepage: e.homepage.clone(),
                    size: e.size,
                    license: e.license.clone(),
                    sha256: e.sha256.clone(),
                    sha256_source: e.sha256_source.clone(),
                    sha1: e.sha1.clone(),
                    verification: e.verification().map(|v| v.name().to_string()),
                    installable: why.is_none(),
                    not_installable: why,
                    optional: e.optional,
                    notes: e.notes.clone(),
                    download_page: e.download_page.clone(),
                    instructions: e.instructions.clone(),
                    github: e.github.clone(),
                    installed: download::read_receipt(&tools.tools_dir().join(&e.name))
                        .map(receipt),
                    last: last.get(&e.name).cloned(),
                    update: ups.iter().find(|u| u.package == e.name).map(update_of),
                    apple_dlls: e.apple_dlls.as_ref().map(|a| ToolAppleInstaller {
                        url: a.url.clone(),
                        host: a.host.clone(),
                        installed: tools::apple::read_apple_receipt(
                            &tools.tools_dir().join(&e.name),
                        )
                        .map(|r| ToolAppleReceipt {
                            itunes_version: r.itunes_version,
                            url: r.url,
                            size: r.size,
                            sha256: r.sha256,
                            dlls: r.dlls,
                            installed_at: r.installed_at,
                        }),
                    }),
                }
            })
            .collect();
        Ok(ToolsStatus {
            tools_dir: tools.tools_dir().to_owned(),
            tools: rows,
            packages,
            blocking: h.blocking().iter().map(|t| t.name().to_string()).collect(),
            video_tools: settings.video_tools.clone(),
        })
    }

    /// Reads each GitHub package's latest release (network; only when the
    /// user asks). Kept for `tools_install_start { update: true }`.
    pub fn tools_check_updates(&self) -> ApiResult<Vec<ToolUpdate>> {
        let tools = self.install_tools();
        let dir = tools.tools_dir().to_path_buf();
        let base = self
            .inner
            .tools
            .api_base
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .unwrap_or_else(|| updates::GITHUB_API.to_string());
        let current = |p: &str| download::read_receipt(&dir.join(p)).map(|r| r.version);
        let got = updates::check(&tools.lock().tools, &current, &base, &HttpFetcher);
        tracing::info!(
            target: "tools",
            "update check: {} packages, {} newer",
            got.len(),
            got.iter().filter(|u| u.newer).count()
        );
        let out = got.iter().map(update_of).collect();
        *lock(&self.inner.tools.updates) = Some(got);
        Ok(out)
    }

    /// Starts installing packages as one job. Only the user may start it:
    /// the GUI after its confirmation, the CLI after its prompt or `--yes`.
    /// Claude (MCP) cannot.
    pub fn tools_install_start(&self, c: &Caller, r: &ToolInstallReq) -> ApiResult<JobStarted> {
        if c.actor != Actor::User {
            return Err(ApiError::Approval(
                "downloads and installs need you: ask the user to use Settings → Tools (or `dubfit tools install`)".into(),
            ));
        }
        let names = r.all();
        if names.is_empty() {
            return Err(ApiError::Invalid("no package named".into()));
        }
        if r.from_file.is_some() && names.len() != 1 {
            return Err(ApiError::Invalid("a file installs one package".into()));
        }
        let busy = self.inner.jobs.list().into_iter().any(|j| {
            j.kind == INSTALL_KIND && matches!(j.state, JobState::Queued | JobState::Running)
        });
        if busy {
            return Err(ApiError::Invalid("an install is already running".into()));
        }
        let tools = self.install_tools();
        if r.apple_dlls {
            return self.apple_dlls_start(c, &names, r, tools);
        }
        let ups = lock(&self.inner.tools.updates).clone().unwrap_or_default();
        let mut plan: Vec<LockEntry> = Vec::new();
        for n in &names {
            let e = tools.lock().get(n).cloned().ok_or_else(|| {
                ApiError::NotFound(format!("no package '{n}' in the download table"))
            })?;
            if e.archive == ArchiveKind::UserSupplied {
                return Err(ApiError::Invalid(format!(
                    "'{n}' can't be installed by the app: {}",
                    e.instructions.as_deref().unwrap_or("choose your own copy")
                )));
            }
            let e = if r.update {
                ups.iter()
                    .find(|u| &u.package == n)
                    .and_then(|u| u.entry(&e))
                    .ok_or_else(|| {
                        ApiError::Invalid(format!(
                            "no installable update for '{n}': check for updates first"
                        ))
                    })?
            } else {
                e
            };
            if r.from_file.is_none() && !e.is_installable() {
                return Err(ApiError::Invalid(format!(
                    "'{n}' has no download the app can verify: {}",
                    e.instructions
                        .as_deref()
                        .unwrap_or("download it, then install it from the file")
                )));
            }
            plan.push(e);
        }
        if let Some(f) = &r.from_file
            && !f.is_file()
        {
            return Err(ApiError::NotFound(format!("{} is not a file", f.display())));
        }
        if r.then_apple_dlls
            && (r.update
                || r.from_file.is_some()
                || tools
                    .lock()
                    .get("qaac")
                    .and_then(|e| e.apple_dlls.as_ref())
                    .is_none())
        {
            return Err(ApiError::Invalid(
                "Apple's DLLs follow a plain download, and the download table must name Apple's installer".into(),
            ));
        }
        let then_apple = r.then_apple_dlls;
        let label = format!(
            "Get tools: {}{}",
            names.join(", "),
            if then_apple {
                ", Apple DLLs for qaac"
            } else {
                ""
            }
        );
        let mut spec = JobSpec::new(INSTALL_KIND, label.clone());
        spec.actor = c.actor.as_str().into();
        spec.exclusive = Some("tools-install".into());
        let api = self.clone();
        let from = r.from_file.clone();
        let id = self.inner.jobs.submit(
            spec,
            Box::new(move |ctx| {
                let t = tools.with_cancel(ctx.cancel_token().clone());
                let mut done = Vec::new();
                let mut failed = Vec::new();
                for e in &plan {
                    if ctx.is_cancelled() {
                        break;
                    }
                    let name = e.name.clone();
                    let mut progress = |st: InstallStage, n: u64, total: Option<u64>| {
                        let f = match (st, total) {
                            (InstallStage::Downloading, Some(t)) if t > 0 => n as f32 / t as f32,
                            (InstallStage::Downloading, _) => 0.0,
                            _ => 1.0,
                        };
                        ctx.progress(f, format!("{name}: {}", st.word()));
                    };
                    let src = match &from {
                        Some(p) => Source::File(p.as_path()),
                        None => Source::Url(&HttpFetcher),
                    };
                    // The user approved this list before the job started.
                    let res = t.install_package(e, src, &mut |_| true, &mut progress);
                    let outcome = match &res {
                        Ok(i) => {
                            tracing::info!(
                                target: "tools",
                                "installed {} {} into {} ({} bytes, verified by {})",
                                e.name, e.version, i.dir.display(), i.bytes, i.receipt.verified
                            );
                            done.push(
                                json!({ "package": e.name, "version": e.version, "dir": i.dir,
                                "verified": i.receipt.verified, "warnings": i.warnings }),
                            );
                            ToolOutcome {
                                state: "installed".into(),
                                message: if i.warnings.is_empty() {
                                    format!("{} {} installed", e.name, e.version)
                                } else {
                                    format!(
                                        "{} {} installed ({})",
                                        e.name,
                                        e.version,
                                        i.warnings.join("; ")
                                    )
                                },
                                version: Some(e.version.clone()),
                                ts: now(),
                                job_id: Some(ctx.id),
                            }
                        }
                        Err(err) => {
                            tracing::warn!(target: "tools", "install of {} failed: {err}", e.name);
                            failed.push(format!("{}: {err}", e.name));
                            ToolOutcome {
                                state: err.kind().into(),
                                message: err.to_string(),
                                version: Some(e.version.clone()),
                                ts: now(),
                                job_id: Some(ctx.id),
                            }
                        }
                    };
                    lock(&api.inner.tools.last).insert(e.name.clone(), outcome);
                }
                // Apple's DLLs go into qaac's folder: skipped when qaac's own
                // install just failed (its error is already listed).
                let mut apple = Value::Null;
                if then_apple
                    && !ctx.is_cancelled()
                    && !failed.iter().any(|f| f.starts_with("qaac:"))
                {
                    match apple_step(&api, &t, ctx) {
                        Ok(v) => apple = v,
                        Err(e) => failed.push(e),
                    }
                }
                if ctx.is_cancelled() {
                    return Err("cancelled".into());
                }
                if !failed.is_empty() {
                    return Err(failed.join("\n"));
                }
                Ok(JobOutput {
                    result: json!({ "installed": done, "apple_dlls": apple }),
                    history_node_id: None,
                })
            }),
        );
        Ok(JobStarted {
            job_id: id,
            kind: INSTALL_KIND.into(),
            message: format!("{label}: started as job {id}"),
        })
    }

    /// "Get Apple DLLs" as a `tools_install` job: downloads Apple's
    /// installer (unversioned link, not pinned) into a staging folder,
    /// takes qaac's CoreAudio DLLs out of it and removes it. Stages `qaac:
    /// downloading`, `verifying`, `extracting`; a failure leaves qaac as it
    /// was.
    fn apple_dlls_start(
        &self,
        c: &Caller,
        names: &[String],
        r: &ToolInstallReq,
        tools: tools::Tools,
    ) -> ApiResult<JobStarted> {
        if names != ["qaac"] || r.update || r.from_file.is_some() {
            return Err(ApiError::Invalid(
                "Apple's DLLs go with package qaac alone".into(),
            ));
        }
        if tools
            .lock()
            .get("qaac")
            .and_then(|e| e.apple_dlls.as_ref())
            .is_none()
        {
            return Err(ApiError::Invalid(
                "the download table names no Apple installer".into(),
            ));
        }
        let label = "Get Apple DLLs for qaac".to_string();
        let mut spec = JobSpec::new(INSTALL_KIND, label.clone());
        spec.actor = c.actor.as_str().into();
        spec.exclusive = Some("tools-install".into());
        let api = self.clone();
        let id = self.inner.jobs.submit(
            spec,
            Box::new(move |ctx| {
                let t = tools.with_cancel(ctx.cancel_token().clone());
                apple_step(&api, &t, ctx).map(|result| JobOutput {
                    result,
                    history_node_id: None,
                })
            }),
        );
        Ok(JobStarted {
            job_id: id,
            kind: INSTALL_KIND.into(),
            message: format!("{label}: started as job {id}"),
        })
    }

    /// Copies Apple's CoreAudio DLLs for qaac from `from` (default: the
    /// Apple Application Support folder) into `tools\qaac\QTfiles64\`.
    pub fn tools_apple_dlls(&self, c: &Caller, from: Option<&Path>) -> ApiResult<Value> {
        if c.actor != Actor::User {
            return Err(ApiError::Approval(
                "copying Apple's DLLs needs you: Settings → Tools".into(),
            ));
        }
        let from = match from {
            Some(p) => p.to_path_buf(),
            None => tools::apple::default_apple_folder()
                .filter(|d| d.is_dir())
                .ok_or_else(|| {
                    ApiError::NotFound(
                        "Apple Application Support is not installed: install iTunes for Windows from Apple, or choose a folder with the DLLs".into(),
                    )
                })?,
        };
        let tools = self.install_tools();
        let dir = tools.tools_dir().join("qaac");
        let copied = tools::apple::copy_apple_dlls(&from, &dir)
            .map_err(|e| ApiError::Failed(e.to_string()))?;
        tracing::info!(target: "tools", "copied {} Apple DLLs from {} into {}", copied.len(), from.display(), dir.display());
        Ok(json!({ "copied": copied, "into": dir.join(tools::apple::QTFILES_DIR) }))
    }

    /// "Extract from an installer…": Apple's DLLs out of an iTunes
    /// installer the user already has, into qaac's QTfiles64 with the
    /// receipt. The user only.
    pub fn tools_apple_installer(&self, c: &Caller, exe: &Path) -> ApiResult<Value> {
        if c.actor != Actor::User {
            return Err(ApiError::Approval(
                "taking Apple's DLLs out of an installer needs you: Settings → Tools".into(),
            ));
        }
        if !exe.is_file() {
            return Err(ApiError::NotFound(format!(
                "{}: no such file",
                exe.display()
            )));
        }
        let tools = self.install_tools();
        let r = tools::apple::add_dlls_from_installer(exe, tools.tools_dir(), None)
            .map_err(|e| ApiError::Failed(e.to_string()))?;
        Ok(
            json!({ "copied": r.dlls, "itunes_version": r.itunes_version, "into": tools.tools_dir().join("qaac").join(tools::apple::QTFILES_DIR) }),
        )
    }
}

/// The Apple DLL step of a `tools_install` job: Apple's installer into
/// staging, the CoreAudio DLLs into qaac's QTfiles64, the outcome recorded
/// on the qaac row.
fn apple_step(api: &Api, t: &tools::Tools, ctx: &jobs::JobContext) -> Result<Value, String> {
    let mut progress = |st: InstallStage, n: u64, total: Option<u64>| {
        let f = match (st, total) {
            (InstallStage::Downloading, Some(t)) if t > 0 => n as f32 / t as f32,
            (InstallStage::Downloading, _) => 0.0,
            _ => 1.0,
        };
        ctx.progress(f, format!("qaac: {}", st.word()));
    };
    let res = t.get_apple_dlls(&HttpFetcher, &mut progress);
    let outcome = match &res {
        Ok(rc) => ToolOutcome {
            state: "installed".into(),
            message: format!(
                "{} Apple DLLs from iTunes {} added to qaac",
                rc.dlls.len(),
                rc.itunes_version
                    .as_deref()
                    .unwrap_or("(version not stated)")
            ),
            version: rc.itunes_version.clone(),
            ts: now(),
            job_id: Some(ctx.id),
        },
        Err(err) => ToolOutcome {
            state: err.kind().into(),
            message: err.to_string(),
            version: None,
            ts: now(),
            job_id: Some(ctx.id),
        },
    };
    lock(&api.inner.tools.last).insert("qaac".into(), outcome);
    match res {
        Ok(rc) => Ok(json!({ "apple_dlls": rc.dlls, "itunes": rc.itunes_version,
                    "url": rc.url, "size": rc.size, "sha256": rc.sha256 })),
        Err(_) if ctx.is_cancelled() => Err("cancelled".into()),
        Err(e) => {
            tracing::warn!(target: "tools", "Apple's DLLs for qaac: {e}");
            Err(format!("qaac: {e}"))
        }
    }
}
