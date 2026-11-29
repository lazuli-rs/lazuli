//! `lazuli run --platform android`: the app in the Android emulator (or a device attached to adb), drawn by a
//! webview (Android's WebView, through wry) or by Blitz (`--renderer blitz`)
//!
//! 1. a device: `ANDROID_SERIAL` (as adb reads it), else the first one `adb devices` lists, else an emulator started
//!    from `LAZULI_ANDROID_AVD` (else the first AVD `emulator -list-avds` lists), with a window (headless with the
//!    test hook), and waited for until it has booted. Its ABI (`ro.product.cpu.abi`) picks the Rust target
//!    (arm64-v8a: aarch64-linux-android, x86_64: x86_64-linux-android, ...);
//! 2. build: `cargo +stable build --target <triple>`, the app's client binary as it is (`fn main`), with the platform
//!    and renderer cfgs (`super::rustflags("android", ..)`) and the NDK's clang as linker, `-Wl,--export-dynamic`
//!    (the activity finds the JNI functions and `main` in it), in `<target>/lazuli/android-build/<renderer>`; a
//!    debug build's dependencies are optimized for size (`profile.dev.package."*".opt-level = "s"`). wry's build
//!    script writes the webview activity's Kotlin (`WryActivity`, ...) into `<target>/lazuli/android-build/kotlin`;
//! 3. package: a Gradle project, `<target>/lazuli/android/<renderer>`, from assets/android (adapted from the Dioxus
//!    CLI's: see assets/android/NOTICE): the binary as `jniLibs/<abi>/libmain.so` (Android loads a PIE executable as
//!    a library; its debug info stripped: `llvm-strip --strip-debug`), the Kotlin, `MainActivity.kt`;
//!    `gradlew assembleDebug` (or `assembleRelease`, signed with the debug key) makes the APK. Gradle runs on
//!    `JAVA_HOME`, else Android Studio's JDK;
//! 4. `adb install -r`, then `am start` (application id `dev.lazuli.<name>`, a running app is stopped first); then
//!    what the app prints (its stdout and stderr go to logcat, tag `RustStdoutStderr`; crashes too) until it exits,
//!    or Ctrl-C (which leaves it running).
//!
//! The app's environment: Android gives an app none, so the activity of a debuggable build sets NAME from each intent
//! extra `lazuli.env.NAME` (base64), and `lazuli run` passes its own LAZULI_WEBVIEW_TEST, RUST_BACKTRACE, RUST_LOG and
//! WGPU_BACKEND that way (see `env`; lazuli-webview's android.rs).
//!
//! Blitz in an emulator gets WGPU_BACKEND=gl unless it is set: wgpu's Vulkan backend crashes in the emulator's Vulkan
//! driver. A release build is not debuggable, so it takes no environment (and the test hook needs a debug build).
//!
//! With `LAZULI_WEBVIEW_TEST` set (lazuli-webview's test hook), the emulator (if `lazuli run` starts one) is
//! headless, and what the app prints is followed until its `lazuli-test:` line; no such line before the app exits,
//! or within `LAZULI_ANDROID_TEST_TIMEOUT` seconds (120), is an error.
//!
//! The SDK: `ANDROID_HOME` (or `ANDROID_SDK_ROOT`, else ~/Library/Android/sdk); the NDK: `NDK_HOME` (or
//! `ANDROID_NDK_HOME`, else the newest in the SDK's `ndk/`). Nothing is installed: a missing Rust target, SDK platform
//! or NDK is an error that says what to install.
//!
//! Renderers: with `blitz`, lazuli-blitz is in the build instead of lazuli-webview (the cfg `lazuli_renderer`), winit
//! runs in Android's NativeActivity (`MainActivity` subclasses it: assets/android/NativeMainActivity.kt;
//! android-activity's `ANativeActivity_onCreate` starts the app: lazuli-blitz's `android_main`, which runs the
//! binary's `main`), and there is no wry Kotlin; the rest is the same.
//!
//! Real devices: the same steps (adb), untested. Release builds are signed with the debug key: a store needs the
//! project's own signing config.
use super::Target;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// The activity's Java package: the same for every app (the JNI names in lazuli-webview's android.rs are made from
/// it). It is the namespace of the generated Kotlin, not the application id.
const PACKAGE: &str = "dev.lazuli.main";
/// The app's library: `lib<LIB>.so` (wry's Kotlin loads it by this name)
const LIB: &str = "main";
/// The oldest Android the APK runs on, and the API level of the NDK's libraries it links (9, Pie)
const MIN_SDK: u32 = 28;
/// The Android the APK is built against and targets (14). Above 34, Android draws an app edge to edge (under the
/// status bar), which the page would have to allow for.
const TARGET_SDK: u32 = 34;

