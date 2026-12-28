//! The editor's player: the editor lanes' audio (`Api::editor_audio`) mixed
//! by the shared `playback` engine. The front end sends the mix (mute /
//! solo / gain per lane, normal / together / A/B) and the transport commands
//! through `app_player`; the playhead goes back as `player-tick` events (see
//! `win`). Claude drives it through the `player_*` tools
//! ([`dubfit_core::Player`]).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use dubfit_core::api::LaneAudio;
use dubfit_core::{Api, Player};
use playback::multi::{LaneMix, LaneMixer, LaneSrc, MixSettings, Mode};
use playback::{Engine, MixSource};
use serde_json::{Value, json};

pub struct EditorPlayer {
    engine: Engine,
    mixer: Mutex<Option<LaneMixer>>,
    settings: Mutex<MixSettings>,
    api: Mutex<Option<Api>>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The mix settings from the front end's JSON.
pub fn parse_mix(v: &Value) -> MixSettings {
    let mut s = MixSettings::default();
    if let Some(l) = v["lanes"].as_array() {
        for x in l {
            let Some(id) = x["id"].as_str() else { continue };
            s.lanes.insert(
                id.to_string(),
                LaneMix {
                    mute: x["mute"].as_bool().unwrap_or(false),
                    solo: x["solo"].as_bool().unwrap_or(false),
                    gain: x["gain"].as_f64().unwrap_or(1.0) as f32,
                },
            );
        }
    }
    // The front end names every lane it knows and what it hears: a lane
    // it does not name (loaded since its last look) stays silent.
    s.only_listed = v["only"].as_bool().unwrap_or(false);
    let lane = |k: &str| v[k].as_str().unwrap_or("").to_string();
    s.mode = match v["mode"].as_str() {
        Some("together") => Mode::Together {
            a: lane("a"),
            b: lane("b"),
            balance: v["balance"].as_f64().unwrap_or(0.5) as f32,
        },
        Some("ab") => Mode::Ab {
            a: lane("a"),
            b: lane("b"),
            b_on: v["b_on"].as_bool().unwrap_or(false),
        },
        Some("split") => Mode::Split {
            base: lane("base"),
            dub: lane("dub"),
        },
        _ => Mode::Normal,
    };
    s
}

/// Split on a mono device cannot put the sides apart: it plays as Together
/// (the front end says so from the state's `channels`).
pub fn split_on(mut s: MixSettings, channels: usize) -> MixSettings {
    if channels < 2
        && let Mode::Split { base, dub } = &s.mode
    {
        s.mode = Mode::Together {
            a: dub.clone(),
            b: base.clone(),
            balance: 0.5,
        };
    }
    s
}

/// A preview lane (`pre:<fit>`) that the mix does not name stays silent: it
/// plays only where the front end's mix puts it.
pub fn quiet_previews(mut s: MixSettings, ids: &[String]) -> MixSettings {
    for id in ids.iter().filter(|i| i.starts_with("pre:")) {
        s.lanes.entry(id.clone()).or_insert(LaneMix {
            mute: true,
            ..Default::default()
        });
    }
    s
}

impl Default for EditorPlayer {
    fn default() -> Self {
        Self {
            engine: Engine::new(),
            mixer: Mutex::new(None),
            settings: Mutex::new(MixSettings::default()),
            api: Mutex::new(None),
        }
    }
}

impl EditorPlayer {
    pub fn new(api: Api) -> Self {
        let p = Self::default();
        *lock(&p.api) = Some(api);
        p
    }

    fn rate(&self) -> f64 {
        self.engine.rate() as f64
    }

    /// (Re)loads the lanes from the editor cache; keeps the position and
    /// the mix. Returns the lane ids.
    pub fn load(&self, duration_secs: Option<f64>) -> Vec<String> {
        let Some(api) = lock(&self.api).clone() else {
            return vec![];
        };
        let mut lanes = HashMap::new();
        for l in api.editor_audio() {
            let src = match (l.audio, l.edl) {
                (LaneAudio::Pcm { pcm, shift, .. }, _) => LaneSrc::Pcm { pcm, shift },
                (LaneAudio::Result { dub, reference, .. }, Some(edl)) => LaneSrc::Result {
                    edl,
                    dub,
                    reference,
                },
                _ => continue,
            };
            lanes.insert(l.id, src);
        }
        let rate = 48_000;
        let end = duration_secs.map(|d| (d * rate as f64) as i64);
        let m = LaneMixer::new(rate, lanes, end);
        let m = m.with_settings(quiet_previews(lock(&self.settings).clone(), &m.ids));
        let ids = m.ids.clone();
        self.engine
            .set_source(Some(Arc::new(m.clone()) as Arc<dyn MixSource>));
        *lock(&self.mixer) = Some(m);
        ids
    }

    /// Replaces the mix without a gap (A/B, together, solo, mute).
    pub fn set_mix(&self, s: MixSettings) {
        let s = split_on(s, self.engine.channels());
        *lock(&self.settings) = s.clone();
        let mut g = lock(&self.mixer);
        if let Some(m) = g.as_mut() {
            *m = m.with_settings(quiet_previews(s, &m.ids));
            self.engine
                .set_source(Some(Arc::new(m.clone()) as Arc<dyn MixSource>));
        }
    }

