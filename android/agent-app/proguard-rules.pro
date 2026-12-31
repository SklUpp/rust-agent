# JNI entry points are resolved by symbol name.
-keep class dev.aragent.agent.AgentNative { *; }
-keepclasseswithmembernames,includedescriptorclasses class * {
    native <methods>;
}

# AIDL Binder contract and generated stubs.
-keep interface dev.aragent.agent.IAgentService { *; }
-keep class dev.aragent.agent.IAgentService$Stub { *; }
-keep class dev.aragent.agent.IAgentService$Stub$Proxy { *; }
-keep class dev.aragent.agent.AgentService { *; }

-keepattributes *Annotation*, InnerClasses, EnclosingMethod, Signature, Exceptions
-keepclassmembers class androidx.compose.runtime.** {
    @androidx.compose.runtime.Composable <methods>;
}
-dontwarn org.jetbrains.annotations.**
-dontnote kotlinx.serialization.**

# kotlinx.serialization: generated serializers and @Serializable DTOs are
# reached reflectively by name (serializer(), Companion) and must survive
# shrinking/obfuscation. Standard keeps from the kotlinx-serialization
# README, scoped to the app's own packages.
-keep,includedescriptorclasses class dev.aragent.**$$serializer { *; }
-keepclassmembers class dev.aragent.** {
    *** Companion;
}
-keepclasseswithmembernames class dev.aragent.** {
    @kotlinx.serialization.Serializable <fields>;
}
-keepclassmembers,allowobfuscation class * {
    @kotlinx.serialization.Transient <fields>;
}
-keepclassmembers class * {
    @kotlinx.serialization.internal.NamedThreadLocal <fields>;
}
-if class * extends kotlinx.serialization.Serializer {
    static kotlinx.serialization.KSerializer serializer(...);
}
-keepclassmembers class <1> {
    static kotlinx.serialization.KSerializer serializer(...);
}
-keepclassmembers class ** {
    kotlinx.serialization.Serializer serializer(...);
}
