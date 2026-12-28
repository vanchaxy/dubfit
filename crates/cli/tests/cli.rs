//! `dubfit` CLI: the approval gate, the history and the other commands on
//! synthetic inputs. Tests that need ffmpeg, ffprobe or mkvmerge skip
//! without them.

use std::path::Path;
use std::process::Command;

use cli::pipeline::Session;
use testkit::ToolId;

fn dubfit(args: &[&str], cwd: &Path) -> (bool, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_dubfit"))
        .env(
            "DUBFIT_DATA_DIR",
            concat!(env!("CARGO_TARGET_TMPDIR"), "/dubfit-data"),
        )
        .args(args)
        .current_dir(cwd)
        .output()
        .unwrap();
    (
        out.status.success(),
        format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ),
    )
}

#[test]
fn render_needs_approval_and_history_works() {
    let dir = tempfile::tempdir().unwrap();
    let (ok, out) = dubfit(&["new", "t.dubfit", "--bridges", "off"], dir.path());
    assert!(ok, "{out}");
    assert!(dir.path().join("t.dubfit").is_file());
    // The approval gate: no --yes, no render.
    let (ok, out) = dubfit(
        &["-p", "t.dubfit", "render", "--accept-suggestions"],
        dir.path(),
    );
    assert!(!ok);
    assert!(out.contains("--yes"), "{out}");
    // Nothing analysed yet: plan explains what is missing.
    let (ok, out) = dubfit(&["-p", "t.dubfit", "plan"], dir.path());
    assert!(!ok && out.contains("import"), "{out}");
    // History: root + settings; undo, redo, revert, checkpoint.
    let (_, out) = dubfit(&["-p", "t.dubfit", "history"], dir.path());
    assert!(out.contains("set settings") && out.contains('*'), "{out}");
    let (ok, out) = dubfit(&["-p", "t.dubfit", "undo"], dir.path());
    assert!(ok && out.contains("HEAD → 1"), "{out}");
    let (ok, out) = dubfit(&["-p", "t.dubfit", "redo"], dir.path());
    assert!(ok && out.contains("HEAD → 2"), "{out}");
    let (ok, _) = dubfit(&["-p", "t.dubfit", "revert", "1"], dir.path());
    assert!(ok);
    let (ok, out) = dubfit(&["-p", "t.dubfit", "checkpoint", "root"], dir.path());
    assert!(ok, "{out}");
    let (ok, _) = dubfit(&["-p", "t.dubfit", "revert", "99"], dir.path());
    assert!(!ok);
}

