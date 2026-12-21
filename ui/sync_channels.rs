#![allow(dead_code)]

use std::sync::mpsc;

// `send` on a bounded channel waits for space.
async fn sends_on_a_bounded_channel(tx: &mpsc::SyncSender<u32>) {
    let _ = tx.send(1);
}

// An unbounded channel never waits to send.
async fn sends_on_an_unbounded_channel(tx: &mpsc::Sender<u32>) {
    let _ = tx.send(1);
}

fn main() {}
