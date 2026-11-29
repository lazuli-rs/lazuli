//! `routes!`: the route tree, once, as Solid 2.0's `createRouter({ routes })` config. It gives
//!
//! * `routes()`: Solid's route definitions (`lazuli_router::types::RouteDefinition`);
//! * `Router`: a component, the app's router (made once, `lazuli_router::app::mount`) rendering the tree;
//! * `paths`: a module of typed constructors (Solid's `Router.paths`), and a params struct per route with params.
//!
//! ```text
//! routes! {
//!     config: RouterConfig { base: Some("/app".into()), ..Default::default() },   // optional
//!     Layout {                                       // the root layout (optional): props.children is the outlet
//!         "/" => Home,
//!         "/todos/:id" (id: int) => lazy!(TodoPage), // a filter: `int` types the param as i64
//!         "/users/:id" => UserLayout {               // a layout: its children are under its path
//!             "/" => Overview,
//!             "/settings" => Settings,
//!         },
//!         #[platform("handheld")] "/scanner" => Scanner,
//!         #[when(|| supports(Capability::Bluetooth))] #[fallback(NoBluetooth)] "/devices" => lazy!(Devices),
//!         #[not_found] "/*rest" => NotFound,
//!     }
//! }
//! ```
//!
//! Paths: a static segment is a function (`paths::about()`); one followed only by params takes them
//! (`paths::todos(3)`); a param elsewhere is a method named after it (`paths::limonite().crates().crate_("port")`).
//! A node is a link's `href` and a `navigate` target. Routes with optional segments get no path constructor.
use proc_macro2::{Span, TokenStream as TS};
use quote::{format_ident, quote};
use syn::parse::{Parse, ParseStream};
use syn::{braced, parenthesized, Attribute, Expr, Ident, LitStr, Token};

