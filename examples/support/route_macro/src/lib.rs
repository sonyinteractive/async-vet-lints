//! Test-only macros from another crate.
//!
//! `#[route]` is shaped like a web framework's route macro. It keeps the handler and adds
//! `<name>_route`, whose generated async block calls the handler. The call carries the span of
//! the handler's name, as frameworks do so that type errors point at user code.

use proc_macro::{Delimiter, Group, Ident, Punct, Spacing, Span, TokenStream, TokenTree};

/// `pause!()` expands to a blocking call, like a dependency's helper macro.
#[proc_macro]
pub fn pause(_input: TokenStream) -> TokenStream {
    "::std::thread::sleep(::std::time::Duration::from_millis(1))"
        .parse()
        .unwrap()
}

/// `paused_future!()` expands to an async block that blocks, so the macro writes both.
#[proc_macro]
pub fn paused_future(_input: TokenStream) -> TokenStream {
    "async { ::std::thread::sleep(::std::time::Duration::from_millis(1)) }"
        .parse()
        .unwrap()
}

/// `blocking_async_fn!()` defines `generated_leaf`, an `async fn` that blocks through a helper
/// the macro also defines.
#[proc_macro]
pub fn blocking_async_fn(_input: TokenStream) -> TokenStream {
    "fn generated_helper() { ::std::thread::sleep(::std::time::Duration::from_millis(1)) } \
     async fn generated_leaf() { generated_helper(); }"
        .parse()
        .unwrap()
}

/// `save!()` expands to two blocking calls that share the invocation's span.
#[proc_macro]
pub fn save(_input: TokenStream) -> TokenStream {
    "{ let _ = ::std::fs::write(\"state.tmp\", b\"{}\"); let _ = ::std::fs::rename(\"state.tmp\", \"state.json\"); }"
        .parse()
        .unwrap()
}

#[proc_macro_attribute]
pub fn route(_attr: TokenStream, item: TokenStream) -> TokenStream {
    let tokens: Vec<TokenTree> = item.clone().into_iter().collect();
    let is_async = tokens
        .iter()
        .any(|token| matches!(token, TokenTree::Ident(ident) if ident.to_string() == "async"));
    let name = tokens
        .windows(2)
        .find_map(|pair| match pair {
            [TokenTree::Ident(keyword), TokenTree::Ident(name)] if keyword.to_string() == "fn" => {
                Some(name.clone())
            }
            _ => None,
        })
        .expect("#[route] goes on a function");

    let span = name.span();
    let mut call = vec![
        TokenTree::Ident(Ident::new(&name.to_string(), span)),
        group(Delimiter::Parenthesis, TokenStream::new(), span),
    ];
    if is_async {
        call.push(TokenTree::Punct(spanned(
            Punct::new('.', Spacing::Alone),
            span,
        )));
        call.push(TokenTree::Ident(Ident::new("await", span)));
    }
    call.push(TokenTree::Punct(Punct::new(';', Spacing::Alone)));

    let mut body: TokenStream = "async move".parse().unwrap();
    body.extend([group(
        Delimiter::Brace,
        call.into_iter().collect(),
        Span::call_site(),
    )]);

    let mut out = item;
    out.extend(
        format!("pub fn {name}_route() -> impl ::std::future::Future<Output = ()>")
            .parse::<TokenStream>()
            .unwrap(),
    );
    out.extend([group(Delimiter::Brace, body, Span::call_site())]);
    out
}

fn group(delimiter: Delimiter, stream: TokenStream, span: Span) -> TokenTree {
    let mut group = Group::new(delimiter, stream);
    group.set_span(span);
    TokenTree::Group(group)
}

fn spanned(mut punct: Punct, span: Span) -> Punct {
    punct.set_span(span);
    punct
}
