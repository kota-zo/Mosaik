package app.omnichat

import android.app.Activity
import android.content.Context
import android.hardware.biometrics.BiometricManager
import android.hardware.biometrics.BiometricPrompt
import android.os.Build
import android.os.CancellationSignal
import android.os.SystemClock
import android.view.WindowManager
import java.io.File

/**
 * App lock: Omnichat asks for the fingerprint, face or screen lock when opened after a
 * minute away. Uses the platform prompt, so it works with whatever the phone has set up.
 */
object AppLock {
    /**
     * When the app went to the background (0: it has been in front since the last unlock).
     * Time since boot, which setting the clock back can't change.
     */
    @Volatile private var backgroundAt = 0L
    @Volatile var unlocked = false
        private set
    /** A system prompt is open: no second one, no lock while it covers the app. */
    @Volatile private var prompting = false
    /** Omnichat opened a picker, the camera…: coming back from it is not "coming back". */
    @Volatile private var awayAt = 0L

    fun available(context: Context): Boolean {
        val bm = context.getSystemService(BiometricManager::class.java) ?: return false
        val kinds = if (Build.VERSION.SDK_INT >= 30) BiometricManager.Authenticators.BIOMETRIC_WEAK or BiometricManager.Authenticators.DEVICE_CREDENTIAL
        else BiometricManager.Authenticators.BIOMETRIC_WEAK
        return if (Build.VERSION.SDK_INT >= 30) bm.canAuthenticate(kinds) == BiometricManager.BIOMETRIC_SUCCESS
        else {
            // Android 10 only answers for biometrics; the prompt also takes the PIN, pattern or
            // password (setDeviceCredentialAllowed), so a phone with only those can lock too.
            @Suppress("DEPRECATION")
            bm.canAuthenticate() == BiometricManager.BIOMETRIC_SUCCESS ||
                context.getSystemService(android.app.KeyguardManager::class.java)?.isDeviceSecure == true
        }
    }

    /**
     * Called when the last Omnichat screen leaves the foreground (calls included). The time is
     * kept even when a picker or a prompt is open: the user may leave from there and not come
     * back. (Skipping it while a prompt was open let a chat's unlock prompt, left with Home,
     * keep the whole app unlocked for good.) A prompt that succeeds clears it again.
     */
    fun left() { backgroundAt = SystemClock.elapsedRealtime() }

    /** Called before Omnichat opens another app's screen for a result (picker, camera). */
    fun stepAway() { awayAt = SystemClock.elapsedRealtime() }

    /** Omnichat itself just opened a picker or the camera (the screen leaving is that). */
    fun justSteppedAway(): Boolean = awayAt != 0L && SystemClock.elapsedRealtime() - awayAt < 3_000L

    /** Whether the lock screen must show now. */
    fun needed(context: Context): Boolean {
        if (!Prefs.appLock(context)) return false
        // The phone's screen lock was removed: nothing to unlock with, don't shut the user out.
        if (!available(context)) return false
        if (prompting) return false
        val lock = mustLock(SystemClock.elapsedRealtime(), unlocked, backgroundAt, awayAt, Prefs.lockDelay(context))
        awayAt = 0L
        backgroundAt = 0L
        if (lock) unlocked = false
        return lock
    }

    /**
     * Whether Mosaik would ask to be unlocked if opened now (the app lock is on): what a
     * notification may show depends on it. Changes nothing.
     */
    fun lockedNow(context: Context): Boolean {
        if (!Prefs.appLock(context) || !available(context)) return false
        if (!unlocked) return true
        return backgroundAt != 0L && SystemClock.elapsedRealtime() - backgroundAt >= Prefs.lockDelay(context)
    }

    /**
     * The rule itself, without the clock: locked unless unlocked and either back from a picker
     * Omnichat opened (within 10 minutes) or away for less than the lock delay.
     */
    internal fun mustLock(now: Long, unlocked: Boolean, backgroundAt: Long, awayAt: Long, delay: Long): Boolean {
        if (!unlocked) return true
        if (awayAt != 0L && now - awayAt < PICKER_GRACE) return false
        return backgroundAt != 0L && now - backgroundAt >= delay
    }

    private const val PICKER_GRACE = 10 * 60_000L

    /** After the lock is switched on (the user just proved it's them). */
    fun markUnlocked() { unlocked = true; backgroundAt = 0L }

