//! (Android) the entry point: winit runs in a NativeActivity (android-activity's `native-activity`), which loads the
//! app's binary as `libmain.so` (`lazuli run --platform android --renderer blitz`) and calls `android_main` on a
//! thread of its own. That keeps the `AndroidApp` for Blitz's event loop and runs the binary's own `main`, which
//! calls `lazuli::mount` as on the desktop.
use std::ffi::{c_char, c_int, c_void};
use winit::platform::android::activity::AndroidApp;

extern "C" {
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
}

/// bionic's RTLD_DEFAULT: 0 on 64-bit, -1 on 32-bit
#[cfg(target_pointer_width = "64")]
const RTLD_DEFAULT: *mut c_void = std::ptr::null_mut();
#[cfg(target_pointer_width = "32")]
const RTLD_DEFAULT: *mut c_void = usize::MAX as *mut c_void;

#[no_mangle]
fn android_main(app: AndroidApp) {
    blitz_shell::set_android_app(app);
    let main = unsafe { dlsym(RTLD_DEFAULT, c"main".as_ptr()) };
    if main.is_null() {
        eprintln!("lazuli: no `main` in libmain.so: is it the app's binary, linked with -Wl,--export-dynamic?");
        std::process::abort()
    }
    // (C's main: argc, argv)
    let main: extern "C" fn(c_int, *const *const c_char) -> c_int = unsafe { std::mem::transmute(main) };
    let code = main(0, std::ptr::null());
    use std::io::Write;
    let _ = std::io::stdout().flush();
    // (what it printed reaches logcat through a pipe and a thread: give it the time)
    std::thread::sleep(std::time::Duration::from_millis(300));
    std::process::exit(code)
}
