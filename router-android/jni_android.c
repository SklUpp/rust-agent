//go:build android

// JNI bridge for dev.aragent.core.nativebridge.RouterJni. Compiled into
// librouter.so on Android only; jni.h comes from the NDK sysroot (CI sets
// CGO_CFLAGS). The C ABI above stays the single implementation.

#include <android/log.h>
#include <jni.h>
#include <stdlib.h>
#include <string.h>

#define ROUTER_LOG_TAG "AragentRouter"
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

static jstring router_oom_jstring(JNIEnv *env) {
    __android_log_write(ANDROID_LOG_ERROR, ROUTER_LOG_TAG, "JNI OOM converting router result");
    jstring result = (*env)->NewStringUTF(env, "{\"status\":\"error\",\"error\":\"out of memory\"}");
    if (result == NULL) {
        (*env)->ExceptionClear(env);
        result = (*env)->NewStringUTF(env, "{}");
    }
    return result;
}

// Decode standard UTF-8 into UTF-16 code units and build the JNI string with
// NewString. NewStringUTF expects modified UTF-8 (no 4-byte sequences, no
// NUL), which used to replace every non-BMP rune (emoji, CJK extensions) with
// '?'. Invalid, overlong, surrogate and truncated sequences still become '?'.
static jstring router_new_jstring(JNIEnv *env, const char *utf8) {
    if (utf8 == NULL) {
        utf8 = "";
    }
    size_t n = strlen(utf8);
    if (n > (size_t)0x7fffffffU) {
        return router_oom_jstring(env);
    }
    jchar *units = (jchar *)malloc((n + 1) * sizeof(jchar));
    if (units == NULL) {
        return router_oom_jstring(env);
    }
    size_t out = 0;
    for (size_t i = 0; i < n;) {
        unsigned char b = (unsigned char)utf8[i];
        if (b < 0x80) {
            units[out++] = (jchar)b;
            i++;
            continue;
        }
        int len;
        unsigned int cp;
        if ((b & 0xE0) == 0xC0) {
            len = 2;
            cp = b & 0x1Fu;
        } else if ((b & 0xF0) == 0xE0) {
            len = 3;
            cp = b & 0x0Fu;
        } else if ((b & 0xF8) == 0xF0) {
            len = 4;
            cp = b & 0x07u;
        } else {
            units[out++] = (jchar)'?';
            i++;
            continue;
        }
        if (i + (size_t)len > n) {
            units[out++] = (jchar)'?';
            i++;
            continue;
        }
        int valid = 1;
        for (int k = 1; k < len; k++) {
            unsigned char c = (unsigned char)utf8[i + (size_t)k];
            if ((c & 0xC0) != 0x80) {
                valid = 0;
                break;
            }
            cp = (cp << 6) | (c & 0x3Fu);
        }
        if (!valid || cp > 0x10FFFFu || (cp >= 0xD800u && cp <= 0xDFFFu) ||
            (len == 2 && cp < 0x80u) || (len == 3 && cp < 0x800u) || (len == 4 && cp < 0x10000u)) {
            units[out++] = (jchar)'?';
            i++;
            continue;
        }
        if (len == 4) {
            cp -= 0x10000u;
            units[out++] = (jchar)(0xD800u + (cp >> 10));
            units[out++] = (jchar)(0xDC00u + (cp & 0x3FFu));
        } else {
            units[out++] = (jchar)cp;
        }
        i += (size_t)len;
    }
    jstring result = (*env)->NewString(env, units, (jsize)out);
    free(units);
    if (result == NULL) {
        (*env)->ExceptionClear(env);
        result = router_oom_jstring(env);
    }
    return result;
}

static jstring router_c_to_jstring(JNIEnv *env, char *value) {
    jstring result;
    if (value == NULL) {
        __android_log_write(ANDROID_LOG_ERROR, ROUTER_LOG_TAG, "Router C ABI returned NULL");
        result = (*env)->NewStringUTF(env, "{\"status\":\"error\",\"error\":\"empty router result\"}");
    } else {
        result = router_new_jstring(env, value);
        FreeCString(value);
    }
    return result;
}

JNIEXPORT jstring JNICALL
Java_dev_aragent_core_nativebridge_RouterJni_nativeStartRouter(JNIEnv *env, jobject thiz, jstring configJson) {
    (void)thiz;
    __android_log_write(ANDROID_LOG_INFO, ROUTER_LOG_TAG, "JNI nativeStartRouter enter");
    char *input = router_jstring_to_c(env, configJson);
    char *output = StartRouter(input);
    free(input);
    return router_c_to_jstring(env, output);
}

JNIEXPORT jint JNICALL
Java_dev_aragent_core_nativebridge_RouterJni_nativeStopRouter(JNIEnv *env, jobject thiz) {
    (void)env;
    (void)thiz;
    __android_log_write(ANDROID_LOG_INFO, ROUTER_LOG_TAG, "JNI nativeStopRouter enter");
    return (jint)StopRouter();
}

JNIEXPORT jstring JNICALL
Java_dev_aragent_core_nativebridge_RouterJni_nativeRouterStatus(JNIEnv *env, jobject thiz) {
    (void)thiz;
    return router_c_to_jstring(env, RouterStatus());
}