/// The Gradle project (assets/android): (path in the project, contents). Text files with `{{...}}` are filled in.
const PROJECT: &[(&str, &[u8])] = &[
    ("build.gradle.kts", include_bytes!("../../assets/android/build.gradle.kts")),
    ("settings.gradle", include_bytes!("../../assets/android/settings.gradle")),
    ("gradle.properties", include_bytes!("../../assets/android/gradle.properties")),
    ("gradlew", include_bytes!("../../assets/android/gradlew")),
    ("gradlew.bat", include_bytes!("../../assets/android/gradlew.bat")),
    ("gradle/wrapper/gradle-wrapper.jar", include_bytes!("../../assets/android/gradle/wrapper/gradle-wrapper.jar")),
    ("gradle/wrapper/gradle-wrapper.properties", include_bytes!("../../assets/android/gradle/wrapper/gradle-wrapper.properties")),
    ("app/build.gradle.kts", include_bytes!("../../assets/android/app/build.gradle.kts")),
    ("app/src/main/AndroidManifest.xml", include_bytes!("../../assets/android/app/src/main/AndroidManifest.xml")),
    ("app/src/main/res/values/strings.xml", include_bytes!("../../assets/android/app/src/main/res/values/strings.xml")),
    ("app/src/main/res/values/styles.xml", include_bytes!("../../assets/android/app/src/main/res/values/styles.xml")),
    ("app/src/main/res/drawable/ic_launcher_background.xml", include_bytes!("../../assets/android/app/src/main/res/drawable/ic_launcher_background.xml")),
    ("app/src/main/res/drawable/ic_launcher_foreground.xml", include_bytes!("../../assets/android/app/src/main/res/drawable/ic_launcher_foreground.xml")),
    ("app/src/main/res/mipmap-anydpi/ic_launcher.xml", include_bytes!("../../assets/android/app/src/main/res/mipmap-anydpi/ic_launcher.xml")),
];

/// The activity (`app/src/main/kotlin/dev/lazuli/main/MainActivity.kt`): wry's for the webview, Android's
/// NativeActivity (winit's, through android-activity) for Blitz
const WEBVIEW_ACTIVITY: &str = include_str!("../../assets/android/MainActivity.kt");
const NATIVE_ACTIVITY: &str = include_str!("../../assets/android/NativeMainActivity.kt");

pub fn run(t: &Target) -> Result<(), String> {
    let tools = Tools::find()?;
    let device = device(&tools)?;
    let abi = Abi::of(&tools, &device)?;
    tool_check(&tools, abi)?;
    let env = env(t, &tools, &device)?;
    let lib = build(t, &tools, abi)?;
    let id = application_id(t.name);
    let apk = package(t, &tools, abi, &lib, &id)?;
    println!("installing {} in {device}", apk.display());
    adb(&tools, &device, &["install", "-r", path_str(&apk)?]).map_err(|e| {
        if !e.contains("INSUFFICIENT_STORAGE") && !e.contains("not enough space") { return e }
        format!("{e}\nandroid: {device} has too little free space for the app (`adb -s {device} shell df -h /data`): uninstall apps from it, or give the emulator a bigger disk (Device Manager: Edit, Advanced: Internal storage) and wipe its data")
    })?;
    launch(&tools, &device, &id, &env)
}

/// The SDK, the NDK, a JDK
struct Tools { sdk: PathBuf, ndk: PathBuf, java_home: PathBuf }

