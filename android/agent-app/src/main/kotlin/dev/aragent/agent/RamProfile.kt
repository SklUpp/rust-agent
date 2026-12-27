package dev.aragent.agent

import android.app.ActivityManager
import android.content.Context

/** Total device RAM at or above which the high-RAM profile is selected. */
internal const val HIGH_RAM_THRESHOLD_BYTES: Long = 8L * 1024L * 1024L * 1024L

private const val BYTES_PER_MIB: Long = 1024L * 1024L

/** Pure profile threshold: 8 GiB or more is high, anything unknown/less is low. */
internal fun isHighRamProfile(totalMemBytes: Long): Boolean =
    totalMemBytes >= HIGH_RAM_THRESHOLD_BYTES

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
