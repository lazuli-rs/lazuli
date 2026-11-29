//! `src/data/query.ts`'s exports (`query` with its `get`/`set`/`delete`/`clear`, `revalidate`, `cacheKeyOp`,
//! `hashKey`, `matchKey`, `readRevalidateKeys`) on lazuli-router's port. A query's function is JS's: it gets JS's
//! arguments and returns a value or a promise (a thenable becomes the flight the port reads, the same JS promise when
//! it crosses back). The hydration the cache adopts from and writes to is `@solidjs/web`'s (`takeHydrationValue`,
//! `getHydrationWriter`) and `solid-js`'s `isHydrating`, which the harness hands over (`lazuli.setup.mts`).
#![allow(improper_ctypes, clashing_extern_declarations)]
use crate::web::{at, computed_result, func, js_fn_args, js_fn1, length, new_array, out, push, rethrow, val};
use lazuli_router::data::query as q;
use port::{Func, Thrown, Value};
use std::rc::Rc;
use wasm_bindgen::prelude::*;

unsafe extern "C" {
    #[link_name = "js:= ($0[$1] = $2, undefined)"]
    fn set_(o: &JsValue, k: &str, v: &JsValue);
    #[link_name = "js:= Array.isArray($0)"]
    fn is_array(v: &JsValue) -> bool;
    #[link_name = "js:= $0 === undefined || $0 === null"]
    fn is_nullish(v: &JsValue) -> bool;
    #[link_name = "js:= String($0)"]
    fn to_string(v: &JsValue) -> String;
    // (Solid's hydration, through what the harness hands over; absent: none)
    #[link_name = "js:= !!(globalThis.__lazuliSolid && globalThis.__lazuliSolid.isHydrating())"]
    fn solid_hydrating() -> bool;
    #[link_name = "js:= (() => { const w = globalThis.__lazuliSolidWeb; return w && w.takeHydrationValue ? w.takeHydrationValue($0) : undefined; })()"]
    fn take_(key: &str) -> JsValue;
    #[link_name = "js:= (() => { const w = globalThis.__lazuliSolidWeb, s = globalThis.__lazuliSolid; const h = w && w.getHydrationWriter && w.getHydrationWriter(); if (!h || !h.async || (s && s.isHydratable && !s.isHydratable())) return; const e = w.getRequestEvent && w.getRequestEvent(); (!e || !e.serverOnly) && h.write($0, $1); })()"]
    fn write_(key: &str, res: &JsValue);
    #[link_name = "js:= $0.status"]
    fn status_(e: &JsValue) -> String;
    // (Solid's responses: `isResponseEnvelope` from @solidjs/web, the codec and the redirect carrier from
    // @solidjs/web/server-functions, which the harness hands over)
    #[link_name = "js:= ((v) => { const w = globalThis.__lazuliSolidWeb; if (w && w.isResponseEnvelope && w.isResponseEnvelope(v)) return { status: v.response.status, headers: [...v.response.headers], envelope: true, value: v.value, body: false }; if (typeof Response !== \"undefined\" && v instanceof Response) return { status: v.status, headers: [...v.headers], envelope: false, body: !!v.body }; return undefined; })($0)"]
    fn response_shape(v: &JsValue) -> JsValue;
    #[link_name = "js:= (() => { const w = globalThis.__lazuliSolidWeb; const rpc = w && w.getServerFunctionRPC && w.getServerFunctionRPC(); return rpc ? rpc.decodeResponse($0) : undefined; })()"]
    fn decode_(r: &JsValue) -> JsValue;
    #[link_name = "js:= (() => { const s = globalThis.__lazuliSolidServerFunctions; return s && s.decodeResponsePayload ? s.decodeResponsePayload($0) : undefined; })()"]
    fn decode_payload_(r: &JsValue) -> JsValue;
    #[link_name = "js:= (() => { const s = globalThis.__lazuliSolidServerFunctions; const c = s && s.decodeRedirectHeaderValue ? s.decodeRedirectHeaderValue($0) : undefined; return c && c.url !== undefined ? String(c.url) : undefined; })()"]
    fn redirect_url_(h: &str) -> JsValue;
    #[link_name = "js:= $0[$1]"]
    fn get_(o: &JsValue, k: &str) -> JsValue;
}

