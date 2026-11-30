#![cfg(unix)]

use std::io::{BufRead as _, BufReader};
use std::process::{Command, Stdio};

#[test]
fn a_tab_replaces_its_process_after_the_gui_is_killed() {
    let app = env!("CARGO_BIN_EXE_btopi");
    let dir = std::env::temp_dir().join(format!("btopi-owner-test-{}", std::process::id()));
    let lease = dir.join("1.lock");

    // This shell plays the part of the GUI. Killing it leaves its owner process
    // alive, just as a force-quit would.
    let mut gui = Command::new("/bin/sh")
        .args([
            "-c",
            r#""$1" --session-owner "$$" "$2" /bin/sh -c "$3" & wait"#,
            "test",
            app,
        ])
        .arg(&lease)
        .arg(r#"trap "" HUP; echo $$; exec /bin/sleep 10"#)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut pid = String::new();
    BufReader::new(gui.stdout.take().unwrap())
        .read_line(&mut pid)
        .unwrap();
    let pid = pid.trim();

    let connect = || {
        Command::new(app)
            .args(["--session-owner", &std::process::id().to_string()])
            .arg(&lease)
            .args(["/bin/echo", "connected"])
            .output()
            .unwrap()
    };
    let overlap = connect();
    let gui_exit = gui.kill().and_then(|()| gui.wait());
    let replacement = connect();
    let old_child = Command::new("/bin/kill")
        .args(["-0", pid])
        .output()
        .unwrap();
    std::fs::remove_dir_all(dir).unwrap();

    assert!(pid.parse::<u32>().is_ok(), "the first child did not start");
    assert!(!overlap.status.success());
    assert!(String::from_utf8_lossy(&overlap.stderr).contains("already open"));
    assert!(overlap.stdout.is_empty());
    assert!(gui_exit.is_ok());
    assert!(replacement.status.success(), "{:?}", replacement);
    assert_eq!(replacement.stdout, b"connected\n");
    assert!(
        !old_child.status.success(),
        "the old child survived reconnect"
    );
}
