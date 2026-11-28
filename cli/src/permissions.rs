//! What the app may ask the user for: `[package.metadata.lazuli.permissions]` in its Cargo.toml, written into the
//! packaged app (AndroidManifest.xml's `<uses-permission>`, Info.plist's usage descriptions).
//!
//! ```toml
//! [package.metadata.lazuli.permissions]
//! camera = { description = "Scan a receipt" }
//! location = { precision = "coarse", description = "Find the stores near you" }   # precision: fine (default), coarse
//! photos = { access = "read", description = "Attach a photo" }    # access: read, write, read-write (default)
//! ```
//!
//! The keys and their fields are Dioxus's (dx's `[permissions]`, `packages/dx/src/config/manifest.rs` and
//! `manifest_mapper.rs` in 0.8.0-alpha.4), and so are the names the runtime's capabilities use
//! (`lazuli::platform::Capability`). Where Lazuli differs:
//! * an unknown key, an unknown field or an empty description is an error, not ignored;
//! * Android's permissions are listed once each, and the ones newer Android versions split up come with the older
//!   permission they replaced, capped with `maxSdkVersion` (the apps run from Android 9, API 28): photos and the
//!   media library read `READ_EXTERNAL_STORAGE` up to 32, writing is `WRITE_EXTERNAL_STORAGE` up to 28, Bluetooth is
//!   `BLUETOOTH`, `BLUETOOTH_ADMIN` and (scanning) `ACCESS_FINE_LOCATION` up to 30.
use serde_json::Value;

/// A permission's kind: which fields it takes
#[derive(Clone, Copy, PartialEq)]
enum Kind { Simple, Location, Storage }

/// Every key: (its name in the TOML, its kind)
const KEYS: &[(&str, Kind)] = &[
    ("location", Kind::Location), ("camera", Kind::Simple), ("microphone", Kind::Simple), ("notifications", Kind::Simple),
    ("photos", Kind::Storage), ("bluetooth", Kind::Simple), ("background-location", Kind::Simple), ("contacts", Kind::Storage),
    ("calendar", Kind::Storage), ("biometrics", Kind::Simple), ("nfc", Kind::Simple), ("motion", Kind::Simple),
    ("health", Kind::Storage), ("speech", Kind::Simple), ("media-library", Kind::Simple), ("siri", Kind::Simple),
    ("homekit", Kind::Simple), ("local-network", Kind::Simple), ("nearby-wifi", Kind::Simple),
];

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Precision { Fine, Coarse }
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Access { Read, Write, ReadWrite }
impl Access {
    fn reads(self) -> bool { self != Access::Write }
    fn writes(self) -> bool { self != Access::Read }
}

/// One permission the app asks for
#[derive(Clone, Debug)]
pub struct Permission {
    /// its key (`camera`, `background-location`, ...)
    pub key: &'static str,
    /// why the app asks: what the user reads in the system's prompt (on Apple's platforms)
    pub description: String,
    pub precision: Precision,
    pub access: Access,
}

/// The app's permissions, by key (cargo metadata's JSON keeps a table's keys sorted)
#[derive(Clone, Debug, Default)]
pub struct Permissions(pub Vec<Permission>);

