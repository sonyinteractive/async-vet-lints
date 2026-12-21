#![allow(dead_code)]
// The lint names are known only when the example is checked by the lint.
#![allow(unknown_lints)]

use route_macro::route;

fn read_settings() -> String {
    std::fs::read_to_string("settings.toml").unwrap_or_default()
}

// The generated `index_route` only forwards to `index`, which is reported once, as its own async
// context.
#[route]
async fn index() {
    let _ = read_settings();
}

// A synchronous handler runs inside the generated async block, which is reported at the handler.
#[route]
fn health() {
    let _ = read_settings();
}

#[allow(async_vet_may_block)]
async fn allowed_helper() {
    let _ = read_settings();
}

// An awaited `async fn` is reported in the generated body only when it is not reported itself as
// visibly and as strictly.
#[tokio::main]
async fn run_allowed_helper() {
    allowed_helper().await;
}

#[expect(async_vet_may_block)]
async fn expected_helper() {
    let _ = read_settings();
}

#[tokio::main]
async fn run_expected_helper() {
    expected_helper().await;
}

route_macro::blocking_async_fn!();

// `generated_leaf` has no finding of its own, because its only path is the macro's code, so the
// await is reported here.
#[tokio::main]
async fn run_generated_leaf() {
    generated_leaf().await;
}

// Its own finding fulfills the expectation.
#[expect(async_vet_may_block)]
#[tokio::main]
async fn expects_a_finding() {
    index().await;
}

// The macro writes both the async block and the blocking call in it.
async fn awaits_a_generated_future() {
    route_macro::paused_future!().await;
}

// Both calls carry the span of the invocation.
async fn saves_in_a_macro() {
    route_macro::save!();
}

// `#[tokio::main]` moves the body into a generated async block. Findings point at the calls in it,
// including a call of another crate's macro.
#[tokio::main]
async fn main() {
    let _ = read_settings();
    route_macro::pause!();
    index().await;
}