/// The first-use defaults, on synthetic tones: a base with video, ukr AAC
/// "MVO StudioA", eng, jpn and ukr/eng/eng ASS, plus raw `jap.aac` and
/// `ukr.aac` without language tags, added in both orders. The base is the
/// file with video even when a raw audio came first; base tracks are
/// pass-through; the raw files get jpn / ukr from their names (marked as
/// suggestions) and are fitted against the base's jpn audio, which the
/// layout API reports as the default reference.
#[test]
fn first_use_track_defaults() {
    if !testkit::have_tools(&[ToolId::Ffmpeg, ToolId::Ffprobe, ToolId::Mkvmerge]) {
        return;
    }
    let dir = tempfile::tempdir_in(testkit::work_dir("")).unwrap();
    let d = dir.path().canonicalize().unwrap();
    let ff = |args: Vec<String>| {
        let mut c = testkit::tools().command(ToolId::Ffmpeg).unwrap();
        for a in args {
            c = if Path::new(&a).is_absolute() {
                c.path_arg(a)
            } else {
                c.arg(a)
            };
        }
        c.current_dir(&d).run_checked().unwrap();
    };
    let p = |x: &Path| x.to_str().unwrap().to_string();
    let v = |s: &str| s.split(' ').map(str::to_string).collect::<Vec<_>>();
    for (hz, name) in [(440, "tone_jpn.aac"), (550, "tone_ukr.aac")] {
        ff(v(&format!(
            "-v error -y -f lavfi -i sine=frequency={hz}:sample_rate=48000:duration=10 -ac 2 -c:a aac -b:a 128k {name}"
        )));
    }
    let (jpn, ukr, ass) = (
        p(&d.join("tone_jpn.aac")),
        p(&d.join("tone_ukr.aac")),
        p(&testkit::fixture("subs/sample.ass")),
    );
    let mut a = v("-v error -y -f lavfi -i testsrc=s=160x90:r=24000/1001:d=8 -t 8 -i");
    a.extend([
        ukr.clone(),
        "-t".into(),
        "8".into(),
        "-i".into(),
        jpn.clone(),
    ]);
    a.extend(["-t".into(), "8".into(), "-i".into(), jpn.clone()]);
    for _ in 0..3 {
        a.extend(["-i".into(), ass.clone()]);
    }
    a.extend(v(
        "-map 0 -map 1 -map 2 -map 3 -map 4 -map 5 -map 6 -c:v mpeg4 -c:a copy -c:s copy",
    ));
    for (k, val) in [
        ("a:0", "language=ukr"),
        ("a:0", "title=MVO StudioA"),
        ("a:1", "language=eng"),
        ("a:2", "language=jpn"),
        ("s:0", "language=ukr"),
        ("s:1", "language=eng"),
        ("s:2", "language=eng"),
    ] {
        a.extend([format!("-metadata:s:{k}"), val.to_string()]);
    }
    a.push("base.mkv".into());
    ff(a);
    ff([v("-v error -y -t 8 -i"), vec![jpn], v("-c copy jap.aac")].concat());
    ff([v("-v error -y -t 8 -i"), vec![ukr], v("-c copy ukr.aac")].concat());
    let td = testkit::tools_dir();
    for order in [
        ["base.mkv", "jap.aac", "ukr.aac"],
        ["jap.aac", "ukr.aac", "base.mkv"],
    ] {
        let name = format!("{}.dubfit", order[0].replace('.', "_"));
        let (ok, out) = dubfit(&["new", &name, "--tools-dir", td.to_str().unwrap()], &d);
        assert!(ok, "{out}");
        let mut s = Session::open(&d.join(&name)).unwrap();
        let mut ids = std::collections::HashMap::new();
        for f in order {
            let (id, _) = s.add_source(&d.join(f), true).unwrap();
            ids.insert(f, id);
        }
        let st = s.project.state().clone();
        let (b, j, u) = (ids["base.mkv"], ids["jap.aac"], ids["ukr.aac"]);
        assert_eq!(
            st.base,
            Some(b),
            "{order:?}: the file with video is the base"
        );
        let entry = |t: String| {
            st.layout
                .iter()
                .find(|x| x.track == t)
                .cloned()
                .unwrap_or_else(|| panic!("{order:?}: {t} not in the layout"))
        };
        // (a) the base's own tracks are kept as is.
        for idx in [0, 1, 3, 4, 5, 6] {
            let e = entry(format!("{b}:{idx}"));
            assert_eq!(
                e.treatment,
                project::Treatment::PassThrough,
                "{order:?} {e:?}"
            );
            assert!(!e.lang_suggested);
        }
        assert_eq!(entry(format!("{b}:1")).lang, "ukr");
        // (b) languages from the file names, as suggestions; (c) not crossed.
        let ja = entry(format!("{j}:0"));
        let uk = entry(format!("{u}:0"));
        assert_eq!(
            (ja.lang.as_str(), ja.lang_suggested),
            ("jpn", true),
            "{order:?}"
        );
        assert_eq!(
            (uk.lang.as_str(), uk.lang_suggested),
            ("ukr", true),
            "{order:?}"
        );
        assert_eq!(ja.treatment, project::Treatment::Fit);
        assert_eq!(uk.treatment, project::Treatment::Fit);
        let pos = |t: &str| st.layout_index(t).unwrap();
        let (bu, uf, bj) = (
            pos(&format!("{b}:1")),
            pos(&format!("{u}:0")),
            pos(&format!("{b}:3")),
        );
        assert!(
            bu < uf && uf < bj,
            "{order:?}: Ukrainian first, then the original"
        );
        assert!(pos(&format!("{j}:0")) > uf);
        // (d) fits default to the base's original-language (jpn) audio.
        let r = format!("{b}:3");
        for t in [format!("{j}:0"), format!("{u}:0")] {
            assert_eq!(st.fits[&t].reference, r, "{order:?}: {t}");
        }
        assert_eq!(st.default_reference(Some("jpn")), Some(r.clone()));
        // (e) the Track roles screen: the expected roles, each guess with its
        // reason, no unknown language.
        let tr = dubfit_core::roles::track_roles(&st);
        let row = |t: String| {
            tr.groups
                .iter()
                .flat_map(|g| g.rows.iter())
                .find(|x| x.track == t)
                .cloned()
                .unwrap_or_else(|| panic!("{order:?}: no row {t}"))
        };
        use dubfit_core::roles::Role;
        for (t, role) in [
            (format!("{b}:0"), Role::Keep),
            (format!("{b}:1"), Role::Keep),
            (format!("{b}:2"), Role::Drop),
            (format!("{b}:3"), Role::ReferenceKeep),
            (format!("{b}:4"), Role::Keep),
            (format!("{b}:5"), Role::Keep),
            (format!("{b}:6"), Role::Keep),
            (format!("{j}:0"), Role::Fit),
            (format!("{u}:0"), Role::Fit),
        ] {
            assert_eq!(row(t.clone()).role, role, "{order:?}: {t}");
        }
        assert!(tr.groups[0].base, "{order:?}: base first");
        for t in [
            format!("{b}:1"),
            format!("{b}:2"),
            format!("{b}:3"),
            format!("{j}:0"),
            format!("{u}:0"),
        ] {
            assert!(
                row(t.clone()).suggested.contains_key("role"),
                "{order:?}: {t} role suggested"
            );
        }
        for t in [format!("{j}:0"), format!("{u}:0")] {
            let x = row(t.clone());
            assert_eq!(
                x.suggested.get("reference").map(String::as_str),
                Some("The base's original-language audio"),
                "{order:?}: {t}"
            );
            assert_eq!(
                x.reference.as_ref().map(|r| r.name.as_str()),
                Some("Japanese audio (base)")
            );
            assert!(
                x.suggested["lang"].starts_with("Language from the file name"),
                "{order:?}: {t}"
            );
        }
        assert_eq!(row(format!("{j}:0")).lang_name, "Japanese");
        assert_eq!(row(format!("{u}:0")).lang_name, "Ukrainian");
        assert!(row(format!("{b}:0")).suggested.is_empty());
        assert!(
            tr.groups
                .iter()
                .flat_map(|g| g.rows.iter())
                .all(|x| x.lang_name != "Unknown language" || x.kind == project::StreamKind::Video),
            "{order:?}: no unknown language"
        );
        assert!(tr.warnings.iter().all(|w| !w.actions.is_empty()));
        drop(s);
        let (ok, out) = dubfit(&["-p", &name, "layout", "show", "--json"], &d);
        assert!(ok, "{out}");
        let l: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(l["default_reference"], serde_json::json!(r), "{l}");
        assert_eq!(l["original_lang"], serde_json::json!("jpn"));
        let fit = |t: String| {
            l["tracks"]
                .as_array()
                .unwrap()
                .iter()
                .find(|x| x["track"] == serde_json::json!(t))
                .cloned()
                .unwrap()
        };
        assert_eq!(
            fit(format!("{j}:0"))["fit"]["reference"],
            serde_json::json!(r)
        );
        assert_eq!(
            fit(format!("{j}:0"))["lang_suggested"],
            serde_json::json!(true)
        );
    }
}

