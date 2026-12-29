package dev.aragent.agent

import android.content.Context
import android.graphics.BitmapFactory
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import java.io.File

private const val STAGED_THUMBNAIL_MAX_PX = 256

/**
 * Sampled thumbnail decode for a staged (large) attachment that
 * carries no inline base64 payload. Single-component staging
 * names only; private staging dir under filesDir. Null when the
 * name is unsafe, the file is missing, or decoding fails.
 */
internal fun decodeStagedThumbnail(context: Context, stagedPath: String): ImageBitmap? {
    val safe = stagedPath.isNotBlank() && !stagedPath.contains('/') && !stagedPath.contains("..")
    val file = if (safe) File(context.filesDir, "agent/staging/$stagedPath") else null
    return file?.takeIf { it.isFile }?.let { stagingFile ->
        val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        BitmapFactory.decodeFile(stagingFile.absolutePath, bounds)
        if (bounds.outWidth <= 0 || bounds.outHeight <= 0) {
            null
        } else {
            var sample = 1
            while (
                bounds.outWidth / sample > STAGED_THUMBNAIL_MAX_PX ||
                bounds.outHeight / sample > STAGED_THUMBNAIL_MAX_PX
            ) {
                sample *= 2
            }
            val options = BitmapFactory.Options().apply { inSampleSize = sample }
            BitmapFactory.decodeFile(stagingFile.absolutePath, options)?.asImageBitmap()
        }
    }
}
