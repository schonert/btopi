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
            let inner = format!(
                "exec -- {}",
                shell_words::join(c.iter().map(String::as_str))
            );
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
            // Replace the login shell so the PTY child is the command itself.
            return vec![
                user_shell(),
                "-lc".into(),
                format!(
                    "exec -- {}",
                    shell_words::join(c.iter().map(String::as_str))
                ),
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
    load_from(&config_path())
}

fn load_from(path: &Path) -> (Config, Option<String>) {
    if !path.exists() {
        return (Config::default(), None);
    }
    match std::fs::read_to_string(path) {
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
                let moved = std::fs::rename(path, &backup).is_ok();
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
    save_to(cfg, &config_path())
}

fn save_to(cfg: &Config, path: &Path) -> Result<()> {
    let tmp = path.with_extension("toml.tmp");
    let text = toml::to_string_pretty(cfg).context("serializing config")?;
    std::fs::write(&tmp, text).with_context(|| format!("writing {}", tmp.display()))?;
    std::fs::rename(&tmp, path).with_context(|| format!("replacing {}", path.display()))?;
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
    let ssh_dir = home_dir().join(".ssh");
    read_ssh_file(&ssh_dir.join("config"), &ssh_dir, &mut out, &mut seen, 0);
    out
}

/// `ssh_dir` is where relative `Include` paths start, as ssh resolves them
/// for the user's own config.
fn read_ssh_file(
    path: &Path,
    ssh_dir: &Path,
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
                        ssh_dir.join(&expanded).to_string_lossy().into_owned()
                    };
                    if let Ok(paths) = glob::glob(&full) {
                        for p in paths.flatten() {
                            read_ssh_file(&p, ssh_dir, out, seen, depth + 1);
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A scratch directory under the system temp dir, removed when dropped.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("btopi-test-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn write(&self, rel: &str, text: &str) -> PathBuf {
            let path = self.0.join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, text).unwrap();
            path
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn remote(target: &str) -> Host {
        Host {
            target: target.into(),
            ..Default::default()
        }
    }

    /// btop's argv on its own: a local host without the login shell skips
    /// all wrapping on every platform.
    fn btop_argv(host: &Host) -> Vec<String> {
        Host {
            local: true,
            login_shell: false,
            ..host.clone()
        }
        .local_argv()
    }

    /// What a POSIX shell on the remote does with the words ssh sends: they
    /// are joined with spaces and split again.
    fn remote_words(host: &Host) -> Vec<String> {
        shell_words::split(&host.remote_command().join(" ")).unwrap()
    }

    // ------------------------------------------------------------ ssh argv

    #[test]
    fn ssh_options_start_with_the_fixed_keepalive_settings() {
        assert_eq!(
            remote("box").ssh_options(),
            [
                "-tt",
                "-o",
                "ConnectTimeout=10",
                "-o",
                "ServerAliveInterval=15",
                "-o",
                "ServerAliveCountMax=3",
            ]
        );
    }

    #[test]
    fn ssh_options_add_port_identity_jump_host_and_extra_arguments_in_order() {
        let host = Host {
            port: Some(2222),
            identity_file: "  /keys/my key  ".into(),
            jump_host: " bastion ".into(),
            extra_ssh_args: "-o 'ProxyCommand=nc %h %p' -v".into(),
            ..remote("box")
        };
        let opts = host.ssh_options();
        assert_eq!(
            opts[7..],
            [
                "-p",
                "2222",
                "-i",
                "/keys/my key",
                "-J",
                "bastion",
                "-o",
                "ProxyCommand=nc %h %p",
                "-v",
            ]
        );
    }

    #[test]
    fn identity_files_under_home_are_expanded() {
        let host = Host {
            identity_file: "~/.ssh/id_work".into(),
            ..remote("box")
        };
        let expected = home_dir()
            .join(".ssh/id_work")
            .to_string_lossy()
            .into_owned();
        let opts = host.ssh_options();
        let i = opts.iter().position(|a| a == "-i").unwrap();
        assert_eq!(opts[i + 1], expected);
    }

    #[test]
    fn extra_ssh_arguments_with_an_unmatched_quote_are_left_out() {
        let host = Host {
            extra_ssh_args: "-o 'Broken".into(),
            ..remote("box")
        };
        assert_eq!(host.ssh_options().len(), 7);
    }

    #[test]
    fn the_ssh_target_adds_a_user_when_one_is_set() {
        assert_eq!(remote(" box ").ssh_target(), "box");
        let host = Host {
            user: " deploy ".into(),
            ..remote(" box ")
        };
        assert_eq!(host.ssh_target(), "deploy@box");
        assert_eq!(host.location(), "deploy@box");
    }

    #[test]
    fn ssh_keeps_the_destination_and_remote_arguments_separate() {
        let host = Host {
            btop_command: "'/opt/btop tools/btop' --config '/tmp/custom config.conf'".into(),
            login_shell: false,
            ..remote("server.example.com")
        };
        let args = host.ssh_args();
        let delimiter = args.iter().position(|arg| arg == "--").unwrap();
        assert_eq!(args[..delimiter], host.ssh_options()[..]);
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

    #[test]
    fn a_target_that_looks_like_an_option_stays_after_the_delimiter() {
        let args = remote("-oProxyCommand=evil").ssh_args();
        let delimiter = args.iter().position(|arg| arg == "--").unwrap();
        assert_eq!(args[delimiter + 1], "-oProxyCommand=evil");
        assert!(!args[..delimiter].iter().any(|a| a.contains("evil")));
    }

    // ----------------------------------------------------------- btop argv

    #[test]
    fn btop_flags_follow_the_command_in_a_fixed_order() {
        let host = Host {
            btop_command: "btop".into(),
            force_utf: true,
            tty_mode: true,
            low_color: true,
            preset: Some(3),
            update_ms: Some(500),
            ..Default::default()
        };
        assert_eq!(
            btop_argv(&host),
            [
                "btop",
                "--force-utf",
                "--tty",
                "--low-color",
                "--preset",
                "3",
                "--update",
                "500"
            ]
        );
    }

    #[test]
    fn a_blank_btop_command_falls_back_to_btop() {
        for command in ["", "   ", "''"] {
            let host = Host {
                btop_command: command.into(),
                force_utf: false,
                ..Default::default()
            };
            assert_eq!(btop_argv(&host), ["btop"], "for {command:?}");
        }
    }

    #[test]
    fn a_btop_command_with_an_unmatched_quote_is_kept_whole() {
        let host = Host {
            btop_command: " btop 'oops ".into(),
            force_utf: false,
            ..Default::default()
        };
        assert_eq!(btop_argv(&host), ["btop 'oops"]);
    }

    // ------------------------------------------------------ remote command

    #[test]
    fn remote_arguments_reach_btop_unchanged_without_a_login_shell() {
        let host = Host {
            btop_command: "btop --config 'a; rm -rf ~' '$HOME/x' \"it's\"".into(),
            login_shell: false,
            force_utf: false,
            ..remote("box")
        };
        assert_eq!(
            remote_words(&host),
            ["btop", "--config", "a; rm -rf ~", "$HOME/x", "it's"]
        );
    }

    #[test]
    fn the_login_shell_receives_btop_as_one_quoted_command() {
        let host = Host {
            btop_command: "'/opt/my btop/btop' --config 'a; rm -rf ~' '$HOME/x'".into(),
            login_shell: true,
            force_utf: false,
            ..remote("box")
        };
        let words = remote_words(&host);
        assert_eq!(words[..3], ["exec", "${SHELL:-/bin/sh}", "-lc"]);
        assert_eq!(words.len(), 4);
        // The login shell then splits the inner command once more.
        assert_eq!(
            shell_words::split(&words[3]).unwrap(),
            [
                "exec",
                "--",
                "/opt/my btop/btop",
                "--config",
                "a; rm -rf ~",
                "$HOME/x"
            ]
        );
    }

    #[test]
    fn the_shell_variable_is_left_for_the_remote_to_expand() {
        let host = Host {
            login_shell: true,
            ..remote("box")
        };
        assert_eq!(host.remote_command()[1], "\"${SHELL:-/bin/sh}\"");
    }

    // -------------------------------------------------------- local command

    #[cfg(not(windows))]
    #[test]
    fn local_tabs_start_btop_through_the_users_login_shell() {
        let host = Host {
            local: true,
            btop_command: "'/opt/my btop/btop' -p 1".into(),
            ..Default::default()
        };
        assert_eq!(
            host.local_argv(),
            [
                user_shell(),
                "-lc".into(),
                "exec -- '/opt/my btop/btop' -p 1 --force-utf".into()
            ]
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

    // ------------------------------------------------------------- preview

    #[test]
    fn the_remote_preview_reads_back_as_the_ssh_command_line() {
        let host = Host {
            user: "deploy".into(),
            identity_file: "/keys/my key".into(),
            btop_command: "btop --config 'my conf'".into(),
            login_shell: false,
            ..remote("box")
        };
        let preview = host.command_preview();
        assert!(preview.starts_with("ssh -tt "), "{preview}");
        let mut expected = vec!["ssh".to_owned()];
        expected.extend(host.ssh_options());
        expected.push("--".into());
        expected.push("deploy@box".into());
        expected.extend(["btop", "--config", "my conf", "--force-utf"].map(String::from));
        assert_eq!(shell_words::split(&preview).unwrap(), expected);
    }

    #[test]
    fn the_local_preview_is_the_command_without_ssh() {
        let host = Host {
            local: true,
            login_shell: false,
            btop_command: "btop".into(),
            tty_mode: true,
            ..Default::default()
        };
        assert_eq!(host.command_preview(), "btop --force-utf --tty");
    }

    #[test]
    fn tabs_are_named_after_the_label_then_the_target() {
        let mut host = Host {
            label: "  Web  ".into(),
            ..remote(" web1.example.com ")
        };
        assert_eq!(host.display(), "Web");
        host.label = "   ".into();
        assert_eq!(host.display(), "web1.example.com");
        host.local = true;
        assert_eq!(host.display(), machine_name());
        assert_eq!(host.location(), machine_name());
    }

    // -------------------------------------------------------------- config

    #[test]
    fn ids_are_handed_out_in_order_and_never_zero() {
        let mut cfg = Config {
            next_id: 0,
            ..Default::default()
        };
        assert_eq!(cfg.take_id(), 1);
        assert_eq!(cfg.take_id(), 2);
        assert_eq!(cfg.next_id, 3);
    }

    #[test]
    fn normalizing_keeps_new_ids_clear_of_existing_hosts() {
        let mut cfg = Config {
            next_id: 2,
            hosts: vec![
                Host {
                    id: 7,
                    ..remote("a")
                },
                Host {
                    id: 3,
                    ..remote("b")
                },
            ],
            ..Default::default()
        };
        cfg.normalize();
        assert_eq!(cfg.next_id, 8);
        assert_eq!(cfg.host(3).unwrap().target, "b");
        assert!(cfg.host(4).is_none());
    }

    #[test]
    fn normalizing_clamps_the_font_size() {
        for (given, kept) in [(1.0, 7.0), (13.0, 13.0), (100.0, 40.0)] {
            let mut cfg = Config {
                font_size: given,
                ..Default::default()
            };
            cfg.normalize();
            assert_eq!(cfg.font_size, kept);
        }
    }

    #[test]
    fn a_saved_config_loads_back_the_same() {
        let dir = TempDir::new("round-trip");
        let path = dir.0.join("hosts.toml");
        let cfg = Config {
            next_id: 3,
            font_path: "/fonts/Mono.ttf".into(),
            font_size: 15.0,
            auto_reconnect: false,
            keep_warm: false,
            forward_input: false,
            last_selected: Some(2),
            hosts: vec![
                Host {
                    id: 1,
                    label: "Web".into(),
                    user: "deploy".into(),
                    port: Some(2222),
                    preset: Some(4),
                    update_ms: Some(1000),
                    extra_ssh_args: "-o 'A=b c'".into(),
                    ..remote("web1")
                },
                Host {
                    id: 2,
                    local: true,
                    login_shell: false,
                    ..Default::default()
                },
            ],
        };
        save_to(&cfg, &path).unwrap();
        assert!(!path.with_extension("toml.tmp").exists());

        let (loaded, warning) = load_from(&path);
        assert_eq!(warning, None);
        assert_eq!(loaded.hosts, cfg.hosts);
        assert_eq!(loaded.next_id, 3);
        assert_eq!(loaded.font_path, cfg.font_path);
        assert_eq!(loaded.font_size, 15.0);
        assert!(!loaded.auto_reconnect && !loaded.keep_warm && !loaded.forward_input);
        assert_eq!(loaded.last_selected, Some(2));
    }

    #[test]
    fn unset_optional_fields_are_left_out_of_the_file() {
        let dir = TempDir::new("optional-fields");
        let path = dir.0.join("hosts.toml");
        let cfg = Config {
            hosts: vec![Host {
                id: 1,
                ..remote("box")
            }],
            ..Default::default()
        };
        save_to(&cfg, &path).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        for key in ["last_selected", "port", "preset", "update_ms"] {
            assert!(!text.contains(key), "{key} in:\n{text}");
        }
    }

    #[test]
    fn saving_replaces_the_previous_file() {
        let dir = TempDir::new("replace");
        let path = dir.write("hosts.toml", "font_size = 20.0\n");
        save_to(&Config::default(), &path).unwrap();
        assert_eq!(load_from(&path).0.font_size, 13.0);
    }

    #[test]
    fn an_older_file_gets_defaults_for_missing_fields() {
        let dir = TempDir::new("older-file");
        let path = dir.write("hosts.toml", "[[hosts]]\nid = 3\ntarget = \"box\"\n");
        let (cfg, warning) = load_from(&path);
        assert_eq!(warning, None);
        assert_eq!(cfg.next_id, 4);
        assert_eq!(cfg.font_size, 13.0);
        assert!(cfg.auto_reconnect && cfg.keep_warm && cfg.forward_input);
        assert_eq!(
            cfg.hosts,
            [Host {
                id: 3,
                ..remote("box")
            }]
        );
    }

    #[test]
    fn a_missing_file_gives_the_defaults_quietly() {
        let dir = TempDir::new("missing-file");
        let (cfg, warning) = load_from(&dir.0.join("hosts.toml"));
        assert_eq!(warning, None);
        assert!(cfg.hosts.is_empty());
        assert_eq!(cfg.next_id, 1);
    }

    #[test]
    fn a_broken_file_is_moved_aside_not_overwritten() {
        let dir = TempDir::new("broken-file");
        let broken = "next_id = = 3\n";
        let path = dir.write("hosts.toml", broken);
        let (cfg, warning) = load_from(&path);
        let warning = warning.unwrap();
        assert!(warning.contains("could not be parsed"), "{warning}");
        assert!(warning.contains("hosts.toml.broken"), "{warning}");
        assert!(cfg.hosts.is_empty());
        assert!(!path.exists());
        assert_eq!(
            std::fs::read_to_string(path.with_extension("toml.broken")).unwrap(),
            broken
        );
    }

    // ---------------------------------------------------------- ssh config

    fn parse(dir: &TempDir, config: &str) -> Vec<SshHostEntry> {
        let path = dir.write("config", config);
        let mut out = Vec::new();
        read_ssh_file(&path, &dir.0, &mut out, &mut HashSet::new(), 0);
        out
    }

    fn aliases(entries: &[SshHostEntry]) -> Vec<&str> {
        entries.iter().map(|e| e.alias.as_str()).collect()
    }

    #[test]
    fn ssh_hosts_pick_up_their_hostname_user_and_port() {
        let dir = TempDir::new("ssh-basic");
        let entries = parse(
            &dir,
            "# work\n\nHost web\n    HostName web1.example.com\n    User deploy\n    Port 2222\n",
        );
        assert_eq!(aliases(&entries), ["web"]);
        let web = &entries[0];
        assert_eq!(web.hostname, "web1.example.com");
        assert_eq!(web.user, "deploy");
        assert_eq!(web.port, Some(2222));
        assert_eq!(web.detail(), "web1.example.com, user deploy, port 2222");
    }

    #[test]
    fn ssh_keys_ignore_case_and_accept_equals_signs() {
        let dir = TempDir::new("ssh-syntax");
        let entries = parse(&dir, "HOST=db\nhostname = db.internal\nUSER=root\n");
        assert_eq!(aliases(&entries), ["db"]);
        assert_eq!(entries[0].hostname, "db.internal");
        assert_eq!(entries[0].user, "root");
    }

    #[test]
    fn ssh_patterns_are_skipped_but_their_neighbours_kept() {
        let dir = TempDir::new("ssh-patterns");
        let entries = parse(
            &dir,
            "Host web1 *.corp web2 !bad db?\n  User ops\nHost *\n  User nobody\n",
        );
        assert_eq!(aliases(&entries), ["web1", "web2"]);
        assert!(entries.iter().all(|e| e.user == "ops"));
    }

    #[test]
    fn ssh_match_blocks_apply_to_no_listed_host() {
        let dir = TempDir::new("ssh-match");
        let entries = parse(&dir, "Host a\n  User x\nMatch host a\n  User z\n");
        assert_eq!(entries[0].user, "x");
    }

    #[test]
    fn the_first_block_for_an_ssh_alias_wins() {
        let dir = TempDir::new("ssh-duplicate");
        let entries = parse(
            &dir,
            "Host a\n  HostName first\nHost a\n  HostName second\n",
        );
        assert_eq!(aliases(&entries), ["a"]);
        assert_eq!(entries[0].hostname, "first");
    }

    #[test]
    fn ssh_ports_out_of_range_are_ignored() {
        let dir = TempDir::new("ssh-port");
        let entries = parse(&dir, "Host a\n  Port 70000\nHost b\n  Port ssh\n");
        assert_eq!(entries[0].port, None);
        assert_eq!(entries[1].port, None);
        assert_eq!(entries[0].detail(), "");
    }

    #[test]
    fn ssh_includes_resolve_relative_to_the_ssh_directory_in_glob_order() {
        let dir = TempDir::new("ssh-include");
        dir.write("conf.d/b", "Host two\n");
        dir.write("conf.d/a", "Host one\n  HostName one.example\n");
        let entries = parse(&dir, "Include conf.d/*\nHost main\n");
        assert_eq!(aliases(&entries), ["one", "two", "main"]);
        assert_eq!(entries[0].hostname, "one.example");
    }

    #[test]
    fn ssh_includes_accept_absolute_paths() {
        let dir = TempDir::new("ssh-include-absolute");
        let other = dir.write("elsewhere/hosts", "Host far\n");
        let entries = parse(&dir, &format!("Include {}\n", other.display()));
        assert_eq!(aliases(&entries), ["far"]);
    }

    #[test]
    fn an_ssh_config_that_includes_itself_stops() {
        let dir = TempDir::new("ssh-include-loop");
        let entries = parse(&dir, "Host a\nInclude config\nHost b\n");
        assert_eq!(aliases(&entries), ["a", "b"]);
    }

    #[test]
    fn a_missing_ssh_config_lists_nothing() {
        let dir = TempDir::new("ssh-missing");
        let mut out = Vec::new();
        read_ssh_file(
            &dir.0.join("config"),
            &dir.0,
            &mut out,
            &mut HashSet::new(),
            0,
        );
        assert!(out.is_empty());
    }
}
