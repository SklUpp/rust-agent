# JNI entry points are looked up by symbol name and must survive shrinking.
-keep class dev.aragent.core.nativebridge.AragentJni { *; }
-keep class dev.aragent.core.nativebridge.RouterJni { *; }
-keep interface dev.aragent.core.nativebridge.FrameSink { *; }
-keep class * implements dev.aragent.core.nativebridge.FrameSink { *; }
-keepclasseswithmembernames,includedescriptorclasses class * {
    native <methods>;
}

# Annotation and signature metadata is read reflectively by Compose codegen and
# kotlinx.serialization.
-keepattributes *Annotation*, InnerClasses, EnclosingMethod, Signature, Exceptions
-keepattributes RuntimeVisibleAnnotations, RuntimeVisibleParameterAnnotations
-keepattributes RuntimeInvisibleAnnotations, RuntimeInvisibleParameterAnnotations
-keepattributes AnnotationDefault

# Compose libraries ship their own consumer rules; keep @Composable metadata used by
# the runtime when R8 full mode strips attributes.
-keepclassmembers class androidx.compose.runtime.** {
    @androidx.compose.runtime.Composable <methods>;
}

# kotlinx.serialization: keep serializers and companion factories for the models
# exchanged over RPC (core/data/RpcModels.kt and friends).
-dontwarn org.jetbrains.annotations.**
-dontnote kotlinx.serialization.**
-keepclassmembers class kotlinx.serialization.json.** {
    *** Companion;
}
-keepclasseswithmembers class kotlinx.serialization.json.** {
    kotlinx.serialization.KSerializer serializer(...);
}
-keep,includedescriptorclasses class dev.aragent.**$$serializer { *; }
-keepclassmembers class dev.aragent.** {
    *** Companion;
}
-keepclasseswithmembers class dev.aragent.** {
    kotlinx.serialization.KSerializer serializer(...);
}
