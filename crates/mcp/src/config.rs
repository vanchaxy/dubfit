//! The user config (`config.toml`): the MCP HTTP port and its token.
//!
//! Location: `$DUBFIT_CONFIG` if set; else `%APPDATA%\dubfit\config.toml`
//! (Windows); else `$XDG_CONFIG_HOME/dubfit/config.toml` or
//! `~/.config/dubfit/config.toml`.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Default port of the Streamable HTTP endpoint: below WSL's Linux
/// ephemeral range (43255–47350), which Windows reserves when WSL runs
/// with mirrored networking, and below Windows' dynamic range
/// (49152–65535, where Hyper-V's excluded ranges land); not a well-known
/// service port.
pub const DEFAULT_PORT: u16 = 38_765;

/// Tried after the configured port and the default when they can't be
/// bound.
pub const FALLBACK_PORTS: [u16; 5] = [38_766, 38_767, 38_768, 38_769, 38_770];

/// The ports to try, in order: the configured one, the default, the
/// fallbacks (each once).
pub fn candidate_ports(configured: u16) -> Vec<u16> {
    let mut v = vec![configured, DEFAULT_PORT];
    v.extend(FALLBACK_PORTS);
    let mut seen = std::collections::HashSet::new();
    v.retain(|p| *p != 0 && seen.insert(*p));
    v
}

/// The first port `bind` accepts among [`candidate_ports`], with the
/// failures before it; all failures when none binds.
#[allow(
    clippy::type_complexity,
    reason = "the bound value plus the per-port failures, used once"
)]
pub fn bind_first<T>(
    configured: u16,
    mut bind: impl FnMut(u16) -> std::io::Result<T>,
) -> Result<(u16, T, Vec<(u16, std::io::Error)>), Vec<(u16, std::io::Error)>> {
    let mut failed = Vec::new();
    for p in candidate_ports(configured) {
        match bind(p) {
            Ok(t) => return Ok((p, t, failed)),
            Err(e) => failed.push((p, e)),
        }
    }
    Err(failed)
}

/// Whether something answers on `127.0.0.1:port` (another program, maybe
/// another Dub Fitter), as opposed to a port Windows reserves.
pub fn port_answers(port: u16) -> bool {
    std::net::TcpStream::connect_timeout(
        &std::net::SocketAddr::from(([127, 0, 0, 1], port)),
        std::time::Duration::from_millis(300),
    )
    .is_ok()
}

/// Why `port` can't be bound, in words, with a port to try instead.
pub fn bind_error_words(port: u16, err: &std::io::Error, answers: bool) -> String {
    let suggest = if port == DEFAULT_PORT {
        FALLBACK_PORTS[0]
    } else {
        DEFAULT_PORT
    };
    if answers {
        format!(
            "Port {port} is in use by another program (another Dub Fitter may be open). Try port {suggest}."
        )
    } else {
        let wsl = (43_255..=47_350).contains(&port);
        let hyperv = port >= 49_152;
        format!(
            "Port {port} can't be used: Windows reserves it{} or another program holds it ({err}). Try port {suggest}.",
            if wsl {
                " (it lies in WSL's range 43255–47350, reserved when WSL runs with mirrored networking)"
            } else if hyperv {
                " (Hyper-V and WSL reserve ranges above 49152)"
            } else {
                " (often WSL's mirrored networking or a Hyper-V reserved range)"
            }
        )
    }
}

