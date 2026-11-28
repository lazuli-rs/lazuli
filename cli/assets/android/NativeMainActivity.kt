// Lazuli's activity for the Blitz renderer: Android's NativeActivity, which loads the app's native library
// (libmain.so, the manifest's `android.app.lib_name`) and starts it through android-activity (winit's Android
// backend): `ANativeActivity_onCreate`, then the app's `android_main` (lazuli-blitz's). In a debuggable build, each
// intent extra `lazuli.env.NAME` (its value base64) becomes the environment variable NAME before the library starts,
// as in MainActivity.kt.
package dev.lazuli.main

import android.app.NativeActivity
import android.content.pm.ApplicationInfo
import android.os.Bundle
import android.system.Os
import android.util.Base64

class MainActivity : NativeActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        val debuggable = (applicationInfo.flags and ApplicationInfo.FLAG_DEBUGGABLE) != 0
        val extras = intent?.extras
        if (debuggable && extras != null) {
            for (key in extras.keySet()) {
                if (!key.startsWith(ENV_PREFIX)) continue
                val value = extras.getString(key) ?: continue
                Os.setenv(key.removePrefix(ENV_PREFIX), String(Base64.decode(value, Base64.DEFAULT), Charsets.UTF_8), true)
            }
        }
        super.onCreate(savedInstanceState)
    }

    companion object {
        private const val ENV_PREFIX = "lazuli.env."
    }
}