    /// The mix as the device would get it, `secs` from output second `t`
    /// (stereo frames; empty before a load): a headless check of what is
    /// heard.
    pub fn mix_at(&self, t: f64, secs: f64) -> Vec<f32> {
        let g = lock(&self.mixer);
        let Some(m) = g.as_ref() else { return vec![] };
        let r = m.rate as f64;
        m.mix((t * r) as i64, (secs * r) as usize)
    }

    /// Switches the output device (`None` = the system default).
    pub fn set_device(&self, name: Option<&str>) {
        self.engine.set_device(name);
    }

    pub fn device_name(&self) -> Option<String> {
        self.engine.device_name()
    }

    /// The output device in words (Settings → Audio and video).
    pub fn device_words(&self) -> String {
        match self.engine.device_name() {
            Some(n) => n,
            None => "No sound device — playback runs silently".into(),
        }
    }

    pub fn state(&self) -> Value {
        let r = self.rate();
        json!({
            "pos": self.engine.position() as f64 / r,
            "playing": self.engine.is_playing(),
            "loop": self.engine.loop_region().map(|(a, b)| [a as f64 / r, b as f64 / r]),
            "meters": self.engine.meters(),
            "loaded": lock(&self.mixer).is_some(),
            "device": self.engine.has_device(),
            "channels": self.engine.channels(),
        })
    }

    /// One `app_player` command.
    pub fn command(&self, args: &Value) -> Result<Value, String> {
        let r = self.rate();
        let secs = |k: &str| args[k].as_f64();
        match args["cmd"].as_str().unwrap_or("state") {
            "load" => {
                let ids = self.load(secs("duration"));
                if let Some(m) = args.get("mix").filter(|m| m.is_object()) {
                    self.set_mix(parse_mix(m));
                }
                return Ok(json!({ "lanes": ids, "state": self.state() }));
            }
            "play" => {
                if lock(&self.mixer).is_none() {
                    self.load(secs("duration"));
                }
                if let Some(t) = secs("from") {
                    self.engine.seek((t * r) as i64);
                }
                match secs("to") {
                    Some(to) => {
                        let a = self.engine.position();
                        self.engine.play_range(a, (to * r) as i64);
                    }
                    None => {
                        let end = lock(&self.mixer).as_ref().and_then(|m| m.end);
                        self.engine.set_end(end);
                        self.engine.play();
                    }
                }
            }
            "pause" => self.engine.pause(),
            "toggle" => self.engine.toggle(),
            "seek" => self.engine.seek((secs("t").unwrap_or(0.0) * r) as i64),
            "loop" => self.engine.set_loop(match (secs("a"), secs("b")) {
                (Some(a), Some(b)) => Some(((a * r) as i64, (b * r) as i64)),
                _ => None,
            }),
            "mix" => {
                // The time the swap takes (A/B switch gap, besides the
                // device buffer).
                let t0 = std::time::Instant::now();
                self.set_mix(parse_mix(args));
                let mut st = self.state();
                st["swap_us"] = json!(t0.elapsed().as_micros() as u64);
                return Ok(st);
            }
            "state" => {}
            x => return Err(format!("unknown player command '{x}'")),
        }
        Ok(self.state())
    }
}

/// Claude's `player_*` tools drive the same player.
pub struct ClaudePlayer(pub Arc<EditorPlayer>);

impl Player for ClaudePlayer {
    fn seek(&self, t: f64) -> Result<(), String> {
        self.0
            .command(&json!({ "cmd": "seek", "t": t }))
            .map(|_| ())
    }

    fn play(&self, tracks: &[String], from: Option<f64>) -> Result<(), String> {
        let p = &self.0;
        let ids = match lock(&p.mixer).as_ref() {
            Some(m) => m.ids.clone(),
            None => p.load(None),
        };
        let find = |pre: &str| {
            ids.iter()
                .find(|i| i.starts_with(pre))
                .cloned()
                .unwrap_or_default()
        };
        let (res, src, rf) = (find("res:"), find("src:"), find("ref:"));
        let mut s = MixSettings::default();
        let want = |k: &str| tracks.iter().any(|t| t == k);
        if want("echo") {
            s.mode = Mode::Together {
                a: res,
                b: rf,
                balance: 0.5,
            };
        } else if want("ab") {
            s.mode = Mode::Ab {
                a: res,
                b: src,
                b_on: false,
            };
        } else {
            for id in &ids {
                let on = (want("out") && id.starts_with("res:"))
                    || (want("dub") && id.starts_with("src:"))
                    || (want("ref") && id.starts_with("ref:"));
                s.lanes.insert(
                    id.clone(),
                    LaneMix {
                        mute: !on,
                        ..Default::default()
                    },
                );
            }
        }
        p.set_mix(s);
        p.command(&json!({ "cmd": "play", "from": from }))
            .map(|_| ())
    }

