//! One live btop session — `ssh host btop`, or btop right here when the host
//! is local: a pty, a vt100 screen, and two threads.

use anyhow::{Result, anyhow};
use portable_pty::{Child, CommandBuilder, ExitStatus, MasterPty, PtySize, native_pty_system};
use std::io::{Read as _, Write};
use std::num::NonZeroU16;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::config::Host;

const CHILD_POLL_INTERVAL: Duration = Duration::from_millis(100);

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
    stop: Sender<()>,
    waiter: Option<JoinHandle<()>>,
}

struct SessionChild {
    child: Box<dyn Child + Send + Sync>,
    #[cfg(windows)]
    owner: crate::ownership::Owner,
}

impl SessionChild {
    #[cfg(unix)]
    fn try_wait(&mut self) -> std::io::Result<Option<ExitStatus>> {
        self.child.try_wait()
    }

    #[cfg(windows)]
    fn try_wait(&mut self) -> std::io::Result<Option<ExitStatus>> {
        use windows_sys::Win32::Foundation::{WAIT_OBJECT_0, WAIT_TIMEOUT};
        use windows_sys::Win32::System::Threading::WaitForSingleObject;

        let Some(handle) = self.child.as_raw_handle() else {
            return self.child.try_wait();
        };
        // The handle stays open while the child owns it. Poll the handle so an
        // actual exit code of 259 still counts as exited.
        match unsafe { WaitForSingleObject(handle, 0) } {
            WAIT_OBJECT_0 => self.child.wait().map(Some),
            WAIT_TIMEOUT => Ok(None),
            _ => Err(std::io::Error::last_os_error()),
        }
    }
}

impl Drop for SessionChild {
    fn drop(&mut self) {
        if !matches!(self.try_wait(), Ok(None)) {
            return;
        }
        // On Unix the original handle escalates to SIGKILL if SIGHUP is ignored.
        #[cfg(unix)]
        let result = self.child.kill();
        // On Windows the cloned handle reports termination errors.
        #[cfg(windows)]
        let result = self.child.clone_killer().kill();
        if result.is_ok() {
            let _ = self.child.wait();
        }
    }
}

fn nz(v: u16) -> NonZeroU16 {
    NonZeroU16::new(v).unwrap_or(NonZeroU16::MIN)
}

impl Session {
    pub fn spawn(host: &Host, rows: u16, cols: u16, ctx: egui::Context) -> Result<Self> {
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
        #[cfg(unix)]
        let cmd =
            crate::ownership::command(&crate::ownership::lease_path(host.id), &program, &args)?;
        #[cfg(windows)]
        let (cmd, owner) = {
            let mut cmd = CommandBuilder::new(program);
            cmd.args(&args);
            (cmd, crate::ownership::Owner::new(host.id)?)
        };
        Self::spawn_command(
            cmd,
            what,
            host.command_preview(),
            (rows, cols),
            ctx,
            #[cfg(windows)]
            owner,
        )
    }

    fn spawn_command(
        mut cmd: CommandBuilder,
        what: &'static str,
        command: String,
        (rows, cols): (u16, u16),
        ctx: egui::Context,
        #[cfg(windows)] owner: crate::ownership::Owner,
    ) -> Result<Self> {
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

        // btop reads these to decide colour depth and glyphs.
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        let home = crate::config::home_dir();
        if home.is_dir() {
            cmd.cwd(home);
        }

        let mut reader = pair
            .master
            .try_clone_reader()
            .map_err(|e| anyhow!("could not read from the pty: {e}"))?;
        let writer = pair
            .master
            .take_writer()
            .map_err(|e| anyhow!("could not write to the pty: {e}"))?;

        let child = SessionChild {
            child: pair
                .slave
                .spawn_command(cmd)
                .map_err(|e| anyhow!("could not start {what}: {e}"))?,
            #[cfg(windows)]
            owner,
        };
        #[cfg(windows)]
        let child = {
            let mut child = child;
            if let Err(e) = child.owner.attach(child.child.as_raw_handle())
                && !matches!(child.try_wait(), Ok(Some(_)))
            {
                return Err(e);
            }
            child
        };
        // Let the reader see EOF once the child exits.
        drop(pair.slave);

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

        let (stop, stop_rx) = mpsc::channel();
        let waiter = {
            let status = Arc::clone(&status);
            let ctx = ctx.clone();
            std::thread::Builder::new()
                .name("btopi-pty-wait".into())
                .spawn(move || {
                    // The same thread reaps and terminates the child so shutdown
                    // cannot signal a PID that has already been reclaimed.
                    let mut child = child;
                    let exit = loop {
                        match child.try_wait() {
                            Ok(Some(status)) => break Ok(status),
                            Err(e) => break Err(e),
                            Ok(None) => {}
                        }
                        if stop_rx.recv_timeout(CHILD_POLL_INTERVAL)
                            != Err(RecvTimeoutError::Timeout)
                        {
                            return;
                        }
                    };
                    let msg = match exit {
                        Ok(st) if st.success() => "btop exited".to_owned(),
                        Ok(st) => format!("{what} exited with code {}", st.exit_code()),
                        Err(e) => format!("lost track of {what}: {e}"),
                    };
                    if let Ok(mut s) = status.lock() {
                        *s = Status::Ended(msg);
                    }
                    ctx.request_repaint();
                })
                .map_err(|e| anyhow!("could not start the wait thread: {e}"))?
        };

        Ok(Self {
            parser,
            status,
            started: Instant::now(),
            rows,
            cols,
            command,
            writer,
            master: pair.master,
            stop,
            waiter: Some(waiter),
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
        let _ = self.stop.send(());
        if let Some(waiter) = self.waiter.take() {
            let _ = waiter.join();
        }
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

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::process::Command;
    use std::thread;
    use std::time::Duration;

    #[test]
    fn closing_a_session_reaps_a_child_that_ignores_hangup() {
        let mut cmd = CommandBuilder::new("/bin/sh");
        cmd.args(["-c", r#"trap "" HUP; echo $$; exec /bin/sleep 10"#]);
        let session = Session::spawn_command(
            cmd,
            "test",
            String::new(),
            (24, 80),
            egui::Context::default(),
        )
        .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let pid = loop {
            let contents = session.parser.lock().unwrap().screen().contents();
            if let Ok(pid) = contents.trim().parse::<u32>() {
                break pid.to_string();
            }
            assert!(
                Instant::now() < deadline,
                "test command did not print its PID"
            );
            thread::sleep(Duration::from_millis(10));
        };

        drop(session);

        let still_running = Command::new("/bin/kill")
            .args(["-0", &pid])
            .output()
            .unwrap()
            .status
            .success();
        if still_running {
            let _ = Command::new("/bin/kill").args(["-KILL", &pid]).output();
        }
        assert!(!still_running, "child {pid} survived session shutdown");
    }
}