impl Tools {
    fn find() -> Result<Tools, String> {
        let env = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
        let home = env("HOME").unwrap_or_default();
        let sdk = env("ANDROID_HOME").or_else(|| env("ANDROID_SDK_ROOT")).unwrap_or_else(|| home.join("Library/Android/sdk"));
        if !sdk.join("platform-tools").exists() {
            return Err(format!("android: no Android SDK at {} (set ANDROID_HOME; Android Studio installs one)", sdk.display()));
        }
        let ndk = match env("NDK_HOME").or_else(|| env("ANDROID_NDK_HOME")) {
            Some(n) => n,
            None => newest(&sdk.join("ndk")).ok_or_else(|| format!("android: no NDK (set NDK_HOME, or install one with Android Studio's SDK Manager into {})", sdk.join("ndk").display()))?,
        };
        let java_home = env("JAVA_HOME").filter(|j| j.join("bin/java").exists())
            .or_else(|| ["/Applications/Android Studio.app/Contents/jbr/Contents/Home", "/Applications/Android Studio.app/Contents/jre/Contents/Home"].iter().map(PathBuf::from).find(|j| j.join("bin/java").exists()))
            .ok_or("android: no JDK for Gradle (set JAVA_HOME; Android Studio's own is used when it is in /Applications)")?;
        Ok(Tools { sdk, ndk, java_home })
    }
    fn adb(&self) -> PathBuf { self.sdk.join("platform-tools/adb") }
    fn emulator(&self) -> PathBuf { self.sdk.join("emulator/emulator") }
    /// the NDK's LLVM tools (clang, llvm-ar)
    fn llvm_bin(&self) -> Result<PathBuf, String> {
        let prebuilt = self.ndk.join("toolchains/llvm/prebuilt");
        // (darwin-x86_64 also on Apple silicon; linux-x86_64)
        std::fs::read_dir(&prebuilt).ok().into_iter().flatten().flatten().map(|e| e.path().join("bin")).find(|b| b.join("clang").exists())
            .ok_or_else(|| format!("android: no NDK toolchain in {}", prebuilt.display()))
    }
}

/// The entry of `dir` with the highest version (`29.0.14206865` > `27.1.12297006`)
fn newest(dir: &Path) -> Option<PathBuf> {
    let version = |p: &PathBuf| -> Vec<u64> { p.file_name().and_then(|n| n.to_str()).unwrap_or("").split('.').map(|n| n.parse().unwrap_or(0)).collect() };
    std::fs::read_dir(dir).ok()?.flatten().map(|e| e.path()).filter(|p| p.is_dir()).max_by_key(version)
}

