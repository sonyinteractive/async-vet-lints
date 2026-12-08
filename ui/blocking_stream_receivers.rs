#![allow(dead_code)]

use std::io::{BufRead, Read, Write};

async fn writes_to_child_stdin(stdin: &mut std::process::ChildStdin) {
    stdin.write_all(b"request").unwrap();
}

async fn reads_from_child_stdout(stdout: &mut std::process::ChildStdout) {
    let mut bytes = Vec::new();
    stdout.read_to_end(&mut bytes).unwrap();
}

async fn reads_from_child_stderr(stderr: &mut std::process::ChildStderr) {
    let mut bytes = Vec::new();
    stderr.read_to_end(&mut bytes).unwrap();
}

async fn reads_from_stdin(stdin: &mut std::io::Stdin) {
    let mut bytes = Vec::new();
    stdin.read_to_end(&mut bytes).unwrap();
}

async fn reads_from_locked_stdin(stdin: &mut std::io::StdinLock<'_>) {
    let mut line = String::new();
    stdin.read_line(&mut line).unwrap();
}

async fn writes_to_stdout(stdout: &mut std::io::Stdout) {
    stdout.write_all(b"response").unwrap();
}

async fn writes_to_locked_stdout(stdout: &mut std::io::StdoutLock<'_>) {
    stdout.write_all(b"response").unwrap();
}

async fn writes_to_stderr(stderr: &mut std::io::Stderr) {
    stderr.write_all(b"diagnostic").unwrap();
}

async fn writes_to_locked_stderr(stderr: &mut std::io::StderrLock<'_>) {
    stderr.write_all(b"diagnostic").unwrap();
}

#[cfg(unix)]
async fn reads_from_unix_stream(stream: &mut std::os::unix::net::UnixStream) {
    let mut bytes = Vec::new();
    stream.read_to_end(&mut bytes).unwrap();
}

fn main() {}