/// The log commands, a job's log, the session log and the corpus counts.
#[test]
fn log_jobs_log_and_session_log_commands() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("l.dubfit");
    let ps = p.to_str().unwrap();
    assert!(dubfit(&["new", ps], d.path()).0);
    let (ok, folder) = dubfit(&["log", "--folder"], d.path());
    assert!(ok && folder.trim().ends_with("logs"), "{folder}");
    let (ok, out) = dubfit(&["log", "--search", "started", "--lines", "5"], d.path());
    assert!(ok && out.contains("dubfit 0.1.0 started"), "{out}");
    assert!(out.lines().count() <= 5, "{out}");
    let (ok, out) = dubfit(&["log", "--set-level", "warning"], d.path());
    assert!(ok && out.contains("log level: warn"), "{out}");
    assert!(dubfit(&["log", "--set-level", "info"], d.path()).0);
    let z = d.path().join("r.zip");
    let (ok, out) = dubfit(&["log", "--report", z.to_str().unwrap()], d.path());
    assert!(ok && z.exists() && out.contains("files"), "{out}");
    let (ok, out) = dubfit(&["-p", ps, "session-log", "--sessions", "--json"], d.path());
    assert!(ok && out.contains("\"sessions\""), "{out}");
    let (ok, out) = dubfit(&["ads", "corpus", "--json"], d.path());
    assert!(ok && out.contains("\"studios\""), "{out}");
    let (ok, out) = dubfit(&["-p", ps, "jobs", "log", "99"], d.path());
    assert!(!ok && out.contains("no job 99"), "{out}");
}

