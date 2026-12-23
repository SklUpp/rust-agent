package dev.aragent.feature.sessions

/** File name offered to the SAF picker for a session archive export. */
internal fun sessionArchiveName(timestampMillis: Long): String = "aragent-session-$timestampMillis.zip"

/** True when the exported HTML was produced from [sessionPath]. */
internal fun exportDependsOnSession(exportedSessionPath: String?, sessionPath: String): Boolean =
    exportedSessionPath != null && exportedSessionPath == sessionPath

/** True when a state update moved to a session other than the export's owner. */
internal fun exportBelongsToAnotherSession(
    exportedSessionPath: String?,
    sessionFile: String?,
): Boolean = exportedSessionPath != null && exportedSessionPath != sessionFile

/** True when a late export response still matches the active session. */
internal fun exportResponseStillOwned(
    currentSessionFile: String?,
    exportingSession: String?,
): Boolean = currentSessionFile == exportingSession
