package app.omnichat

import android.content.Context
import android.content.Intent
import android.content.pm.PackageInfo
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.provider.Settings
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.core.content.FileProvider
import app.omnichat.ui.AppleColors
import app.omnichat.ui.Banner
import app.omnichat.ui.LocalSkin
import app.omnichat.ui.MosaikSheet
import app.omnichat.ui.SheetButton
import app.omnichat.ui.SheetCard
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONObject
import java.io.File
import java.net.HttpURLConnection
import java.net.URL
import java.security.MessageDigest

data class GitHubRelease(
    val tagName: String,
    val version: String,
    val name: String,
    val notes: String,
    val apkUrl: String,
    val htmlUrl: String,
    val sizeBytes: Long,
    /** The asset's SHA-256 as GitHub computed it ("" when GitHub gives none). */
    val sha256: String = "",
)

/**
 * In-app updater backed by GitHub Releases (`https://api.github.com/repos/<repo>/releases`),
 * only in builds that come from there (BuildConfig.UPDATER: the published APK; never a store build).
 *
 * Nothing is installed silently: the APK is downloaded over HTTPS into the cache, checked (its
 * SHA-256 against the one GitHub publishes for the asset, then that it is Mosaik itself — same
 * application ID, a higher version code, signed with the same key as this install), and only
 * then handed to Android's package installer, which asks the user to confirm. Android itself
 * also refuses an update signed with another key. A repository with no release yet (or not
 * created yet) answers 404: the app then simply has no update.
 */
object GitHubUpdater {
    private const val PREF_FILE = "mosaik_updater"
    private const val KEY_LAST_CHECK = "last_check"
    private const val KEY_SKIPPED = "skipped_version"
    private const val CHECK_INTERVAL_MS = 6 * 3_600_000L
    private const val MAX_APK_BYTES = 400L * 1024 * 1024

    /** Whether this build updates itself from GitHub (not a test build, not a store build). */
    val enabled: Boolean get() = BuildConfig.UPDATER

    val repoSlug: String
        get() = BuildConfig.GITHUB_REPO.ifBlank { "kota-zo/Mosaik" }

    /** A beta build (1.0.0-beta.2) is offered the next betas and the releases; a release only releases. */
    private val beta: Boolean get() = BuildConfig.VERSION_NAME.contains("-beta", ignoreCase = true)

    private fun prefs(context: Context) = context.getSharedPreferences(PREF_FILE, Context.MODE_PRIVATE)

    fun skipVersion(context: Context, version: String) {
        prefs(context).edit().putString(KEY_SKIPPED, version).apply()
    }

    /**
     * Compares versions as semver does: `1.2.0` > `1.0.0`, `1.0.0` > `1.0.0-beta.3`,
     * `1.0.0-beta.10` > `1.0.0-beta.9`, any of them > `1.0.0-test`.
     */
    fun isNewer(remote: String, local: String): Boolean {
        fun clean(v: String) = v.trim().removePrefix("v").removePrefix("V")
        fun base(v: String): List<Int> = clean(v).substringBefore('-').split('.').map { it.toIntOrNull() ?: 0 }
        fun pre(v: String): List<String> = clean(v).substringAfter('-', "").split('.').filter { it.isNotEmpty() }
        val r = base(remote)
        val l = base(local)
        for (i in 0 until maxOf(r.size, l.size)) {
            val rv = r.getOrElse(i) { 0 }
            val lv = l.getOrElse(i) { 0 }
            if (rv != lv) return rv > lv
        }
        val rp = pre(remote)
        val lp = pre(local)
        // Same base: a release is newer than any pre-release of it.
        if (rp.isEmpty() || lp.isEmpty()) return rp.isEmpty() && lp.isNotEmpty()
        for (i in 0 until maxOf(rp.size, lp.size)) {
            val a = rp.getOrNull(i) ?: return false
            val b = lp.getOrNull(i) ?: return true
            if (a == b) continue
            val an = a.toIntOrNull()
            val bn = b.toIntOrNull()
            return when {
                an != null && bn != null -> an > bn
                an != null -> false
                bn != null -> true
                // "test" builds are below everything published.
                b.equals("test", true) -> true
                a.equals("test", true) -> false
                else -> a > b
            }
        }
        return false
    }

