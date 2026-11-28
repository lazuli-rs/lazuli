//! (Android) the host's entry point. Android starts an app from an activity, which loads a shared library; a Lazuli
//! app is a binary (`fn main() { lazuli::mount(app) }`). As the Dioxus CLI does, `lazuli run --platform android`
//! links the binary as it is (a position-independent executable, which Android's loader also loads as a library) with
//! `-Wl,--export-dynamic`, and packs it as `lib/<abi>/libmain.so`. The activity is wry's (`WryActivity`, Kotlin that
//! wry's build script writes into the package `dev.lazuli.main`; ours is `dev.lazuli.main.MainActivity`), and its
//! native methods are the JNI functions tao's and wry's `android_binding!` define here. When the first activity is
//! created, tao starts the app's thread, which runs [`root`]: the binary's own `main`, found by name in the loaded
//! library. From there everything is as on the desktop: `main` calls `lazuli::mount`, which calls
//! `lazuli_webview::launch` (tao's event loop and window, wry's webview: Android's WebView).
//!
//! The package `dev.lazuli.main` is the same for every app (the JNI names of these functions are made from it); the
//! app's own id (`dev.lazuli.<name>`) is the APK's application id.
//!
//! Environment: Android gives an app no environment of its own, so in a debuggable build the activity sets the
//! environment variable NAME from each intent extra `lazuli.env.NAME` (its value base64) before this library starts:
//! `lazuli run` passes LAZULI_WEBVIEW_TEST that way (`adb shell am start ... --es lazuli.env.LAZULI_WEBVIEW_TEST
//! <base64>`). What the app prints (stdout, stderr) goes to logcat, tag `RustStdoutStderr` (tao's pipe).
use std::ffi::{c_char, c_int, c_void};

extern "C" {
    // (bionic's libc; the binary links it anyway)
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
}

/// bionic's RTLD_DEFAULT: 0 on 64-bit, -1 on 32-bit
#[cfg(target_pointer_width = "64")]
const RTLD_DEFAULT: *mut c_void = std::ptr::null_mut();
#[cfg(target_pointer_width = "32")]
const RTLD_DEFAULT: *mut c_void = usize::MAX as *mut c_void;

/// Holds the JNI functions of the activity (`Java_dev_lazuli_main_Rust_*`, `..._RustWebChromeClient_*`): the macros
/// define them as `#[no_mangle]` items inside this function; it is never called. Being `#[no_mangle]` itself keeps it
/// (and with it them) in the linked binary, and `--export-dynamic` makes them visible to the JVM.
#[no_mangle]
#[inline(never)]
pub extern "C" fn lazuli_android_bindings() {
    tao::android_binding!(dev_lazuli, main, Rust, wry::android_setup, root, tao);
    wry::android_binding!(dev_lazuli, main, wry);
}

/// The app's thread (tao starts it when the first activity is created): runs the binary's `main` as if Android had
/// started the executable, and ends the process with its exit code. A panic out of it aborts (it may not unwind
/// into the JVM).
fn root() {
    let main = unsafe { dlsym(RTLD_DEFAULT, c"main".as_ptr()) };
    if main.is_null() {
        eprintln!("lazuli: no `main` in libmain.so: is it the app's binary, linked with -Wl,--export-dynamic?");
        std::process::abort()
    }
    // (C's main: argc, argv; std reads its arguments from these)
    let main: extern "C" fn(c_int, *const *const c_char) -> c_int = unsafe { std::mem::transmute(main) };
    let code = match std::panic::catch_unwind(|| main(0, std::ptr::null())) {
        Ok(code) => code,
        Err(_) => std::process::abort(),
    };
    exit(code)
}

/// Ends the process after what it printed has reached logcat. stdout and stderr are a pipe that a thread of tao's
/// copies to logcat, line by line; ending the process right after a `println!` can lose that line (the host's
/// `lazuli-test: ...` line, which `lazuli run` waits for). The host calls this instead of `std::process::exit` on
/// Android.
pub(crate) fn exit(code: c_int) -> ! {
    use std::io::Write;
    let _ = std::io::stdout().flush();
    let _ = std::io::stderr().flush();
    std::thread::sleep(std::time::Duration::from_millis(300));
    std::process::exit(code)
}