/// An Android `<uses-permission>`: `android.permission.<name>`, up to an API level when newer ones replace it
#[derive(Clone, Debug, PartialEq)]
pub struct AndroidPermission { pub name: &'static str, pub max_sdk: Option<u32> }

/// The Apple platform an Info.plist is for (they differ in which keys they have). `Macos` is for a macOS bundle,
/// which `lazuli run --platform macos` doesn't make yet (it runs the binary as it is)
#[derive(Clone, Copy, PartialEq)]
#[cfg_attr(not(test), allow(dead_code))]
pub enum Apple { Ios, Macos }

impl Permissions {
    /// From the package's `metadata.lazuli.permissions` (cargo metadata's JSON), checked
    pub fn from_metadata(pkg: &Value) -> Result<Permissions, String> {
        let table = &pkg["metadata"]["lazuli"]["permissions"];
        if table.is_null() { return Ok(Permissions::default()) }
        let at = "[package.metadata.lazuli.permissions]";
        let table = table.as_object().ok_or(format!("{at} must be a table (`camera = {{ description = \"..\" }}`)"))?;
        let mut out = vec![];
        for (name, v) in table {
            let (key, kind) = KEYS.iter().find(|(k, _)| k == name).copied().ok_or_else(|| {
                let alike = if name.contains('_') && KEYS.iter().any(|(k, _)| *k == name.replace('_', "-")) { format!(" (did you mean `{}`?)", name.replace('_', "-")) } else { String::new() };
                format!("{at}: no permission `{name}`{alike}; there are: {}", KEYS.iter().map(|(k, _)| *k).collect::<Vec<_>>().join(", "))
            })?;
            let fields = v.as_object().ok_or(format!("{at}: `{name}` must be a table: {name} = {{ description = \"..\" }}"))?;
            let allowed: &[&str] = match kind { Kind::Simple => &["description"], Kind::Location => &["description", "precision"], Kind::Storage => &["description", "access"] };
            if let Some(f) = fields.keys().find(|f| !allowed.contains(&f.as_str())) {
                return Err(format!("{at}: `{name}` has no field `{f}` (it takes: {})", allowed.join(", ")));
            }
            let description = fields.get("description").and_then(Value::as_str).map(str::trim).unwrap_or_default().to_string();
            if description.is_empty() {
                return Err(format!("{at}: `{name}` needs a description: why the app asks, which the user reads when the system asks them ({name} = {{ description = \"..\" }})"));
            }
            let precision = match fields.get("precision").map(|p| p.as_str()) {
                None | Some(Some("fine")) => Precision::Fine,
                Some(Some("coarse")) => Precision::Coarse,
                Some(p) => return Err(format!("{at}: `{name}`'s precision is \"fine\" or \"coarse\", not {}", p.map(|s| format!("\"{s}\"")).unwrap_or("that".into()))),
            };
            let access = match fields.get("access").map(|a| a.as_str()) {
                None | Some(Some("read-write")) => Access::ReadWrite,
                Some(Some("read")) => Access::Read,
                Some(Some("write")) => Access::Write,
                Some(a) => return Err(format!("{at}: `{name}`'s access is \"read\", \"write\" or \"read-write\", not {}", a.map(|s| format!("\"{s}\"")).unwrap_or("that".into()))),
            };
            out.push(Permission { key, description, precision, access });
        }
        Ok(Permissions(out))
    }

    pub fn is_empty(&self) -> bool { self.0.is_empty() }

    /// AndroidManifest.xml's permissions, each once (INTERNET is the manifest's own)
    pub fn android(&self) -> Vec<AndroidPermission> {
        let mut out: Vec<AndroidPermission> = vec![];
        let mut add = |name: &'static str, max_sdk: Option<u32>| match out.iter_mut().find(|p| p.name == name) {
            // (asked for both up to some level and always: always)
            Some(p) => if p.max_sdk.is_some() && (max_sdk.is_none() || max_sdk > p.max_sdk) { p.max_sdk = max_sdk },
            None => out.push(AndroidPermission { name, max_sdk }),
        };
        for p in &self.0 {
            match p.key {
                "location" => {
                    if p.precision == Precision::Fine { add("ACCESS_FINE_LOCATION", None) }
                    add("ACCESS_COARSE_LOCATION", None)
                }
                "camera" => add("CAMERA", None),
                "microphone" | "speech" => add("RECORD_AUDIO", None),
                "notifications" => add("POST_NOTIFICATIONS", None),
                "photos" => {
                    if p.access.reads() { add("READ_MEDIA_IMAGES", None); add("READ_EXTERNAL_STORAGE", Some(32)) }
                    if p.access.writes() { add("WRITE_EXTERNAL_STORAGE", Some(28)) }
                }
                "media-library" => { add("READ_MEDIA_AUDIO", None); add("READ_EXTERNAL_STORAGE", Some(32)) }
                "bluetooth" => {
                    add("BLUETOOTH_CONNECT", None); add("BLUETOOTH_SCAN", None);
                    add("BLUETOOTH", Some(30)); add("BLUETOOTH_ADMIN", Some(30)); add("ACCESS_FINE_LOCATION", Some(30))
                }
                "background-location" => add("ACCESS_BACKGROUND_LOCATION", None),
                "contacts" => { if p.access.reads() { add("READ_CONTACTS", None) } if p.access.writes() { add("WRITE_CONTACTS", None) } }
                "calendar" => { if p.access.reads() { add("READ_CALENDAR", None) } if p.access.writes() { add("WRITE_CALENDAR", None) } }
                "biometrics" => add("USE_BIOMETRIC", None),
                "nfc" => add("NFC", None),
                "motion" => add("ACTIVITY_RECOGNITION", None),
                "health" => add("BODY_SENSORS", None),
                "nearby-wifi" => add("NEARBY_WIFI_DEVICES", None),
                // (Apple's only)
                "siri" | "homekit" | "local-network" => {}
                k => unreachable!("permissions: no Android mapping for `{k}`"),
            }
        }
        out
    }

