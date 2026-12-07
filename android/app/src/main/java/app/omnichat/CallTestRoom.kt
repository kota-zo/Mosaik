package app.omnichat

import android.content.Context
import android.database.sqlite.SQLiteDatabase
import java.io.File
import java.util.UUID

/** Read-only exact lookup used by the DUMP-protected test receiver. */
internal object CallTestRoom {
    private const val CANDIDATES = """
        SELECT p.mxid, p.id, p.name, g.name, r.contact_name, r.nickname, r.profile_name
        FROM portal p
        LEFT JOIN ghost g ON g.bridge_id=p.bridge_id AND g.id=p.id
        LEFT JOIN signalmeow_recipients r ON r.aci_uuid=p.id AND (p.receiver='' OR r.account_id=p.receiver)
        WHERE p.room_type='dm' AND p.mxid IS NOT NULL AND p.mxid!=''
          AND (r.e164_number IN (?, ?) OR
               (COALESCE(r.e164_number,'')='' AND EXISTS (
                SELECT 1 FROM json_each(g.identifiers) WHERE value=?)))
    """

    private fun open(file: File) = SQLiteDatabase.openDatabase(file.path, null,
        SQLiteDatabase.OPEN_READONLY or SQLiteDatabase.NO_LOCALIZED_COLLATORS)

    fun resolve(context: Context, network: String, contact: String?, name: String?): Int {
        if (!GoSide.callTestLogging() || network != "signal" || contact == null ||
            !Regex("""\+[1-9][0-9]{4,14}""").matches(contact)) return 4
        val data = File(context.filesDir, "core")
        return try {
            val matches = linkedSetOf<String>()
            var nameMatched = name.isNullOrBlank()
            open(File(data, "net-signal.db")).use { db ->
                db.rawQuery(CANDIDATES, arrayOf(contact, contact.substring(1), "tel:$contact")).use { rows ->
                    while (rows.moveToNext()) {
                        // Only ACI portals can be dialed. Group IDs and PNI portals are excluded.
                        val id = rows.getString(1)
                        if (runCatching { UUID.fromString(id).toString() }.getOrNull() != id) continue
                        matches.add(rows.getString(0))
                        if (!name.isNullOrBlank() && (2..6).any { name.equals(rows.getString(it), ignoreCase = true) }) nameMatched = true
                    }
                }
            }
            if (matches.isEmpty()) return 2
            if (matches.size != 1) return 3
            if (!nameMatched) return 6
            val room = matches.single()
            open(File(data, "inbox.db")).use { db ->
                db.rawQuery("SELECT 1 FROM room WHERE room_id=? AND network='signal' AND is_dm=1 AND kind='chat'", arrayOf(room)).use {
                    if (!it.moveToFirst()) return 2
                }
            }
            val base = context.getExternalFilesDir(null) ?: return 5
            val dir = File(base, "call-probe").apply { mkdirs() }
            val tmp = File(dir, "resolved-room.tmp")
            tmp.writeText(room + "\n")
            if (tmp.renameTo(File(dir, "resolved-room"))) 1 else 5
        } catch (_: Exception) {
            5
        }
    }
}
