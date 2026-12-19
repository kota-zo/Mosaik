import java.security.MessageDigest

plugins {
    alias(libs.plugins.android.application)
    alias(libs.plugins.kotlin.compose)
}

// A local build can include the v102 SDP dictionary obtained from its Instagram APK.
// Copy a single file so adjacent private files can never enter the assets tree.
abstract class PrepareInstagramDictionary : DefaultTask() {
    @get:InputFile
    @get:PathSensitive(PathSensitivity.NONE)
    abstract val dictionary: RegularFileProperty

    @get:OutputDirectory
    abstract val output: DirectoryProperty

    @TaskAction
    fun prepare() {
        val target = output.file("instagram-sdp/102.dict").get().asFile
        target.parentFile.mkdirs()
        dictionary.get().asFile.copyTo(target, overwrite = true)
    }
}

providers.gradleProperty("igSdpDictionary").orNull?.let { localDictionary ->
    androidComponents.onVariants { variant ->
        val suffix = variant.name.replaceFirstChar { it.uppercaseChar() }
        val prepare = tasks.register<PrepareInstagramDictionary>("prepare${suffix}InstagramDictionary") {
            dictionary.fileValue(project.file(localDictionary))
        }
        variant.sources.assets?.addGeneratedSourceDirectory(prepare, PrepareInstagramDictionary::output)
    }
}

// Mosaik's messaging engine: omnicore, in Rust (rust/omnicore), through its UniFFI bindings.
val engine = "rust"

// -Prelease=true: the published app (tools/build-release.sh). Its ID can never change once out,
// and it is signed with the release key (lab/secrets/release-signing.properties, never
// committed). Without it: the test app, which installs over the phone's test install.
val publishBuild = findProperty("release") == "true"
val releaseSigningFile = rootProject.file("../lab/secrets/release-signing.properties")
val releaseSigning: Map<String, String>? = releaseSigningFile.takeIf { it.exists() }?.readLines()
    ?.filter { "=" in it && !it.startsWith("#") }
    ?.associate { it.substringBefore("=").trim() to it.substringAfter("=").trim() }
val smsBuild = (findProperty("sms") as String?)?.let { it != "false" } ?: !publishBuild
if (publishBuild && releaseSigning == null) throw GradleException("-Prelease=true needs lab/secrets/release-signing.properties")
// The published APK takes only an engine built for it (tools/build-omnicore.sh with RELEASE=1
// PREMIUM=1 writes the stamp): a development engine unlocks every paid feature and must never
// be signed with the release key.
if (publishBuild) {
    val abis = (findProperty("abis") as String?)?.split(",") ?: listOf("arm64-v8a")
    for (abi in abis) {
        val lib = file("src/main/jniLibs/$abi/libomnicore.so")
        val stamp = file("src/main/jniLibs/$abi/libomnicore.release-sha256")
        val want = stamp.takeIf { it.exists() }?.readText()?.trim().orEmpty()
        val have = if (!lib.exists()) "" else MessageDigest.getInstance("SHA-256").digest(lib.readBytes()).joinToString("") { b -> "%02x".format(b) }
        if (want.isEmpty() || want != have) throw GradleException("-Prelease=true needs the engine built by tools/build-omnicore.sh with RELEASE=1 PREMIUM=1 ($abi)")
    }
}