    fun prompt(activity: Activity, title: String = tr("Unlock Mosaik"), done: (Boolean) -> Unit) {
        if (prompting) return
        prompting = true
        val b = BiometricPrompt.Builder(activity)
            .setTitle(title)
        if (Build.VERSION.SDK_INT >= 30) {
            b.setAllowedAuthenticators(BiometricManager.Authenticators.BIOMETRIC_WEAK or BiometricManager.Authenticators.DEVICE_CREDENTIAL)
        } else {
            @Suppress("DEPRECATION") b.setDeviceCredentialAllowed(true)
        }
        runCatching {
            b.build().authenticate(CancellationSignal(), activity.mainExecutor, object : BiometricPrompt.AuthenticationCallback() {
                override fun onAuthenticationSucceeded(result: BiometricPrompt.AuthenticationResult) {
                    prompting = false
                    markUnlocked()
                    done(true)
                }
                override fun onAuthenticationError(errorCode: Int, errString: CharSequence) {
                    prompting = false
                    done(false)
                }
            })
        }.onFailure { prompting = false; done(false) }
    }

    /** Hides the window's content from the recent apps and screenshots, when asked for. */
    fun applySecure(activity: Activity) {
        if (PrivateSpace.isOpen || Prefs.secureScreen(activity) || Shield.on(Shield.Part.SCREEN)) activity.window.addFlags(WindowManager.LayoutParams.FLAG_SECURE)
        else activity.window.clearFlags(WindowManager.LayoutParams.FLAG_SECURE)
        // Locked app: no picture of the chats in the recent apps either (as WhatsApp does).
        if (Build.VERSION.SDK_INT >= 33) activity.setRecentsScreenshotEnabled(!PrivateSpace.isOpen && !Prefs.appLock(activity))
    }

    /**
     * Android 10 to 12 have no setRecentsScreenshotEnabled: with the app lock on, the window is
     * made secure while it leaves the screen (its recents picture is taken then) and given back
     * its usual state when it returns ([applySecure]).
     */
    fun leavingScreen(activity: Activity) {
        if (Build.VERSION.SDK_INT < 33 && Prefs.appLock(activity)) activity.window.addFlags(WindowManager.LayoutParams.FLAG_SECURE)
    }
}

/**
 * Crash reports, kept on the phone: when Omnichat stops on an error, the report is written
 * to a file; on the next start the user may share it (or not). Nothing is sent by itself.
 */
object CrashReports {
    private fun dir(context: Context) = File(context.filesDir, "core/logs").apply { mkdirs() }

    fun install(context: Context) {
        val previous = Thread.getDefaultUncaughtExceptionHandler()
        Thread.setDefaultUncaughtExceptionHandler { thread, error ->
            runCatching {
                val info = context.packageManager.getPackageInfo(context.packageName, 0)
                val text = buildString {
                    appendLine("Mosaik ${info.versionName} (${info.longVersionCode})")
                    appendLine("Android ${Build.VERSION.RELEASE} (API ${Build.VERSION.SDK_INT}), ${Build.MANUFACTURER} ${Build.MODEL}")
                    appendLine("Thread: ${thread.name}")
                    appendLine()
                    appendLine(error.stackTraceToString())
                }
                File(dir(context), "crash-${System.currentTimeMillis()}.txt").writeText(text)
                // Counted for the anonymous statistics on the next start: the kind of error
                // only (its class name), never the report itself.
                Analytics.crashed(context, error)
            }
            previous?.uncaughtException(thread, error)
        }
    }

    /** The newest report not yet looked at, if any. */
    fun pending(context: Context): File? = dir(context).listFiles { f -> f.name.startsWith("crash-") && f.name.endsWith(".txt") }
        ?.maxByOrNull { it.lastModified() }

    /** The user decided (shared it or not): not asked again. Kept a week, for a problem report. */
    fun clear(context: Context) {
        val d = dir(context)
        d.listFiles { f -> f.name.startsWith("crash-") }?.forEach { it.renameTo(File(d, "seen-" + it.name)) }
        val weekAgo = System.currentTimeMillis() - 7 * 86_400_000L
        d.listFiles { f -> f.name.startsWith("seen-crash-") && f.lastModified() < weekAgo }?.forEach { it.delete() }
    }
}