    suspend fun check(context: Context, force: Boolean = false): Result<GitHubRelease?> = withContext(Dispatchers.IO) {
        runCatching {
            if (!enabled) {
                if (force) error(tr("This version of Mosaik is updated where it was installed from."))
                return@runCatching null
            }
            val p = prefs(context)
            val now = System.currentTimeMillis()
            if (!force && now - p.getLong(KEY_LAST_CHECK, 0L) < CHECK_INTERVAL_MS) return@runCatching null
            // The list (newest first) holds the pre-releases too, which /releases/latest skips.
            val url = URL("https://api.github.com/repos/$repoSlug/releases?per_page=15")
            val conn = (url.openConnection() as HttpURLConnection).apply {
                connectTimeout = 10_000
                readTimeout = 15_000
                setRequestProperty("Accept", "application/vnd.github+json")
                setRequestProperty("User-Agent", "Mosaik/${BuildConfig.VERSION_NAME}")
            }
            val code = conn.responseCode
            if (code == 404) {
                // No release published yet (or the repository does not exist yet).
                p.edit().putLong(KEY_LAST_CHECK, now).apply()
                if (force) error(tr("No version is published on GitHub yet."))
                return@runCatching null
            }
            if (code == 403 || code == 429) error(tr("GitHub is busy, try again in a while."))
            if (code !in 200..299) error(tr("GitHub answered %1\$s", code))
            val body = conn.inputStream.bufferedReader().use { it.readText() }
            p.edit().putLong(KEY_LAST_CHECK, now).apply()

            val list = org.json.JSONArray(body)
            val obj = (0 until list.length()).mapNotNull { list.optJSONObject(it) }
                .filter { !it.optBoolean("draft") && (beta || !it.optBoolean("prerelease")) }
                // Only the phone's releases: the desktop app's, on the same page, carry no APK.
                .filter { r -> r.optJSONArray("assets")?.let { a -> (0 until a.length()).any { a.optJSONObject(it)?.optString("name")?.lowercase()?.endsWith(".apk") == true } } == true }
                .map { it to it.optString("tag_name").removePrefix("v").removePrefix("V") }
                .filter { (_, v) -> v.isNotBlank() }
                .fold(null as Pair<JSONObject, String>?) { best, cur -> if (best == null || isNewer(cur.second, best.second)) cur else best }
                ?.first ?: return@runCatching null
            val tag = obj.optString("tag_name")
            val version = tag.removePrefix("v").removePrefix("V")
            if (!isNewer(version, BuildConfig.VERSION_NAME)) return@runCatching null
            if (!force && p.getString(KEY_SKIPPED, "") == version) return@runCatching null

            val assets = obj.optJSONArray("assets")
            // The phone's ABIs, the one it prefers first (Build.SUPPORTED_ABIS is in that order).
            val abis = Build.SUPPORTED_ABIS.map { it.lowercase() }
            val notes = obj.optString("body")
            var bestUrl = ""
            var bestSize = 0L
            var bestSha = ""
            var bestScore = -1
            if (assets != null) {
                for (i in 0 until assets.length()) {
                    val a = assets.optJSONObject(i) ?: continue
                    val name = a.optString("name").lowercase()
                    if (!name.endsWith(".apk")) continue
                    val dl = a.optString("browser_download_url")
                    if (!dl.startsWith("https://github.com/")) continue
                    // An APK made for one ABI: the higher the phone prefers it, the better; one
                    // for an ABI the phone can't run is never taken. One without an ABI in its
                    // name (universal) comes after any that fits (its libraries are checked
                    // once downloaded).
                    val score = when (val abi = apkAbi(name)) {
                        null -> 0
                        else -> abis.indexOf(abi).takeIf { it >= 0 }?.let { 100 - it } ?: continue
                    }
                    if (score > bestScore) {
                        bestScore = score
                        bestUrl = dl
                        bestSize = a.optLong("size", 0L)
                        // GitHub's digest, else one the release notes give beside the file's name.
                        bestSha = a.optString("digest").takeIf { it.startsWith("sha256:") }?.removePrefix("sha256:")?.lowercase()
                            ?: notesSha256(notes, a.optString("name")).orEmpty()
                    }
                }
            }
            GitHubRelease(
                tagName = tag,
                version = version,
                name = obj.optString("name").ifBlank { "Mosaik $version" },
                notes = obj.optString("body").trim(),
                apkUrl = bestUrl,
                htmlUrl = obj.optString("html_url").takeIf { it.startsWith("https://github.com/") } ?: "https://github.com/$repoSlug/releases/latest",
                sizeBytes = bestSize,
                sha256 = bestSha,
            )
        }
    }

    private val mainHandler by lazy { android.os.Handler(android.os.Looper.getMainLooper()) }