android {
    namespace = "app.omnichat"
    compileSdk = 37

    defaultConfig {
        applicationId = if (publishBuild) "chat.mosaik" else "app.omnichat.experimental"
        minSdk = 29
        targetSdk = 36
        // Each published APK: versionCode +1 and a new versionName; the GitHub release is tagged
        // v<versionName> (the in-app updater compares the tag, then the APK's versionCode).
        versionCode = 21
        versionName = if (publishBuild) "1.0.0-beta.6" else "1.0.0-test"
        // -Pabis=arm64-v8a,x86_64 for emulator tests.
        // Where the source can be read, if it is published: -PsourceUrl=https://… or gradle.properties.
        buildConfigField("String", "ENGINE", "\"$engine\"")
        val sourceUrl = (findProperty("sourceUrl") as String?) ?: "https://github.com/kota-zo/Mosaik"
        val githubRepo = (findProperty("githubRepo") as String?)
            ?: sourceUrl.removePrefix("https://github.com/").removeSuffix(".git").trim('/').ifEmpty { "kota-zo/Mosaik" }
        buildConfigField("String", "SOURCE_URL", "\"$sourceUrl\"")
        buildConfigField("String", "GITHUB_REPO", "\"$githubRepo\"")
        // Where people talk about Mosaik and follow ideas (a Discord invite): -PcommunityUrl=https://… or
        // gradle.properties; none hides the links.
        buildConfigField("String", "COMMUNITY_URL", "\"${(findProperty("communityUrl") as String?).orEmpty()}\"")
        // The in-app updater (GitHub Releases): only in the published APK. -Pupdater=false for a
        // store build (Google Play forbids self-updating; drop REQUEST_INSTALL_PACKAGES there too).
        buildConfigField("boolean", "UPDATER", (publishBuild && findProperty("updater") != "false").toString())
        // The adb-only call test receiver is off in the published APK.
        manifestPlaceholders["testHooks"] = (!publishBuild).toString()
        // Snapchat is in the app; -Psnapchat=false leaves it out of a build.
        buildConfigField("boolean", "SNAPCHAT", (findProperty("snapchat") != "false").toString())
        // SMS: off in the published APK. Android's Play Protect blocks, with no way around it, any
        // app installed from a browser or file manager that asks to read SMS (an anti-fraud rule).
        // -Psms=true/false overrides; test builds keep SMS.
        buildConfigField("boolean", "SMS", smsBuild.toString())
        ndk { abiFilters += ((findProperty("abis") as String?)?.split(",") ?: listOf("arm64-v8a")) }
    }

    buildFeatures { compose = true; buildConfig = true }

    signingConfigs {
        if (releaseSigning != null) create("publish") {
            storeFile = File(releaseSigningFile.parentFile, releaseSigning.getValue("storeFile"))
            storePassword = releaseSigning.getValue("storePassword")
            keyAlias = releaseSigning.getValue("keyAlias")
            keyPassword = releaseSigning.getValue("keyPassword")
        }
    }

    buildTypes {
        release {
            // -Pdev=true (tools/build-release.sh DEV=1): not shrunk, quicker to build and test.
            val dev = findProperty("dev") == "true"
            isMinifyEnabled = !dev
            isShrinkResources = !dev
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"), "proguard-rules.pro")
            // The published app with the release key; test builds with the local debug key.
            signingConfig = signingConfigs.getByName(if (publishBuild) "publish" else "debug")
            // -Pdebuggable=true: installs over the same app with its data kept, so the
            // engine's database can be read with `adb shell run-as` while chasing a bug.
            isDebuggable = !publishBuild && findProperty("debuggable") == "true"
        }
    }
    packaging {
        // Compressed in the APK (smaller download).
        jniLibs {
            useLegacyPackaging = true
        }
    }
    // Without SMS: the permissions and components that make Android treat the app as an SMS app
    // are taken out of the manifest (src/nosms/AndroidManifest.xml, merged over the main one).
    if (!smsBuild) sourceSets["release"].manifest.srcFile("src/nosms/AndroidManifest.xml")
    sourceSets["main"].java.directories += "src/$engine/java"
    sourceSets["main"].kotlin.directories += "src/$engine/java"
    sourceSets["main"].assets.directories += "src/$engine/assets"
}

dependencies {
    // The Rust core's Kotlin bindings (UniFFI) call libomnicore.so through JNA.
    implementation("net.java.dev.jna:jna:5.17.0@aar")
    implementation(libs.androidx.core.ktx)
    // The login web views' client hints (WebSettingsCompat.setUserAgentMetadata).
    implementation("androidx.webkit:webkit:1.13.0")
    implementation("androidx.emoji2:emoji2-emojipicker:1.7.0")
    implementation(platform(libs.compose.bom))
    implementation(libs.compose.ui)
    implementation(libs.compose.foundation)
    implementation(libs.compose.material3)
    implementation(libs.compose.material.icons)
    implementation(libs.activity.compose)
    implementation(libs.lifecycle.runtime.compose)
    implementation(libs.coroutines.android)
    // Window size classes and the fold of foldable phones (two-pane layouts, hinge, tabletop).
    implementation(libs.androidx.window)
    // Drawn stickers (Discord, Telegram, WhatsApp).
    implementation("com.airbnb.android:lottie-compose:6.7.1")
    implementation(libs.media3.exoplayer)
    implementation(libs.media3.datasource)
    implementation(libs.media3.database)
    implementation(libs.media3.ui)
    testImplementation("junit:junit:4.13.2")
    // The JSON the engine answers with, read in unit tests (android.jar only has stubs of it).
    testImplementation("org.json:json:20240303")
}
