//! `view!`: JSX-like markup into renderer calls (one per node), for both targets.
//!
//! ```text
//! view! {
//!     <div class="counter">
//!         <span>"count: " {count}</span>
//!         <button on:click={move |_| count.update(|c| *c += 1)}>"+1"</button>
//!         <Show when={move || count.get() > 3} fallback={|| view! { <em>"small"</em> }}>"big"</Show>
//!         <ul><For each={move || items.get()}>{|item| view! { <li>{item}</li> }}</For></ul>
//!     </div>
//! }
//! ```
//!
//! * Parsed by rstml; the code is ours. It evaluates to `R<Value>`: the root node, or a fragment of several roots.
//! * Elements: `"text"` is a text node; `{expr}` a child (`lazuli::view::Child`: text, a number, a node, a signal, a
//!   closure); `name="text"` / `name={expr}` an attribute (`lazuli::view::Attr`: set once, or kept up to date for a
//!   signal or a closure); `on:click={f}` / `onClick={f}` an event handler; `name` alone is `true`.
//! * Components (a tag starting with an uppercase letter, declared with `#[component]`): `<Card a={x}>..</Card>` is
//!   `Card(builder(Card).a(x).children(..).build())`, called untracked (`lazuli::flow`): the builder is found from
//!   `Card`'s signature, each setter converts its value to the prop's type, and a missing required prop is a compile
//!   error at the tag. Children: one `{block}` is passed as it is (a render function: `<For>{|item| ..}</For>`);
//!   anything else becomes a closure building them.
//! * On the web, each element root (the view's, or each of a fragment's) is a template, parsed once and cloned per
//!   render; when hydrating, the server's node for it is taken instead (`lazuli::view`).
//! * Spreads on elements: `<div class="a" {..rest} id={x}>` is one `spread(el, [sources])`, the attributes and spreads
//!   in the order written, a later one winning per key (Solid's `{...rest}`; `lazuli::view::spread`). Not yet: spreads
//!   on components.
use proc_macro::TokenStream;
use proc_macro2::{Span, TokenStream as TS};
use quote::{format_ident, quote};
use rstml::node::{Node, NodeAttribute, NodeElement};

type El = NodeElement<rstml::Infallible>;

mod component;
mod platform;
mod routes;

