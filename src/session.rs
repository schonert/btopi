//! One live btop session — `ssh host btop`, or btop right here when the host
//! is local: a pty, a vt100 screen, and two threads.

use anyhow::{Result, anyhow};
use portable_pty::{ChildKiller, CommandBuilder, MasterPty, PtySize, native_pty_system};
use std::io::{Read as _, Write};
use std::num::NonZeroU16;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use crate::config::Host;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    /// The child started, nothing drawn yet.
    Connecting,
    /// Bytes are arriving.
    Live,
    /// The remote command finished, or the connection dropped.
    Ended(String),
    /// We never got as far as a running child.
    Failed(String),
}

impl Status {
    pub fn is_over(&self) -> bool {
        matches!(self, Self::Ended(_) | Self::Failed(_))
    }

    pub fn message(&self) -> &str {
        match self {
            Self::Connecting => "connecting",
            Self::Live => "live",
            Self::Ended(m) | Self::Failed(m) => m,
        }
    }
}

pub struct Session {
    pub parser: Arc<Mutex<vt100::Parser>>,
    status: Arc<Mutex<Status>>,
    pub started: Instant,
    pub rows: u16,
    pub cols: u16,
    pub command: String,
    writer: Box<dyn Write + Send>,
    master: Box<dyn MasterPty + Send>,
    killer: Box<dyn ChildKiller + Send + Sync>,
}

fn nz(v: u16) -> NonZeroU16 {
    NonZeroU16::new(v).unwrap_or(NonZeroU16::MIN)
}

impl Session {
    pub fn spawn(host: &Host, rows: u16, cols: u16, ctx: egui::Context) -> Result<Self> {
        let rows = rows.clamp(10, 400);
        let cols = cols.clamp(40, 600);

        let pair = native_pty_system()
            .openpty(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|e| anyhow!("could not open a pty: {e}"))?;

        // `what` names the process in the status line: ssh for a remote host,
        // btop itself when it runs here.
        let (program, args, what) = if host.local {
            let argv = host.local_argv();
            let (program, rest) = argv
                .split_first()
                .ok_or_else(|| anyhow!("there is no command to run"))?;
            (program.clone(), rest.to_vec(), "btop")
        } else {
            (ssh_program(), host.ssh_args(), "ssh")
        };
        let mut cmd = CommandBuilder::new(program);
        for a in &args {
            cmd.arg(a);
        }
        // btop reads these to decide colour depth and glyphs.
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        let home = crate::config::home_dir();
        if home.is_dir() {
            cmd.cwd(home);
        }

        let child = pair
            .slave
            .spawn_command(cmd)
            .map_err(|e| anyhow!("could not start {what}: {e}"))?;
        // Let the reader see EOF once the child exits.
        drop(pair.slave);

        let killer = child.clone_killer();
        let mut reader = pair
            .master
            .try_clone_reader()
            .map_err(|e| anyhow!("could not read from the pty: {e}"))?;
        let writer = pair
            .master
            .take_writer()
            .map_err(|e| anyhow!("could not write to the pty: {e}"))?;

        let parser = Arc::new(Mutex::new(vt100::Parser::new(nz(rows), nz(cols), 0)));
        let status = Arc::new(Mutex::new(Status::Connecting));

        {
            let parser = Arc::clone(&parser);
            let status = Arc::clone(&status);
            let ctx = ctx.clone();
            std::thread::Builder::new()
                .name("btopi-pty-read".into())
                .spawn(move || {
                    let mut buf = [0u8; 16 * 1024];
                    loop {
                        match reader.read(&mut buf) {
                            Ok(0) | Err(_) => break,
                            Ok(n) => {
                                if let Ok(mut p) = parser.lock() {
                                    p.process(&buf[..n]);
                                }
                                if let Ok(mut s) = status.lock() {
                                    if *s == Status::Connecting {
                                        *s = Status::Live;
                                    }
                                }
                                ctx.request_repaint();
                            }
                        }
                    }
                    ctx.request_repaint();
                })
                .map_err(|e| anyhow!("could not start the reader thread: {e}"))?;
        }

        {
            let status = Arc::clone(&status);
            let ctx = ctx.clone();
            std::thread::Builder::new()
                .name("btopi-pty-wait".into())
                .spawn(move || {
                    let mut child = child;
                    let msg = match child.wait() {
                        Ok(st) if st.success() => "btop exited".to_owned(),
                        Ok(st) => format!("{what} exited with code {}", st.exit_code()),
                        Err(e) => format!("lost track of {what}: {e}"),
                    };
                    if let Ok(mut s) = status.lock() {
                        *s = Status::Ended(msg);
                    }
                    ctx.request_repaint();
                })
                .map_err(|e| anyhow!("could not start the wait thread: {e}"))?;
        }

        Ok(Self {
            parser,
            status,
            started: Instant::now(),
            rows,
            cols,
            command: host.command_preview(),
            writer,
            master: pair.master,
            killer,
        })
    }

    pub fn status(&self) -> Status {
        self.status
            .lock()
            .map(|s| s.clone())
            .unwrap_or(Status::Failed("session state is unreadable".into()))
    }

    pub fn resize(&mut self, rows: u16, cols: u16) {
        let rows = rows.clamp(10, 400);
        let cols = cols.clamp(40, 600);
        if rows == self.rows && cols == self.cols {
            return;
        }
        self.rows = rows;
        self.cols = cols;
        let _ = self.master.resize(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        });
        if let Ok(mut p) = self.parser.lock() {
            p.set_size(nz(rows), nz(cols));
        }
    }

    pub fn send(&mut self, data: &[u8]) {
        if data.is_empty() {
            return;
        }
        let _ = self.writer.write_all(data);
        let _ = self.writer.flush();
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.killer.kill();
    }
}

/// `ssh` from `$BTOPI_SSH` or PATH, falling back to the usual location.
fn ssh_program() -> String {
    if let Some(custom) = std::env::var_os("BTOPI_SSH") {
        if !custom.is_empty() {
            return custom.to_string_lossy().into_owned();
        }
    }
    let executable = if cfg!(windows) { "ssh.exe" } else { "ssh" };
    if let Some(paths) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&paths) {
            let p = dir.join(executable);
            if p.is_file() {
                return p.to_string_lossy().into_owned();
            }
        }
    }
    #[cfg(windows)]
    {
        if let Some(root) = std::env::var_os("SystemRoot") {
            let p = std::path::PathBuf::from(root).join("System32/OpenSSH/ssh.exe");
            if p.is_file() {
                return p.to_string_lossy().into_owned();
            }
        }
        executable.to_owned()
    }
    #[cfg(not(windows))]
    {
        "/usr/bin/ssh".to_owned()
    }
}
