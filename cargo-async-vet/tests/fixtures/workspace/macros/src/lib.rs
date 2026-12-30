//! A proc-macro crate is a unit of its own kind.

use proc_macro::TokenStream;

#[proc_macro]
pub fn identity(input: TokenStream) -> TokenStream {
    input
}

#[allow(dead_code)]
async fn macro_crate_finding() {
    std::thread::sleep(std::time::Duration::from_millis(1));
}
