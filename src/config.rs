//! Host list + app settings, persisted as TOML, plus a reader for ~/.ssh/config.

use anyhow::{Context as _, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

fn default_btop() -> String {
    "btop".to_owned()
}

/// One remote machine we can show btop for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Host {
    pub id: u64,
    /// Shown in the sidebar. Falls back to `target` when empty, and is unused
    /// when `local` — a local tab is always named after this machine.
    pub label: String,
    /// Hostname, IP, or an alias from ~/.ssh/config. Unused when `local`.
    pub target: String,
    /// Run btop on this machine, with no ssh in the way. Every ssh field
    /// here is ignored; `btop_command` and `login_shell` still apply.
    pub local: bool,
    pub user: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    pub identity_file: String,
    /// `ssh -J` jump host.
    pub jump_host: String,
    /// Remote program to run. Nothing else ever runs on the host.
    pub btop_command: String,
    /// Start it from a login shell so PATH matches an interactive session.
    /// ssh already runs the command through the user's shell; this only adds
    /// `-l`, so profile files get read and /opt/homebrew/bin & co. are found.
    pub login_shell: bool,
    pub force_utf: bool,
    /// btop --tty: ANSI block graphs and 16 colors, for fonts without braille.
    pub tty_mode: bool,
    /// btop --low-color: 256 colors instead of truecolor.
    pub low_color: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preset: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub update_ms: Option<u32>,
    pub extra_ssh_args: String,
}

impl Default for Host {
    fn default() -> Self {
        Self {
            id: 0,
            label: String::new(),
            target: String::new(),
            local: false,
            user: String::new(),
            port: None,
            identity_file: String::new(),
            jump_host: String::new(),
            btop_command: default_btop(),
            login_shell: true,
            force_utf: true,
            tty_mode: false,
            low_color: false,
            preset: None,
            update_ms: None,
            extra_ssh_args: String::new(),
        }
    }
}

impl Host {
    /// The tab name: this machine, a label, or the target it was opened with.
    pub fn display(&self) -> &str {
        if self.local {
            return machine_name();
        }
        let label = self.label.trim();
        if !label.is_empty() {
            return label;
        }
        self.target.trim()
    }

    /// The machine this tab shows, as the tooltip names it.
    pub fn location(&self) -> String {
        if self.local {
            machine_name().to_owned()
        } else {
            self.ssh_target()
        }
    }

    /// `user@host` or just `host`.
    pub fn ssh_target(&self) -> String {
        let t = self.target.trim();
        if self.user.trim().is_empty() {
            t.to_owned()
        } else {
            format!("{}@{}", self.user.trim(), t)
        }
    }

    /// ssh's own options, without the target or the remote command.
    ///
    /// Host key checking is deliberately left at the user's ssh defaults: an
    /// unknown host prompts inside the view, where they can answer it.
    pub fn ssh_options(&self) -> Vec<String> {
        let mut a: Vec<String> = vec![
            "-tt".into(),
            "-o".into(),
            "ConnectTimeout=10".into(),
            "-o".into(),
            "ServerAliveInterval=15".into(),
            "-o".into(),
            "ServerAliveCountMax=3".into(),
        ];
        if let Some(p) = self.port {
            a.push("-p".into());
            a.push(p.to_string());
        }
        if !self.identity_file.trim().is_empty() {
            a.push("-i".into());
            a.push(expand_tilde(self.identity_file.trim()));
        }
        if !self.jump_host.trim().is_empty() {
            a.push("-J".into());
            a.push(self.jump_host.trim().to_owned());
        }
        if let Ok(extra) = shell_words::split(&self.extra_ssh_args) {
            a.extend(extra);
        }
        a
    }

    /// The full argv for the `ssh` process on this machine.
    pub fn ssh_args(&self) -> Vec<String> {
        let mut a = self.ssh_options();
        a.push("--".into());
        a.push(self.ssh_target());
        a.extend(self.remote_command());
        a
    }

    /// btop and its flags, before any shell wrapping.
    fn btop_argv(&self) -> Vec<String> {
        let raw = self.btop_command.trim();
        let mut c = shell_words::split(raw).unwrap_or_else(|_| vec![raw.to_owned()]);
        c.retain(|s| !s.is_empty());
        if c.is_empty() {
            c.push("btop".into());
        }
        if self.force_utf {
            c.push("--force-utf".into());
        }
        if self.tty_mode {
            c.push("--tty".into());
        }
        if self.low_color {
            c.push("--low-color".into());
        }
        if let Some(p) = self.preset {
            c.push("--preset".into());
            c.push(p.to_string());
        }
        if let Some(u) = self.update_ms {
            c.push("--update".into());
            c.push(u.to_string());
        }
        c
    }

