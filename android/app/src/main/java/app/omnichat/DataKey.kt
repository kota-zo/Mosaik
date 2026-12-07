package app.omnichat

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.Log
import java.io.File
import java.io.FileOutputStream
import java.security.KeyStore
import java.security.SecureRandom
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.Mac
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec
import javax.crypto.spec.SecretKeySpec

/**
 * The phone's data key: 32 random bytes the engine encrypts its databases and session files
 * with (rust/omnicore/src/at_rest), and this app its drafts. Made once, kept wrapped (AES-GCM)
 * by an Android Keystore key in the app's no-backup folder. The Keystore key asks for no
 * screen unlock, so syncing and notifications keep working with the phone locked; it never
 * leaves the phone's secure hardware and is never backed up (nor is anything of the app's: see
 * data_extraction_rules.xml), so an encrypted copy can't be opened anywhere else.
 *
 * When the key can't be had (Keystore error, wrapped key unreadable), [get] answers null: the
 * engine then works on its files as they are (plain ones stay plain) and refuses encrypted ones
 * rather than lose them; the wrapped key is never deleted or replaced, and the next start tries
 * again.
 */
object DataKey {
    private const val TAG = "Omnichat"
    private const val ALIAS = "mosaik_data_key"
    private const val FILE = "data-key.bin"
    private const val VERSION: Byte = 1
    private val AAD = "mosaik data key v1".toByteArray()

    private val lock = Any()
    @Volatile private var tried = false
    @Volatile private var key: ByteArray? = null

    /** The key (asked of the Keystore once per process), or null when it can't be had now. */
    fun get(context: Context): ByteArray? {
        if (tried) return key
        synchronized(lock) {
            if (!tried) {
                key = runCatching { load(context.applicationContext) }
                    .onFailure { Log.w(TAG, "Data key unavailable (${it.javaClass.simpleName}): data stays as it is") }
                    .getOrNull()
                tried = true
            }
            return key
        }
    }

    private fun file(context: Context) = File(context.noBackupFilesDir, FILE)

    private fun load(context: Context): ByteArray {
        val f = file(context)
        // Kept even when it can't be opened: it may open at the next start.
        if (f.exists()) return unwrap(f.readBytes())
        val fresh = ByteArray(32).also { SecureRandom().nextBytes(it) }
        val blob = wrap(fresh)
        check(unwrap(blob).contentEquals(fresh)) { "wrapped key check" }
        val tmp = File(f.parentFile, "$FILE.new")
        FileOutputStream(tmp).use { out ->
            out.write(blob)
            out.fd.sync()
        }
        check(tmp.renameTo(f)) { "wrapped key not saved" }
        // Read back from disk before the engine encrypts anything with it.
        check(unwrap(f.readBytes()).contentEquals(fresh)) { "saved key check" }
        return fresh
    }

    private fun keystore() = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }

    private fun wrappingKey(create: Boolean): SecretKey {
        (keystore().getKey(ALIAS, null) as? SecretKey)?.let { return it }
        check(create) { "Keystore key missing" }
        val spec = KeyGenParameterSpec.Builder(ALIAS, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
            .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
            .setKeySize(256)
            .setUserAuthenticationRequired(false)
            .build()
        return KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore").apply { init(spec) }.generateKey()
    }

    /** VERSION, IV length, IV, then AES-GCM of the key. */
    private fun wrap(plain: ByteArray): ByteArray {
        val c = Cipher.getInstance("AES/GCM/NoPadding")
        c.init(Cipher.ENCRYPT_MODE, wrappingKey(create = true))
        c.updateAAD(AAD)
        val ct = c.doFinal(plain)
        val iv = c.iv
        return byteArrayOf(VERSION, iv.size.toByte()) + iv + ct
    }

    private fun unwrap(blob: ByteArray): ByteArray {
        check(blob.size > 2 && blob[0] == VERSION) { "unknown wrapped key" }
        val ivLen = blob[1].toInt()
        check(ivLen in 12..16 && blob.size == 2 + ivLen + 32 + 16) { "wrapped key size" }
        val c = Cipher.getInstance("AES/GCM/NoPadding")
        c.init(Cipher.DECRYPT_MODE, wrappingKey(create = false), GCMParameterSpec(128, blob, 2, ivLen))
        c.updateAAD(AAD)
        return c.doFinal(blob, 2 + ivLen, blob.size - 2 - ivLen).also { check(it.size == 32) { "key size" } }
    }

    // ---- Small values the app keeps itself (drafts) ----

    private const val SEALED = "e1:"
    @Volatile private var textKey: SecretKeySpec? = null

    /** A key of its own for the app's texts, derived from the data key. */
    private fun textKey(context: Context): SecretKeySpec? {
        textKey?.let { return it }
        val k = get(context) ?: return null
        val mac = Mac.getInstance("HmacSHA256").apply { init(SecretKeySpec(k, "HmacSHA256")) }
        return SecretKeySpec(mac.doFinal("mosaik app texts v1".toByteArray()), "AES").also { textKey = it }
    }

    fun isSealed(value: String) = value.startsWith(SEALED)

    /** Encrypts the plain string values of [prefs] whose key [pick] takes (once the key is there). */
    fun sealPlain(context: Context, prefs: android.content.SharedPreferences, pick: (String) -> Boolean) {
        if (get(context) == null) return
        val plain = prefs.all.mapNotNull { (k, v) -> (v as? String)?.takeIf { pick(k) && !isSealed(it) }?.let { k to it } }
        if (plain.isEmpty()) return
        val e = prefs.edit()
        plain.forEach { (k, v) -> e.putString(k, seal(context, v)) }
        e.apply()
    }

    /** [plain] encrypted ("e1:…"), or as it is when there is no key. */
    fun seal(context: Context, plain: String): String {
        val k = textKey(context) ?: return plain
        return runCatching {
            val iv = ByteArray(12).also { SecureRandom().nextBytes(it) }
            val c = Cipher.getInstance("AES/GCM/NoPadding")
            c.init(Cipher.ENCRYPT_MODE, k, GCMParameterSpec(128, iv))
            SEALED + android.util.Base64.encodeToString(iv + c.doFinal(plain.toByteArray()), android.util.Base64.NO_WRAP)
        }.getOrDefault(plain)
    }

    /** The text of a value [seal] made (a plain one as it is); null when it can't be opened now. */
    fun open(context: Context, value: String): String? {
        if (!isSealed(value)) return value
        val k = textKey(context) ?: return null
        return runCatching {
            val raw = android.util.Base64.decode(value.substring(SEALED.length), android.util.Base64.NO_WRAP)
            val c = Cipher.getInstance("AES/GCM/NoPadding")
            c.init(Cipher.DECRYPT_MODE, k, GCMParameterSpec(128, raw, 0, 12))
            String(c.doFinal(raw, 12, raw.size - 12))
        }.getOrNull()
    }
}