/// Test-binds `port` on 127.0.0.1 (Settings, before saving a typed port).
pub fn check_port(port: u16) -> Result<(), String> {
    std::net::TcpListener::bind(("127.0.0.1", port))
        .map(drop)
        .map_err(|e| bind_error_words(port, &e, port_answers(port)))
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("config {0}: {1}")]
    Io(PathBuf, std::io::Error),
    #[error("config {0}: {1}")]
    Parse(PathBuf, String),
    #[error("no config folder (set DUBFIT_CONFIG, APPDATA or HOME)")]
    NoHome,
    #[error("random token: {0}")]
    Random(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpConfig {
    pub port: u16,
    /// Bearer token for the HTTP endpoint (random, 256 bits).
    pub token: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserConfig {
    pub mcp: Option<McpConfig>,
}

pub fn config_path() -> Result<PathBuf, ConfigError> {
    let env = |k: &str| {
        std::env::var_os(k)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    if let Some(p) = env("DUBFIT_CONFIG") {
        return Ok(p);
    }
    let dir = env("APPDATA")
        .or_else(|| env("XDG_CONFIG_HOME"))
        .or_else(|| env("HOME").map(|h| h.join(".config")))
        .ok_or(ConfigError::NoHome)?;
    Ok(dir.join("dubfit").join("config.toml"))
}

pub fn random_token() -> Result<String, ConfigError> {
    let mut b = [0u8; 32];
    getrandom::fill(&mut b).map_err(|e| ConfigError::Random(e.to_string()))?;
    Ok(hex::encode(b))
}

impl UserConfig {
    pub fn load(path: &Path) -> Result<Self, ConfigError> {
        match std::fs::read_to_string(path) {
            Ok(s) => toml::from_str(&s).map_err(|e| ConfigError::Parse(path.into(), e.to_string())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(ConfigError::Io(path.into(), e)),
        }
    }

    pub fn save(&self, path: &Path) -> Result<(), ConfigError> {
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d).map_err(|e| ConfigError::Io(d.into(), e))?;
        }
        let s =
            toml::to_string(self).map_err(|e| ConfigError::Parse(path.into(), e.to_string()))?;
        std::fs::write(path, s).map_err(|e| ConfigError::Io(path.into(), e))
    }

    /// The MCP settings, creating the token (and saving) on first use.
    /// `port` overrides the stored port and is saved.
    pub fn mcp_settings(path: &Path, port: Option<u16>) -> Result<McpConfig, ConfigError> {
        let mut c = Self::load(path)?;
        let before = c.clone();
        let m = match c.mcp.take() {
            Some(m) => m,
            None => McpConfig {
                port: DEFAULT_PORT,
                token: random_token()?,
            },
        };
        let m = McpConfig {
            port: port.unwrap_or(m.port),
            ..m
        };
        c.mcp = Some(m.clone());
        if c != before {
            c.save(path)?;
        }
        Ok(m)
    }
}

#[cfg(test)]
mod port_tests {
    use super::*;

    /// The configured port is reserved (WSL mirrored networking: 10048):
    /// the default is used and the failure is reported in words.
    #[test]
    fn bind_falls_back_from_a_reserved_port() {
        assert_eq!(candidate_ports(47_100)[..2], [47_100, DEFAULT_PORT]);
        assert_eq!(candidate_ports(DEFAULT_PORT).len(), 6);
        assert!(!(43_255..=47_350).contains(&DEFAULT_PORT) && DEFAULT_PORT < 49_152);
        let reserved = |p: u16| {
            if p == 47_100 {
                Err(std::io::Error::from(std::io::ErrorKind::AddrInUse))
            } else {
                Ok(p)
            }
        };
        let (p, _, failed) = bind_first(47_100, reserved).unwrap();
        assert_eq!(p, DEFAULT_PORT);
        assert_eq!(failed.len(), 1);
        let w = bind_error_words(47_100, &failed[0].1, false);
        assert!(
            w.contains("reserves") && w.contains("WSL") && w.contains("38765"),
            "{w}"
        );
        assert!(!w.contains("Dub Fitter"), "{w}");
        assert!(bind_error_words(47_100, &failed[0].1, true).contains("another Dub Fitter"));
        // Nothing binds: every failure is returned.
        let none = bind_first(47_100, |_| Err::<(), _>(std::io::Error::other("x"))).unwrap_err();
        assert_eq!(none.len(), 7);
        // A real bind: a free port binds, a held one does not.
        let held = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let hp = held.local_addr().unwrap().port();
        assert!(check_port(hp).is_err());
        assert!(check_port(hp).unwrap_err().contains("another Dub Fitter"));
    }
}