    suspend fun downloadAndInstall(
        context: Context,
        release: GitHubRelease,
        onProgress: (Float) -> Unit,
    ): Result<Unit> = withContext(Dispatchers.IO) {
        runCatching {
            if (release.apkUrl.isBlank()) {
                withContext(Dispatchers.Main) {
                    context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(release.htmlUrl)).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
                }
                return@runCatching
            }
            // Android asks once whether Mosaik may install apps; without it, its settings page.
            if (!context.packageManager.canRequestPackageInstalls()) {
                withContext(Dispatchers.Main) {
                    runCatching {
                        context.startActivity(
                            Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES, Uri.parse("package:${context.packageName}"))
                                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK),
                        )
                    }
                }
                error(tr("Allow Mosaik to install the update, then tap \"Download & install\" again."))
            }
            val dir = File(context.cacheDir, "updates").apply { mkdirs() }
            dir.listFiles()?.forEach { it.delete() }
            val safeVer = release.version.replace(Regex("[^0-9A-Za-z._-]"), "_")
            val target = File(dir, "mosaik-$safeVer.apk")
            val conn = (URL(release.apkUrl).openConnection() as HttpURLConnection).apply {
                instanceFollowRedirects = true
                connectTimeout = 15_000
                readTimeout = 60_000
                setRequestProperty("User-Agent", "Mosaik/${BuildConfig.VERSION_NAME}")
            }
            if (conn.responseCode !in 200..299) error(tr("Download failed: HTTP %1\$s", conn.responseCode))
            // Redirects (to GitHub's file servers) must stay on HTTPS.
            if (conn.url.protocol != "https") error(tr("Download failed"))
            val total = conn.contentLengthLong.takeIf { it > 0 } ?: release.sizeBytes
            if (total > MAX_APK_BYTES) error(tr("Download failed"))
            val sha = MessageDigest.getInstance("SHA-256")
            var done = 0L
            var lastPct = -1
            try {
                conn.inputStream.use { input ->
                    target.outputStream().use { out ->
                        val buf = ByteArray(64 * 1024)
                        while (true) {
                            val n = input.read(buf)
                            if (n <= 0) break
                            out.write(buf, 0, n)
                            sha.update(buf, 0, n)
                            done += n
                            if (done > MAX_APK_BYTES) error(tr("Download failed"))
                            val pct = if (total > 0) (done * 100 / total).toInt() else -1
                            if (pct != lastPct && pct >= 0) {
                                lastPct = pct
                                // Posted, not waited for: the download no longer stops at each
                                // percent until the screen is free (a busy screen slowed it down).
                                val p = (pct / 100f).coerceIn(0f, 1f)
                                mainHandler.post { onProgress(p) }
                            }
                        }
                    }
                }
                if (total > 0 && done != total) error(tr("Download failed"))
                val sum = sha.digest().joinToString("") { "%02x".format(it) }
                if (release.sha256.isNotEmpty() && sum != release.sha256) error(tr("The downloaded file is damaged. Try again."))
                verifyApk(context, target)
                checkAbi(target)
            } catch (e: Throwable) {
                target.delete()
                throw e
            }
            val uri = FileProvider.getUriForFile(context, "${BuildConfig.APPLICATION_ID}.files", target)
            val install = Intent(Intent.ACTION_VIEW).apply {
                setDataAndType(uri, "application/vnd.android.package-archive")
                addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_ACTIVITY_NEW_TASK)
            }
            withContext(Dispatchers.Main) {
                context.startActivity(install)
            }
        }
    }

    /** The ABI an APK's file name says it is made for (null: none, a universal APK). */
    private fun apkAbi(name: String): String? = when {
        "arm64" in name || "aarch64" in name -> "arm64-v8a"
        "armeabi-v7a" in name || "armv7" in name -> "armeabi-v7a"
        "armeabi" in name -> "armeabi"
        "x86_64" in name || "x86-64" in name -> "x86_64"
        "x86" in name -> "x86"
        else -> null
    }

    /** A SHA-256 the release notes give on the line of [file] (as sha256sum prints it), else null. */
    private fun notesSha256(notes: String, file: String): String? {
        if (file.isBlank()) return null
        val hex = Regex("\\b[0-9a-fA-F]{64}\\b")
        return notes.lineSequence().filter { it.contains(file, ignoreCase = true) }
            .firstNotNullOfOrNull { hex.find(it)?.value?.lowercase() }
    }

    /**
     * The native libraries the APK holds must include one of the phone's ABIs (an APK built for
     * arm64 only can't run on a 32-bit or x86 phone, whatever its name). An APK without native
     * libraries runs anywhere.
     */
    private fun checkAbi(apk: File) {
        val libs = java.util.zip.ZipFile(apk).use { z ->
            z.entries().asSequence().map { it.name }.filter { it.startsWith("lib/") }.mapNotNull { it.split('/').getOrNull(1) }.toSet()
        }
        if (libs.isNotEmpty() && Build.SUPPORTED_ABIS.none { it in libs }) error(tr("This update is not made for this phone."))
    }

    /**
     * The downloaded file must be Mosaik itself: this application ID, a newer version code, and
     * signed by this install's key (a rotated key keeps the old one in its history).
     */
    private fun verifyApk(context: Context, apk: File) {
        val pm = context.packageManager
        val flags = PackageManager.GET_SIGNING_CERTIFICATES
        val info = (
            if (Build.VERSION.SDK_INT >= 33) pm.getPackageArchiveInfo(apk.path, PackageManager.PackageInfoFlags.of(flags.toLong()))
            else @Suppress("DEPRECATION") pm.getPackageArchiveInfo(apk.path, flags)
            ) ?: error(tr("The downloaded file is not a valid app."))
        if (info.packageName != context.packageName) error(tr("The downloaded file is not Mosaik."))
        val mine = if (Build.VERSION.SDK_INT >= 33) pm.getPackageInfo(context.packageName, PackageManager.PackageInfoFlags.of(flags.toLong()))
        else @Suppress("DEPRECATION") pm.getPackageInfo(context.packageName, flags)
        if (info.longVersionCode <= mine.longVersionCode) error(tr("The downloaded version is not newer than this one."))
        val ours = signers(mine, history = false)
        val theirs = signers(info, history = true)
        if (ours.isEmpty() || theirs.isEmpty() || !theirs.containsAll(ours)) error(tr("The downloaded file is not signed by Mosaik."))
    }

    private fun signers(p: PackageInfo, history: Boolean): Set<String> {
        val s = p.signingInfo ?: return emptySet()
        val certs = when {
            s.hasMultipleSigners() -> s.apkContentsSigners
            history -> s.signingCertificateHistory
            else -> s.apkContentsSigners
        } ?: return emptySet()
        return certs.map { c -> MessageDigest.getInstance("SHA-256").digest(c.toByteArray()).joinToString("") { "%02x".format(it) } }.toSet()
    }
}

