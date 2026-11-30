use anyhow::{Context as _, Result, bail};
use std::fs::{File, OpenOptions, TryLockError};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

const POLL_INTERVAL: Duration = Duration::from_millis(50);

pub fn lease_path(id: u64) -> PathBuf {
    crate::config::config_dir()
        .join("sessions")
        .join(format!("{id}.lock"))
}

fn acquire(path: &Path) -> Result<File> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).context("could not create the session directory")?;
    }
    // Keep the file in place so all instances lock the same file, even when
    // an instance opens it at the same time that another releases the lock.
    let lease = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
        .context("could not open the session lock")?;
    let deadline = Instant::now() + Duration::from_secs(1);
    loop {
        match lease.try_lock() {
            Ok(()) => return Ok(lease),
            Err(TryLockError::WouldBlock) if Instant::now() < deadline => {
                thread::sleep(POLL_INTERVAL);
            }
            Err(TryLockError::WouldBlock) => {
                bail!("This tab is already open in another btopi instance.")
            }
            Err(TryLockError::Error(e)) => return Err(e).context("could not lock the session"),
        }
    }
}

#[cfg(unix)]
mod unix {
    use super::*;
    use portable_pty::CommandBuilder;
    use std::ffi::{OsStr, OsString};
    use std::io;
    use std::os::unix::process::ExitStatusExt as _;
    use std::process::{Child, Command};
    use std::sync::atomic::{AtomicBool, Ordering};

    const OWNER_ARG: &str = "--session-owner";
    static STOP: AtomicBool = AtomicBool::new(false);

    pub fn command(lease: &Path, program: &str, args: &[String]) -> Result<CommandBuilder> {
        let mut cmd = CommandBuilder::new(std::env::current_exe()?);
        cmd.arg(OWNER_ARG);
        cmd.arg(std::process::id().to_string());
        cmd.arg(lease);
        cmd.arg(program);
        cmd.args(args);
        Ok(cmd)
    }

    pub fn run_if_session_owner() {
        let mut args = std::env::args_os().skip(1);
        if args.next().as_deref() != Some(OsStr::new(OWNER_ARG)) {
            return;
        }
        let exit = match run(args) {
            Ok(code) => code,
            Err(e) => {
                eprintln!("btopi: {e:#}");
                1
            }
        };
        std::process::exit(exit);
    }

    fn run(mut args: impl Iterator<Item = OsString>) -> Result<i32> {
        let parent = args
            .next()
            .and_then(|id| id.to_str()?.parse::<u32>().ok())
            .context("missing session parent PID")?;
        let path = args.next().context("missing session lock path")?;
        let program = args.next().context("missing session command")?;

        // The PTY can deliver a hangup when its GUI disappears. Keep the owner
        // alive long enough to stop and reap its child.
        for signal in [libc::SIGHUP, libc::SIGTERM] {
            set_handler(signal, request_stop)?;
        }
        // Terminal job control still reaches the child. Caught dispositions
        // reset to their defaults when the child executes its command.
        for signal in [libc::SIGINT, libc::SIGQUIT, libc::SIGTSTP] {
            set_handler(signal, ignore)?;
        }

        let _lease = acquire(Path::new(&path))?;
        if stopping(parent) {
            return Ok(0);
        }
        let mut child = Command::new(&program)
            .args(args)
            .spawn()
            .with_context(|| format!("could not start {}", Path::new(&program).display()))?;
        loop {
            if let Some(exit) = child.try_wait()? {
                return Ok(exit
                    .code()
                    .unwrap_or_else(|| 128 + exit.signal().unwrap_or(0)));
            }
            if stopping(parent) {
                stop_child(&mut child)?;
                return Ok(0);
            }
            thread::sleep(POLL_INTERVAL);
        }
    }

    fn stopping(parent: u32) -> bool {
        // A kernel-reparented child cannot be adopted by a process that later
        // happens to get the GUI's PID.
        STOP.load(Ordering::Relaxed) || unsafe { libc::getppid() } as u32 != parent
    }

    fn stop_child(child: &mut Child) -> io::Result<()> {
        // The child is still ours because this process is its sole waiter.
        unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGHUP) };
        for _ in 0..2 {
            if child.try_wait()?.is_some() {
                return Ok(());
            }
            thread::sleep(POLL_INTERVAL);
        }
        child.kill()?;
        child.wait()?;
        Ok(())
    }

    extern "C" fn request_stop(_: libc::c_int) {
        STOP.store(true, Ordering::Relaxed);
    }

    extern "C" fn ignore(_: libc::c_int) {}

    fn set_handler(signal: libc::c_int, handler: extern "C" fn(libc::c_int)) -> io::Result<()> {
        let mut action: libc::sigaction = unsafe { std::mem::zeroed() };
        action.sa_sigaction = handler as *const () as libc::sighandler_t;
        unsafe { libc::sigemptyset(&mut action.sa_mask) };
        if unsafe { libc::sigaction(signal, &action, std::ptr::null_mut()) } < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

#[cfg(unix)]
pub use unix::{command, run_if_session_owner};

#[cfg(windows)]
mod windows {
    use super::*;
    use std::io;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject,
    };

    pub struct Owner {
        job: OwnedHandle,
        _lease: File,
    }

    impl Owner {
        pub fn new(id: u64) -> Result<Self> {
            let lease = acquire(&lease_path(id))?;
            let handle = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
            if handle.is_null() {
                return Err(io::Error::last_os_error()).context("could not create a session job");
            }
            let job = unsafe { OwnedHandle::from_raw_handle(handle) };
            let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let result = unsafe {
                SetInformationJobObject(
                    job.as_raw_handle(),
                    JobObjectExtendedLimitInformation,
                    (&raw const limits).cast(),
                    std::mem::size_of_val(&limits) as u32,
                )
            };
            if result == 0 {
                return Err(io::Error::last_os_error())
                    .context("could not configure the session job");
            }
            Ok(Self { job, _lease: lease })
        }

        pub fn attach(&self, process: Option<RawHandle>) -> Result<()> {
            let process = process.context("the session process has no handle")?;
            if unsafe { AssignProcessToJobObject(self.job.as_raw_handle(), process) } == 0 {
                return Err(io::Error::last_os_error())
                    .context("could not attach the session to its job");
            }
            Ok(())
        }
    }
}

#[cfg(windows)]
pub use windows::Owner;
