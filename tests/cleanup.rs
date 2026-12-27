#![cfg(unix)]

use std::{
    fs,
    io::{BufRead, BufReader},
    process::{Command, Stdio},
    time::Duration,
};

#[test]
fn killing_a_workspace_user_removes_only_its_unpublished_files() {
    let parent = tempfile::tempdir().unwrap();
    let original = parent.path().join("original.srt");
    fs::write(&original, b"source").unwrap();
    let mut writer = Command::new("sleep")
        .arg("60")
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut owner = Command::new(env!("CARGO_BIN_EXE_subsync-studio"))
        .arg("--internal-scratch-owner")
        .env("XDG_STATE_HOME", parent.path().join("state"))
        .arg(parent.path())
        .stdin(writer.stdout.take().unwrap())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut name = String::new();
    BufReader::new(owner.stdout.take().unwrap())
        .read_line(&mut name)
        .unwrap();
    assert!(name.starts_with(".subsync-"));
    let scratch = parent.path().join(name.trim());
    fs::write(scratch.join("corrected.srt"), b"subtitles").unwrap();
    fs::write(scratch.join("partial.mkv"), b"incomplete").unwrap();
    let published = parent.path().join("finished.mkv");
    fs::write(&published, b"verified").unwrap();
    writer.kill().unwrap();
    writer.wait().unwrap();
    for _ in 0..200 {
        if let Some(status) = owner.try_wait().unwrap() {
            assert!(status.success());
            assert!(!scratch.exists());
            assert_eq!(fs::read(original).unwrap(), b"source");
            assert_eq!(fs::read(published).unwrap(), b"verified");
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let _ = owner.kill();
    let _ = owner.wait();
    panic!("scratch owner did not exit after the writer died");
}
