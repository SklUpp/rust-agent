//go:build android

// JNI bridge for dev.aragent.core.nativebridge.RouterJni. Compiled into
// librouter.so on Android only; jni.h comes from the NDK sysroot (CI sets
// CGO_CFLAGS). The C ABI above stays the single implementation.

#include <jni.h>
#include <stdlib.h>
#include <string.h>

extern char *StartRouter(char *configJson);
extern int StopRouter(void);
extern char *RouterStatus(void);
extern void FreeCString(char *s);

static char *router_jstring_to_c(JNIEnv *env, jstring value) {
    if (value == NULL) {
        return NULL;
    }
    const char *chars = (*env)->GetStringUTFChars(env, value, NULL);
    if (chars == NULL) {
        return NULL;
    }
    char *copy = strdup(chars);
    (*env)->ReleaseStringUTFChars(env, value, chars);
    return copy;
}

static jstring router_c_to_jstring(JNIEnv *env, char *value) {
    const char *text = value != NULL ? value : "{\"status\":\"error\",\"error\":\"empty router result\"}";
    jstring result = (*env)->NewStringUTF(env, text);
    if (value != NULL) {
        FreeCString(value);
    }
    return result;
}

JNIEXPORT jstring JNICALL
Java_dev_aragent_core_nativebridge_RouterJni_nativeStartRouter(JNIEnv *env, jobject thiz, jstring configJson) {
    (void)thiz;
    char *input = router_jstring_to_c(env, configJson);
    char *output = StartRouter(input);
    free(input);
    return router_c_to_jstring(env, output);
}

JNIEXPORT jint JNICALL
Java_dev_aragent_core_nativebridge_RouterJni_nativeStopRouter(JNIEnv *env, jobject thiz) {
    (void)env;
    (void)thiz;
    return (jint)StopRouter();
}

JNIEXPORT jstring JNICALL
Java_dev_aragent_core_nativebridge_RouterJni_nativeRouterStatus(JNIEnv *env, jobject thiz) {
    (void)thiz;
    return router_c_to_jstring(env, RouterStatus());
}