/// `dubfit extras`, `cover`, `chapters`, `tags`, `fonts` on a project
/// without a base: the report, the junk preview, and refusals that name
/// the problem; nothing is changed.
#[test]
fn mux_extras_commands() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("x.dubfit");
    let ps = p.to_str().unwrap();
    assert!(dubfit(&["new", ps], d.path()).0);
    let (ok, out) = dubfit(&["-p", ps, "extras", "--json"], d.path());
    assert!(
        ok && out.contains("\"chapter_list\"") && out.contains("\"partial\""),
        "{out}"
    );
    let (ok, out) = dubfit(&["-p", ps, "tags", "strip-junk"], d.path());
    assert!(ok && out.contains("nothing changed"), "{out}");
    let (ok, out) = dubfit(&["-p", ps, "chapters", "add", "10", "Opening"], d.path());
    assert!(!ok && out.contains("source"), "{out}");
    let (ok, out) = dubfit(&["-p", ps, "cover", "portrait"], d.path());
    assert!(!ok && out.contains("--file"), "{out}");
    let (ok, out) = dubfit(&["-p", ps, "cover", "middle", "--remove"], d.path());
    assert!(!ok && out.contains("portrait or landscape"), "{out}");
    let txt = d.path().join("not-a-font.ttf");
    std::fs::write(&txt, "hello").unwrap();
    let (ok, out) = dubfit(&["-p", ps, "fonts", "add", txt.to_str().unwrap()], d.path());
    assert!(!ok && out.contains("not a TTF"), "{out}");
    let (ok, out) = dubfit(&["-p", ps, "tags", "add", "lower", "x"], d.path());
    assert!(!ok && out.contains("capitals"), "{out}");
    let (ok, out) = dubfit(&["-p", ps, "history"], d.path());
    assert!(
        ok && !out.contains("chapter") && !out.contains("font"),
        "{out}"
    );
}

/// Chapters on scene starts: `snap-all`, `threshold`, `--snap auto`
/// (argument parsing and the Api's refusals).
#[test]
fn chapters_scene_commands() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("x.dubfit");
    let ps = p.to_str().unwrap();
    assert!(dubfit(&["new", ps], d.path()).0);
    let (ok, out) = dubfit(&["-p", ps, "chapters", "threshold", "2"], d.path());
    assert!(!ok && out.contains("0.05"), "{out}");
    let (ok, out) = dubfit(&["-p", ps, "chapters", "threshold", "0.25"], d.path());
    assert!(ok && out.contains("Scene threshold 0.25"), "{out}");
    let (ok, out) = dubfit(&["-p", ps, "chapters", "snap-all"], d.path());
    assert!(!ok && out.contains("source"), "{out}");
    let (ok, out) = dubfit(
        &["-p", ps, "chapters", "add", "10", "--snap", "sideways"],
        d.path(),
    );
    assert!(
        !ok && out.contains("auto, scene, keyframe or none"),
        "{out}"
    );
    let (ok, out) = dubfit(
        &["-p", ps, "chapters", "add", "10", "--snap", "auto"],
        d.path(),
    );
    assert!(!ok && out.contains("source"), "{out}");
}

/// `dubfit tools` status, and installs that stop before any download (no
/// terminal and no --yes; DEE; an unknown package).
#[test]
fn tools_commands() {
    let d = tempfile::tempdir().unwrap();
    let run = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_dubfit"))
            .env(
                "DUBFIT_DATA_DIR",
                concat!(env!("CARGO_TARGET_TMPDIR"), "/dubfit-data"),
            )
            .env("DUBFIT_TOOLS_DIR", d.path())
            .args(args)
            .current_dir(d.path())
            .output()
            .unwrap();
        (
            out.status.success(),
            format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            ),
        )
    };
    let (ok, out) = run(&["tools", "status", "--json"]);
    assert!(ok, "{out}");
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert!(v["packages"].as_array().unwrap().len() >= 12);
    let (ok, out) = run(&["tools", "status"]);
    assert!(ok && out.contains("missing required tools"), "{out}");
    let (ok, out) = run(&["tools", "install", "sox"]);
    assert!(
        !ok && out.contains("pass --yes") && out.contains("sourceforge"),
        "{out}"
    );
    let (ok, out) = run(&["tools", "install", "dee", "--yes"]);
    assert!(
        !ok && out.contains("can't be installed by the app"),
        "{out}"
    );
    let (ok, out) = run(&["tools", "install", "nope", "--yes"]);
    assert!(!ok && out.contains("no package 'nope'"), "{out}");
    // Apple's installer: shown, then refused without a terminal.
    let (ok, out) = run(&["tools", "apple-dlls", "--get"]);
    assert!(
        !ok && out.contains("pass --yes") && out.contains("apple.com/itunes/download/win64"),
        "{out}"
    );
    let (ok, _) = run(&["tools", "apple-dlls", "--yes"]);
    assert!(!ok, "--yes needs --get");
    assert_eq!(
        std::fs::read_dir(d.path()).unwrap().count(),
        0,
        "nothing written to tools"
    );
}

