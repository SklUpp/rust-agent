package dev.aragent.feature.router

import android.annotation.SuppressLint
import android.net.Uri
import android.webkit.ConsoleMessage
import android.webkit.CookieManager
import android.webkit.RenderProcessGoneDetail
import android.webkit.WebChromeClient
import android.webkit.WebResourceRequest
import android.webkit.WebResourceResponse
import android.webkit.WebSettings
import android.webkit.WebStorage
import android.webkit.WebView
import androidx.browser.customtabs.CustomTabsIntent
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Button
import androidx.compose.material3.ElevatedCard
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.viewinterop.AndroidView
import androidx.compose.ui.unit.dp
import androidx.webkit.WebResourceErrorCompat
import androidx.webkit.WebViewClientCompat
import androidx.webkit.WebViewFeature
import dev.aragent.core.data.log.AragentLog
import dev.aragent.core.data.router.RouterUrlGuard

@SuppressLint("SetJavaScriptEnabled")
@Composable
fun RouterScreen(
    state: RouterUiState,
    managementKey: String,
    onStart: () -> Unit,
    onStop: () -> Unit,
    onRefresh: () -> Unit,
    onDismissError: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val context = LocalContext.current
    val expectedPort = state.expectedPort
    val webView = remember(expectedPort) {
        WebView(context).apply {
            settings.javaScriptEnabled = true
            settings.domStorageEnabled = true
            settings.allowFileAccess = false
            settings.allowContentAccess = false
            settings.mixedContentMode = WebSettings.MIXED_CONTENT_NEVER_ALLOW
            webChromeClient = object : WebChromeClient() {
                override fun onConsoleMessage(consoleMessage: ConsoleMessage): Boolean {
                    val msg = "WebView JS [${consoleMessage.messageLevel()}] ${consoleMessage.sourceId()}:${consoleMessage.lineNumber()} ${consoleMessage.message()}"
                    when (consoleMessage.messageLevel()) {
                        ConsoleMessage.MessageLevel.ERROR -> AragentLog.e(AragentLog.TAG_WEB, msg)
                        ConsoleMessage.MessageLevel.WARNING -> AragentLog.w(AragentLog.TAG_WEB, msg)
                        else -> AragentLog.d(AragentLog.TAG_WEB, msg)
                    }
                    return true
                }
            }
            webViewClient = object : WebViewClientCompat() {
                override fun shouldOverrideUrlLoading(
                    view: WebView,
                    request: WebResourceRequest,
                ): Boolean {
                    if (!request.isForMainFrame) return false
                    val url = request.url.toString()
                    return when {
                        RouterUrlGuard.isAllowedPanelUrl(url, expectedPort) -> false
                        RouterUrlGuard.isExternalHttps(url) -> {
                            AragentLog.i(AragentLog.TAG_WEB, "Launching CustomTab for OAuth URL")
                            CustomTabsIntent.Builder().build().launchUrl(context, Uri.parse(url))
                            true
                        }
                        else -> {
                            AragentLog.w(AragentLog.TAG_WEB, "Blocked WebView navigation to $url")
                            true
                        }
                    }
                }

                override fun onPageFinished(view: WebView, url: String?) {
                    AragentLog.d(AragentLog.TAG_WEB, "WebView onPageFinished url=$url")
                    val current = view.url
                    if (current != null && RouterUrlGuard.isAllowedPanelUrl(current, expectedPort)) {
                        view.evaluateJavascript(AUTO_SUBMIT_PANEL_JS, null)
                    }
                }

                override fun onReceivedError(
                    view: WebView,
                    request: WebResourceRequest,
                    error: WebResourceErrorCompat,
                ) {
                    val code = if (WebViewFeature.isFeatureSupported(WebViewFeature.WEB_RESOURCE_ERROR_GET_CODE)) {
                        error.errorCode
                    } else {
                        -1
                    }
                    val desc = if (WebViewFeature.isFeatureSupported(WebViewFeature.WEB_RESOURCE_ERROR_GET_DESCRIPTION)) {
                        error.description.toString()
                    } else {
                        "unknown"
                    }
                    AragentLog.w(AragentLog.TAG_WEB, "WebView resource error url=${request.url} code=$code desc=$desc")
                }

                override fun onReceivedHttpError(
                    view: WebView,
                    request: WebResourceRequest,
                    errorResponse: WebResourceResponse,
                ) {
                    AragentLog.w(AragentLog.TAG_WEB, "WebView HTTP ${errorResponse.statusCode} url=${request.url}")
                }

                override fun onRenderProcessGone(
                    view: WebView,
                    detail: RenderProcessGoneDetail,
                ): Boolean {
                    AragentLog.e(AragentLog.TAG_WEB, "WebView render process gone didCrash=${detail.didCrash()}")
                    return true
                }
            }
        }
    }

    LaunchedEffect(state.panelUrl, expectedPort, managementKey) {
        val panel = state.panelUrl ?: return@LaunchedEffect
        if (RouterUrlGuard.isAllowedPanelUrl(panel, expectedPort)) {
            AragentLog.i(AragentLog.TAG_WEB, "Loading management panel $panel")
            webView.loadUrl(panel, mapOf(HEADER_AUTHORIZATION to "Bearer $managementKey"))
        } else {
            AragentLog.w(AragentLog.TAG_WEB, "Rejected disallowed panel URL: $panel")
        }
    }
    DisposableEffect(Unit) {
        onDispose {
            webView.stopLoading()
            CookieManager.getInstance().removeAllCookies(null)
            WebStorage.getInstance().deleteAllData()
            webView.clearCache(true)
            webView.clearFormData()
            webView.clearHistory()
            webView.destroy()
        }
    }

    Column(modifier = modifier.fillMaxSize().padding(12.dp)) {
        ElevatedCard(modifier = Modifier.fillMaxWidth()) {
            Column(modifier = Modifier.padding(12.dp)) {
                Text("Router", style = MaterialTheme.typography.titleMedium)
                Text("Status: ${state.status}")
                state.baseUrl?.let { Text(it, style = MaterialTheme.typography.bodySmall) }
            }
        }

        state.error?.let { message ->
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Text(message, color = MaterialTheme.colorScheme.error)
                TextButton(onClick = onDismissError) { Text("Dismiss") }
            }
        }

        Row(
            modifier = Modifier.fillMaxWidth().padding(vertical = 8.dp),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Button(onClick = onStart, enabled = !state.busy) { Text("Start") }
            Button(onClick = onStop, enabled = !state.busy) { Text("Stop") }
            TextButton(onClick = onRefresh) { Text("Refresh") }
        }

        if (state.panelUrl != null) {
            AndroidView(
                factory = { webView },
                modifier = Modifier.weight(1f).fillMaxWidth(),
            )
        } else {
            Text(
                "Router is not running. Start it to manage providers.",
                modifier = Modifier.padding(top = 16.dp),
            )
        }
    }
}

private const val HEADER_AUTHORIZATION = "Authorization"

/**
 * The router converts the Authorization header into an HttpOnly session
 * cookie. The panel still renders its key form in some builds, so submit it
 * with a non-secret placeholder; the server upgrades the cookie session and
 * no real secret ever enters the DOM, storage, JS or a URL.
 */
private const val AUTO_SUBMIT_PANEL_JS = """
(function () {
  var attempts = 0;
  function unlock() {
    var input = document.querySelector('input[name="cpa-management-key"]');
    if (!input) {
      if (++attempts < 20) setTimeout(unlock, 100);
      return;
    }
    var setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set;
    setter.call(input, 'aragent-cookie-session');
    input.dispatchEvent(new Event('input', { bubbles: true }));
    input.dispatchEvent(new Event('change', { bubbles: true }));
    requestAnimationFrame(function () {
      var form = input.form;
      if (!form) return;
      if (typeof form.requestSubmit === 'function') form.requestSubmit();
      else form.submit();
    });
  }
  unlock();
})();
"""
