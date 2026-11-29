//! The links that open the app: `[package.metadata.lazuli.deep-links]` in its Cargo.toml, written into the packaged
//! app (Info.plist's `CFBundleURLTypes`, AndroidManifest.xml's intent filters). The app's router navigates to the path
//! a link names (`lazuli_router::app::deep_link_path`: `myapp://todos/3` opens `/todos/3`).
//!
//! ```toml
//! [package.metadata.lazuli.deep-links]
//! schemes = ["myapp"]                # myapp://todos/3
//! hosts = ["example.com"]            # https://example.com/..: Android's app links (verified: the site serves
//! paths = ["/todos/*"]               #   /.well-known/assetlinks.json); optional, every path otherwise
//! ```
//!
//! The keys are Dioxus's (dx's `[deep_links]`, `packages/dx/src/config/manifest.rs` in 0.8.0-alpha.4). Where Lazuli
//! differs: an unknown key, or a scheme that isn't one, is an error; and iOS's universal links (`hosts`) need an app
//! signed with a team's provisioning profile (the Associated Domains entitlement), which `lazuli run --platform ios`
//! doesn't sign yet: it says so, rather than leaving them out.
use serde_json::Value;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct DeepLinks { pub schemes: Vec<String>, pub hosts: Vec<String>, pub paths: Vec<String> }

impl DeepLinks {
    pub fn from_metadata(pkg: &Value) -> Result<DeepLinks, String> {
        let table = &pkg["metadata"]["lazuli"]["deep-links"];
        if table.is_null() { return Ok(DeepLinks::default()) }
        let at = "[package.metadata.lazuli.deep-links]";
        let table = table.as_object().ok_or(format!("{at} must be a table (`schemes = [\"myapp\"]`)"))?;
        if let Some(k) = table.keys().find(|k| !["schemes", "hosts", "paths"].contains(&k.as_str())) {
            return Err(format!("{at}: no key `{k}` (it takes: schemes, hosts, paths)"));
        }
        let list = |k: &str| -> Result<Vec<String>, String> {
            match table.get(k) {
                None => Ok(vec![]),
                Some(Value::Array(a)) => a.iter().map(|v| v.as_str().map(str::to_string).ok_or(format!("{at}: `{k}` is a list of strings"))).collect(),
                Some(_) => Err(format!("{at}: `{k}` is a list of strings (`{k} = [\"..\"]`)")),
            }
        };
        let d = DeepLinks { schemes: list("schemes")?, hosts: list("hosts")?, paths: list("paths")? };
        for s in &d.schemes {
            let ok = s.chars().next().is_some_and(|c| c.is_ascii_alphabetic()) && s.chars().all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c));
            if !ok || matches!(s.as_str(), "http" | "https") {
                return Err(format!("{at}: `{s}` isn't a scheme of the app's own (letters, digits, `+`, `-`, `.`, starting with a letter; for https links use `hosts`)"));
            }
        }
        if let Some(p) = d.paths.iter().find(|p| !p.starts_with('/')) { return Err(format!("{at}: the path `{p}` starts with `/`")) }
        if !d.paths.is_empty() && d.hosts.is_empty() { return Err(format!("{at}: `paths` are the paths of `hosts`' links: name the hosts too")) }
        Ok(d)
    }

    /// iOS's Info.plist: the URL schemes (`CFBundleURLTypes`). Universal links (`hosts`) can't be signed yet.
    pub fn plist_xml(&self, bundle_id: &str) -> Result<String, String> {
        if !self.hosts.is_empty() {
            return Err("[package.metadata.lazuli.deep-links]: `hosts` (iOS's universal links) need the app signed with a team's provisioning profile (the Associated Domains entitlement), which `lazuli run --platform ios` doesn't do yet (ROADMAP: real devices); the schemes work".into());
        }
        if self.schemes.is_empty() { return Ok(String::new()) }
        let schemes: String = self.schemes.iter().map(|s| format!("\t\t\t\t<string>{s}</string>\n")).collect();
        Ok(format!("\t<key>CFBundleURLTypes</key>\n\t<array>\n\t\t<dict>\n\t\t\t<key>CFBundleURLName</key>\n\t\t\t<string>{bundle_id}</string>\n\t\t\t<key>CFBundleURLSchemes</key>\n\t\t\t<array>\n{schemes}\t\t\t</array>\n\t\t</dict>\n\t</array>\n"))
    }

    /// Android's activity: an intent filter for the schemes, and a verified one for the hosts' https links
    pub fn android_xml(&self) -> String {
        let mut out = String::new();
        let open = |verify: bool| format!("            <intent-filter{}>\n                <action android:name=\"android.intent.action.VIEW\" />\n                <category android:name=\"android.intent.category.DEFAULT\" />\n                <category android:name=\"android.intent.category.BROWSABLE\" />\n", if verify { " android:autoVerify=\"true\"" } else { "" });
        if !self.schemes.is_empty() {
            out += &open(false);
            for s in &self.schemes { out += &format!("                <data android:scheme=\"{s}\" />\n") }
            out += "            </intent-filter>\n";
        }
        if !self.hosts.is_empty() {
            out += &open(true);
            out += "                <data android:scheme=\"https\" />\n";
            for h in &self.hosts { out += &format!("                <data android:host=\"{}\" />\n", xml_escape(h)) }
            for p in &self.paths {
                // (`/todos/*`: a prefix; an exact path otherwise)
                match p.strip_suffix('*') { Some(prefix) => out += &format!("                <data android:pathPrefix=\"{}\" />\n", xml_escape(prefix)), None => out += &format!("                <data android:path=\"{}\" />\n", xml_escape(p)) }
            }
            out += "            </intent-filter>\n";
        }
        out
    }
}