/// An Android ABI and the Rust target for it
#[derive(Clone, Copy)]
struct Abi { name: &'static str, triple: &'static str, clang: &'static str }

impl Abi {
    const ALL: [Abi; 4] = [
        Abi { name: "arm64-v8a", triple: "aarch64-linux-android", clang: "aarch64-linux-android" },
        Abi { name: "x86_64", triple: "x86_64-linux-android", clang: "x86_64-linux-android" },
        Abi { name: "armeabi-v7a", triple: "armv7-linux-androideabi", clang: "armv7a-linux-androideabi" },
        Abi { name: "x86", triple: "i686-linux-android", clang: "i686-linux-android" },
    ];
    /// the device's primary ABI
    fn of(tools: &Tools, device: &str) -> Result<Abi, String> {
        let abi = adb(tools, device, &["shell", "getprop", "ro.product.cpu.abi"])?;
        let abi = abi.trim();
        Abi::ALL.into_iter().find(|a| a.name == abi).ok_or_else(|| format!("android: {device} has the ABI `{abi}`, which Rust does not build for"))
    }
}

/// The Rust target and the NDK's clang for it
fn tool_check(tools: &Tools, abi: Abi) -> Result<(), String> {
    let out = Command::new("rustc").args(["+stable", "--print", "sysroot"]).output().map_err(|e| format!("cannot run rustc: {e}"))?;
    let sysroot = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    if !sysroot.join("lib/rustlib").join(abi.triple).exists() {
        return Err(format!("android: the Rust target {} is not installed (`rustup +stable target add {}`)", abi.triple, abi.triple));
    }
    let clang = tools.llvm_bin()?.join(format!("{}{MIN_SDK}-clang", abi.clang));
    if !clang.exists() { return Err(format!("android: the NDK has no {} (an NDK too old or too new for API {MIN_SDK}?)", clang.display())) }
    if !tools.sdk.join("platforms").join(format!("android-{TARGET_SDK}")).exists() {
        return Err(format!("android: the SDK has no platform android-{TARGET_SDK} (install \"Android 14.0\" (API {TARGET_SDK}) in Android Studio's SDK Manager)"));
    }
    Ok(())
}

/// The device to run on (see the module's doc), booted
fn device(tools: &Tools) -> Result<String, String> {
    if let Ok(serial) = std::env::var("ANDROID_SERIAL") { return wait_booted(tools, &serial).map(|_| serial) }
    if let Some(d) = devices(tools)?.into_iter().next() { return wait_booted(tools, &d).map(|_| d) }
    let avd = match std::env::var("LAZULI_ANDROID_AVD") {
        Ok(a) => a,
        Err(_) => {
            let out = Command::new(tools.emulator()).arg("-list-avds").output().map_err(|e| format!("cannot run {}: {e}", tools.emulator().display()))?;
            // (it may print INFO lines first)
            String::from_utf8_lossy(&out.stdout).lines().map(str::trim).find(|l| !l.is_empty() && !l.contains(' ')).map(str::to_string)
                .ok_or("android: no device attached and no emulator (AVD) to start: make one in Android Studio's Device Manager")?
        }
    };
    let headless = std::env::var_os("LAZULI_WEBVIEW_TEST").is_some();
    println!("starting the emulator {avd}{}", if headless { " (headless)" } else { "" });
    let mut cmd = Command::new(tools.emulator());
    cmd.args(["-avd", &avd, "-no-boot-anim"]);
    if headless { cmd.args(["-no-window", "-no-audio"]); }
    // (it outlives `lazuli run`: stop it with `adb emu kill`)
    cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().map_err(|e| format!("cannot start the emulator: {e}"))?;
    let start = Instant::now();
    let serial = loop {
        if let Some(d) = devices(tools)?.into_iter().find(|d| d.starts_with("emulator-")) { break d }
        if start.elapsed() > Duration::from_secs(120) { return Err(format!("android: the emulator {avd} did not come up in 2 minutes")) }
        std::thread::sleep(Duration::from_secs(1));
    };
    wait_booted(tools, &serial).map(|_| serial)
}

/// The serials of the devices adb sees, ready ("device", not "offline" or "unauthorized")
fn devices(tools: &Tools) -> Result<Vec<String>, String> {
    let out = Command::new(tools.adb()).arg("devices").output().map_err(|e| format!("cannot run adb: {e}"))?;
    Ok(String::from_utf8_lossy(&out.stdout).lines().skip(1).filter_map(|l| {
        let mut w = l.split_whitespace();
        let (serial, state) = (w.next()?, w.next()?);
        (state == "device").then(|| serial.to_string())
    }).collect())
}

/// Waits (5 minutes at most) until the device has booted
fn wait_booted(tools: &Tools, device: &str) -> Result<(), String> {
    let start = Instant::now();
    loop {
        let out = Command::new(tools.adb()).args(["-s", device, "shell", "getprop", "sys.boot_completed"]).output();
        if out.is_ok_and(|o| String::from_utf8_lossy(&o.stdout).trim() == "1") { return Ok(()) }
        if start.elapsed() > Duration::from_secs(300) { return Err(format!("android: {device} did not finish booting in 5 minutes")) }
        if start.elapsed() < Duration::from_secs(1) { println!("waiting for {device} to boot"); }
        std::thread::sleep(Duration::from_secs(2));
    }
}

/// `adb -s <device> <args>`: its stdout, or why it failed
fn adb(tools: &Tools, device: &str, args: &[&str]) -> Result<String, String> {
    let out = Command::new(tools.adb()).args(["-s", device]).args(args).output().map_err(|e| format!("cannot run adb: {e}"))?;
    if !out.status.success() {
        return Err(format!("android: `adb {}` failed:\n{}{}", args.join(" "), String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// The app's client binary for the device's ABI (cargo's output goes straight to the terminal)
fn build(t: &Target, tools: &Tools, abi: Abi) -> Result<PathBuf, String> {
    let bin = tools.llvm_bin()?;
    let clang = bin.join(format!("{}{MIN_SDK}-clang", abi.clang));
    let target = t.target.join("lazuli/android-build").join(t.renderer);
    // wry's build script writes the activity's Kotlin here (it must exist); `package` copies it into the project
    let kotlin = t.target.join("lazuli/android-build/kotlin");
    std::fs::create_dir_all(&kotlin).map_err(|e| format!("android: cannot make {}: {e}", kotlin.display()))?;
    // the binary as the activity loads it: Android's libraries, the JNI functions and `main` exported, 16 KB pages
    // (Android 15 devices may use them)
    let link = ["-landroid", "-llog", "-Wl,--export-dynamic", "-Wl,-z,max-page-size=16384"].map(|a| format!("-Clink-arg={a}"));
    let rustflags = [super::rustflags("android", t.renderer)].into_iter().chain(link).collect::<Vec<_>>().join("\x1f");
    let triple_env = abi.triple.replace('-', "_");
    let mut cmd = Command::new("cargo");
    cmd.args(["+stable", "build", "--target", abi.triple, "--bin", t.bin]);
    if t.release {
        cmd.arg("--release");
    } else {
        // a debug build's dependencies (all but the app's own crate) optimized for size, without debug info: unoptimized,
        // the counter with Blitz is a 160 MB library (65 MB so), more than an emulator's small disk may have room for,
        // and slow to draw
        cmd.args(["--config", "profile.dev.package.\"*\".opt-level=\"s\"", "--config", "profile.dev.package.\"*\".debug=false"]);
    }
    cmd.env("CARGO_TARGET_DIR", &target)
        .env("CARGO_ENCODED_RUSTFLAGS", rustflags)
        .env("LAZULI_CSS", super::css_env(t))
        .env(format!("CARGO_TARGET_{}_LINKER", triple_env.to_uppercase()), &clang)
        // (C and C++ that crates build with cc)
        .env(format!("CC_{triple_env}"), &clang)
        .env(format!("CXX_{triple_env}"), bin.join(format!("{}{MIN_SDK}-clang++", abi.clang)))
        .env(format!("AR_{triple_env}"), bin.join("llvm-ar"))
        .env("ANDROID_NDK_ROOT", &tools.ndk)
        .env("WRY_ANDROID_PACKAGE", PACKAGE)
        .env("WRY_ANDROID_LIBRARY", LIB)
        .env("WRY_ANDROID_KOTLIN_FILES_OUT_DIR", &kotlin)
        .current_dir(t.dir);
    println!("building {} for Android ({}, renderer {})", t.name, abi.triple, t.renderer);
    let status = cmd.status().map_err(|e| format!("cannot run cargo: {e}"))?;
    if !status.success() { return Err(format!("android: the build of {} failed", t.name)) }
    let exe = target.join(abi.triple).join(if t.release { "release" } else { "debug" }).join(t.bin);
    if !exe.exists() { return Err(format!("android: the build made no {}", exe.display())) }
    if t.renderer == "webview" && std::fs::read_dir(&kotlin).map(|d| d.count()).unwrap_or(0) == 0 {
        return Err(format!("android: wry wrote no Kotlin into {} (is wry in the build? `lazuli run --platform android` needs the webview renderer)", kotlin.display()));
    }
    Ok(exe)
}

/// `dev.lazuli.<name>`: each part of an application id is a letter, then letters, digits and `_`
fn application_id(name: &str) -> String {
    let mut n: String = name.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
    if !n.starts_with(|c: char| c.is_ascii_alphabetic()) { n.insert(0, 'a'); }
    format!("dev.lazuli.{n}")
}

/// The APK: the Gradle project (written where it changed, so Gradle redoes only what it must), built
fn package(t: &Target, tools: &Tools, abi: Abi, lib: &Path, id: &str) -> Result<PathBuf, String> {
    let dir = t.target.join("lazuli/android").join(t.renderer);
    let io = |what: &str, p: &Path, e: std::io::Error| format!("android: cannot {what} {}: {e}", p.display());
    let version = version(t.dir);
    let fill = |s: &str| s
        .replace("{{application_id}}", id)
        .replace("{{app_name}}", &xml_escape(t.name))
        .replace("{{compile_sdk}}", &TARGET_SDK.to_string())
        .replace("{{target_sdk}}", &TARGET_SDK.to_string())
        .replace("{{min_sdk}}", &MIN_SDK.to_string())
        .replace("{{version}}", &version)
        .replace("{{abis}}", &format!("\"{}\"", abi.name))
        .replace("{{permissions}}", &t.permissions.android_xml())
        .replace("{{deep_links}}", &t.deep_links.android_xml());
    for (path, contents) in PROJECT {
        let contents = match std::str::from_utf8(contents) {
            Ok(text) if text.contains("{{") => fill(text).into_bytes(),
            _ => contents.to_vec(),
        };
        write_if_changed(&dir.join(path), &contents)?;
    }
    write_if_changed(&dir.join("local.properties"), format!("sdk.dir={}\n", tools.sdk.display()).as_bytes())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let gradlew = dir.join("gradlew");
        std::fs::set_permissions(&gradlew, std::fs::Permissions::from_mode(0o755)).map_err(|e| io("make executable", &gradlew, e))?;
    }
    // the activity, and for the webview wry's Kotlin
    let into = dir.join("app/src/main/kotlin/dev/lazuli/main");
    let webview = t.renderer == "webview";
    write_if_changed(&into.join("MainActivity.kt"), fill(if webview { WEBVIEW_ACTIVITY } else { NATIVE_ACTIVITY }).as_bytes())?;
    if webview {
        let kotlin = t.target.join("lazuli/android-build/kotlin");
        for e in std::fs::read_dir(&kotlin).map_err(|e| io("read", &kotlin, e))?.flatten() {
            let contents = std::fs::read(e.path()).map_err(|err| io("read", &e.path(), err))?;
            write_if_changed(&into.join(e.file_name()), &contents)?;
        }
    }
    // the library, for this ABI only (another's left from an earlier run would go into the APK too)
    let jni = dir.join("app/src/main/jniLibs");
    for a in Abi::ALL.iter().filter(|a| a.name != abi.name) {
        let p = jni.join(a.name);
        if p.exists() { std::fs::remove_dir_all(&p).map_err(|e| io("remove", &p, e))?; }
    }
    let so = jni.join(abi.name).join(format!("lib{LIB}.so"));
    std::fs::create_dir_all(so.parent().unwrap()).map_err(|e| io("make", &so, e))?;
    // without its debug info (a debug build's is most of it: 100 MB for the counter, which an emulator's small disk
    // may not have room for); its symbols stay, for backtraces
    let strip = tools.llvm_bin()?.join("llvm-strip");
    let out = Command::new(&strip).arg("--strip-debug").arg(lib).arg("-o").arg(&so).output().map_err(|e| format!("cannot run {}: {e}", strip.display()))?;
    if !out.status.success() { return Err(format!("android: llvm-strip failed:\n{}", String::from_utf8_lossy(&out.stderr))) }

    let task = if t.release { "assembleRelease" } else { "assembleDebug" };
    let kind = if t.release { "release" } else { "debug" };
    let apk = dir.join("app/build/outputs/apk").join(kind).join(format!("app-{kind}.apk"));
    // (made anew: Gradle updates an APK in place, leaving the old library's room in it: 170 MB for 70 of content)
    if apk.exists() { std::fs::remove_file(&apk).map_err(|e| io("remove", &apk, e))?; }
    println!("packaging {} ({}: gradlew {task})", t.name, dir.display());
    let out = Command::new(dir.join("gradlew")).args([task, "--console=plain", "-q"])
        .env("JAVA_HOME", &tools.java_home).env("ANDROID_HOME", &tools.sdk).current_dir(&dir)
        .output().map_err(|e| format!("cannot run gradlew: {e}"))?;
    if !out.status.success() {
        return Err(format!("android: gradlew {task} failed:\n{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)));
    }
    if !apk.exists() { return Err(format!("android: gradlew made no {}", apk.display())) }
    Ok(apk)
}

fn write_if_changed(path: &Path, contents: &[u8]) -> Result<(), String> {
    if std::fs::read(path).is_ok_and(|c| c == contents) { return Ok(()) }
    if let Some(parent) = path.parent() { std::fs::create_dir_all(parent).map_err(|e| format!("android: cannot make {}: {e}", parent.display()))?; }
    std::fs::write(path, contents).map_err(|e| format!("android: cannot write {}: {e}", path.display()))
}

/// the package's version, from its Cargo.toml; 0.1.0 if it has none
fn version(dir: &Path) -> String {
    let toml = std::fs::read_to_string(dir.join("Cargo.toml")).unwrap_or_default();
    toml.lines()
        .find_map(|l| { let l = l.trim(); l.strip_prefix("version")?.trim_start().strip_prefix('=').map(|v| v.trim().trim_matches('"').to_string()) })
        .filter(|v| !v.is_empty() && !v.contains(['"', '\\', '$']))
        .unwrap_or_else(|| "0.1.0".into())
}

fn xml_escape(s: &str) -> String { s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('\'', "\\'") }

fn path_str(p: &Path) -> Result<&str, String> { p.to_str().ok_or_else(|| format!("android: a path that is not UTF-8: {}", p.display())) }

/// The environment the app gets (as the activity's `lazuli.env.NAME` extras): from `lazuli run`'s own,
/// LAZULI_WEBVIEW_TEST, RUST_BACKTRACE, RUST_LOG and WGPU_BACKEND. With Blitz in the emulator, WGPU_BACKEND is `gl`
/// unless set: wgpu's Vulkan backend crashes in the emulator's Vulkan driver (gfxstream: in
/// vkSetDebugUtilsObjectNameEXT, then in vkQueueSubmit), its OpenGL ES one works. A release build takes no
/// environment (only a debuggable one: else any app could set it), so the test hook needs a debug build.
fn env(t: &Target, tools: &Tools, device: &str) -> Result<Vec<(&'static str, String)>, String> {
    let mut env: Vec<(&'static str, String)> = ["LAZULI_WEBVIEW_TEST", "RUST_BACKTRACE", "RUST_LOG", "WGPU_BACKEND"].into_iter()
        .filter_map(|k| Some((k, std::env::var(k).ok()?)))
        // (the test hook is lazuli-webview's)
        .filter(|(k, _)| *k != "LAZULI_WEBVIEW_TEST" || t.renderer == "webview")
        .collect();
    let emulator = adb(tools, device, &["shell", "getprop", "ro.kernel.qemu"]).is_ok_and(|q| q.trim() == "1") || device.starts_with("emulator-");
    if t.renderer == "blitz" && emulator && !env.iter().any(|(k, _)| *k == "WGPU_BACKEND") {
        println!("(Blitz in the emulator: WGPU_BACKEND=gl; its Vulkan driver crashes wgpu)");
        env.push(("WGPU_BACKEND", "gl".into()));
    }
    if t.release && !env.is_empty() {
        if env.iter().any(|(k, _)| *k == "LAZULI_WEBVIEW_TEST") { return Err("android: the test hook (LAZULI_WEBVIEW_TEST) needs a debug build: a release build takes no environment".into()) }
        println!("(a release build takes no environment: {} not passed)", env.iter().map(|(k, _)| *k).collect::<Vec<_>>().join(", "));
        env.clear();
    }
    Ok(env)
}

/// Starts the app (a running one is stopped first) and prints what it prints (its logcat lines) until it exits (or
/// Ctrl-C, which leaves it running). With the test hook, until its `lazuli-test:` line. A crash is an error.
fn launch(tools: &Tools, device: &str, id: &str, env: &[(&str, String)]) -> Result<(), String> {
    let activity = format!("{id}/{PACKAGE}.MainActivity");
    adb(tools, device, &["shell", "am", "force-stop", id])?;
    let test = env.iter().any(|(k, _)| *k == "LAZULI_WEBVIEW_TEST");
    let mut start: Vec<String> = ["shell", "am", "start", "-W", "-n", &activity].map(String::from).to_vec();
    for (k, v) in env { start.extend(["--es".into(), format!("lazuli.env.{k}"), base64(v.as_bytes())]); }
    let out = adb(tools, device, &start.iter().map(String::as_str).collect::<Vec<_>>())?;
    if out.contains("Error") { return Err(format!("android: `am start` failed:\n{out}")) }
    let pid = pid_of(tools, device, id).ok_or_else(|| format!("android: {id} started, but is not running (`adb -s {device} logcat` may say why)"))?;
    if !test { println!("started {id} on {device} (process {pid}); its output follows (Ctrl-C stops following, the app goes on)"); }
    // its stdout and stderr (tao's tag), and how it may crash: a Java exception, a native signal. (The lines of this
    // process only: logcat prints those it already has, then follows.)
    let mut child = Command::new(tools.adb())
        .args(["-s", device, "logcat", "-v", "raw", &format!("--pid={pid}"), "-s", "RustStdoutStderr:V", "AndroidRuntime:E", "libc:F", "DEBUG:F"])
        .stdout(Stdio::piped()).stderr(Stdio::null()).spawn().map_err(|e| format!("cannot run adb logcat: {e}"))?;
    let (tx, rx) = std::sync::mpsc::channel();
    let stdout = child.stdout.take().unwrap();
    std::thread::spawn(move || { for line in BufReader::new(stdout).lines().map_while(Result::ok) { if tx.send(line).is_err() { break } } });
    let timeout = std::env::var("LAZULI_ANDROID_TEST_TIMEOUT").ok().and_then(|s| s.parse().ok()).unwrap_or(120);
    let deadline = Instant::now() + Duration::from_secs(timeout);
    let mut alive = true;
    let mut last_check = Instant::now();
    let mut crashed = false;
    let result = loop {
        if test && Instant::now() > deadline { break Err(format!("android: no `lazuli-test:` line from the app in {timeout} s")) }
        match rx.recv_timeout(Duration::from_millis(500)) {
            Ok(line) => {
                let line = line.trim_end();
                // (logcat's own header lines)
                if line.starts_with("--------- beginning of") { continue }
                println!("{line}");
                if test && line.starts_with("lazuli-test: ") { break Ok(()) }
                crashed |= line.starts_with("Fatal signal") || line.contains("FATAL EXCEPTION");
            }
            // (once it has exited, what logcat still had is printed: then done)
            Err(_) if !alive => break if crashed {
                Err(format!("android: the app crashed (`adb -s {device} logcat -b crash` has the backtrace)"))
            } else if test {
                Err("android: the app exited before its test called __lazuliTestDone".into())
            } else {
                Ok(())
            },
            Err(_) => {}
        }
        if alive && last_check.elapsed() > Duration::from_secs(1) {
            last_check = Instant::now();
            alive = pid_of(tools, device, id).as_deref() == Some(pid.as_str());
        }
    };
    let _ = child.kill();
    let _ = child.wait();
    result
}

/// The app's process id, while it runs
fn pid_of(tools: &Tools, device: &str, id: &str) -> Option<String> {
    let out = Command::new(tools.adb()).args(["-s", device, "shell", "pidof", id]).output().ok()?;
    let pid = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!pid.is_empty()).then_some(pid)
}

/// Standard base64 (with `=` padding): only `A-Za-z0-9+/=`, which `adb shell` passes through as one word
fn base64(bytes: &[u8]) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = chunk.iter().enumerate().fold(0u32, |n, (i, &b)| n | (b as u32) << (16 - 8 * i));
        for i in 0..4 {
            out.push(if i <= chunk.len() { ABC[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn base64() {
        assert_eq!(super::base64(b""), "");
        assert_eq!(super::base64(b"f"), "Zg==");
        assert_eq!(super::base64(b"fo"), "Zm8=");
        assert_eq!(super::base64(b"foo"), "Zm9v");
        assert_eq!(super::base64(b"foobar!"), "Zm9vYmFyIQ==");
    }

    #[test]
    fn application_id() {
        assert_eq!(super::application_id("counter"), "dev.lazuli.counter");
        assert_eq!(super::application_id("my-app"), "dev.lazuli.my_app");
        assert_eq!(super::application_id("3d"), "dev.lazuli.a3d");
    }
}
