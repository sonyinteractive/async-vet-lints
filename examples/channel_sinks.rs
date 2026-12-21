#![allow(dead_code)]

use std::time::Duration;

async fn receives_from_crossbeam(rx: &crossbeam_channel::Receiver<u8>) {
    let _ = rx.recv();
}

async fn sends_to_crossbeam_with_a_timeout(tx: &crossbeam_channel::Sender<u8>) {
    let _ = tx.send_timeout(1, Duration::from_millis(5));
}

async fn receives_from_flume_with_a_timeout(rx: &flume::Receiver<u8>) {
    let _ = rx.recv_timeout(Duration::from_millis(5));
}

async fn runs_a_future_to_completion() {
    futures_executor::block_on(async {});
}

// An `extern crate` alias does not hide a sink.
extern crate futures_executor as executor;

async fn runs_a_future_through_an_alias() {
    executor::block_on(async {});
}

// `send` waits only on a bounded channel, and the type does not say which kind it is.
async fn sends_without_a_timeout(
    crossbeam: &crossbeam_channel::Sender<u8>,
    flume: &flume::Sender<u8>,
) {
    let _ = crossbeam.send(1);
    let _ = flume.send(1);
}

fn main() {}
