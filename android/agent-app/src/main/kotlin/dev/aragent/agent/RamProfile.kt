package dev.aragent.agent

import android.app.ActivityManager
import android.content.Context

private const val BYTES_PER_MIB: Long = 1024L * 1024L


/** Exact MiB conversion; non-positive/unknown readings map to 0 (low profile). */
internal fun totalMemMbFromBytes(totalMemBytes: Long): Long =
    if (totalMemBytes <= 0L) 0L else totalMemBytes / BYTES_PER_MIB

/** Device total RAM in MiB from [ActivityManager.MemoryInfo.totalMem]; 0 when unavailable. */
internal fun deviceTotalMemMb(context: Context): Long {
    val activityManager = context.getSystemService(ActivityManager::class.java) ?: return 0L
    val info = ActivityManager.MemoryInfo()
    activityManager.getMemoryInfo(info)
    return totalMemMbFromBytes(info.totalMem)
}