    /// Info.plist's usage descriptions for `platform`: (key, description), each key once (the first description)
    pub fn plist(&self, platform: Apple) -> Vec<(&'static str, String)> {
        let mut out: Vec<(&'static str, String)> = vec![];
        let ios = platform == Apple::Ios;
        for p in &self.0 {
            let mut add = |k: &'static str| if !out.iter().any(|(o, _)| *o == k) { out.push((k, p.description.clone())) };
            match p.key {
                "location" => add(if ios { "NSLocationWhenInUseUsageDescription" } else { "NSLocationUsageDescription" }),
                "camera" => add("NSCameraUsageDescription"),
                "microphone" => add("NSMicrophoneUsageDescription"),
                "photos" if ios => {
                    if p.access.reads() { add("NSPhotoLibraryUsageDescription") }
                    if p.access.writes() { add("NSPhotoLibraryAddUsageDescription") }
                }
                "photos" => add("NSPhotoLibraryUsageDescription"),
                "bluetooth" => add("NSBluetoothAlwaysUsageDescription"),
                "contacts" => add("NSContactsUsageDescription"),
                "calendar" => add("NSCalendarsUsageDescription"),
                "background-location" if ios => add("NSLocationAlwaysAndWhenInUseUsageDescription"),
                "biometrics" if ios => add("NSFaceIDUsageDescription"),
                "nfc" if ios => add("NFCReaderUsageDescription"),
                "motion" if ios => add("NSMotionUsageDescription"),
                "health" if ios => {
                    if p.access.reads() { add("NSHealthShareUsageDescription") }
                    if p.access.writes() { add("NSHealthUpdateUsageDescription") }
                }
                "speech" if ios => add("NSSpeechRecognitionUsageDescription"),
                "media-library" if ios => add("NSAppleMusicUsageDescription"),
                "siri" if ios => add("NSSiriUsageDescription"),
                "homekit" if ios => add("NSHomeKitUsageDescription"),
                "local-network" if ios => add("NSLocalNetworkUsageDescription"),
                // (notifications: asked at runtime; nearby-wifi: Android's only; the rest: iOS's only)
                _ => {}
            }
        }
        out
    }

    /// The `<uses-permission>` lines for AndroidManifest.xml
    pub fn android_xml(&self) -> String {
        self.android().iter().map(|p| match p.max_sdk {
            Some(m) => format!("    <uses-permission android:name=\"android.permission.{}\" android:maxSdkVersion=\"{m}\" />\n", p.name),
            None => format!("    <uses-permission android:name=\"android.permission.{}\" />\n", p.name),
        }).collect()
    }

    /// The `<key>`/`<string>` pairs for an Info.plist's top `<dict>`
    pub fn plist_xml(&self, platform: Apple) -> String {
        self.plist(platform).iter().map(|(k, d)| format!("\t<key>{k}</key>\n\t<string>{}</string>\n", xml_escape(d))).collect()
    }
}

fn xml_escape(s: &str) -> String { s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;") }

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn perms(table: Value) -> Result<Permissions, String> {
        Permissions::from_metadata(&json!({ "metadata": { "lazuli": { "permissions": table } } }))
    }
    fn android(p: &Permissions) -> Vec<String> {
        p.android().iter().map(|a| match a.max_sdk { Some(m) => format!("{}<={m}", a.name), None => a.name.to_string() }).collect()
    }

    #[test]
    fn none_is_empty() {
        assert!(Permissions::from_metadata(&serde_json::json!({ "metadata": {} })).unwrap().is_empty());
    }

    #[test]
    fn maps_as_dioxus_does() {
        let p = perms(json!({ "camera": { "description": "Scan a receipt" }, "location": { "precision": "coarse", "description": "Stores near you" }, "contacts": { "access": "read", "description": "Invite a friend" } })).unwrap();
        assert_eq!(android(&p), ["CAMERA", "READ_CONTACTS", "ACCESS_COARSE_LOCATION"]);
        assert_eq!(p.plist(Apple::Ios), [
            ("NSCameraUsageDescription", "Scan a receipt".to_string()),
            ("NSContactsUsageDescription", "Invite a friend".to_string()),
            ("NSLocationWhenInUseUsageDescription", "Stores near you".to_string()),
        ]);
        assert_eq!(p.plist(Apple::Macos)[2].0, "NSLocationUsageDescription");
    }

    #[test]
    fn fine_location_is_coarse_too() {
        assert_eq!(android(&perms(json!({ "location": { "description": "x" } })).unwrap()), ["ACCESS_FINE_LOCATION", "ACCESS_COARSE_LOCATION"]);
    }

    #[test]
    fn older_androids_get_the_permission_newer_ones_split() {
        assert_eq!(android(&perms(json!({ "photos": { "description": "x" } })).unwrap()), ["READ_MEDIA_IMAGES", "READ_EXTERNAL_STORAGE<=32", "WRITE_EXTERNAL_STORAGE<=28"]);
        assert_eq!(android(&perms(json!({ "bluetooth": { "description": "x" } })).unwrap()), ["BLUETOOTH_CONNECT", "BLUETOOTH_SCAN", "BLUETOOTH<=30", "BLUETOOTH_ADMIN<=30", "ACCESS_FINE_LOCATION<=30"]);
    }

    #[test]
    fn each_android_permission_once() {
        // (microphone and speech are both RECORD_AUDIO; bluetooth's fine location up to 30 gives way to location's)
        let p = perms(json!({ "microphone": { "description": "x" }, "speech": { "description": "y" }, "bluetooth": { "description": "z" }, "location": { "description": "w" } })).unwrap();
        let a = android(&p);
        assert_eq!(a.iter().filter(|n| n.starts_with("RECORD_AUDIO")).count(), 1);
        assert!(a.contains(&"ACCESS_FINE_LOCATION".to_string()) && !a.iter().any(|n| n == "ACCESS_FINE_LOCATION<=30"));
    }

    #[test]
    fn apple_only_and_android_only() {
        let p = perms(json!({ "siri": { "description": "x" }, "nearby-wifi": { "description": "y" }, "notifications": { "description": "z" } })).unwrap();
        assert_eq!(android(&p), ["NEARBY_WIFI_DEVICES", "POST_NOTIFICATIONS"]);  // (siri: none)
        assert_eq!(p.plist(Apple::Ios), [("NSSiriUsageDescription", "x".to_string())]);
        assert!(p.plist(Apple::Macos).is_empty());
    }

    #[test]
    fn mistakes_are_errors() {
        let e = |t: Value| perms(t).unwrap_err();
        assert!(e(json!({ "camra": { "description": "x" } })).contains("no permission `camra`"));
        assert!(e(json!({ "local_network": { "description": "x" } })).contains("did you mean `local-network`"));
        assert!(e(json!({ "camera": { "description": "" } })).contains("needs a description"));
        assert!(e(json!({ "camera": {} })).contains("needs a description"));
        assert!(e(json!({ "camera": { "description": "x", "precision": "fine" } })).contains("no field `precision`"));
        assert!(e(json!({ "location": { "precision": "exact", "description": "x" } })).contains("\"fine\" or \"coarse\""));
        assert!(e(json!({ "photos": { "access": "all", "description": "x" } })).contains("\"read\", \"write\" or \"read-write\""));
        assert!(e(json!({ "camera": "x" })).contains("must be a table"));
    }

    #[test]
    fn xml() {
        let p = perms(json!({ "camera": { "description": "Tom & Jerry's <scanner>" }, "photos": { "access": "write", "description": "x" } })).unwrap();
        assert_eq!(p.android_xml(), "    <uses-permission android:name=\"android.permission.CAMERA\" />\n    <uses-permission android:name=\"android.permission.WRITE_EXTERNAL_STORAGE\" android:maxSdkVersion=\"28\" />\n");
        assert!(p.plist_xml(Apple::Ios).contains("<string>Tom &amp; Jerry's &lt;scanner&gt;</string>"));
        assert!(p.plist_xml(Apple::Ios).contains("<key>NSPhotoLibraryAddUsageDescription</key>"));
    }
}