/// `#[platform("desktop | android")]` on an item (a function, a struct, an impl, a `mod`): it is compiled only for those
/// platforms (`platform.rs`: names, `|`, `&`, `!`, `cfg(..)`, the app's own names)
#[proc_macro_attribute]
pub fn platform(attr: TokenStream, item: TokenStream) -> TokenStream {
    let lit = match syn::parse::<syn::LitStr>(attr) { Ok(l) => l, Err(_) => return syn::Error::new(Span::call_site(), "#[platform(\"..\")] takes a platform expression in quotes").to_compile_error().into() };
    let pred = match platform::predicate(&lit.value(), lit.span()) { Ok(p) => p, Err(e) => return e.to_compile_error().into() };
    let item = TS::from(item);
    quote! { #[allow(unexpected_cfgs)] #[cfg(#pred)] #item }.into()
}

/// `is_platform!("mobile")`: whether this build is for those platforms (a constant)
#[proc_macro]
pub fn is_platform(input: TokenStream) -> TokenStream {
    let lit = match syn::parse::<syn::LitStr>(input) { Ok(l) => l, Err(_) => return syn::Error::new(Span::call_site(), "is_platform!(\"..\") takes a platform expression in quotes").to_compile_error().into() };
    match platform::predicate(&lit.value(), lit.span()) { Ok(p) => quote! {{ #[allow(unexpected_cfgs)] let b = cfg!(#p); b }}.into(), Err(e) => e.to_compile_error().into() }
}

/// `on!("desktop | android", Feature, fallback = Prompt)`: a component's children that are `Feature` on those platforms
/// and `Prompt` on the others, where `Feature` is not reached. (A server renders what the web shows.) Mark `Feature`
/// itself `#[platform("desktop | android")]` too: then it is not compiled elsewhere at all (and is not an unused
/// function there).
#[proc_macro]
pub fn on(input: TokenStream) -> TokenStream {
    struct On { pred: syn::LitStr, f: syn::Path, g: syn::Path }
    impl syn::parse::Parse for On {
        fn parse(i: syn::parse::ParseStream) -> syn::Result<On> {
            let pred: syn::LitStr = i.parse()?; i.parse::<syn::Token![,]>()?;
            let f: syn::Path = i.parse()?; i.parse::<syn::Token![,]>()?;
            let kw: syn::Ident = i.parse()?;
            if kw != "fallback" { return Err(syn::Error::new(kw.span(), "on!(\"platforms\", Feature, fallback = Prompt)")) }
            i.parse::<syn::Token![=]>()?;
            Ok(On { pred, f, g: i.parse()? })
        }
    }
    let On { pred, f, g } = match syn::parse::<On>(input) { Ok(o) => o, Err(e) => return e.to_compile_error().into() };
    let p = match platform::predicate(&pred.value(), pred.span()) { Ok(p) => p, Err(e) => return e.to_compile_error().into() };
    quote! {{
        #[allow(unexpected_cfgs)]
        #[cfg(#p)]
        let v: ::lazuli::Children = { let _ = #g as fn() -> ::lazuli::R<::lazuli::Value>; ::std::rc::Rc::new(|| ::lazuli::flow::component(#f as fn() -> ::lazuli::R<::lazuli::Value>)) };
        #[allow(unexpected_cfgs)]
        #[cfg(not(#p))]
        let v: ::lazuli::Children = ::std::rc::Rc::new(|| ::lazuli::flow::component(#g as fn() -> ::lazuli::R<::lazuli::Value>));
        v
    }}.into()
}

/// `#[component] fn Card(title: String, #[prop(optional)] note: Option<String>, children: Children) -> R<Value>`:
/// the props as parameters. Generates `CardProps` and its builder (see `component.rs`); `view!` writes
/// `<Card title="x">..</Card>` through them, and a required prop left out is a compile error naming it.
#[proc_macro_attribute]
pub fn component(attr: TokenStream, item: TokenStream) -> TokenStream {
    component::component(attr.into(), item.into()).unwrap_or_else(|e| e.to_compile_error()).into()
}

/// `#[derive(Props)]` on a hand-written props struct (`fn Card(p: CardProps) -> R<Value>`): the same builder
/// `#[component]` generates, with the same `#[prop(optional)]` / `#[prop(default = ..)]` field attributes
#[proc_macro_derive(Props, attributes(prop))]
pub fn derive_props(item: TokenStream) -> TokenStream {
    component::derive_props(item.into()).unwrap_or_else(|e| e.to_compile_error()).into()
}

#[proc_macro]
pub fn view(input: TokenStream) -> TokenStream {
    let nodes = match rstml::parse(input) { Ok(n) => n, Err(e) => return e.to_compile_error().into() };
    let roots: Vec<&Node> = nodes.iter().filter(|n| !matches!(n, Node::Comment(_) | Node::Doctype(_))).collect();
    let mut g = Gen { n: 0, web: false };
    let native = match roots.as_slice() {
        [Node::Element(e)] if !is_component(e) && !has_platform(e) => g.element(e, None).map(|(code, var)| quote! { #code Ok(#var) }),
        _ => g.fragment(&roots),
    };
    let native = match native { Ok(b) => b, Err(e) => return e.to_compile_error().into() };
    // on the web, each element root is a cloned template (of the root, or of each element of a fragment)
    let mut g = Gen { n: 0, web: true };
    let web = match roots.as_slice() {
        [Node::Element(e)] if !is_component(e) && !has_platform(e) => g.web_root(e),
        _ => g.fragment(&roots),
    };
    let web = match web { Ok(b) => b, Err(e) => return e.to_compile_error().into() };
    quote! {{
        // (a `{block}` child or value is passed as it is written: its braces are the markup's, not redundant; `limonite`
        // is the cfg the limonite build sets)
        #[allow(unused_braces, unexpected_cfgs)]
        #[cfg(limonite)]
        let __lazuli_build = || -> ::lazuli::R<::lazuli::Value> { let __lazuli_r = ::lazuli::view::renderer(); #web };
        #[allow(unused_braces, unexpected_cfgs)]
        #[cfg(not(limonite))]
        let __lazuli_build = || -> ::lazuli::R<::lazuli::Value> { let __lazuli_r = ::lazuli::view::renderer(); #native };
        __lazuli_build()
    }}.into()
}

const VOID: &[&str] = &["area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "source", "track", "wbr"];
fn esc_text(s: &str) -> String { s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;") }
fn esc_attr(s: &str) -> String { s.replace('&', "&amp;").replace('"', "&quot;") }
fn is_event(key: &str) -> bool { key.starts_with("on:") || key.len() > 2 && key.starts_with("on") && key[2..].starts_with(|c: char| c.is_ascii_uppercase()) }
/// a string literal value: goes into the template as it is (`None`: a dynamic value; `Some(None)`: no value, a
/// boolean attribute). rstml's `syn` may be another version than ours: the tokens are read again.
fn static_attr<T: quote::ToTokens>(v: Option<&T>) -> Option<Option<String>> {
    match v {
        None => Some(None),
        Some(v) => syn::parse2::<syn::LitStr>(quote! { #v }).ok().map(|s| Some(s.value())),
    }
}
/// whether an element (or anything inside) has a part the template cannot hold
fn has_dynamic(e: &El) -> bool {
    e.attributes().iter().any(|a| match a { NodeAttribute::Attribute(a) => { let k = a.key.to_string(); k == "ref" || is_event(&k) || static_attr(a.value()).is_none() } _ => true })
        || e.children.iter().any(|c| match c { Node::Block(_) => true, Node::Element(c) => is_component(c) || has_platform(c) || has_dynamic(c), Node::Fragment(_) => true, _ => false })
}
/// `platform="desktop | android"` on an element or a component: compiled only for those platforms
fn has_platform(e: &El) -> bool { e.attributes().iter().any(|a| matches!(a, NodeAttribute::Attribute(a) if a.key.to_string() == "platform")) }
fn platform_of(e: &El) -> syn::Result<Option<TS>> {
    for a in e.attributes() {
        let NodeAttribute::Attribute(a) = a else { continue };
        if a.key.to_string() != "platform" { continue }
        let lit = a.value().and_then(|v| syn::parse2::<syn::LitStr>(quote! { #v }).ok()).ok_or_else(|| syn::Error::new_spanned(&a.key, "view!: platform=\"..\" takes a platform expression in quotes"))?;
        return platform::predicate(&lit.value(), first_span(&a.key)).map(Some);
    }
    Ok(None)
}

/// the span of a node's first token (rstml's types may come from another `syn`: read through their tokens)
fn first_span<T: quote::ToTokens>(t: &T) -> Span { t.to_token_stream().into_iter().next().map(|t| t.span()).unwrap_or_else(Span::call_site) }
fn respan(ts: TS, span: Span) -> TS {
    ts.into_iter().map(|mut t| { if let proc_macro2::TokenTree::Group(g) = &t { let mut n = proc_macro2::Group::new(g.delimiter(), respan(g.stream(), span)); n.set_span(span); t = n.into() } else { t.set_span(span) } t }).collect()
}

/// `.method(args)` with the dot and the parentheses at `span` (each step of a component's builder chain spans its
/// prop or the tag, so the chain's span is the tag's: errors about it point there, not at the whole `view!`)
fn method_call(method: &syn::Ident, args: TS, span: Span) -> TS {
    let mut dot = proc_macro2::Punct::new('.', proc_macro2::Spacing::Alone);
    dot.set_span(span);
    let mut g = proc_macro2::Group::new(proc_macro2::Delimiter::Parenthesis, args);
    g.set_span(span);
    quote! { #dot #method #g }
}

/// `{..props}` in a tag: the expression spread (`None`: not a block; a block that isn't a spread is an error)
fn spread_of(a: &NodeAttribute) -> Option<syn::Result<TS>> {
    let NodeAttribute::Block(b) = a else { return None };
    let tokens: Vec<proc_macro2::TokenTree> = match quote! { #b }.into_iter().next() {
        Some(proc_macro2::TokenTree::Group(g)) if g.delimiter() == proc_macro2::Delimiter::Brace => g.stream().into_iter().collect(),
        _ => return Some(Err(syn::Error::new_spanned(b, "view!: a block in a tag must be a spread: {..props}"))),
    };
    let dots = tokens.len() > 2 && tokens[..2].iter().all(|t| matches!(t, proc_macro2::TokenTree::Punct(p) if p.as_char() == '.'));
    if !dots { return Some(Err(syn::Error::new_spanned(b, "view!: a block in a tag must be a spread: {..props}"))) }
    Some(Ok(tokens[2..].iter().cloned().collect()))
}
fn has_spread(e: &El) -> bool { e.attributes().iter().any(|a| matches!(a, NodeAttribute::Block(_))) }
/// An element with a spread: its attributes, handlers and spreads as one `spread(el, [sources])`, in the order written
/// (a later source wins per key, as in Solid); its `ref` as usual. Its markup children, if any, take the place of a
/// spread's `children`.
fn spread_call(e: &El, var: &syn::Ident) -> syn::Result<TS> {
    let (mut sources, mut refs) = (vec![], TS::new());
    for a in e.attributes() {
        if let Some(rest) = spread_of(a) { let rest = rest?; sources.push(quote! { ::lazuli::view::spread_rest(#rest) }); continue }
        let NodeAttribute::Attribute(a) = a else { unreachable!() };
        let key = a.key.to_string();
        if key == "platform" { continue }
        if key == "ref" {
            let v = a.value().ok_or_else(|| syn::Error::new_spanned(&a.key, "view!: ref needs a function: ref={|el| ..}"))?;
            refs.extend(quote! { ::lazuli::view::node_ref(&__lazuli_r, &#var, #v)?; });
            continue;
        }
        sources.push(match (a.value(), is_event(&key)) {
            (None, false) => quote! { ::lazuli::view::spread_attr(#key, true) },
            (None, true) => return Err(syn::Error::new_spanned(&a.key, "view!: an event prop needs a handler: on:click={move |e| ..}")),
            (Some(v), true) => quote! { ::lazuli::view::spread_handler(#key, #v) },
            (Some(v), false) => quote! { ::lazuli::view::spread_attr(#key, #v) },
        });
    }
    let skip = e.children.iter().any(|n| !matches!(n, Node::Comment(_)));
    Ok(quote! { ::lazuli::view::spread(&__lazuli_r, &#var, vec![#(#sources),*], #skip)?; #refs })
}

fn is_component(e: &El) -> bool { e.name().to_string().rsplit("::").next().is_some_and(|s| s.starts_with(|c: char| c.is_ascii_uppercase())) }

/// (`web`: the limonite build's code, with templates; else the renderer calls)
struct Gen { n: usize, web: bool }
impl Gen {
    fn var(&mut self) -> syn::Ident { let v = format_ident!("__lazuli_e{}", self.n); self.n += 1; v }

    /// An element: its code, and the variable holding it (inserted into `parent` when there is one)
    fn element(&mut self, e: &El, parent: Option<&syn::Ident>) -> syn::Result<(TS, syn::Ident)> {
        let tag = e.name().to_string();
        let var = self.var();
        let mut out = quote! { let #var = __lazuli_r.createElement(#tag, None)?; };
        // a root: where the web build clones a template, so its key (a server's render writes it)
        if parent.is_none() { out.extend(quote! { ::lazuli::view::hydration_key(&__lazuli_r, &#var)?; }) }
        if has_spread(e) { out.extend(spread_call(e, &var)?) }
        for a in e.attributes().iter().filter(|_| !has_spread(e)) {
            let NodeAttribute::Attribute(a) = a else { unreachable!() };
            let key = a.key.to_string();
            if key == "platform" { continue }
            let is_event = key.starts_with("on:") || key.len() > 2 && key.starts_with("on") && key[2..].starts_with(|c: char| c.is_ascii_uppercase());
            if key == "ref" {
                let v = a.value().ok_or_else(|| syn::Error::new_spanned(&a.key, "view!: ref needs a function: ref={|el| ..}"))?;
                out.extend(quote! { ::lazuli::view::node_ref(&__lazuli_r, &#var, #v)?; });
                continue;
            }
            out.extend(match (a.value(), is_event) {
                (None, false) => quote! { ::lazuli::view::attr(&__lazuli_r, &#var, #key, true)?; },
                (None, true) => return Err(syn::Error::new_spanned(&a.key, "view!: an event prop needs a handler: on:click={move |e| ..}")),
                (Some(v), true) => quote! { ::lazuli::view::handler(&__lazuli_r, &#var, #key, #v)?; },
                (Some(v), false) => quote! { ::lazuli::view::attr(&__lazuli_r, &#var, #key, #v)?; },
            });
        }
        let kids: Vec<&Node> = e.children.iter().filter(|n| !matches!(n, Node::Comment(_))).collect();
        for (i, c) in kids.iter().enumerate() {
            // the same dynamic parts as the web's template has (a server's regions are where they are)
            let dynamic = matches!(c, Node::Block(_) | Node::Fragment(_)) || matches!(c, Node::Element(x) if is_component(x) || has_platform(x));
            if !dynamic { out.extend(self.child(c, &var)?); continue }
            let value = self.part(c)?;
            if i + 1 < kids.len() {
                // a part with anything after it is placed before a marker (an empty text node), so it keeps its place
                // when it changes
                let m = self.var();
                out.extend(quote! {
                    let #m = __lazuli_r.createTextNode("")?;
                    __lazuli_r.insertNode(&#var, &#m, &::lazuli::Value::undefined())?;
                    ::lazuli::view::insert_at(&__lazuli_r, &#var, #value, #m.clone())?;
                });
            } else {
                out.extend(quote! { ::lazuli::view::insert_at(&__lazuli_r, &#var, #value, ::lazuli::Value::null())?; });
            }
        }
        if let Some(p) = parent { out.extend(quote! { ::lazuli::view::child(&__lazuli_r, &#p, #var.clone())?; }) }
        Ok((out, var))
    }

    /// A component call: `Name(builder(Name).k(v)..children(..).build())`, untracked. The builder comes from `Name`'s
    /// signature (`lazuli::flow::Props`, generated by `#[component]`); each setter converts its value to the prop's
    /// type, and `build` is where a missing required prop is reported (at the tag's name).
    fn component(&mut self, e: &El) -> syn::Result<TS> {
        let name: syn::Path = syn::parse_str(&e.name().to_string()).map_err(|_| syn::Error::new_spanned(e.name(), "view!: a component's name must be a path"))?;
        let tag_span = first_span(e.name());
        // (the path re-spanned to the tag: errors about the component point at it)
        let name = respan(quote! { #name }, tag_span);
        let mut chain = TS::new();
        let mut seen: Vec<String> = vec![];
        let mut seen_prop = |key: &str, at: Span| -> syn::Result<()> {
            if seen.iter().any(|k| k == key) { return Err(syn::Error::new(at, format!("view!: the prop `{key}` is given twice"))) }
            seen.push(key.to_string());
            Ok(())
        };
        for a in e.attributes() {
            let NodeAttribute::Attribute(a) = a else { return Err(syn::Error::new_spanned(a, "view!: spread props are not supported yet")) };
            let span = first_span(&a.key);
            if a.key.to_string() == "platform" { continue }
            let k = a.key.to_string().replace(['-', ':'], "_");
            seen_prop(&k, span)?;
            let key = syn::parse_str::<syn::Ident>(&k).map(|i| syn::Ident::new(&i.to_string(), span)).unwrap_or_else(|_| syn::Ident::new_raw(&k, span));
            let v = match a.value() { Some(v) => quote! { #v }, None => quote! { true } };
            chain.extend(method_call(&key, v, span));
        }
        let kids: Vec<&Node> = e.children.iter().filter(|n| !matches!(n, Node::Comment(_))).collect();
        if !kids.is_empty() { seen_prop("children", tag_span)? }
        let children = syn::Ident::new("children", tag_span);
        match kids.as_slice() {
            [] => {}
            // one block: passed as it is (a render function for <For>, or anything the prop accepts)
            [Node::Block(b)] => chain.extend(method_call(&children, quote! { #b }, tag_span)),
            _ => { let body = self.fragment(&kids)?; chain.extend(method_call(&children, quote! { move || -> ::lazuli::R<::lazuli::Value> { let __lazuli_r = ::lazuli::view::renderer(); #body } }, tag_span)) }
        }
        let build = syn::Ident::new("build", tag_span);
        // (the builder call spanned at the tag too: the whole chain's span is then the tag, where a missing prop's
        // error points)
        let start = respan(quote! { ::lazuli::flow::builder }, tag_span);
        let build = method_call(&build, quote! {}, tag_span);
        let mut props = proc_macro2::Group::new(proc_macro2::Delimiter::Parenthesis, quote! { #start(#name) #chain #build });
        props.set_span(tag_span);
        Ok(quote! { ::lazuli::flow::component(|| #name #props) })
    }

    /// Several parts as one value (`Ok(fragment(vec![..]))`)
    fn fragment(&mut self, parts: &[&Node]) -> syn::Result<TS> {
        let mut code = TS::new();
        let mut vals = vec![];
        for p in parts {
            match p {
                Node::Element(e) if has_platform(e) => { let c = self.part(p)?; vals.push(quote! { #c? }) }
                Node::Element(e) if is_component(e) => { let c = self.component(e)?; vals.push(quote! { #c? }) }
                Node::Element(e) if self.web => { let b = self.web_root(e)?; vals.push(quote! { (|| -> ::lazuli::R<::lazuli::Value> { #b })()? }) }
                Node::Element(e) => { let (c, v) = self.element(e, None)?; code.extend(c); vals.push(quote! { #v }) }
                Node::Text(t) => { let s = t.value_string(); vals.push(quote! { ::lazuli::Value::with_eq(::std::string::String::from(#s)) }) }
                Node::Block(b) => vals.push(quote! { ::lazuli::flow::IntoView::into_view(#b)? }),
                Node::Fragment(f) => { let inner: Vec<&Node> = f.children.iter().collect(); let b = self.fragment(&inner)?; vals.push(quote! { (|| -> ::lazuli::R<::lazuli::Value> { #b })()? }) }
                Node::Comment(_) => {}
                other => return Err(syn::Error::new_spanned(other, "view!: not supported here yet")),
            }
        }
        Ok(quote! { #code Ok(::lazuli::flow::fragment(vec![#(#vals),*])) })
    }

    /// The web's body for one element root: the template, the walk to its dynamic parts, then those parts
    fn web_root(&mut self, e: &El) -> syn::Result<TS> {
        let root = self.var();
        let (mut html, mut walk, mut acts) = (String::new(), TS::new(), TS::new());
        self.web_el(e, &root, &mut html, &mut walk, &mut acts)?;
        Ok(quote! {
            ::lazuli::port::thread_local! { static __LAZULI_TEMPLATE: ::std::cell::OnceCell<::lazuli::Value> = const { ::std::cell::OnceCell::new() }; }
            let #root = ::lazuli::view::template(&__LAZULI_TEMPLATE, #html)?;
            #walk
            #acts
            Ok(#root)
        })
    }
    /// One element of a template: its HTML, the walk to the nodes its dynamic parts need (all lookups, done before any
    /// part changes the clone), and those parts
    fn web_el(&mut self, e: &El, var: &syn::Ident, html: &mut String, walk: &mut TS, acts: &mut TS) -> syn::Result<()> {
        let tag = e.name().to_string();
        html.push('<');
        html.push_str(&tag);
        // (with a spread, no attribute is in the template: every key goes through the spread, in order)
        if has_spread(e) { acts.extend(spread_call(e, var)?) }
        for a in e.attributes().iter().filter(|_| !has_spread(e)) {
            let NodeAttribute::Attribute(a) = a else { unreachable!() };
            let key = a.key.to_string();
            if key == "platform" { continue }
            if key == "ref" {
                let v = a.value().ok_or_else(|| syn::Error::new_spanned(&a.key, "view!: ref needs a function: ref={|el| ..}"))?;
                acts.extend(quote! { ::lazuli::view::node_ref(&__lazuli_r, &#var, #v)?; });
                continue;
            }
            match (is_event(&key), static_attr(a.value())) {
                (false, Some(None)) => { html.push(' '); html.push_str(&key) }
                (false, Some(Some(v))) => { html.push_str(&format!(" {key}=\"{}\"", esc_attr(&v))) }
                (true, _) => { let v = a.value().ok_or_else(|| syn::Error::new_spanned(&a.key, "view!: an event prop needs a handler: on:click={move |e| ..}"))?; acts.extend(quote! { ::lazuli::view::handler(&__lazuli_r, &#var, #key, #v)?; }) }
                (false, None) => { let v = a.value().unwrap(); acts.extend(quote! { ::lazuli::view::attr(&__lazuli_r, &#var, #key, #v)?; }) }
            }
        }
        html.push('>');
        if VOID.contains(&tag.as_str()) { return Ok(()) }
        // the template's child nodes, and where the walk has reached among them
        let kids: Vec<&Node> = e.children.iter().filter(|n| !matches!(n, Node::Comment(_))).collect();
        let mut index = 0usize; // template nodes so far
        let mut last_text = false;
        let mut at: Option<(usize, syn::Ident)> = None; // the last bound child: its index and variable
        let mut bind = |g: &mut Gen, walk: &mut TS, k: usize| -> syn::Ident {
            let mut cur = match at.take() {
                Some((i, v)) if i <= k => (i, v),
                _ => { let v = g.var(); walk.extend(quote! { let #v = ::lazuli::view::first_child(&#var); }); (0, v) }
            };
            while cur.0 < k { let v = g.var(); let p = &cur.1; walk.extend(quote! { let #v = ::lazuli::view::next_sibling(&#p); }); cur = (cur.0 + 1, v) }
            at = Some((cur.0, cur.1.clone()));
            cur.1
        };
        for (i, c) in kids.iter().enumerate() {
            match c {
                Node::Text(t) => {
                    if !last_text { index += 1 }
                    last_text = true;
                    html.push_str(&esc_text(&t.value_string()));
                }
                Node::Element(c) if !is_component(c) && !has_platform(c) => {
                    last_text = false;
                    let k = index;
                    index += 1;
                    if has_dynamic(c) {
                        let v = bind(self, walk, k);
                        self.web_el(c, &v, html, walk, acts)?;
                    } else {
                        // static all the way down: only its HTML
                        let mut no_walk = TS::new();
                        let mut no_acts = TS::new();
                        let v = self.var();
                        self.web_el(c, &v, html, &mut no_walk, &mut no_acts)?;
                    }
                }
                Node::Block(_) | Node::Element(_) | Node::Fragment(_) => {
                    let value = self.part(c)?;
                    // a part with anything after it is placed before a marker (`<!>`), so it keeps its place when it
                    // changes; the last part is appended
                    let marker = if i + 1 < kids.len() {
                        html.push_str("<!>");
                        last_text = false;
                        let k = index;
                        index += 1;
                        let m = bind(self, walk, k);
                        quote! { #m.clone() }
                    } else { quote! { ::lazuli::Value::null() } };
                    acts.extend(quote! { ::lazuli::view::insert_at(&__lazuli_r, &#var, #value, #marker)?; });
                }
                other => return Err(syn::Error::new_spanned(other, "view!: not supported here yet")),
            }
        }
        html.push_str(&format!("</{tag}>"));
        Ok(())
    }

    /// A dynamic part's value: a `{block}`, a component, a fragment
    fn part(&mut self, c: &Node) -> syn::Result<TS> {
        if let Node::Element(e) = c { if let Some(p) = platform_of(e)? { return self.platform_part(e, p) } }
        Ok(match c {
            Node::Block(b) => quote! { #b },
            Node::Element(c) => self.component(c)?,
            Node::Fragment(f) => { let inner: Vec<&Node> = f.children.iter().collect(); let b = self.fragment(&inner)?; quote! { (|| -> ::lazuli::R<::lazuli::Value> { #b })() } }
            _ => unreachable!(),
        })
    }

    /// An element or component with `platform="..."`: itself on those platforms, nothing on the others (its code is
    /// not compiled there)
    fn platform_part(&mut self, e: &El, p: TS) -> syn::Result<TS> {
        let inner = if is_component(e) { self.component(e)? }
            else if self.web { let b = self.web_root(e)?; quote! { (|| -> ::lazuli::R<::lazuli::Value> { #b })() } }
            else { let (code, var) = self.element(e, None)?; quote! { (|| -> ::lazuli::R<::lazuli::Value> { let __lazuli_r = ::lazuli::view::renderer(); #code Ok(#var) })() } };
        Ok(quote! {{
            #[allow(unexpected_cfgs)]
            #[cfg(#p)]
            let __lazuli_v: ::lazuli::R<::lazuli::Value> = #inner;
            #[allow(unexpected_cfgs)]
            #[cfg(not(#p))]
            let __lazuli_v: ::lazuli::R<::lazuli::Value> = Ok(::lazuli::Value::undefined());
            __lazuli_v
        }})
    }

    fn child(&mut self, c: &Node, parent: &syn::Ident) -> syn::Result<TS> {
        Ok(match c {
            Node::Element(e) if is_component(e) => { let call = self.component(e)?; quote! { ::lazuli::view::child(&__lazuli_r, &#parent, #call)?; } }
            Node::Element(e) => self.element(e, Some(parent))?.0,
            Node::Text(t) => { let s = t.value_string(); quote! { ::lazuli::view::child(&__lazuli_r, &#parent, #s)?; } }
            Node::Block(b) => quote! { ::lazuli::view::child(&__lazuli_r, &#parent, #b)?; },
            Node::Fragment(f) => { let mut out = TS::new(); for c in &f.children { out.extend(self.child(c, parent)?) } out }
            Node::Comment(_) => quote! {},
            other => return Err(syn::Error::new_spanned(other, "view!: not supported here yet")),
        })
    }
}

/// `routes! { .. }`: an app's route tree, as Solid 2.0's `createRouter({ routes })` config, giving `routes()`, the
/// `Router` component and a typed `paths` module (`routes.rs`; lazuli-router re-exports it)
#[proc_macro]
pub fn routes(input: TokenStream) -> TokenStream { routes::routes(input.into()).unwrap_or_else(|e| e.to_compile_error()).into() }