enum Comp { Path(syn::Path), Macro(syn::Macro), Expr(Expr) }
impl Parse for Comp {
    fn parse(input: ParseStream) -> syn::Result<Comp> {
        if input.peek(syn::token::Paren) { let c; parenthesized!(c in input); return Ok(Comp::Expr(c.parse()?)) }
        let path: syn::Path = input.parse()?;
        if input.peek(Token![!]) {
            let bang_token: Token![!] = input.parse()?;
            let c;
            let paren = parenthesized!(c in input);
            return Ok(Comp::Macro(syn::Macro { path, bang_token, delimiter: syn::MacroDelimiter::Paren(paren), tokens: c.parse()? }));
        }
        Ok(Comp::Path(path))
    }
}
impl Comp {
    fn tokens(&self) -> TS {
        match self {
            Comp::Path(p) => quote! { ::lazuli_router::app::component_of(#p) },
            Comp::Macro(m) => quote! { ::lazuli_router::app::component_of(#m) },
            Comp::Expr(e) => quote! { ::lazuli_router::app::component_of(#e) },
        }
    }
}

enum Filter { Int, Expr(Expr) }
struct Entry {
    platform: Option<LitStr>,
    not_found: bool,
    when: Option<Expr>,
    fallback: Option<Comp>,
    preload: Option<Expr>,
    info: Option<Expr>,
    path: Option<LitStr>,
    name: Option<Ident>,
    filters: Vec<(Ident, Filter)>,
    comp: Option<Comp>,
    children: Vec<Entry>,
}
fn entries(input: ParseStream) -> syn::Result<Vec<Entry>> {
    let mut v = vec![];
    while !input.is_empty() {
        v.push(input.parse()?);
        if input.peek(Token![,]) { input.parse::<Token![,]>()?; }
    }
    Ok(v)
}
impl Parse for Entry {
    fn parse(input: ParseStream) -> syn::Result<Entry> {
        let attrs = Attribute::parse_outer(input)?;
        let mut e = Entry { platform: None, not_found: false, when: None, fallback: None, preload: None, info: None, path: None, name: None, filters: vec![], comp: None, children: vec![] };
        for a in attrs {
            let k = a.path().get_ident().map(|i| i.to_string()).unwrap_or_default();
            match k.as_str() {
                "platform" => e.platform = Some(a.parse_args()?),
                "not_found" => e.not_found = true,
                "when" => e.when = Some(a.parse_args()?),
                "fallback" => e.fallback = Some(a.parse_args()?),
                "preload" => e.preload = Some(a.parse_args()?),
                "info" => e.info = Some(a.parse_args()?),
                _ => return Err(syn::Error::new_spanned(a, "routes!: a route takes #[platform(\"..\")], #[not_found], #[when(cond)], #[fallback(Component)], #[preload(f)] or #[info(value)]")),
            }
        }
        if e.not_found && e.info.is_some() { return Err(syn::Error::new(Span::call_site(), "routes!: #[not_found] is the route's info; it can't have #[info] too")) }
        if e.fallback.is_some() && e.when.is_none() { return Err(syn::Error::new(Span::call_site(), "routes!: #[fallback] goes with #[when(cond)]")) }
        if input.peek(LitStr) {
            e.path = Some(input.parse()?);
            if input.peek(Token![as]) { input.parse::<Token![as]>()?; e.name = Some(input.parse()?); }
            if input.peek(syn::token::Paren) {
                let c; parenthesized!(c in input);
                while !c.is_empty() {
                    let name: Ident = c.parse()?;
                    c.parse::<Token![:]>()?;
                    let f: Expr = c.parse()?;
                    let f = if matches!(&f, Expr::Path(p) if p.path.is_ident("int")) { Filter::Int } else { Filter::Expr(f) };
                    e.filters.push((name, f));
                    if c.peek(Token![,]) { c.parse::<Token![,]>()?; }
                }
            }
            if input.peek(Token![=>]) { input.parse::<Token![=>]>()?; e.comp = Some(input.parse()?); }
        } else {
            // a pathless layout: `Component { .. }`
            e.comp = Some(input.parse()?);
            if !input.peek(syn::token::Brace) { return Err(input.error("routes!: a route is `\"/path\" => Component`, or a layout `Component { routes.. }`")) }
        }
        if input.peek(syn::token::Brace) { let c; braced!(c in input); e.children = entries(&c)?; }
        if e.comp.is_none() && e.children.is_empty() { return Err(syn::Error::new(e.path.as_ref().map(|p| p.span()).unwrap_or_else(Span::call_site), "routes!: a route needs a component (`=> Page`) or child routes")) }
        Ok(e)
    }
}

struct Routes { config: Option<Expr>, layout: Option<Comp>, entries: Vec<Entry> }
impl Parse for Routes {
    fn parse(input: ParseStream) -> syn::Result<Routes> {
        let mut config = None;
        if input.peek(Ident) && input.peek2(Token![:]) && !input.peek2(Token![::]) {
            let k: Ident = input.parse()?;
            if k != "config" { return Err(syn::Error::new_spanned(k, "routes!: the only option is `config: RouterConfig { .. }`")) }
            input.parse::<Token![:]>()?;
            config = Some(input.parse()?);
            input.parse::<Token![,]>()?;
        }
        let mut entries = entries(input)?;
        // one block without a path at the top: the root layout (Solid's `<Router>{props => <Layout ..>}</Router>`)
        let mut layout = None;
        if entries.len() == 1 && entries[0].path.is_none() && entries[0].platform.is_none() && entries[0].when.is_none() {
            let e = entries.remove(0);
            layout = e.comp;
            entries = e.children;
        }
        Ok(Routes { config, layout, entries })
    }
}

// ---- routes()

fn platform_cfg(p: &Option<LitStr>) -> syn::Result<TS> {
    match p {
        None => Ok(quote! {}),
        Some(l) => { let pred = crate::platform::predicate(&l.value(), l.span())?; Ok(quote! { #[allow(unexpected_cfgs)] #[cfg(#pred)] }) }
    }
}
fn definitions(es: &[Entry]) -> syn::Result<TS> {
    let mut pushes = vec![];
    for e in es {
        let path = match &e.path { Some(p) => quote! { ::std::option::Option::Some(#p) }, None => quote! { ::std::option::Option::None } };
        let filters = if e.filters.is_empty() { quote! { ::std::option::Option::None } } else {
            let fs = e.filters.iter().map(|(n, f)| {
                let n = n.to_string();
                let f = match f { Filter::Int => quote! { ::lazuli_router::paths::int() }, Filter::Expr(x) => quote! { ::lazuli_router::app::filter(#x) } };
                quote! { m.set(#n.to_string(), #f); }
            });
            quote! { ::std::option::Option::Some({ let m = ::lazuli_router::__port::Map::new(); #(#fs)* m }) }
        };
        let comp = match &e.comp {
            None => quote! { ::std::option::Option::None },
            Some(c) => {
                let c = c.tokens();
                match (&e.when, &e.fallback) {
                    (Some(w), Some(f)) => { let f = f.tokens(); quote! { ::std::option::Option::Some(::lazuli_router::app::when(::std::rc::Rc::new(#w), #c, #f)) } }
                    _ => quote! { ::std::option::Option::Some(#c) },
                }
            }
        };
        let children = definitions(&e.children)?;
        let preload = match &e.preload { Some(p) => quote! { ::std::option::Option::Some(::lazuli_router::app::preload_of(#p)) }, None => quote! { ::std::option::Option::None } };
        let info = if e.not_found { quote! { ::lazuli_router::app::not_found_info() } } else { match &e.info { Some(i) => quote! { ::std::option::Option::Some(::lazuli_router::__port::Value::new(#i)) }, None => quote! { ::std::option::Option::None } } };
        let def = quote! { ::lazuli_router::app::route(#path, #filters, #comp, #children, #preload, #info) };
        let cfg = platform_cfg(&e.platform)?;
        // `#[when]` without a fallback: the route is there only while the condition holds when the router is made
        let push = match (&e.when, &e.fallback) {
            (Some(w), None) => quote! { if (#w)() { v.push(#def); } },
            _ => quote! { v.push(#def); },
        };
        pushes.push(quote! { #cfg { #push } });
    }
    Ok(quote! { { #[allow(unused_mut)] let mut v: ::std::vec::Vec<::lazuli_router::types::RouteDefinition> = ::std::vec::Vec::new(); #(#pushes)* v } })
}

// ---- paths

#[derive(Clone)]
enum Seg { Static(String), Param { name: String, int: bool } }
struct Node { seg: Option<Seg>, end: bool, children: Vec<Node>, platform: Option<LitStr>, name: Option<Ident> }
fn segs(p: &str) -> Option<Vec<String>> {
    if p.contains('?') { return None }
    Some(p.split('/').filter(|s| !s.is_empty()).map(String::from).collect())
}
fn insert(n: &mut Node, path: &[Seg], platform: &Option<LitStr>, name: &Option<Ident>) {
    let Some((first, rest)) = path.split_first() else { n.end = true; if n.name.is_none() { n.name = name.clone() } return };
    let same = |s: &Seg| match (s, first) { (Seg::Static(a), Seg::Static(b)) => a == b, (Seg::Param { name: a, .. }, Seg::Param { name: b, .. }) => a == b, _ => false };
    let i = match n.children.iter().position(|c| c.seg.as_ref().is_some_and(same)) {
        Some(i) => i,
        None => { n.children.push(Node { seg: Some(first.clone()), end: false, children: vec![], platform: platform.clone(), name: None }); n.children.len() - 1 }
    };
    // (a node shared by routes of several platforms is in every build: only one route's platform narrows it)
    if n.children[i].platform.as_ref().map(|p| p.value()) != platform.as_ref().map(|p| p.value()) { n.children[i].platform = None }
    insert(&mut n.children[i], rest, platform, name);
}
fn collect(root: &mut Node, es: &[Entry], base: &[Seg], ints: &[String], platform: &Option<LitStr>, params: &mut Vec<(Vec<Seg>, Option<Ident>, Option<LitStr>)>) {
    for e in es {
        let mut ints: Vec<String> = ints.to_vec();
        ints.extend(e.filters.iter().filter(|(_, f)| matches!(f, Filter::Int)).map(|(n, _)| n.to_string()));
        let platform = e.platform.clone().or(platform.clone());
        let here: Option<Vec<Seg>> = match &e.path {
            None => Some(base.to_vec()),
            Some(p) => segs(&p.value()).map(|ss| {
                let mut v = base.to_vec();
                for s in ss {
                    if let Some(n) = s.strip_prefix(':') { v.push(Seg::Param { name: n.into(), int: ints.contains(&n.to_string()) }) }
                    else if let Some(n) = s.strip_prefix('*') { if !n.is_empty() { v.push(Seg::Param { name: n.into(), int: false }) } }
                    else { v.push(Seg::Static(s)) }
                }
                v
            }),
        };
        let Some(here) = here else { continue };
        let leaf = e.children.is_empty() || e.comp.is_some();
        if e.path.is_some() && leaf {
            insert(root, &here, &platform, &e.name);
            if here.iter().any(|s| matches!(s, Seg::Param { .. })) { params.push((here.clone(), e.name.clone(), platform.clone())) }
        }
        collect(root, &e.children, &here, &ints, &platform, params);
    }
}
fn ident(s: &str) -> Ident {
    let s: String = s.chars().map(|c| if c.is_alphanumeric() || c == '_' { c } else { '_' }).collect();
    let s = if s.starts_with(|c: char| c.is_ascii_digit()) { format!("_{s}") } else { s };
    match s.as_str() {
        "crate" | "self" | "super" | "Self" => format_ident!("{}_", s),
        _ if syn::parse_str::<Ident>(&s).is_err() => Ident::new_raw(&s, Span::call_site()),
        _ => Ident::new(&s, Span::call_site()),
    }
}
fn pascal(parts: &[String]) -> String {
    let mut out = String::new();
    for p in parts { for w in p.split(|c: char| !c.is_alphanumeric()) { let mut cs = w.chars(); if let Some(f) = cs.next() { out.extend(f.to_uppercase()); out.push_str(cs.as_str()) } } }
    if out.is_empty() { "Root".into() } else { out }
}
fn seg_name(s: &Seg) -> String { match s { Seg::Static(s) => s.clone(), Seg::Param { name, .. } => name.clone() } }
fn arg_ty(s: &Seg) -> TS { match s { Seg::Param { int: true, .. } => quote! { i64 }, _ => quote! { impl ::std::fmt::Display } } }

/// a node's struct, and (recursively) its children's; `structs` gets each, `name` is this node's
fn node_structs(n: &Node, trail: &[String], structs: &mut Vec<TS>) -> syn::Result<Ident> {
    let name = format_ident!("{}", pascal(trail));
    let mut methods = vec![];
    for c in &n.children {
        let mut t = trail.to_vec();
        t.push(seg_name(c.seg.as_ref().unwrap()));
        let cn = node_structs(c, &t, structs)?;
        methods.push(step(c, &cn, quote! { self.0 }, trail.is_empty(), trail)?);
    }
    let cfg = platform_cfg(&n.platform)?;
    let (fns, meths): (Vec<_>, Vec<_>) = methods.into_iter().unzip();
    if trail.is_empty() {
        structs.push(quote! {
            /// the router's root path (`paths()` in Solid)
            pub fn root() -> #name { #name(::lazuli_router::app::paths_root()) }
            #(#fns)*
        });
    }
    structs.push(quote! {
        #cfg
        #[derive(Clone)]
        pub struct #name(pub ::lazuli_router::paths::Path);
        #cfg
        ::lazuli_router::__path_node!(#name);
        #cfg
        impl #name { #(#meths)* }
    });
    Ok(name)
}
/// The constructor of child `c` (struct `cn`): a function at the top (`at_root`), a method below. A static segment
/// followed only by params takes them (Solid's call); a param elsewhere is a method named after it.
fn step(c: &Node, cn: &Ident, from: TS, at_root: bool, trail: &[String]) -> syn::Result<(TS, TS)> {
    let seg = c.seg.as_ref().unwrap();
    let cfg = platform_cfg(&c.platform)?;
    let base = if at_root { quote! { ::lazuli_router::app::paths_root() } } else { from };
    let (fname, args, body, ret) = match seg {
        Seg::Static(s) => {
            // collapse a chain of params: the static isn't a route end, and each node has one child, a param
            let mut chain = vec![];
            let mut at = c;
            while !at.end && at.children.len() == 1 && matches!(at.children[0].seg, Some(Seg::Param { .. })) { at = &at.children[0]; chain.push(at) }
            let fname = c.name.clone().unwrap_or_else(|| ident(s));
            if chain.is_empty() {
                (fname, vec![], quote! { #cn(#base.segment(#s)) }, cn.clone())
            } else {
                let mut t = trail.to_vec();
                t.push(s.clone());
                for p in &chain { t.push(seg_name(p.seg.as_ref().unwrap())) }
                let last = format_ident!("{}", pascal(&t));
                let args: Vec<(Ident, TS)> = chain.iter().map(|p| { let s = p.seg.as_ref().unwrap(); (ident(&seg_name(s)), arg_ty(s)) }).collect();
                let name = chain.last().unwrap().name.clone().unwrap_or(fname);
                let binds: Vec<TS> = args.iter().map(|(a, _)| quote! { .param(#a) }).collect();
                let body = quote! { #last(#base.segment(#s) #(#binds)*) };
                (name, args, body, last)
            }
        }
        Seg::Param { name, .. } => { let a = ident(name); let ty = arg_ty(seg); (c.name.clone().unwrap_or_else(|| a.clone()), vec![(a.clone(), ty)], quote! { #cn(#base.param(#a)) }, cn.clone()) }
    };
    let params = args.iter().map(|(a, t)| quote! { #a: #t }).collect::<Vec<_>>();
    Ok((
        quote! { #cfg pub fn #fname(#(#params),*) -> #ret { #body } },
        quote! { #cfg pub fn #fname(&self, #(#params),*) -> #ret { #body } },
    ))
}

/// the params structs: one per route with params
fn params_structs(params: &[(Vec<Seg>, Option<Ident>, Option<LitStr>)]) -> syn::Result<Vec<TS>> {
    let mut out = vec![];
    let mut seen: Vec<String> = vec![];
    for (path, name, platform) in params {
        let statics: Vec<String> = path.iter().filter_map(|s| if let Seg::Static(s) = s { Some(s.clone()) } else { None }).collect();
        let mut n = match name { Some(n) => pascal(&[n.to_string()]), None => pascal(&statics) } + "Params";
        if seen.contains(&n) { let mut i = 2; while seen.contains(&format!("{n}{i}")) { i += 1 } n = format!("{n}{i}") }
        seen.push(n.clone());
        let sname = format_ident!("{}", n);
        let cfg = platform_cfg(platform)?;
        let fields = path.iter().filter_map(|s| if let Seg::Param { name, int } = s { Some((name.clone(), *int)) } else { None }).collect::<Vec<_>>();
        let decls = fields.iter().map(|(f, int)| { let i = ident(f); if *int { quote! { pub #i: i64 } } else { quote! { pub #i: ::std::string::String } } });
        let reads = fields.iter().map(|(f, int)| { let i = ident(f); if *int { quote! { #i: ::lazuli_router::app::param_int(p, #f)? } } else { quote! { #i: ::lazuli_router::app::param_text(p, #f)? } } });
        out.push(quote! {
            #cfg
            /// this route's params (`lazuli_router::app::use_params::<Self>()`)
            #[derive(Clone, Debug, PartialEq)]
            pub struct #sname { #(#decls),* }
            #cfg
            impl ::lazuli_router::app::RouteParams for #sname {
                fn from_params(p: &::lazuli_router::__port::Object) -> ::lazuli_router::__lazuli::R<Self> { ::std::result::Result::Ok(#sname { #(#reads),* }) }
            }
        });
    }
    Ok(out)
}

pub fn routes(input: TS) -> syn::Result<TS> {
    let r: Routes = syn::parse2(input)?;
    let defs = definitions(&r.entries)?;
    let config = match &r.config { Some(c) => quote! { || #c }, None => quote! { ::std::default::Default::default } };
    let layout = match &r.layout { Some(l) => { let l = l.tokens(); quote! { ::std::option::Option::Some(#l) } } None => quote! { ::std::option::Option::None } };
    let mut root = Node { seg: None, end: false, children: vec![], platform: None, name: None };
    let mut params = vec![];
    collect(&mut root, &r.entries, &[], &[], &None, &mut params);
    let mut structs = vec![];
    node_structs(&root, &[], &mut structs)?;
    let params = params_structs(&params)?;
    Ok(quote! {
        /// The route tree as Solid's route definitions
        pub fn routes() -> ::std::vec::Vec<::lazuli_router::types::RouteDefinition> { #defs }
        /// The app's router: its routes in their layout
        #[allow(non_snake_case)]
        #[::lazuli::component]
        pub fn Router() -> ::lazuli::R<::lazuli::Value> { ::lazuli_router::app::mount(#config, routes, #layout) }
        /// The routes' typed paths (Solid's `Router.paths`): each a link's `href` and a `navigate` target
        #[allow(non_snake_case, non_camel_case_types, dead_code)]
        pub mod paths {
            #(#structs)*
            #(#params)*
        }
    })
}
