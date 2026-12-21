#![allow(dead_code)]

async fn blocking_async() {
    std::thread::sleep(std::time::Duration::from_millis(1));
}

// A future dropped without being polled never runs its body.
async fn drops_the_future_of_a_call_statement() {
    blocking_async();
}

async fn drops_the_future_with_let_underscore() {
    let _ = blocking_async();
}

async fn binds_the_future_and_never_reads_it() {
    let _future = blocking_async();
}

async fn drops_the_future_explicitly() {
    drop(blocking_async());
}

// A binding that is read may be polled, so the call is followed.
async fn awaits_a_bound_future() {
    let future = blocking_async();
    future.await;
}

async fn awaits_a_bound_future_in_an_async_block() {
    let future = blocking_async();
    async move { future.await }.await;
}

fn main() {}
