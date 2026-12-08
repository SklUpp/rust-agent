# JNI entry points are looked up by symbol name and must survive shrinking.
-keep class dev.aragent.core.nativebridge.AragentJni { *; }
-keep class dev.aragent.core.nativebridge.RouterJni { *; }
-keep interface dev.aragent.core.nativebridge.FrameSink { *; }
-keep class * implements dev.aragent.core.nativebridge.FrameSink { *; }
