//! `#[get]`, `#[post]`, `#[put]`, `#[patch]`, `#[delete]`: server functions with Dioxus 0.8's syntax, for
//! `lazuli-server` (its README says what each expands to and why the code is not Dioxus's own macro).
//!
//! ```text
//! #[get("/api/todos/{id}?verbose")]
//! pub async fn todo(id: u32, verbose: Option<bool>) -> Result<Todo, ServerFnError> { .. }
//! ```
//!
//! With the calling crate's `server` feature, the function stays as written and an axum handler for it is
//! registered (inventory) for `lazuli_server::router()`. Without it, the function's body is replaced by an HTTP call
//! to that route, on the web (JS's `fetch`) and natively (port's `fetch`).
//!
//! Route syntax adapted from dioxus-fullstack-macro 0.8.0-alpha.4 (`RouteParser`, `PathParam`, `QueryParam`;
//! https://github.com/DioxusLabs/dioxus, by Jonathan Kelley, Evan Almloff and the Dioxus contributors; MIT OR
//! Apache-2.0, used here under MIT; see lazuli/server/README.md for the notice).
use proc_macro::TokenStream;
use proc_macro2::{Span, TokenStream as TokenStream2};
use quote::quote;
use syn::{spanned::Spanned, Error, FnArg, GenericArgument, Ident, ItemFn, LitStr, Pat, PathArguments, ReturnType, Type};

#[proc_macro_attribute]
pub fn get(attr: TokenStream, item: TokenStream) -> TokenStream { expand("GET", attr, item) }
#[proc_macro_attribute]
pub fn post(attr: TokenStream, item: TokenStream) -> TokenStream { expand("POST", attr, item) }
#[proc_macro_attribute]
pub fn put(attr: TokenStream, item: TokenStream) -> TokenStream { expand("PUT", attr, item) }
#[proc_macro_attribute]
pub fn patch(attr: TokenStream, item: TokenStream) -> TokenStream { expand("PATCH", attr, item) }
#[proc_macro_attribute]
pub fn delete(attr: TokenStream, item: TokenStream) -> TokenStream { expand("DELETE", attr, item) }

fn expand(method: &str, attr: TokenStream, item: TokenStream) -> TokenStream {
    match route_impl(method, attr.into(), item.clone().into()) {
        Ok(t) => t.into(),
        // the function as written, with the error: better for completion while typing
        Err(e) => { let mut out: TokenStream = item; out.extend(TokenStream::from(e.to_compile_error())); out }
    }
}

/// one segment of the route's path
enum Segment { Static(String), Capture(Ident), Wildcard(Ident) }
/// one query parameter: `name` (bound to the argument of that name), `name=binding`, or the whole query as one
/// argument (`{all}` / `:all`)
struct QueryParam { name: String, binding: Ident, catch_all: bool }

/// `"/api/todos/{id}?page&limit"` (Dioxus's `RouteParser`): the path's segments and the query's parameters
fn parse_route(lit: &LitStr) -> syn::Result<(Vec<Segment>, Vec<QueryParam>)> {
    let val = lit.value();
    let span = lit.span();
    let err = |m: &str| Error::new(span, m);
    let mut parts = val.split('?');
    let path = parts.next().unwrap_or_default();
    let query = parts.next();
    if parts.next().is_some() { return Err(err("expected at most one '?'")) }
    let path = path.strip_prefix('/').ok_or_else(|| err("expected the path to start with '/'"))?;
    let ident = |s: &str| -> syn::Result<Ident> { syn::parse_str::<Ident>(s).map(|i| Ident::new(&i.to_string(), span)).map_err(|_| err(&format!("`{s}` is not an argument name"))) };
    let mut segments = vec![];
    let list: Vec<&str> = path.split('/').collect();
    for (i, s) in list.iter().enumerate() {
        let seg = if let Some(inner) = s.strip_prefix('{') {
            let inner = inner.strip_suffix('}').ok_or_else(|| err("expected a path parameter wrapped in braces: `{name}`"))?;
            match inner.strip_prefix('*') { Some(w) => Segment::Wildcard(ident(w)?), None => Segment::Capture(ident(inner)?) }
        } else if let Some(c) = s.strip_prefix(':').filter(|c| !c.is_empty()) {
            Segment::Capture(ident(c)?)
        } else if let Some(w) = s.strip_prefix('*').filter(|w| !w.is_empty()) {
            Segment::Wildcard(ident(w)?)
        } else {
            Segment::Static(s.to_string())
        };
        if matches!(seg, Segment::Wildcard(_)) && i != list.len() - 1 { return Err(err("a wildcard path parameter must be the last segment")) }
        segments.push(seg);
    }
    let mut params = vec![];
    if let Some(q) = query.filter(|q| !q.is_empty()) {
        for p in q.split('&') {
            if let Some(all) = p.strip_prefix(':').or_else(|| p.strip_prefix('{').and_then(|x| x.strip_suffix('}'))) {
                params.push(QueryParam { name: all.into(), binding: ident(all)?, catch_all: true });
            } else if let Some((n, b)) = p.split_once('=') {
                params.push(QueryParam { name: n.into(), binding: ident(b)?, catch_all: false });
            } else {
                params.push(QueryParam { name: p.into(), binding: ident(p)?, catch_all: false });
            }
        }
    }
    if params.iter().any(|p| p.catch_all) && params.len() > 1 { return Err(err("a catch-all query parameter must be the only one")) }
    Ok((segments, params))
}