/// The subtitle edit commands parse and reach the Api.
#[test]
fn subsync_edit_commands() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("x.dubfit");
    let ps = p.to_str().unwrap();
    assert!(dubfit(&["new", ps], d.path()).0);
    let (ok, out) = dubfit(
        &[
            "-p",
            ps,
            "subsync",
            "edit",
            "9:0",
            "shift",
            "--delta",
            "-0.5",
            "--preview",
        ],
        d.path(),
    );
    assert!(!ok && out.contains("not a subtitle track"), "{out}");
    let (ok, out) = dubfit(
        &["-p", ps, "subsync", "edit", "9:0", "two-point", "--a", "12"],
        d.path(),
    );
    assert!(!ok && out.contains("CUE=SECS"), "{out}");
    let (ok, out) = dubfit(&["-p", ps, "subsync", "edit", "9:0", "wiggle"], d.path());
    assert!(!ok && out.contains("two_point"), "{out}");
    let (ok, out) = dubfit(&["-p", ps, "subsync", "checks", "9:0"], d.path());
    assert!(!ok && out.contains("9:0"), "{out}");
    let (ok, out) = dubfit(&["-p", ps, "subsync", "link", "9:0", "1:1"], d.path());
    assert!(!ok && out.contains("not a fitted audio track"), "{out}");
}

#[test]
fn subsync_text_commands() {
    if !testkit::have_tools(&[tools::ToolId::Ffprobe]) {
        return;
    }
    // A cue's text, `\n` as a line break, tags kept; then back to the
    // original.
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("x.dubfit");
    let ps = p.to_str().unwrap();
    let td = testkit::tools_dir();
    assert!(dubfit(&["new", ps, "--tools-dir", td.to_str().unwrap()], d.path()).0);
    let ass = d.path().join("x.ass");
    std::fs::write(
        &ass,
        "[Script Info]\nScriptType: v4.00+\n\n[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\nDialogue: 0,0:00:01.00,0:00:02.00,Default,,0,0,0,,{\\an8}Перша\\Nрядок\n",
    )
    .unwrap();
    let (ok, out) = dubfit(
        &["-p", ps, "source", "add", ass.to_str().unwrap()],
        d.path(),
    );
    assert!(ok, "{out}");
    let (ok, out) = dubfit(
        &[
            "-p",
            ps,
            "subsync",
            "edit",
            "0:0",
            "text",
            "--cue",
            "1",
            "--text",
            "Перша\\nзмінена",
        ],
        d.path(),
    );
    assert!(ok && out.contains("Cue 1: text"), "{out}");
    assert!(out.contains("written as: {\\an8}Перша\\Nзмінена"), "{out}");
    let (ok, out) = dubfit(&["-p", ps, "subsync", "cues", "0:0"], d.path());
    assert!(ok && out.contains("Перша / змінена"), "{out}");
    let (ok, out) = dubfit(
        &["-p", ps, "subsync", "edit", "0:0", "original", "--cue", "1"],
        d.path(),
    );
    assert!(ok && out.contains("back to its original"), "{out}");
    let (ok, out) = dubfit(&["-p", ps, "subsync", "cues", "0:0"], d.path());
    assert!(ok && out.contains("Перша / рядок"), "{out}");
}

