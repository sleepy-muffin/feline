plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
    id("org.jetbrains.kotlin.plugin.compose")
}

val appVersion = rootProject.file("../VERSION").readText().trim()
val appVersionParts = appVersion.substringBefore('-').split('.').map { it.toIntOrNull() ?: 0 }
val appVersionCode = maxOf(
    1,
    appVersionParts.getOrElse(0) { 0 } * 10000 +
        appVersionParts.getOrElse(1) { 0 } * 100 +
        appVersionParts.getOrElse(2) { 0 }
)

// Distribution splits: a device needs exactly one ABI, so the arm64 APK is the
// only file most users download. The universal APK stays as the last resort for
// unusual devices and as the updater's mirror fallback.
val abiSplits = listOf("armeabi-v7a", "arm64-v8a", "x86", "x86_64")

// The release key comes from the environment and nothing else. A fallback to
// the debug keystore would produce an APK that Android treats as a different
// app, so the next real release could not upgrade an installed copy.
val releaseKeystore = System.getenv("FELINE_KEYSTORE")
val releaseKeystorePass = System.getenv("FELINE_KEYSTORE_PASS")
val releaseKeyAlias = System.getenv("FELINE_KEY_ALIAS")
val releaseKeyPass = System.getenv("FELINE_KEY_PASS") ?: releaseKeystorePass

android {
    namespace = "top.felineio.feline.android"
    compileSdk = 35

    // Release builds are signed here, not after packaging: an unsigned APK in
    // app/build/outputs is not installable (Android rejects it while collecting
    // certificates), and it is far too easy to grab that file by mistake.
    signingConfigs {
        create("release") {
            // Left unset without a key; release packaging then fails (see the
            // task-graph check below) rather than quietly signing with debug.
            if (releaseKeystore != null) {
                storeFile = file(releaseKeystore)
                storePassword = releaseKeystorePass
                keyAlias = releaseKeyAlias
                keyPassword = releaseKeyPass
            }
        }
    }

    defaultConfig {
        applicationId = "top.felineio.feline.android"
        minSdk = 26
        targetSdk = 35
        versionCode = appVersionCode
        versionName = appVersion
        buildConfigField("String", "APP_VERSION", "\"$appVersion\"")
        buildConfigField(
            "String",
            "UPDATE_MANIFEST_URL",
            "\"https://dl.felineio.top/update.json\""
        )
    }

    splits {
        abi {
            isEnable = true
            reset()
            include(*abiSplits.toTypedArray())
            isUniversalApk = true
        }
    }

    buildTypes {
        release {
            signingConfig = signingConfigs.getByName("release")
        }
    }

    buildFeatures {
        compose = true
        buildConfig = true
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    kotlinOptions { jvmTarget = "17" }

    // Release APKs are named after the files the updater publishes:
    // `feline-0.1.0-arm64_v8a.apk` (ABI underscored) and
    // `feline-0.1.0-universal.apk`. Debug builds keep AGP's own names so the
    // adb install task stays version-independent.
    @Suppress("DEPRECATION")
    applicationVariants.all {
        if (buildType?.name != "release") return@all
        outputs.all {
            val output = this as com.android.build.gradle.internal.api.BaseVariantOutputImpl
            val abi = output.getFilter("ABI")
            val name = "feline-$appVersion-" + (abi?.replace('-', '_') ?: "universal")
            output.outputFileName = "$name.apk"
        }
    }
}

// Packaging a release APK without the project key is a mistake, not a
// convenience, so it stops the build with one clear message. The check runs
// once the task graph is known: debug builds and the CI check tasks never
// package a release, and they must keep working without secrets.
gradle.taskGraph.whenReady {
    // `packageReleaseResources` is excluded: it is part of the compile path
    // (`compileReleaseKotlin` depends on it) and packs resources, not an APK.
    val packaging = allTasks.any { task ->
        task.path.startsWith(":app:") &&
            task.name.startsWith("packageRelease") && task.name != "packageReleaseResources"
    }
    if (!packaging) return@whenReady

    val missing = buildList {
        if (releaseKeystore == null) add("FELINE_KEYSTORE")
        if (releaseKeystorePass == null) add("FELINE_KEYSTORE_PASS")
        if (releaseKeyAlias == null) add("FELINE_KEY_ALIAS")
    }
    if (missing.isNotEmpty()) {
        throw GradleException(
            "Release APKs are signed with the project's key, but " +
                "${missing.joinToString()} must be set. See \"Release signing\" in " +
                "README.md; debug builds need no key."
        )
    }

    val keystore = releaseKeystore
    if (keystore != null && !file(keystore).isFile) {
        throw GradleException(
            "FELINE_KEYSTORE points to $keystore, which does not exist."
        )
    }
}

dependencies {
    implementation(platform("androidx.compose:compose-bom:2024.12.01"))
    implementation("androidx.activity:activity-compose:1.10.0")
    implementation("androidx.compose.ui:ui")
    implementation("androidx.compose.ui:ui-graphics")
    implementation("androidx.compose.ui:ui-tooling-preview")
    implementation("androidx.compose.material3:material3")
    implementation("androidx.compose.material:material-icons-extended")
    implementation("androidx.lifecycle:lifecycle-runtime-ktx:2.8.7")
    implementation("androidx.lifecycle:lifecycle-viewmodel-compose:2.8.7")
    implementation("net.java.dev.jna:jna:5.19.1@aar")
    implementation("org.jetbrains.kotlinx:kotlinx-coroutines-android:1.9.0")
    debugImplementation("androidx.compose.ui:ui-tooling")
}
