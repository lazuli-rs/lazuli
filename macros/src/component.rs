//! `#[component]` and `#[derive(Props)]`: a component's props type and its typestate builder, which `view!` drives.
//!
//! ```text
//! #[component]
//! pub fn Badge(label: String, #[prop(optional)] note: Option<String>, children: Children) -> R<Value> { .. }
//! ```
//!
//! becomes `pub struct BadgeProps { label, note, children }`, a builder for it, and `pub fn Badge(p: BadgeProps)`
//! with the body unchanged (the parameters are bound from `p`). `view!` writes `<Badge label="x">..</Badge>` as
//! `Badge(builder(Badge).label("x").children(..).build())`: the props type is found from `Badge`'s signature
//! (`lazuli::flow::Props`), each setter converts its value to the field's type (`lazuli::flow::IntoProp`).
//!
//! * A required prop is a type parameter of the builder: `Unset` until its setter runs, `Set<T>` after. `build` asks
//!   each one to be `Set` through a trait of its own whose `#[diagnostic::on_unimplemented]` names the prop, so a
//!   missing one is a compile error reading "`<Badge>` is missing the required prop `label`" at the tag.
//! * Optional props are plain fields of the builder: `#[prop(optional)]` (an `Option<T>`: `None` when absent, the
//!   setter takes a `T`; any other type: its `Default`), `#[prop(default = expr)]`. `children: Option<..>` is
//!   optional without the attribute; `children` of any other type is required.
//! * Generic components keep their generics on the props type and the builder, so `T` is inferred from the values.
use proc_macro2::TokenStream as TS;
use quote::{format_ident, quote};

enum Kind {
    /// a type parameter of the builder (`Unset` / `Set<T>`), checked by `build`
    Required,
    /// `#[prop(optional)]` on `Option<T>`: the setter takes a `T`
    OptionalSome(syn::Type),
    /// `#[prop(optional)]` on another type: its `Default` when absent
    OptionalDefault,
    /// `#[prop(default = expr)]`
    Default(syn::Expr),
}

struct Field { attrs: Vec<syn::Attribute>, ident: syn::Ident, mutability: Option<syn::Token![mut]>, ty: syn::Type, kind: Kind }

/// `Option<T>` (as written: `Option`, `std::option::Option`, ..): its `T`
fn option_inner(ty: &syn::Type) -> Option<syn::Type> {
    let syn::Type::Path(p) = ty else { return None };
    if p.qself.is_some() { return None }
    let last = p.path.segments.last()?;
    if last.ident != "Option" { return None }
    let syn::PathArguments::AngleBracketed(a) = &last.arguments else { return None };
    match a.args.first() { Some(syn::GenericArgument::Type(t)) if a.args.len() == 1 => Some(t.clone()), _ => None }
}

/// A field's kind from its `#[prop(..)]` attributes (removed from `attrs`)
fn field_kind(ident: &syn::Ident, ty: &syn::Type, attrs: &mut Vec<syn::Attribute>) -> syn::Result<Kind> {
    let mut kind = None;
    let mut err = None;
    attrs.retain(|a| {
        if !a.path().is_ident("prop") { return true }
        let r = a.parse_nested_meta(|m| {
            if kind.is_some() { return Err(m.error("lazuli: one of `optional` or `default = ..` per prop")) }
            if m.path.is_ident("optional") {
                kind = Some(match option_inner(ty) { Some(t) => Kind::OptionalSome(t), None => Kind::OptionalDefault });
                Ok(())
            } else if m.path.is_ident("default") {
                kind = Some(Kind::Default(m.value()?.parse()?));
                Ok(())
            } else {
                Err(m.error("lazuli: unknown prop option; expected `optional` or `default = expr`"))
            }
        });
        if let Err(e) = r { err.get_or_insert(e); }
        false
    });
    if let Some(e) = err { return Err(e) }
    Ok(match kind {
        Some(k) => k,
        // `children: Option<Children>`: optional, `None` without markup between the tags
        None if ident == "children" => match option_inner(ty) { Some(t) => Kind::OptionalSome(t), None => Kind::Required },
        None => Kind::Required,
    })
}