#[test]
fn subsync_delete_commands() {
    if !testkit::have_tools(&[tools::ToolId::Ffprobe]) {
        return;
    }
    // Delete a cue (and several), restore one; the cue list says which are
    // deleted.
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("x.dubfit");
    let ps = p.to_str().unwrap();
    let td = testkit::tools_dir();
    assert!(dubfit(&["new", ps, "--tools-dir", td.to_str().unwrap()], d.path()).0);
    let ass = d.path().join("x.ass");
    std::fs::write(
        &ass,
        "[Script Info]\nScriptType: v4.00+\n\n[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\nDialogue: 0,0:00:01.00,0:00:02.00,Default,,0,0,0,,Перша\nDialogue: 0,0:00:03.00,0:00:04.00,Default,,0,0,0,,Друга\nDialogue: 0,0:00:05.00,0:00:06.00,Default,,0,0,0,,Третя\n",
    )
    .unwrap();
    let (ok, out) = dubfit(
        &["-p", ps, "source", "add", ass.to_str().unwrap()],
        d.path(),
    );
    assert!(ok, "{out}");
    let edit = |args: &[&str]| {
        let mut a = vec!["-p", ps, "subsync", "edit", "0:0"];
        a.extend_from_slice(args);
        dubfit(&a, d.path())
    };
    let (ok, out) = edit(&["delete", "--cue", "2"]);
    assert!(ok && out.contains("Deleted cue 2 \"Друга\""), "{out}");
    let (ok, out) = edit(&["delete", "--cue", "2"]);
    assert!(!ok && out.contains("already deleted"), "{out}");
    let (ok, out) = edit(&["delete", "--cues", "1,3", "--preview"]);
    assert!(ok && out.contains("preview — Deleted 2 cues"), "{out}");
    let (ok, out) = dubfit(&["-p", ps, "subsync", "cues", "0:0"], d.path());
    assert!(
        ok && out.contains("deleted") && out.contains("Перша"),
        "{out}"
    );
    let (ok, out) = edit(&["restore", "--cue", "2"]);
    assert!(ok && out.contains("Restored cue 2"), "{out}");
    let (ok, out) = dubfit(&["-p", ps, "subsync", "cues", "0:0"], d.path());
    assert!(ok && !out.contains("deleted"), "{out}");
}

#[test]
fn analyze_takes_the_drift_plan() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("x.dubfit");
    let ps = p.to_str().unwrap();
    assert!(dubfit(&["new", ps], d.path()).0);
    let (ok, out) = dubfit(&["-p", ps, "analyze", "--drift-plan", "sideways"], d.path());
    assert!(
        !ok && out.contains("use auto, frame_copy or retime"),
        "{out}"
    );
    let (ok, out) = dubfit(&["-p", ps, "analyze", "--sync-limit-ms", "500"], d.path());
    assert!(!ok && out.contains("0 to 100 ms"), "{out}");
    // A valid plan gets as far as the missing sources.
    let (ok, out) = dubfit(
        &[
            "-p",
            ps,
            "analyze",
            "--drift-plan",
            "frame-copy",
            "--sync-limit-ms",
            "15",
        ],
        d.path(),
    );
    assert!(!ok && !out.contains("drift_plan"), "{out}");
}

/// The sync tolerance from `new`, `settings` and `analyze`
/// (`--sync-limit-ms` is its alias); `predict` needs an analysis.
#[test]
fn predict_and_tolerance_commands() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("x.dubfit");
    let ps = p.to_str().unwrap();
    let (ok, out) = dubfit(&["new", ps], d.path());
    assert!(ok, "{out}");
    let (ok, out) = dubfit(&["-p", ps, "settings"], d.path());
    assert!(
        ok && out.contains("\"sync_tolerance_ms\": 40.0"),
        "a new project has 40 ms: {out}"
    );
    let (ok, out) = dubfit(
        &["-p", ps, "settings", "--sync-tolerance-ms", "30"],
        d.path(),
    );
    assert!(ok && out.contains("\"sync_tolerance_ms\": 30.0"), "{out}");
    let (ok, out) = dubfit(
        &["-p", ps, "settings", "--sync-tolerance-ms", "101"],
        d.path(),
    );
    assert!(!ok && out.contains("0 to 100 ms"), "{out}");
    let (ok, out) = dubfit(&["-p", ps, "analyze", "--sync-tolerance-ms=-1"], d.path());
    assert!(!ok && out.contains("0 to 100 ms"), "{out}");
    let (ok, out) = dubfit(&["-p", ps, "predict"], d.path());
    assert!(!ok, "{out}");
}