/// the arguments of a JS call, as `Value`s
fn args_of(a: &JsValue) -> Vec<Value> { (0..unsafe { length(a) } as usize).map(|i| val(&unsafe { at(a, i as f64) })).collect() }
/// JS's `string | string[] | void` key
fn keys_of(k: &JsValue) -> Option<Vec<String>> {
    if unsafe { is_nullish(k) } { return None }
    if unsafe { is_array(k) } { return Some((0..unsafe { length(k) } as usize).map(|i| unsafe { to_string(&at(k, i as f64)) }).collect()) }
    Some(vec![unsafe { to_string(k) }])
}

/// The cache's hydration is Solid's (installed with the first query)
fn install() {
    port::thread_local! { static DONE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }
    if DONE.with(|d| d.replace(true)) { return }
    q::setHydration(Some(q::Hydration {
        isHydrating: Rc::new(|| unsafe { solid_hydrating() }),
        take: Rc::new(|_name, key| {
            let e = unsafe { take_(key) };
            if e.is_undefined() { return None }
            Some(match unsafe { status_(&e) }.as_str() {
                "pending" => q::HydrationValue::Pending(computed_result(val(&unsafe { get_(&e, "promise") })).unwrap_or_else(|_| Value::undefined())),
                "resolved" => q::HydrationValue::Resolved(val(&unsafe { get_(&e, "value") })),
                _ => q::HydrationValue::Rejected(crate::web::err_in(unsafe { get_(&e, "error") })),
            })
        }),
        write: Rc::new(|_name, key, res| unsafe { write_(key, &out(res)) }),
    }));
    q::setResponses(Some(q::Responses {
        of: Rc::new(|v: &Value| {
            let j = out(v);
            let shape = unsafe { response_shape(&j) };
            if shape.is_undefined() { return None }
            let hs = unsafe { get_(&shape, "headers") };
            let headers = (0..unsafe { length(&hs) } as usize).map(|i| { let p = unsafe { at(&hs, i as f64) }; (unsafe { to_string(&at(&p, 0.0)) }, unsafe { to_string(&at(&p, 1.0)) }) }).collect();
            let envelope = unsafe { get_(&shape, "envelope") }.as_bool().unwrap_or(false);
            Some(q::ServerResponse {
                status: unsafe { get_(&shape, "status") }.as_f64().unwrap_or(200.0) as u16,
                headers,
                envelope: envelope.then(|| val(&unsafe { get_(&shape, "value") })),
                hasBody: unsafe { get_(&shape, "body") }.as_bool().unwrap_or(false),
                raw: val(&j),
            })
        }),
        decode: Rc::new(|r: &q::ServerResponse| {
            let p = unsafe { decode_(&out(&r.raw)) };
            if p.is_undefined() { return None }
            match computed_result(val(&p)) { Ok(v) if v.is::<lazuli_signals::core::r#async::Flight>() => match v.get::<lazuli_signals::core::r#async::Flight>() { lazuli_signals::core::r#async::Flight::Promise(p) => Some(p), _ => None }, Ok(v) => Some(port::Promise::resolve(v)), Err(e) => Some(port::Promise::reject(e)) }
        }),
        decodePayload: Rc::new(|r: &q::ServerResponse| {
            let p = unsafe { decode_payload_(&out(&r.raw)) };
            if p.is_undefined() { return None }
            let p = match computed_result(val(&p)) { Ok(v) if v.is::<lazuli_signals::core::r#async::Flight>() => match v.get::<lazuli_signals::core::r#async::Flight>() { lazuli_signals::core::r#async::Flight::Promise(p) => p, _ => return None }, Ok(v) => port::Promise::resolve(v), Err(e) => port::Promise::reject(e) };
            Some(p.then_ok(|v| {
                let j = out(&v);
                let flight = unsafe { get_(&j, "flightData") };
                Ok(port::Next::Value((val(&unsafe { get_(&j, "value") }), if flight.is_undefined() || flight.is_null() { None } else { port::Object::from_value(&val(&flight)) })))
            }))
        }),
        forward: None,
    }));
    q::setRedirectDecoder(Some(Rc::new(|h: &str| { let u = unsafe { redirect_url_(h) }; u.as_string() })));
}
/// (the action edge) the cache's and responses' seams, once
pub(super) fn install_seams() { install() }

/// a query's cached function, as JS calls it: `cachedFn(...args)`, with `key` and `keyFor`
fn cached_js(cf: q::CachedFunction) -> JsValue {
    let c = cf.clone();
    let f = js_fn_args(move |a| Ok(out(&c.call(&args_of(&a))?)));
    let c = cf.clone();
    unsafe {
        set_(&f, "keyFor", &js_fn_args(move |a| Ok(JsValue::from_str(&c.keyFor(&args_of(&a))?))));
        set_(&f, "key", &JsValue::from_str(&cf.key));
    }
    f
}

fn query_js(f: JsValue, name: String) -> R<JsValue> {
    install();
    let fj = func(&f);
    let qf: q::QueryFn = Func::from_rc(Rc::new(move |args: &[Value]| {
        let arr = unsafe { new_array() };
        for a in args { unsafe { push(&arr, &out(a)) } }
        let r = fj.apply(&JsValue::undefined(), arr.unchecked_ref()).map_err(crate::web::err_in)?;
        computed_result(val(&r))
    }));
    Ok(cached_js(q::query(qf, &name)))
}
type R<T> = Result<T, Thrown>;

/// `query`: the function, with `query.get`, `query.set`, `query.delete`, `query.clear`
#[wasm_bindgen(js_name = query, constant)]
pub fn query_export() -> JsValue {
    let f = js_fn_args(|a| query_js(unsafe { at(&a, 0.0) }, unsafe { to_string(&at(&a, 1.0)) }));
    unsafe {
        set_(&f, "get", &js_fn1(|k| Ok(out(&q::queryGet(&unsafe { to_string(&k) })?))));
        set_(&f, "set", &js_fn_args(|a| { q::querySet(&unsafe { to_string(&at(&a, 0.0)) }, val(&unsafe { at(&a, 1.0) }))?; Ok(JsValue::undefined()) }));
        set_(&f, "delete", &js_fn1(|k| Ok(JsValue::from_bool(q::queryDelete(&unsafe { to_string(&k) })?))));
        set_(&f, "clear", &js_fn_args(|_| { q::queryClear()?; Ok(JsValue::undefined()) }));
    }
    f
}

/// `revalidate(key?, force = true)`
#[wasm_bindgen(js_name = revalidate)]
pub fn revalidate_js(key: JsValue, force: JsValue) -> Result<JsValue, JsValue> {
    let keys = keys_of(&key);
    rethrow(q::revalidate(keys.as_deref(), force.is_undefined() || force.as_bool().unwrap_or(true)).map(|_| JsValue::undefined()))
}

/// `cacheKeyOp(key, fn)`: `fn` gets each entry as the TS's tuple (`[stamp, promise, value, intent, version]`)
#[wasm_bindgen(js_name = cacheKeyOp)]
pub fn cache_key_op_js(key: JsValue, f: JsValue) -> Result<JsValue, JsValue> {
    let keys = keys_of(&key);
    let f = func(&f);
    rethrow(q::cacheKeyOp(keys.as_deref(), |e| {
        let t = unsafe { new_array() };
        unsafe {
            push(&t, &JsValue::from_f64(e.stamp.get()));
            push(&t, &out(&e.res.get()));
            push(&t, &out(&e.value.get()));
            push(&t, &e.intent.get().map(|i| JsValue::from_str(i.name())).unwrap_or(JsValue::undefined()));
            push(&t, &JsValue::undefined());
        }
        f.call1(&JsValue::undefined(), &t).map(|_| ()).map_err(crate::web::err_in)
    }).map(|_| JsValue::undefined()))
}

/// `hashKey(args)`
#[wasm_bindgen(js_name = hashKey)]
pub fn hash_key_js(args: JsValue) -> Result<String, JsValue> { rethrow(q::hashKey(&args_of(&args))) }

/// `matchKey(key, keys)`
#[wasm_bindgen(js_name = matchKey)]
pub fn match_key_js(key: String, keys: JsValue) -> bool { q::matchKey(&key, &keys_of(&keys).unwrap_or_default()) }

/// `readRevalidateKeys(value)`
#[wasm_bindgen(js_name = readRevalidateKeys)]
pub fn read_revalidate_keys_js(value: String) -> JsValue {
    match q::readRevalidateKeys(&value) {
        None => JsValue::undefined(),
        Some(ks) => { let a = unsafe { new_array() }; for k in ks { unsafe { push(&a, &JsValue::from_str(&k)) } } a }
    }
}

/// `REVALIDATE_ALL`
#[wasm_bindgen(js_name = REVALIDATE_ALL, constant)]
pub fn revalidate_all() -> String { q::REVALIDATE_ALL.to_string() }