@Composable
fun UpdateDialog(release: GitHubRelease, close: () -> Unit) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var downloading by remember { mutableStateOf(false) }
    var progress by remember { mutableFloatStateOf(0f) }
    var error by remember { mutableStateOf<String?>(null) }

    val skin = LocalSkin.current
    // Pulled down during a download: the download goes on, a failure then shows in a banner.
    var hidden by remember { mutableStateOf(false) }
    MosaikSheet(
        title = tr("Update available: %1\$s", release.version),
        subtitle = tr("Current version: %1\$s", BuildConfig.VERSION_NAME),
        onDismiss = { if (!downloading) close() else hidden = true },
    ) { sheet ->
        if (release.notes.isNotEmpty() || downloading || error != null) SheetCard {
            Column(Modifier.fillMaxWidth().heightIn(max = 360.dp).verticalScroll(rememberScrollState()).padding(16.dp)) {
                if (release.notes.isNotEmpty()) {
                    Text(tr("What's new"), fontWeight = FontWeight.SemiBold, style = MaterialTheme.typography.labelLarge, color = skin.text)
                    Column(Modifier.padding(top = 4.dp)) { app.omnichat.ui.ReleaseNotes(release.notes) }
                }
                if (downloading) {
                    Spacer(Modifier.height(12.dp))
                    if (progress > 0f) LinearProgressIndicator(progress = { progress }, modifier = Modifier.fillMaxWidth())
                    else LinearProgressIndicator(modifier = Modifier.fillMaxWidth())
                    Text(
                        tr("Downloading… %1\$s%%", (progress * 100).toInt()),
                        style = MaterialTheme.typography.labelSmall, color = skin.textDim,
                        modifier = Modifier.padding(top = 4.dp),
                    )
                }
                error?.let {
                    Text(it, color = AppleColors.iosRed(skin.dark), style = MaterialTheme.typography.bodySmall, modifier = Modifier.padding(top = 8.dp))
                }
            }
        }
        SheetButton(
            if (release.apkUrl.isNotBlank()) tr("Download & install") else tr("Open on GitHub"),
            enabled = !downloading,
            onClick = {
                downloading = true
                error = null
                scope.launch {
                    GitHubUpdater.downloadAndInstall(context, release) { progress = it }
                        .onSuccess { downloading = false; if (hidden) close() else sheet.close() }
                        .onFailure {
                            downloading = false
                            error = it.shown ?: tr("Download failed")
                            if (hidden) { Banner.error(error.orEmpty()); close() }
                        }
                }
            },
        )
        if (!downloading) SheetButton(tr("Skip this version"), primary = false, onClick = {
            sheet.close { GitHubUpdater.skipVersion(context, release.version) }
        })
    }
}