/// `ads classifier` prints the status (the key from the environment
/// outside Windows, never printed); `ads detect` takes `--llm` or
/// `--no-llm`, not both.
#[test]
fn ads_classifier_status_and_llm_flags() {
    let d = tempfile::tempdir().unwrap();
    let data = d.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(
        data.join("app.json"),
        r#"{"ad_classifier":{"mode":"preset","preset":"openai","base_url":"","model":""}}"#,
    )
    .unwrap();
    let key = "test-only-cli-key-not-real-9";
    let run = |args: &[&str], with_key: bool| {
        let mut c = Command::new(env!("CARGO_BIN_EXE_dubfit"));
        c.env("DUBFIT_DATA_DIR", &data)
            .env_remove("DUBFIT_AD_CLASSIFIER_KEY")
            .args(args)
            .current_dir(d.path());
        if with_key {
            c.env("DUBFIT_AD_CLASSIFIER_KEY", key);
        }
        let o = c.output().unwrap();
        (
            o.status.success(),
            format!(
                "{}{}",
                String::from_utf8_lossy(&o.stdout),
                String::from_utf8_lossy(&o.stderr)
            ),
        )
    };
    let (ok, out) = run(&["ads", "classifier"], false);
    assert!(ok, "{out}");
    assert!(
        out.contains("llm:openai/gpt-4o-mini") && out.contains("key not set"),
        "{out}"
    );
    assert!(out.contains("no API key"), "{out}");
    let (ok, out) = run(&["ads", "classifier", "--json"], true);
    assert!(ok, "{out}");
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["key_set"], true);
    if !cfg!(windows) {
        assert_eq!(v["key_store"], "environment (DUBFIT_AD_CLASSIFIER_KEY)");
    }
    assert!(!out.contains(key));
    let p = d.path().join("x.dubfit");
    let ps = p.to_str().unwrap();
    assert!(run(&["new", ps], false).0);
    let (ok, out) = run(&["-p", ps, "ads", "detect", "--llm", "--no-llm"], false);
    assert!(!ok && out.contains("cannot be used with"), "{out}");
    let (ok, out) = run(&["-p", ps, "ads", "detect", "--no-llm"], false);
    assert!(!ok && !out.contains("unexpected argument"), "{out}");
}

/// `ads subtitles` and `ads sub-decide` reach the subtitle ad scan.
#[test]
fn ads_subtitles_commands() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("x.dubfit");
    let ps = p.to_str().unwrap();
    assert!(dubfit(&["new", ps], d.path()).0);
    let (ok, out) = dubfit(&["-p", ps, "ads", "subtitles", "--no-llm"], d.path());
    assert!(!ok && out.contains("no subtitle tracks"), "{out}");
    let (ok, out) = dubfit(
        &["-p", ps, "ads", "subtitles", "--list", "--json"],
        d.path(),
    );
    assert!(ok && out.contains("\"tracks\": []"), "{out}");
    let (ok, out) = dubfit(
        &["-p", ps, "ads", "sub-decide", "9:0", "link@1-1", "delete"],
        d.path(),
    );
    assert!(!ok && out.contains("no subtitle ad scan of 9:0"), "{out}");
}

/// `edit range` and `analyze --no-ads` parse; on a project without fits
/// they fail in words, not with a usage error.
#[test]
fn edit_range_and_analyze_flags() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("x.dubfit");
    let ps = p.to_str().unwrap();
    assert!(dubfit(&["new", ps], d.path()).0);
    let (ok, out) = dubfit(
        &[
            "-p", ps, "edit", "range", "restore", "0", "0.192", "--tracks", "2:1,3:1",
        ],
        d.path(),
    );
    assert!(!ok && !out.contains("Usage"), "{out}");
    let (ok, out) = dubfit(&["-p", ps, "edit", "range", "silence"], d.path());
    assert!(!ok && out.contains("START"), "{out}");
    // A cut's new length parses (no fit here, so it fails later).
    let (ok, out) = dubfit(
        &[
            "-p",
            ps,
            "edit",
            "range",
            "cut_length",
            "10",
            "--length",
            "0.192",
        ],
        d.path(),
    );
    assert!(!ok && !out.contains("Usage"), "{out}");
    let (ok, out) = dubfit(&["-p", ps, "analyze", "--no-ads", "--no-llm"], d.path());
    assert!(!ok && !out.contains("Usage"), "{out}");
    let (ok, out) = dubfit(&["edit", "range", "silence", "0", "1"], d.path());
    assert!(!ok, "{out}");
}

