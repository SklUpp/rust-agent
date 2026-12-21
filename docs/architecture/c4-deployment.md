---
title: "C4 Deployment — Android APK"
kind: architecture
status: active
date: 2026-12-21
updated: 2026-12-21
domain: android
---

# C4 Deployment — процессы APK на устройстве

Диаграмма уровня C4 Deployment: процессы `app` и `:router`, файловое хранилище и внешний
контур LLM-провайдеров.

```mermaid
C4Deployment
  title Развёртывание Aragent на Android

  Deployment_Node(phone, "Android устройство", "arm64-v8a, API 26+") {
    Deployment_Node(app, "Процесс app", "dev.aragent.app") {
      Container(ui, "Compose UI", "Kotlin", "Основной интерфейс")
      Container(svc, "AgentForegroundService", "Android specialUse", "Владелец runtime")
      Container(jni, "libaragent.so", "Rust", "RPC и agent runtime")
    }

    Deployment_Node(routerProc, "Процесс :router", "android:process=:router") {
      Container(rsvc, "RouterService", "Android Service", "IPC через Messenger")
      Container(rso, "librouter.so", "Go c-shared", "CLIProxyAPI и management panel")
    }

    ContainerDb(files, "filesDir", "App-private storage", "aragent, workspaces, router, logs")
  }

  Deployment_Node(remote, "Внешний контур", "Internet") {
    Container(providers, "LLM providers", "HTTPS API", "Модели и OAuth")
  }

  Rel(ui, svc, "Binder", "same app")
  Rel(svc, jni, "JNI", "in-process")
  Rel(svc, rsvc, "Messenger IPC", "cross-process")
  Rel(rsvc, rso, "JNI", "in-process")
  Rel(jni, rso, "HTTP 127.0.0.1:8199", "loopback")
  Rel(jni, files, "Читает и пишет", "POSIX FS")
  Rel(rso, files, "Конфиг и логи роутера", "POSIX FS")
  Rel(rso, providers, "Проксирует HTTPS", "Internet")
```

## Замечания по развёртыванию

- `AgentForegroundService` объявлен как `specialUse` (`android/core/native/src/main/AndroidManifest.xml:7`).
- `RouterService` работает в отдельном процессе `:router` (`android/core/native/src/main/AndroidManifest.xml:16-18`).
- Параметры APK: `minSdk 26`, `targetSdk 28`, `arm64-v8a`, `useLegacyPackaging = true`
  (`android/app/build.gradle.kts:12-45`).
- `libaragent.so`, `librouter.so`, `libaragent_py.so`, `libaragent_qjs.so` и `python314.zip`
  собираются в CI (`.github/workflows/android-apk.yml`) и проверяются на 16 KB выравнивание.