/// what each argument is: a path parameter, a query parameter, or a field of the JSON body
#[derive(Clone, Copy, PartialEq)]
enum Role { Path, Query, QueryAll, Body }

fn route_impl(method: &str, attr: TokenStream2, item: TokenStream2) -> syn::Result<TokenStream2> {
    let lit: LitStr = syn::parse2(attr).map_err(|e| Error::new(e.span(), "expected the route as a string: #[get(\"/api/todos/{id}?page\")]"))?;
    let (segments, query) = parse_route(&lit)?;
    let f: ItemFn = syn::parse2(item)?;
    let sig = &f.sig;
    if sig.asyncness.is_none() { return Err(Error::new(sig.fn_token.span(), "a server function is an `async fn`")) }
    if !sig.generics.params.is_empty() || sig.generics.where_clause.is_some() { return Err(Error::new(sig.generics.span(), "a server function cannot be generic (yet)")) }
    let ok_ty = ok_type(&sig.output)?;

    // the arguments, in order, with their names, types and roles
    let mut args: Vec<(Ident, Type, Role)> = vec![];
    for a in &sig.inputs {
        let FnArg::Typed(pt) = a else { return Err(Error::new(a.span(), "a server function cannot take `self`")) };
        let Pat::Ident(pi) = &*pt.pat else { return Err(Error::new(pt.pat.span(), "a server function's arguments are plain names (`id: u32`)")) };
        let name = pi.ident.clone();
        let in_path = segments.iter().any(|s| matches!(s, Segment::Capture(i) | Segment::Wildcard(i) if *i == name));
        let q = query.iter().find(|q| q.binding == name);
        let role = match (in_path, q) {
            (true, Some(_)) => return Err(Error::new(name.span(), format!("`{name}` is both a path and a query parameter"))),
            (true, None) => Role::Path,
            (false, Some(q)) => if q.catch_all { Role::QueryAll } else { Role::Query },
            (false, None) => Role::Body,
        };
        args.push((name, (*pt.ty).clone(), role));
    }
    for s in &segments {
        if let Segment::Capture(i) | Segment::Wildcard(i) = s {
            if !args.iter().any(|a| a.0 == *i) { return Err(Error::new(lit.span(), format!("path parameter `{i}` is not an argument of the function"))) }
        }
    }
    for q in &query {
        if !args.iter().any(|a| a.0 == q.binding) { return Err(Error::new(lit.span(), format!("query parameter `{}` is not an argument of the function", q.binding))) }
    }
    let body_args: Vec<_> = args.iter().filter(|a| a.2 == Role::Body).collect();
    if method == "GET" && !body_args.is_empty() {
        let n = &body_args[0].0;
        return Err(Error::new(n.span(), format!("a GET request has no body: declare `{n}` in the route, as a path (`/{{{n}}}`) or query (`?{n}`) parameter")))
    }

    let name = &sig.ident;
    let vis = &f.vis;
    let attrs = &f.attrs;
    let inputs = &sig.inputs;
    let output = &sig.output;
    let lz = quote! { ::lazuli_server::__private };
    let serde_crate = LitStr::new("::lazuli_server::__private::serde", Span::call_site());
    let method_lit = LitStr::new(method, Span::call_site());

    // the query's struct (named parameters), and the body's
    let q_fields: Vec<_> = query.iter().filter(|q| !q.catch_all).map(|q| {
        let b = &q.binding;
        let ty = &args.iter().find(|a| a.0 == *b).unwrap().1;
        let rename = LitStr::new(&q.name, Span::call_site());
        quote! { #[serde(rename = #rename)] #b: #ty }
    }).collect();
    let q_names: Vec<_> = query.iter().filter(|q| !q.catch_all).map(|q| &q.binding).collect();
    let b_fields: Vec<_> = body_args.iter().map(|(n, t, _)| quote! { #n: #t }).collect();
    let b_names: Vec<_> = body_args.iter().map(|a| &a.0).collect();
    let catch_all = args.iter().find(|a| a.2 == Role::QueryAll);

    // ---- the client: an HTTP call to the route
    let push_path = segments.iter().map(|s| match s {
        Segment::Static(t) => { let t = format!("/{t}"); quote! { __path.push_str(#t); } }
        Segment::Capture(i) => quote! { __path.push('/'); #lz::push_segment(&mut __path, &#i); },
        Segment::Wildcard(i) => quote! { __path.push('/'); #lz::push_wildcard(&mut __path, &#i); },
    });
    let client_query = if let Some((n, _, _)) = catch_all {
        quote! { let __query = match #lz::query_string(&#n) { Ok(q) => Some(q), Err(e) => return Err(e) }; }
    } else if !q_fields.is_empty() {
        quote! {
            #[derive(#lz::serde::Serialize)]
            #[serde(crate = #serde_crate)]
            struct __Query { #(#q_fields,)* }
            let __query = match #lz::query_string(&__Query { #(#q_names,)* }) { Ok(q) => Some(q), Err(e) => return Err(e) };
        }
    } else { quote! { let __query: Option<String> = None; } };
    // a body for a method that has one, even with no arguments (an empty object), as Dioxus sends
    let client_body = if method == "GET" { quote! { let __body: Option<String> = None; } } else {
        quote! {
            #[derive(#lz::serde::Serialize)]
            #[serde(crate = #serde_crate)]
            struct __Body { #(#b_fields,)* }
            let __body = match #lz::json_body(&__Body { #(#b_names,)* }) { Ok(b) => Some(b), Err(e) => return Err(e) };
        }
    };
    let server_check = LitStr::new(
        "server functions need a `server` feature in your Cargo.toml: [features] server = [\"lazuli-server/server\"]; \
         with it the function runs on the server (an axum handler in lazuli_server::router()), without it it is an HTTP call",
        Span::call_site(),
    );
    let doc = LitStr::new(&format!(" `{method} {}` (a server function: an HTTP call to the server, or the handler there)", lit.value()), Span::call_site());

    // ---- the server: the function as written, and its handler
    let path_ext = {
        let caps: Vec<_> = args.iter().filter(|a| a.2 == Role::Path).map(|a| (&a.0, &a.1)).collect();
        // the tuple in route order, as axum's `Path` fills it
        let order: Vec<_> = segments.iter().filter_map(|s| match s { Segment::Capture(i) | Segment::Wildcard(i) => Some(i), _ => None }).collect();
        if caps.is_empty() { None } else {
            let tys: Vec<_> = order.iter().map(|i| &caps.iter().find(|c| c.0 == *i).unwrap().1).collect();
            Some(quote! { #lz::Path((#(#order,)*)): #lz::Path<(#(#tys,)*)> })
        }
    };
    let query_ext = if let Some((n, t, _)) = catch_all { Some(quote! { #lz::Query(#n): #lz::Query<#t> }) }
        else if !q_fields.is_empty() { Some(quote! { #lz::Query(__q): #lz::Query<__Query> }) } else { None };
    // (the body is read last, from the request: JSON from the client, or a browser form's fields)
    let body_ext = if method == "GET" { None } else { Some(quote! { __req: #lz::Request }) };
    let extractors: Vec<_> = [path_ext, query_ext, body_ext].into_iter().flatten().collect();
    let call_args = args.iter().map(|(n, _, r)| match r { Role::Path | Role::QueryAll => quote! { #n }, Role::Query => quote! { __q.#n }, Role::Body => quote! { __b.#n } });
    let server_query_struct = if catch_all.is_none() && !q_fields.is_empty() {
        quote! { #[derive(#lz::serde::Deserialize)] #[serde(crate = #serde_crate)] struct __Query { #(#q_fields,)* } }
    } else { quote! {} };
    let server_body_struct = if method == "GET" { quote! {} } else {
        quote! { #[derive(#lz::serde::Deserialize)] #[serde(crate = #serde_crate)] struct __Body { #(#b_fields,)* } }
    };
    let axum_path = LitStr::new(&segments.iter().map(|s| match s {
        Segment::Static(t) => format!("/{t}"),
        Segment::Capture(i) => format!("/{{{i}}}"),
        Segment::Wildcard(i) => format!("/{{*{i}}}"),
    }).collect::<String>(), lit.span());
    let block = &f.block;
    let route_lit = LitStr::new(&segments.iter().map(|s| match s {
        Segment::Static(t) => format!("/{t}"),
        Segment::Capture(i) => format!("/{{{i}}}"),
        Segment::Wildcard(i) => format!("/{{*{i}}}"),
    }).collect::<String>(), lit.span());
    let read_body = if method == "GET" { quote! { let __form: Option<#lz::FormPost> = None; } } else {
        quote! { let #lz::Body(__b, __form) = match #lz::body::<__Body>(#route_lit, __req).await { Ok(b) => b, Err(r) => return r }; }
    };
    // a form's target: a non-GET function whose arguments are all its body's (a type named as the function, which
    // `server_action::<f>()` takes)
    let form_fn = if method != "GET" && args.iter().all(|a| a.2 == Role::Body) {
        let input = syn::Ident::new(&format!("__{name}_form"), name.span());
        let fields = body_args.iter().map(|(n, t, _)| quote! { pub #n: #t });
        let names = body_args.iter().map(|a| &a.0);
        let fdoc = LitStr::new(&format!(" `{name}` as a form's target: `server_action::<{name}>()`"), Span::call_site());
        quote! {
            #[doc = #fdoc]
            #[allow(non_camel_case_types, dead_code)]
            #vis struct #name {}
            #[doc(hidden)]
            #[allow(non_camel_case_types)]
            #[derive(#lz::serde::Serialize, #lz::serde::Deserialize)]
            #[serde(crate = #serde_crate)]
            #vis struct #input { #(#fields,)* }
            impl ::lazuli_server::FormFunction for #name {
                const PATH: &'static str = #route_lit;
                type Input = #input;
                type Output = #ok_ty;
                fn call(i: #input) -> ::std::pin::Pin<::std::boxed::Box<dyn ::std::future::Future<Output = ::std::result::Result<#ok_ty, ::lazuli_server::ServerFnError>>>> {
                    ::std::boxed::Box::pin(#name(#(i.#names),*))
                }
            }
        }
    } else { quote! {} };

    Ok(quote! {
        #form_fn

        #(#attrs)*
        #[doc = #doc]
        #[cfg(feature = "server")]
        #vis async fn #name(#inputs) #output #block

        #[cfg(feature = "server")]
        const _: () = {
            #server_query_struct
            #server_body_struct
            fn __router() -> #lz::MethodRouter {
                #lz::method_router(#method_lit, |#(#extractors),*| async move {
                    #read_body
                    #lz::respond_with::<#ok_ty>(#name(#(#call_args),*), __form).await
                })
            }
            #lz::inventory::submit! { #lz::ServerFunction::new(#method_lit, #axum_path, __router) }
        };

        #(#attrs)*
        #[doc = #doc]
        #[cfg(not(feature = "server"))]
        #[deny(unexpected_cfgs, reason = #server_check)]
        #[allow(unused_mut)]
        #vis async fn #name(#inputs) #output {
            #[cfg(feature = "server")] {}
            let mut __path = ::std::string::String::new();
            #(#push_path)*
            #client_query
            #client_body
            #lz::call::<#ok_ty>(#method_lit, __path, __query, __body).await
        }
    })
}

/// `T` of `Result<T, ServerFnError>` (or of `ServerFnResult<T>`)
fn ok_type(out: &ReturnType) -> syn::Result<Type> {
    let bad = |s: Span| Error::new(s, "a server function returns `Result<T, ServerFnError>`");
    let ReturnType::Type(_, ty) = out else { return Err(bad(out.span())) };
    let Type::Path(tp) = &**ty else { return Err(bad(ty.span())) };
    let last = tp.path.segments.last().ok_or_else(|| bad(ty.span()))?;
    let PathArguments::AngleBracketed(a) = &last.arguments else { return Err(bad(ty.span())) };
    let tys: Vec<_> = a.args.iter().filter_map(|g| if let GenericArgument::Type(t) = g { Some(t) } else { None }).collect();
    match (last.ident.to_string().as_str(), tys.len()) {
        ("Result", 2) | ("ServerFnResult", 1) => Ok(tys[0].clone()),
        _ => Err(bad(ty.span())),
    }
}