    pub fn remote_command(&self) -> Vec<String> {
        let c = self.btop_argv();
        if self.login_shell {
            // ssh joins these with spaces and hands the result to the remote
            // shell, so the inner command is quoted as one word.
            let inner = shell_words::join(c.iter().map(String::as_str));
            return vec![
                "exec".into(),
                "\"${SHELL:-/bin/sh}\"".into(),
                "-lc".into(),
                shell_words::quote(&inner).into_owned(),
            ];
        }
        c.iter()
            .map(|arg| shell_words::quote(arg).into_owned())
            .collect()
    }

    /// The argv for a local session. Nothing is quoted: this goes straight to
    /// the pty rather than through a shell. The login shell matters more here
    /// than it does remotely — a btopi started from the Finder or a .desktop
    /// file inherits a PATH without /opt/homebrew/bin or ~/.local/bin.
    pub fn local_argv(&self) -> Vec<String> {
        let c = self.btop_argv();
        #[cfg(not(windows))]
        if self.login_shell {
            return vec![
                user_shell(),
                "-lc".into(),
                shell_words::join(c.iter().map(String::as_str)),
            ];
        }
        c
    }

    /// The command line as it would be typed, for the editor's preview. The
    /// remote part is shown as ssh sends it: joined, already quoted.
    pub fn command_preview(&self) -> String {
        if self.local {
            return shell_words::join(self.local_argv().iter().map(String::as_str));
        }
        let mut v = vec!["ssh".to_owned()];
        v.extend(
            self.ssh_options()
                .iter()
                .map(|s| shell_words::quote(s).into_owned()),
        );
        v.push("--".into());
        v.push(shell_words::quote(&self.ssh_target()).into_owned());
        v.push(self.remote_command().join(" "));
        v.join(" ")
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub next_id: u64,
    /// Optional override for the terminal font (a .ttf/.otf/.ttc path).
    pub font_path: String,
    pub font_size: f32,
    /// Retry a dropped connection after a few seconds.
    pub auto_reconnect: bool,
    /// Keep background hosts connected so switching is instant.
    pub keep_warm: bool,
    /// Send keys and clicks to the remote btop.
    pub forward_input: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_selected: Option<u64>,
    // Must stay last: TOML puts arrays-of-tables after all scalar keys.
    pub hosts: Vec<Host>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            next_id: 1,
            font_path: String::new(),
            font_size: 13.0,
            auto_reconnect: true,
            keep_warm: true,
            forward_input: true,
            last_selected: None,
            hosts: Vec::new(),
        }
    }
}

impl Config {
    pub fn host(&self, id: u64) -> Option<&Host> {
        self.hosts.iter().find(|h| h.id == id)
    }

    pub fn take_id(&mut self) -> u64 {
        let id = self.next_id.max(1);
        self.next_id = id + 1;
        id
    }

    fn normalize(&mut self) {
        let max = self.hosts.iter().map(|h| h.id).max().unwrap_or(0);
        self.next_id = self.next_id.max(max + 1);
        self.font_size = self.font_size.clamp(7.0, 40.0);
    }
}

pub fn config_dir() -> PathBuf {
    directories::ProjectDirs::from("", "", "btopi")
        .map(|d| d.config_dir().to_path_buf())
        .unwrap_or_else(|| home_dir().join(".config/btopi"))
}

pub fn config_path() -> PathBuf {
    config_dir().join("hosts.toml")
}

/// Loads the config. Returns a warning instead of failing, so a broken file
/// never stops the app from starting (it is moved aside, not overwritten).
pub fn load() -> (Config, Option<String>) {
    let path = config_path();
    if !path.exists() {
        return (Config::default(), None);
    }
    match std::fs::read_to_string(&path) {
        Err(e) => (
            Config::default(),
            Some(format!("Could not read {}: {e}", path.display())),
        ),
        Ok(text) => match toml::from_str::<Config>(&text) {
            Ok(mut c) => {
                c.normalize();
                (c, None)
            }
            Err(e) => {
                let backup = path.with_extension("toml.broken");
                let moved = std::fs::rename(&path, &backup).is_ok();
                let where_ = if moved {
                    format!(" It was moved to {}.", backup.display())
                } else {
                    String::new()
                };
                (
                    Config::default(),
                    Some(format!("hosts.toml could not be parsed: {e}.{where_}")),
                )
            }
        },
    }
}

pub fn save(cfg: &Config) -> Result<()> {
    let dir = config_dir();
    std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    let path = config_path();
    let tmp = path.with_extension("toml.tmp");
    let text = toml::to_string_pretty(cfg).context("serializing config")?;
    std::fs::write(&tmp, text).with_context(|| format!("writing {}", tmp.display()))?;
    std::fs::rename(&tmp, &path).with_context(|| format!("replacing {}", path.display()))?;
    Ok(())
}

pub fn home_dir() -> PathBuf {
    if let Some(home) = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }) {
        return PathBuf::from(home);
    }
    directories::BaseDirs::new()
        .map(|dirs| dirs.home_dir().to_path_buf())
        .unwrap_or_default()
}