fn xml_escape(s: &str) -> String { s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;") }

#[cfg(test)]
mod tests {
    use super::*;
    fn of(toml: &str) -> Result<DeepLinks, String> {
        let v: Value = serde_json::json!({ "metadata": { "lazuli": { "deep-links": serde_json::from_str::<Value>(toml).unwrap() } } });
        DeepLinks::from_metadata(&v)
    }
    #[test]
    fn read_and_written() {
        let d = of(r#"{ "schemes": ["myapp"], "hosts": ["example.com"], "paths": ["/todos/*", "/about"] }"#).unwrap();
        let a = d.android_xml();
        assert!(a.contains("<data android:scheme=\"myapp\" />"));
        assert!(a.contains("android:autoVerify=\"true\"") && a.contains("<data android:host=\"example.com\" />"));
        assert!(a.contains("android:pathPrefix=\"/todos/\"") && a.contains("android:path=\"/about\""));
        assert!(d.plist_xml("dev.lazuli.x").unwrap_err().contains("provisioning profile"));
        let s = of(r#"{ "schemes": ["myapp", "x.y-z"] }"#).unwrap();
        let p = s.plist_xml("dev.lazuli.x").unwrap();
        assert!(p.contains("<key>CFBundleURLSchemes</key>") && p.contains("<string>myapp</string>") && p.contains("<string>x.y-z</string>"));
        assert_eq!(of("{}").unwrap(), DeepLinks::default());
    }
    #[test]
    fn mistakes_are_errors() {
        assert!(of(r#"{ "scheme": ["myapp"] }"#).unwrap_err().contains("no key `scheme`"));
        assert!(of(r#"{ "schemes": ["https"] }"#).unwrap_err().contains("use `hosts`"));
        assert!(of(r#"{ "schemes": ["my app"] }"#).is_err());
        assert!(of(r#"{ "schemes": "myapp" }"#).unwrap_err().contains("list of strings"));
        assert!(of(r#"{ "hosts": ["example.com"], "paths": ["todos"] }"#).unwrap_err().contains("starts with `/`"));
        assert!(of(r#"{ "paths": ["/x"] }"#).unwrap_err().contains("name the hosts"));
    }
}
