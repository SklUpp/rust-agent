# JNI entry points are resolved by symbol name.
-keep class dev.aragent.agent.AgentNative { *; }
-keep class dev.aragent.core.nativebridge.RouterJni { *; }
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
