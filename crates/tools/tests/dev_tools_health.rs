//! Health report against the dev tools (`testkit`: `$DUBFIT_TOOLS_DIR` or
//! `dev-tools.toml`, laid out like the bundled `tools\<name>\`), resolved by
//! the normal resolver.

use tools::{Origin, ToolId, ToolStatus, Version};

#[test]
fn health_report_of_the_dev_tools() {
    let settings = testkit::tool_settings();
    let tools_dir = settings.tools_dir.clone().unwrap();
    if !testkit::have_tools(&[ToolId::Ffmpeg]) {
        return;
    }
    // `$DUBFIT_FFMPEG` / `$DUBFIT_FFPROBE` alone are not a tool set.
    if !tools_dir.is_dir() {
        eprintln!("skipping: no tools folder is configured");
        return;
    }
    let report = tools::Tools::new(settings.clone()).health();
    println!("{report}");

    for t in [
        ToolId::Ffmpeg,
        ToolId::Ffprobe,
        ToolId::Eac3to,
        ToolId::Mkvmerge,
        ToolId::Mkvextract,
        ToolId::Mkvpropedit,
        ToolId::Mediainfo,
    ] {
        let h = report.get(t).unwrap();
        match h.origin {
            Some(Origin::Bundled) => {
                assert!(h.path.as_ref().unwrap().starts_with(&tools_dir), "{t}")
            }
            Some(Origin::Override) => assert!(settings.overrides.contains_key(&t), "{t}"),
            None => panic!("{t} missing from the dev tools: {:?}", h.status),
        }
        assert!(h.version.is_some(), "{t}: no version from {:?}", h.banner);
    }
    let ff = report.get(ToolId::Ffmpeg).unwrap();
    assert_eq!(ff.status, ToolStatus::Ok);
    assert!(ff.version.as_ref().unwrap().at_least(&[8]));

    // eac3to below 4.03 carries the version caveats (3.61: both).
    let e = report.get(ToolId::Eac3to).unwrap();
    let v: &Version = e.version.as_ref().unwrap();
    if !v.at_least(&[4, 3]) {
        assert_eq!(e.status, ToolStatus::Outdated);
        assert!(e.caveats.iter().any(|c| c.text.contains("4.03")));
    }
    if !v.at_least(&[3, 63]) {
        assert!(e.caveats.iter().any(|c| c.text.contains("3.63")));
    }

    // DEE is user-supplied: when it is absent it blocks the Dolby encodes.
    if report.get(ToolId::Dee).unwrap().status == ToolStatus::Missing {
        assert!(report.blocking().contains(&ToolId::Dee));
    }
}
