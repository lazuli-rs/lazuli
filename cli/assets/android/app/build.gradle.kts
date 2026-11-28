plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
}

android {
    namespace = "{{application_id}}"
    compileSdk = {{compile_sdk}}
    defaultConfig {
        applicationId = "{{application_id}}"
        minSdk = {{min_sdk}}
        targetSdk = {{target_sdk}}
        versionCode = 1
        versionName = "{{version}}"
        ndk { abiFilters += listOf({{abis}}) }
    }
    buildTypes {
        getByName("debug") {
            isDebuggable = true
            isJniDebuggable = true
            isMinifyEnabled = false
            packaging {
                jniLibs.keepDebugSymbols.add("**/*.so")
            }
        }
        getByName("release") {
            isMinifyEnabled = true
            // unsigned unless the project adds a signing config: `lazuli run --release` signs it with the debug key
            signingConfig = signingConfigs.getByName("debug")
            proguardFiles(
                *fileTree(".") { include("**/*.pro") }
                    .plus(getDefaultProguardFile("proguard-android-optimize.txt"))
                    .toList().toTypedArray()
            )
        }
    }
    kotlinOptions {
        jvmTarget = "17"
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    sourceSets {
        getByName("main") {
            java.srcDirs("src/main/kotlin")
        }
    }
}

dependencies {
    implementation("androidx.webkit:webkit:1.13.0")
    implementation("androidx.appcompat:appcompat:1.7.1")
    implementation("androidx.lifecycle:lifecycle-process:2.8.7")
}
