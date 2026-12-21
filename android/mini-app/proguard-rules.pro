# JNI entry points are resolved by symbol name.
-keep class dev.aragent.mini.MiniAgentJni { *; }
-keep class dev.aragent.core.nativebridge.RouterJni { *; }
-keepclasseswithmembernames,includedescriptorclasses class * {
    native <methods>;
}

# AIDL Binder contract and generated stubs.
-keep interface dev.aragent.mini.IMiniAgent { *; }
-keep class dev.aragent.mini.IMiniAgent$Stub { *; }
-keep class dev.aragent.mini.IMiniAgent$Stub$Proxy { *; }
-keep class dev.aragent.mini.MiniAgentService { *; }

-keepattributes *Annotation*, InnerClasses, EnclosingMethod, Signature, Exceptions
-keepclassmembers class androidx.compose.runtime.** {
    @androidx.compose.runtime.Composable <methods>;
}
-dontwarn org.jetbrains.annotations.**
-dontnote kotlinx.serialization.**
