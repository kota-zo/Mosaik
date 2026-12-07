package app.omnichat

import android.content.ContentValues
import android.content.Context
import android.net.Uri
import android.os.Build
import android.os.Environment
import android.provider.MediaStore
import android.webkit.MimeTypeMap
import java.io.File

/**
 * Saves a received photo, video, voice note or file, or a story, to the phone's shared
 * storage (Pictures/Omnichat, Movies/Omnichat, Music/Omnichat or Download/Omnichat), as the
 * official apps' "Save" does. Needs no permission on Android 10+.
 */
object GallerySaver {
    fun save(context: Context, file: File, mimeType: String, displayName: String = file.name): Uri {
        val mime = mimeType.ifEmpty {
            MimeTypeMap.getSingleton().getMimeTypeFromExtension(file.extension.lowercase()) ?: "application/octet-stream"
        }
        val (collection, dir) = when {
            mime.startsWith("image/") -> MediaStore.Images.Media.EXTERNAL_CONTENT_URI to Environment.DIRECTORY_PICTURES
            mime.startsWith("video/") -> MediaStore.Video.Media.EXTERNAL_CONTENT_URI to Environment.DIRECTORY_MOVIES
            mime.startsWith("audio/") -> MediaStore.Audio.Media.EXTERNAL_CONTENT_URI to Environment.DIRECTORY_MUSIC
            else -> MediaStore.Downloads.EXTERNAL_CONTENT_URI to Environment.DIRECTORY_DOWNLOADS
        }
        val name = withExtension(displayName.ifEmpty { file.name }, mime)
        val values = ContentValues().apply {
            put(MediaStore.MediaColumns.DISPLAY_NAME, name)
            put(MediaStore.MediaColumns.MIME_TYPE, mime)
            if (Build.VERSION.SDK_INT >= 29) {
                put(MediaStore.MediaColumns.RELATIVE_PATH, "$dir/Mosaik")
                put(MediaStore.MediaColumns.IS_PENDING, 1)
            }
        }
        // The engine hands the copy to save, and refuses without Premium (checked there, not
        // only in the app).
        val copy = File(kotlinx.coroutines.runBlocking { OmniApp.instance.core() }.mediaExport(file.path, name))
        val resolver = context.contentResolver
        val uri = resolver.insert(collection, values) ?: run { copy.delete(); error("could not create the file") }
        try {
            resolver.openOutputStream(uri)!!.use { out -> copy.inputStream().use { it.copyTo(out) } }
            if (Build.VERSION.SDK_INT >= 29) {
                resolver.update(uri, ContentValues().apply { put(MediaStore.MediaColumns.IS_PENDING, 0) }, null, null)
            }
        } catch (e: Exception) {
            resolver.delete(uri, null, null)
            throw e
        } finally {
            copy.delete()
        }
        return uri
    }

    private fun withExtension(name: String, mime: String): String {
        if (name.contains('.')) return name
        val ext = MimeTypeMap.getSingleton().getExtensionFromMimeType(mime) ?: return name
        return "$name.$ext"
    }
}