/// This machine's name, which is what a local tab is called. Looked up once;
/// the short form, because "max.local" and "max.lan" are the same machine as
/// "max" and a tab has no room for either.
pub fn machine_name() -> &'static str {
    static NAME: OnceLock<String> = OnceLock::new();
    NAME.get_or_init(|| {
        let full = std::process::Command::new("hostname")
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
            .unwrap_or_default();
        match full.split('.').next().unwrap_or_default().trim() {
            "" => "this machine".to_owned(),
            short => short.to_owned(),
        }
    })
    .as_str()
}

/// The user's shell, for local sessions.
#[cfg(not(windows))]
pub fn user_shell() -> String {
    match std::env::var("SHELL") {
        Ok(s) if !s.trim().is_empty() => s,
        _ => "/bin/sh".to_owned(),
    }
}

pub fn expand_tilde(s: &str) -> String {
    if let Some(rest) = s.strip_prefix("~/") {
        home_dir().join(rest).to_string_lossy().into_owned()
    } else if s == "~" {
        home_dir().to_string_lossy().into_owned()
    } else {
        s.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::Host;

    #[test]
    fn ssh_keeps_the_destination_and_remote_arguments_separate() {
        let host = Host {
            target: "server.example.com".into(),
            btop_command: "'/opt/btop tools/btop' --config '/tmp/custom config.conf'".into(),
            login_shell: false,
            ..Default::default()
        };
        let args = host.ssh_args();
        let delimiter = args.iter().position(|arg| arg == "--").unwrap();
        assert_eq!(args[delimiter + 1], "server.example.com");
        assert_eq!(
            shell_words::split(&args[delimiter + 2..].join(" ")).unwrap(),
            [
                "/opt/btop tools/btop",
                "--config",
                "/tmp/custom config.conf",
                "--force-utf"
            ],
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_local_commands_run_without_a_login_shell() {
        let host = Host {
            local: true,
            btop_command: "wsl.exe --exec btop".into(),
            ..Default::default()
        };
        assert_eq!(
            host.local_argv(),
            ["wsl.exe", "--exec", "btop", "--force-utf"]
        );
    }
}

// ---------------------------------------------------------------- ssh config

#[derive(Clone, Debug)]
pub struct SshHostEntry {
    pub alias: String,
    pub hostname: String,
    pub user: String,
    pub port: Option<u16>,
}

impl SshHostEntry {
    pub fn detail(&self) -> String {
        let mut bits = Vec::new();
        if !self.hostname.is_empty() && self.hostname != self.alias {
            bits.push(self.hostname.clone());
        }
        if !self.user.is_empty() {
            bits.push(format!("user {}", self.user));
        }
        if let Some(p) = self.port {
            bits.push(format!("port {p}"));
        }
        bits.join(", ")
    }
}

/// Reads ~/.ssh/config (following `Include`), skipping wildcard patterns.
pub fn read_ssh_config() -> Vec<SshHostEntry> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    read_ssh_file(&home_dir().join(".ssh/config"), &mut out, &mut seen, 0);
    out
}

fn read_ssh_file(
    path: &Path,
    out: &mut Vec<SshHostEntry>,
    seen: &mut HashSet<String>,
    depth: usize,
) {
    if depth > 4 {
        return;
    }
    let Ok(text) = std::fs::read_to_string(path) else {
        return;
    };
    // Indices in `out` that the directives below apply to.
    let mut current: Vec<usize> = Vec::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, rest)) = line.split_once(|c: char| c.is_whitespace() || c == '=') else {
            continue;
        };
        let key = key.trim().to_ascii_lowercase();
        let val = rest
            .trim_matches(|c: char| c.is_whitespace() || c == '=')
            .trim();
        match key.as_str() {
            "host" => {
                current.clear();
                for pat in val.split_whitespace() {
                    if pat.contains('*') || pat.contains('?') || pat.starts_with('!') {
                        continue;
                    }
                    if !seen.insert(pat.to_owned()) {
                        continue;
                    }
                    current.push(out.len());
                    out.push(SshHostEntry {
                        alias: pat.to_owned(),
                        hostname: String::new(),
                        user: String::new(),
                        port: None,
                    });
                }
            }
            "match" => current.clear(),
            "hostname" => {
                for &i in &current {
                    out[i].hostname = val.to_owned();
                }
            }
            "user" => {
                for &i in &current {
                    out[i].user = val.to_owned();
                }
            }
            "port" => {
                if let Ok(p) = val.parse::<u16>() {
                    for &i in &current {
                        out[i].port = Some(p);
                    }
                }
            }
            "include" => {
                current.clear();
                for pat in val.split_whitespace() {
                    let expanded = expand_tilde(pat);
                    let full = if Path::new(&expanded).is_absolute() {
                        expanded
                    } else {
                        home_dir()
                            .join(".ssh")
                            .join(&expanded)
                            .to_string_lossy()
                            .into_owned()
                    };
                    if let Ok(paths) = glob::glob(&full) {
                        for p in paths.flatten() {
                            read_ssh_file(&p, out, seen, depth + 1);
                        }
                    }
                }
            }
            _ => {}
        }
    }
}
