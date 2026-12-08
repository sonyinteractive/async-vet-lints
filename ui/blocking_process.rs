#![allow(dead_code)]

use std::process::Command;

async fn collects_output(command: &mut Command) {
    let _output = command.output();
}

async fn waits_for_status(command: &mut Command) {
    let _status = command.status();
}

async fn spawns_a_child(command: &mut Command) {
    let _child = command.spawn();
}

fn main() {}