/// `#[component] fn Name(a: A, #[prop(..)] b: B, ..) -> R<Value> { body }`
pub fn component(attr: TS, item: TS) -> syn::Result<TS> {
    if !attr.is_empty() { return Err(syn::Error::new_spanned(attr, "lazuli: #[component] takes no arguments")) }
    let f: syn::ItemFn = syn::parse2(item)?;
    let sig = &f.sig;
    if let Some(a) = &sig.asyncness { return Err(syn::Error::new_spanned(a, "lazuli: a component cannot be async")) }
    let name = &sig.ident;
    let props = format_ident!("{}Props", name);
    let mut fields = vec![];
    for arg in &sig.inputs {
        let syn::FnArg::Typed(pt) = arg else { return Err(syn::Error::new_spanned(arg, "lazuli: a component is a free function, not a method")) };
        let syn::Pat::Ident(pi) = &*pt.pat else { return Err(syn::Error::new_spanned(&pt.pat, "lazuli: a component's parameters are plain names (each is a prop)")) };
        if pi.by_ref.is_some() || pi.subpat.is_some() { return Err(syn::Error::new_spanned(&pt.pat, "lazuli: a component's parameters are plain names (each is a prop)")) }
        if let syn::Type::ImplTrait(_) = &*pt.ty { return Err(syn::Error::new_spanned(&pt.ty, "lazuli: a prop cannot be `impl Trait`; use a generic parameter or a boxed type (`Rc<dyn Fn(..)>`)")) }
        let mut attrs = pt.attrs.clone();
        let kind = field_kind(&pi.ident, &pt.ty, &mut attrs)?;
        fields.push(Field { attrs, ident: pi.ident.clone(), mutability: pi.mutability, ty: (*pt.ty).clone(), kind });
    }
    let vis = &f.vis;
    let generics = &sig.generics;
    let (_, ty_generics, where_clause) = generics.split_for_impl();
    let phantom = phantom_field(generics);
    let field_defs = fields.iter().map(|x| { let (attrs, i, t) = (&x.attrs, &x.ident, &x.ty); quote! { #(#attrs)* #vis #i: #t } });
    let doc = format!("The props of [`{name}`], generated by `#[component]` (`view!` builds them; each field is one of `{name}`'s parameters)");
    let props_struct = quote! {
        #[doc = #doc]
        #[allow(non_camel_case_types)]
        #vis struct #props #generics #where_clause { #(#field_defs,)* #phantom }
    };
    let builder = builder(&name.to_string(), vis, &props, generics, &fields);
    let binds = fields.iter().map(|x| { let (m, i) = (&x.mutability, &x.ident); quote! { #m #i } });
    let (attrs, output, stmts) = (&f.attrs, &sig.output, &f.block.stmts);
    let (fn_token, constness, unsafety, abi) = (&sig.fn_token, &sig.constness, &sig.unsafety, &sig.abi);
    Ok(quote! {
        #props_struct
        #builder
        #(#attrs)*
        #[allow(non_snake_case)]
        #vis #constness #unsafety #abi #fn_token #name #generics (__lazuli_props: #props #ty_generics) #output #where_clause {
            let #props { #(#binds,)* .. } = __lazuli_props;
            // (the body's statements as written: a nested block would be "unnecessary braces" to the lint)
            #(#stmts)*
        }
    })
}

/// `#[derive(Props)] struct CardProps { title: String, #[prop(optional)] note: Option<String>, .. }`: the builder
/// for a hand-written props struct (`fn Card(p: CardProps) -> R<Value>`)
pub fn derive_props(item: TS) -> syn::Result<TS> {
    let s: syn::DeriveInput = syn::parse2(item)?;
    let syn::Data::Struct(syn::DataStruct { fields: syn::Fields::Named(named), .. }) = &s.data else {
        return Err(syn::Error::new_spanned(&s.ident, "lazuli: #[derive(Props)] is for a struct with named fields"));
    };
    let mut fields = vec![];
    for f in &named.named {
        let mut attrs = f.attrs.clone();
        let ident = f.ident.clone().unwrap();
        let kind = field_kind(&ident, &f.ty, &mut attrs)?;
        fields.push(Field { attrs: vec![], ident, mutability: None, ty: f.ty.clone(), kind });
    }
    let name = s.ident.to_string();
    let component = name.strip_suffix("Props").filter(|n| !n.is_empty()).unwrap_or(&name).to_string();
    // (a hand-written struct has no phantom field: its generics are used by its fields)
    Ok(builder_with(&component, &s.vis, &s.ident, &s.generics, &fields, false))
}

/// `__lazuli_phantom: PhantomData<..>` when the component has generics (a parameter only the return type uses)
fn phantom_field(g: &syn::Generics) -> TS {
    let tys: Vec<TS> = g.params.iter().filter_map(|p| match p {
        syn::GenericParam::Type(t) => { let i = &t.ident; Some(quote! { #i }) }
        syn::GenericParam::Lifetime(l) => { let l = &l.lifetime; Some(quote! { &#l () }) }
        syn::GenericParam::Const(_) => None,
    }).collect();
    if tys.is_empty() { return quote! {} }
    quote! { #[doc(hidden)] pub __lazuli_phantom: ::core::marker::PhantomData<fn() -> (#(#tys,)*)> }
}

fn builder(component: &str, vis: &syn::Visibility, props: &syn::Ident, generics: &syn::Generics, fields: &[Field]) -> TS {
    let has_phantom = generics.params.iter().any(|p| !matches!(p, syn::GenericParam::Const(_)));
    builder_with(component, vis, props, generics, fields, has_phantom)
}

/// The builder: `PropsBuilder<G.., S0, S1, ..>` (one state per required prop), its setters and `build`, the `Props`
/// impl, and the trait per required prop that names it when it is missing
fn builder_with(component: &str, vis: &syn::Visibility, props: &syn::Ident, generics: &syn::Generics, fields: &[Field], has_phantom: bool) -> TS {
    let bname = format_ident!("{}Builder", props);
    let flow = quote! { ::lazuli::flow };
    // the component's own generic parameters (declared with their bounds) and as arguments
    let params: Vec<TS> = generics.params.iter().map(|p| quote! { #p }).collect();
    let args: Vec<TS> = generics.params.iter().map(|p| match p {
        syn::GenericParam::Type(t) => { let i = &t.ident; quote! { #i } }
        syn::GenericParam::Lifetime(l) => { let l = &l.lifetime; quote! { #l } }
        syn::GenericParam::Const(c) => { let i = &c.ident; quote! { #i } }
    }).collect();
    let preds: Vec<TS> = generics.where_clause.as_ref().map(|w| w.predicates.iter().map(|p| quote! { #p }).collect()).unwrap_or_default();
    let (_, props_args, _) = generics.split_for_impl();
    // a required prop's state parameter is named after it, so the builder's type in messages lists the required
    // props (`BadgePropsBuilder<label, children>`), unless the name could stand for another type
    let taken: Vec<String> = generics.params.iter().filter_map(|p| match p { syn::GenericParam::Type(t) => Some(t.ident.to_string()), _ => None }).collect();
    const PRIMITIVES: &[&str] = &["bool", "char", "str", "u8", "u16", "u32", "u64", "u128", "usize", "i8", "i16", "i32", "i64", "i128", "isize", "f32", "f64", "Self"];
    let state = |i: usize| {
        let n = fields[i].ident.to_string();
        if n.starts_with("r#") || PRIMITIVES.contains(&n.as_str()) || taken.contains(&n) || n.starts_with(|c: char| c.is_ascii_uppercase()) { format_ident!("__LazuliS{}", i) } else { format_ident!("{}", n) }
    };
    let is_req = |f: &Field| matches!(f.kind, Kind::Required);
    // the builder's type arguments with each required prop's state: `keep` (its parameter), or a given type
    let bargs = |subst: &dyn Fn(usize) -> Option<TS>| -> TS {
        let st = fields.iter().enumerate().filter(|(_, f)| is_req(f)).map(|(i, _)| subst(i).unwrap_or_else(|| { let s = state(i); quote! { #s } }));
        quote! { #bname<#(#args,)* #(#st,)*> }
    };
    let states: Vec<syn::Ident> = fields.iter().enumerate().filter(|(_, f)| is_req(f)).map(|(i, _)| state(i)).collect();
    // its fields: a required prop's state, an optional prop's value so far
    let bfields: Vec<TS> = fields.iter().enumerate().map(|(i, f)| {
        let id = &f.ident;
        match &f.kind {
            Kind::Required => { let s = state(i); quote! { #id: #s } }
            Kind::OptionalSome(t) => quote! { #id: ::core::option::Option<#t> },
            Kind::OptionalDefault | Kind::Default(_) => { let t = &f.ty; quote! { #id: ::core::option::Option<#t> } }
        }
    }).collect();
    let init: Vec<TS> = fields.iter().map(|f| {
        let id = &f.ident;
        if is_req(f) { quote! { #id: #flow::Unset } } else { quote! { #id: ::core::option::Option::None } }
    }).collect();
    let phantom_ty = quote! { ::core::marker::PhantomData<fn() -> #props #props_args> };
    let preds = quote! { #(#preds,)* };
    let doc = format!("Builds [`{props}`] for `view!` (`<{component} ..>`): a required prop's parameter is `Unset` until it is given");
    let unset = bargs(&|_| Some(quote! { #flow::Unset }));
    let mut out = quote! {
        #[doc = #doc]
        #[allow(non_camel_case_types)]
        #vis struct #bname<#(#params,)* #(#states,)*> where #preds { #(#bfields,)* __lazuli_phantom: #phantom_ty }
        impl<#(#params,)*> #flow::Props for #props #props_args where #preds {
            type Builder = #unset;
            #[inline]
            fn builder() -> Self::Builder { #bname { #(#init,)* __lazuli_phantom: ::core::marker::PhantomData } }
        }
    };
    // a setter per prop: a required one moves its state from `Unset` to `Set<T>`; an optional one sets its value
    for (i, f) in fields.iter().enumerate() {
        let (id, ty) = (&f.ident, &f.ty);
        match &f.kind {
            Kind::Required => {
                let others: Vec<&syn::Ident> = states.iter().filter(|s| **s != state(i)).collect();
                let from = bargs(&|j| (j == i).then(|| quote! { #flow::Unset }));
                let to = bargs(&|j| (j == i).then(|| quote! { #flow::Set<#ty> }));
                let moved = fields.iter().filter(|g| g.ident != *id).map(|g| { let g = &g.ident; quote! { #g: self.#g } });
                out.extend(quote! {
                    #[allow(non_camel_case_types)]
                    impl<#(#params,)* #(#others,)*> #from where #preds {
                        #[inline]
                        #vis fn #id<__LazuliE: #flow::IntoProp<#ty>>(self, value: __LazuliE) -> #to {
                            #bname { #id: #flow::Set(#flow::IntoProp::into_prop(value)), #(#moved,)* __lazuli_phantom: ::core::marker::PhantomData }
                        }
                    }
                });
            }
            _ => {
                let (arg, store) = match &f.kind {
                    Kind::OptionalSome(t) => (quote! { #t }, quote! { ::core::option::Option::Some(#flow::IntoProp::<#t>::into_prop(value)) }),
                    _ => (quote! { #ty }, quote! { ::core::option::Option::Some(#flow::IntoProp::<#ty>::into_prop(value)) }),
                };
                let me = bargs(&|_| None);
                out.extend(quote! {
                    #[allow(non_camel_case_types)]
                    impl<#(#params,)* #(#states,)*> #me where #preds {
                        #[inline]
                        #vis fn #id<__LazuliE: #flow::IntoProp<#arg>>(mut self, value: __LazuliE) -> Self { self.#id = #store; self }
                    }
                });
            }
        }
    }
    // `build`: every required prop given (else the trait naming it is not implemented: the compile error), the
    // optional ones filled in
    let mut checks = vec![];
    for (i, f) in fields.iter().enumerate().filter(|(_, f)| is_req(f)) {
        let (id, ty) = (&f.ident, &f.ty);
        let tr = format_ident!("__Lazuli{}Requires_{}", props, id.to_string().trim_start_matches("r#"));
        let prop = id.to_string().trim_start_matches("r#").to_string();
        let (message, label, note) = if prop == "children" {
            (format!("`<{component}>` needs children: its prop `children` is required"),
             format!("`<{component}>` has no children here"),
             format!("put them between the tags: `<{component} ..>..</{component}>`, or make the parameter `children: Option<..>`"))
        } else {
            (format!("`<{component}>` is missing the required prop `{prop}`"),
             format!("`{prop}` is not given here"),
             format!("give it: `<{component} {prop}={{..}}>` (`{prop}` has neither `#[prop(optional)]` nor `#[prop(default = ..)]`)"))
        };
        let s = state(i);
        out.extend(quote! {
            #[doc(hidden)]
            #[allow(non_camel_case_types)]
            #[diagnostic::on_unimplemented(message = #message, label = #label, note = #note)]
            #vis trait #tr<__LazuliT> { fn __lazuli_take(self) -> __LazuliT; }
            impl<__LazuliT> #tr<__LazuliT> for #flow::Set<__LazuliT> { #[inline] fn __lazuli_take(self) -> __LazuliT { self.0 } }
        });
        checks.push((quote! { #s: #tr<#ty> }, quote! { #id: #tr::__lazuli_take(self.#id) }));
    }
    let (bounds, takes): (Vec<TS>, Vec<TS>) = checks.into_iter().unzip();
    let mut takes = takes.into_iter();
    let built = fields.iter().map(|f| {
        let id = &f.ident;
        match &f.kind {
            Kind::Required => takes.next().unwrap(),
            Kind::OptionalSome(_) => quote! { #id: self.#id },
            Kind::OptionalDefault => quote! { #id: self.#id.unwrap_or_default() },
            Kind::Default(e) => quote! { #id: match self.#id { ::core::option::Option::Some(v) => v, ::core::option::Option::None => #e } },
        }
    });
    let phantom_init = if has_phantom { quote! { __lazuli_phantom: ::core::marker::PhantomData, } } else { quote! {} };
    let me = bargs(&|_| None);
    out.extend(quote! {
        #[allow(non_camel_case_types)]
        impl<#(#params,)* #(#states,)*> #me where #preds {
            /// The props, once every required one is given. (The check is on the method, not the impl: then a
            /// missing prop is an unsatisfied bound, reported with the message of the trait that names it.)
            #[inline]
            #vis fn build(self) -> #props #props_args where #(#bounds,)* { #props { #(#built,)* #phantom_init } }
        }
    });
    out
}