    fn mark(&self, t: f64, note: &str) -> Result<(), String> {
        let api = lock(&self.0.api).clone().ok_or("no project")?;
        api.marker_add(
            &dubfit_core::Caller::mcp(),
            &dubfit_core::types::MarkerReq {
                t,
                note: note.to_string(),
            },
        )
        .map(|_| ())
        .map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mix_from_the_front_end_and_transport_commands() {
        let s = parse_mix(&json!({
            "lanes": [{ "id": "res:2:1", "solo": true }, { "id": "ref:0:3", "mute": true }],
            "mode": "ab", "a": "res:2:1", "b": "src:2:1", "b_on": true
        }));
        assert!(s.lanes["res:2:1"].solo && s.lanes["ref:0:3"].mute);
        assert!(matches!(&s.mode, Mode::Ab { b_on: true, b, .. } if b == "src:2:1"));
        let sp = parse_mix(&json!({ "mode": "split", "base": "ref:0:1", "dub": "res:2:1" }));
        assert!(
            matches!(&sp.mode, Mode::Split { base, dub } if base == "ref:0:1" && dub == "res:2:1")
        );
        assert_eq!(split_on(sp.clone(), 2), sp, "stereo: split stays");
        assert!(
            matches!(&split_on(sp, 1).mode, Mode::Together { a, b, .. } if a == "res:2:1" && b == "ref:0:1"),
            "mono: split plays as Together"
        );
        let p = EditorPlayer::default();
        assert_eq!(
            p.command(&json!({ "cmd": "seek", "t": 2.5 })).unwrap()["pos"],
            2.5
        );
        let st = p
            .command(&json!({ "cmd": "loop", "a": 1.0, "b": 3.0 }))
            .unwrap();
        assert_eq!(st["loop"], json!([1.0, 3.0]));
        assert_eq!(st["playing"], false, "nothing loaded: nothing plays");
        assert!(p.command(&json!({ "cmd": "zap" })).is_err());
    }

    /// The front end's mix is exact: only the lanes it hears play; a muted
    /// lane is silent even when soloed; a lane it does not name is silent.
    #[test]
    fn the_front_ends_mix_is_what_plays() {
        let ids: Vec<String> = ["keep:0:2", "ref:0:3", "res:1:1", "res:2:1", "src:1:1"]
            .map(String::from)
            .into();
        let s = quiet_previews(
            parse_mix(&json!({ "lanes": [
                { "id": "ref:0:3", "mute": true, "solo": false },
                { "id": "res:1:1", "mute": false, "solo": true },
                { "id": "src:1:1", "mute": true, "solo": false }
            ], "mode": "normal", "only": true })),
            &ids,
        );
        assert_eq!(s.audible(&ids), vec![("res:1:1".to_string(), 1.0)]);
        let s = parse_mix(&json!({ "lanes": [
            { "id": "res:1:1", "mute": true, "solo": true }
        ], "mode": "normal", "only": true }));
        assert!(s.audible(&ids).is_empty(), "every lane muted: nothing");
    }

    /// The option preview's lane plays only where the mix names it.
    #[test]
    fn preview_lane_is_silent_unless_the_mix_names_it() {
        let ids: Vec<String> = ["pre:1:1", "ref:0:3", "res:1:1"].map(String::from).into();
        let s = quiet_previews(parse_mix(&json!({ "mode": "normal" })), &ids);
        assert_eq!(s.audible(&ids).len(), 2);
        assert!(s.audible(&ids).iter().all(|(id, _)| id != "pre:1:1"));
        let s = quiet_previews(
            parse_mix(&json!({ "lanes": [
                { "id": "res:1:1", "mute": true }, { "id": "pre:1:1", "solo": true }
            ], "mode": "normal" })),
            &ids,
        );
        assert_eq!(s.audible(&ids), vec![("pre:1:1".to_string(), 1.0)]);
        let s = quiet_previews(
            parse_mix(&json!({ "mode": "ab", "a": "res:1:1", "b": "pre:1:1", "b_on": true })),
            &ids,
        );
        assert_eq!(s.audible(&ids)[0].0, "pre:1:1");
    }

    /// S on a dub's Source lane: the source plays, its result does not;
    /// after Together the normal mix takes over.
    #[test]
    fn a_soloed_source_lane_is_what_plays() {
        let ids: Vec<String> = ["ref:0:3", "res:2:1", "src:2:1"].map(String::from).into();
        let together = parse_mix(&json!({ "mode": "together", "a": "res:2:1", "b": "ref:0:3" }));
        let heard: Vec<String> = together
            .audible(&ids)
            .into_iter()
            .map(|(id, _)| id)
            .collect();
        assert_eq!(heard, ["res:2:1", "ref:0:3"]);
        let s = quiet_previews(
            parse_mix(&json!({ "lanes": [
                { "id": "ref:0:3", "mute": true, "solo": false },
                { "id": "res:2:1", "mute": true, "solo": false },
                { "id": "src:2:1", "mute": false, "solo": true }
            ], "mode": "normal", "only": true })),
            &ids,
        );
        assert_eq!(s.audible(&ids), vec![("src:2:1".to_string(), 1.0)]);
    }
}