/// Sync by hand: the time and offset forms, the arguments and the "no
/// project" error.
#[test]
fn sync_by_hand_commands() {
    use cli::timearg::{parse_offset, parse_time};
    assert_eq!(parse_time("12.5").unwrap(), 12.5);
    assert_eq!(parse_time("10:09.195").unwrap(), 609.195);
    assert!((parse_time("0:10:09.195").unwrap() - 609.195).abs() < 1e-9);
    assert!(parse_time("1:75").is_err());
    assert!(parse_time("-3").is_err());
    assert!(parse_time("abc").is_err());
    assert_eq!(parse_offset("late 3.43").unwrap(), 3.43);
    assert_eq!(parse_offset("early 0.2").unwrap(), -0.2);
    assert_eq!(parse_offset("Late 3.43 s").unwrap(), 3.43);
    assert_eq!(parse_offset("-0.2").unwrap(), -0.2);
    assert_eq!(parse_offset("+3.43").unwrap(), 3.43);
    assert!(parse_offset("early -1").is_err());
    assert!(parse_offset("soon").is_err());

    let dir = tempfile::tempdir().unwrap();
    for args in [
        &["sync", "list"][..],
        &["sync", "offset", "10:09.2", "late", "3.43"],
        &["sync", "offset", "1", "-0.2", "--preview"],
        &["sync", "boundary", "609.195", "609.4"],
        &["sync", "split", "600"],
        &["sync", "point", "add", "10:12.3", "10:15.7"],
        &["sync", "point", "remove", "1"],
        &["sync", "reset"],
        &["sync", "again", "10:05", "10:15"],
        &["analyze", "--reference", "1:2", "--wide"],
    ] {
        let (ok, out) = dubfit(args, dir.path());
        assert!(!ok, "{args:?}: {out}");
        assert!(out.contains("--project is required"), "{args:?}: {out}");
    }
    // Bad arguments are refused by the parser.
    let (ok, out) = dubfit(&["sync", "point", "add", "1"], dir.path());
    assert!(!ok && !out.contains("--project"), "{out}");
}

/// `validate` through `release_check`: the same text lines and a non-zero
/// exit code on errors; `--json` prints the reply.
#[cfg(unix)]
#[test]
fn validate_prints_the_check() {
    let mk = Path::new("/usr/bin/mkvmerge");
    if !mk.is_file() {
        eprintln!("skipping: needs /usr/bin/mkvmerge");
        return;
    }
    let d = tempfile::tempdir().unwrap();
    let tools = d.path().join("tools").join("mkvtoolnix");
    std::fs::create_dir_all(&tools).unwrap();
    std::os::unix::fs::symlink(mk, tools.join("mkvmerge")).unwrap();
    let srt = testkit::fixture("subs/sample.srt");
    let raw = d.path().join("raw.mkv");
    let made = Command::new(mk)
        .args(["-q", "-o"])
        .arg(&raw)
        .args(["--language", "0:jpn"])
        .arg(&srt)
        .status()
        .unwrap();
    assert!(made.code().is_some_and(|c| c <= 1), "mkvmerge failed");
    let run = |json: bool| {
        let mut c = Command::new(env!("CARGO_BIN_EXE_dubfit"));
        c.env(
            "DUBFIT_DATA_DIR",
            concat!(env!("CARGO_TARGET_TMPDIR"), "/dubfit-data"),
        )
        .env("DUBFIT_TOOLS_DIR", d.path().join("tools"))
        .arg("validate")
        .arg(&raw);
        if json {
            c.arg("--json");
        }
        let out = c.current_dir(d.path()).output().unwrap();
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };
    let (ok, out, err) = run(false);
    assert!(!ok, "{out}{err}");
    assert!(
        out.starts_with(&format!("{}: FAIL\n", raw.display())),
        "{out}"
    );
    assert!(
        out.contains("  [Error] pages/33: the file name does not parse as a release name\n"),
        "{out}"
    );
    assert!(err.contains("validation failed"), "{err}");
    let (ok, out, _) = run(true);
    assert!(!ok);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["files"][0]["file"], raw.display().to_string());
    assert!(
        v["files"][0]["findings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["rule"] == "pages/33" && f["plain"].is_string())
    );
    assert!(v["files"][0]["mediainfo"].is_null() && v["files"][0]["mediainfo_note"].is_null());
}
