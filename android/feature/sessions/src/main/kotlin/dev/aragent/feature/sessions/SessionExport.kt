package dev.aragent.feature.sessions

/** File name offered to the SAF picker for a session archive export. */
internal fun sessionArchiveName(timestampMillis: Long): String = "aragent-session-$timestampMillis.zip"
