# JNI entry points are looked up by symbol name and must survive shrinking.
-keep class dev.aragent.core.nativebridge.RouterJni { *; }
