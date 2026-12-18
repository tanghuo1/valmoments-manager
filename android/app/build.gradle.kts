plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
}

// 手机 App 自己的版本号（和电脑端分开），写在 android/version.txt
val appVer = rootProject.file("version.txt").readText().trim().ifBlank { "1.0" }
val parts = appVer.split(".").map { it.toIntOrNull() ?: 0 }
val vCode = (parts.getOrElse(0) { 0 } * 10000) + (parts.getOrElse(1) { 0 } * 100) + parts.getOrElse(2) { 0 }

android {
    namespace = "com.valmoments.app"
    compileSdk = 35
    defaultConfig {
        applicationId = "com.valmoments.app"
        minSdk = 26
        targetSdk = 35
        versionCode = if (vCode > 0) vCode else 1
        versionName = appVer
    }
    signingConfigs {
        create("release") {
            storeFile = file("release.p12")
            storeType = "pkcs12"
            storePassword = System.getenv("VM_KS_PASS") ?: "vmks2026"
            keyAlias = "valmoments"
            keyPassword = System.getenv("VM_KS_PASS") ?: "vmks2026"
        }
    }
    buildTypes {
        release {
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"), "proguard-rules.pro")
            signingConfig = signingConfigs.getByName("release")
        }
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    kotlinOptions { jvmTarget = "17" }
    packaging { resources { excludes += setOf("META-INF/**", "kotlin/**", "DebugProbesKt.bin") } }
    dependenciesInfo { includeInApk = false; includeInBundle = false }
}

dependencies {
    implementation("com.journeyapps:zxing-android-embedded:4.3.0")
    // 扫码库申请相机权限要用 ContextCompat / ActivityCompat，它自己不带
    implementation("androidx.core:core:1.13.1")
    implementation("com.google.zxing:core:3.5.3")
}
