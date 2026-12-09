package dev.aragent.feature.sessions

/** File name offered to the SAF picker for a session archive export. */
internal fun sessionArchiveName(timestampMillis: Long): String = "aragent-session-$timestampMillis.zip"

/** True when the exported HTML was produced from [sessionPath]. */
internal fun exportDependsOnSession(exportedSessionPath: String?, sessionPath: String): Boolean =
    exportedSessionPath != null && exportedSessionPath == sessionPath
